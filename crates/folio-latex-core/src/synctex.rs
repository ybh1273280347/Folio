//! Bidirectional SyncTeX lookups (source ↔ PDF) with `.bbl` → `.bib` redirection,
//! `minted` cache fallback, scaled-box measurement correction, and paragraph
//! blank-line snapping.
//!
//! Adapted from Lattice (`src-tauri/lattice-core/src/latex/synctex.rs`, Apache-2.0).

use crate::synctex_records as records;
use crate::tex_env;
use crate::{PdfSyncTarget, SyncTexTarget};
use regex::Regex;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, LazyLock};

pub use crate::synctex_records::clear_synctex_cache;

const POINT_MARKER_WIDTH: f64 = 24.0;
const POINT_MARKER_HEIGHT: f64 = 12.0;

/// Context describing where the compiled PDF and its `.synctex(.gz)` map live.
#[derive(Clone, Debug)]
pub struct SyncTexContext {
    /// Project root directory (or standalone `.tex` parent directory).
    pub project_root: PathBuf,
    /// Working directory where TeX ran (the main `.tex` file's parent directory).
    pub compile_dir: PathBuf,
    /// Path to the compiled PDF that corresponds to the `.synctex(.gz)` map.
    pub pdf_path: PathBuf,
    /// Path to the `.synctex.gz` or `.synctex` file.
    pub synctex_map: PathBuf,
}

impl SyncTexContext {
    pub fn has_map(&self) -> bool {
        self.synctex_map.is_file()
    }
}

/// Forward search: map `(source_rel_path, 1-based line, 1-based column)` to a primary PDF box.
pub fn forward_search(
    ctx: &SyncTexContext,
    source_rel_path: &str,
    line: u32,
    column: u32,
) -> Result<Option<PdfSyncTarget>, String> {
    Ok(forward_search_rects(ctx, source_rel_path, line, column)?
        .into_iter()
        .next())
}

/// Forward search returning all PDF rectangles corresponding to a single source line
/// (for instance, all wrapped visual lines of a paragraph line on the target page).
pub fn forward_search_rects(
    ctx: &SyncTexContext,
    source_rel_path: &str,
    line: u32,
    column: u32,
) -> Result<Vec<PdfSyncTarget>, String> {
    if line == 0 {
        return Err("Source line must be >= 1.".to_string());
    }
    forward_search_lines(ctx, source_rel_path, line, line, column)
}

fn forward_lookup(
    ctx: &SyncTexContext,
    source_rel_path: &str,
    lines: std::ops::RangeInclusive<u32>,
    column: u32,
    parsed: Option<&Arc<records::ParsedSyncTex>>,
    corrections: &mut std::collections::HashMap<u32, Vec<records::Correction>>,
) -> Result<Vec<PdfSyncTarget>, String> {
    let canonical_root = canonicalize_soft(&ctx.project_root);
    let rel_norm = source_rel_path.trim().replace('\\', "/");
    let source_full = canonicalize_soft(&ctx.project_root.join(&rel_norm));
    if !source_full.starts_with(&canonical_root) {
        return Err("Source path is outside the project root.".to_string());
    }

    // Any multi-line TeX selection uses one in-process pass over the cached map
    // instead of spawning up to dozens of `synctex.exe` child processes.
    if lines.start() != lines.end() {
        let parsed = parsed.ok_or("Could not read the SyncTeX map for this selection.")?;
        let inputs = Inputs::from_parsed(Some(parsed.as_ref()), &ctx.compile_dir, &ctx.pdf_path);
        let raw = records::forward_all_at_cached(parsed, lines, |name| {
            canonicalize_soft(&inputs.path(name)) == source_full
        });
        return Ok(merge_line_rects(raw));
    }
    let line = *lines.start();
    // If searching from a `.bib` file, redirect to the corresponding entry in `<stem>.bbl`.
    let (lookup_full, lookup_line, lookup_col) = if Path::new(&rel_norm)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("bib"))
    {
        let mut bbl = ctx.synctex_map.clone();
        if bbl.extension().is_some_and(|e| e.eq_ignore_ascii_case("gz")) {
            bbl.set_extension("");
        }
        bbl.set_extension("bbl");
        let bbl = if bbl.is_file() {
            bbl
        } else {
            ctx.pdf_path.with_extension("bbl")
        };
        let key = bib_key_at_line(&source_full, line).ok_or_else(|| {
            "No BibTeX entry found at the cursor line.".to_string()
        })?;
        let bbl_line = find_key_in_bbl(&bbl, &key).ok_or_else(|| {
            format!("Citation `{key}` is not present in the compiled bibliography.")
        })?;
        (bbl, bbl_line, 0)
    } else {
        (source_full, line, column.saturating_sub(1))
    };

    let canonical_base = canonicalize_soft(&ctx.compile_dir);
    let lookup_name = parsed
        .and_then(|p| recorded_name_in_parsed(p, &ctx.compile_dir, &ctx.pdf_path, &lookup_full))
        .unwrap_or_else(|| {
            lookup_full
                .strip_prefix(&canonical_base)
                .or_else(|_| lookup_full.strip_prefix(&canonical_root))
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| lookup_full.to_string_lossy().into_owned())
        });

    // Prefer `synctex view` CLI for single-line lookups when installed; fall back to pure-Rust parser.
    if let Ok(output) = run_synctex_cli(
        ctx,
        &[
            "view".into(),
            "-i".into(),
            format!("{lookup_line}:{lookup_col}:{lookup_name}"),
            "-o".into(),
            ctx.pdf_path.display().to_string(),
        ],
    ) {
        return all_synctex_view_targets(&output, |page| {
            corrections
                .entry(page)
                .or_insert_with(|| {
                    parsed
                        .map(|p| records::corrections_cached(p, page))
                        .unwrap_or_default()
                })
                .as_slice()
        });
    }

    let Some(parsed) = parsed else {
        return Err("SyncTeX CLI unavailable and `.synctex` map could not be read.".to_string());
    };
    let inputs = Inputs::from_parsed(Some(parsed.as_ref()), &ctx.compile_dir, &ctx.pdf_path);
    let raw = records::forward_all_at_cached(parsed, lookup_line..=lookup_line, |name| {
        canonicalize_soft(&inputs.path(name)) == lookup_full
    });
    Ok(merge_line_rects(raw))
}

/// Forward search across a 1-based inclusive line range (e.g. an editor selection),
/// collecting and merging all visual line boxes on the primary matched page.
pub fn forward_search_lines(
    ctx: &SyncTexContext,
    source_rel_path: &str,
    start_line: u32,
    end_line: u32,
    column: u32,
) -> Result<Vec<PdfSyncTarget>, String> {
    if !ctx.has_map() {
        return Err("No SyncTeX data found. Compile the LaTeX document first.".to_string());
    }
    let parsed = records::load_synctex_cached(&ctx.synctex_map);
    let mut corrections = std::collections::HashMap::new();
    let mut lookup = |lines, col| {
        forward_lookup(ctx, source_rel_path, lines, col, parsed.as_ref(), &mut corrections)
    };
    let lo = start_line.min(end_line).max(1);
    let hi = start_line.max(end_line).max(lo);
    let is_bib = Path::new(source_rel_path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("bib"));
    // Single-line lookup OR any multi-line non-`.bib` selection goes through one pass.
    if lo == hi || (!is_bib && parsed.is_some()) {
        return lookup(lo..=hi, column);
    }
    let mut primary_page: Option<u32> = None;
    let mut collected = Vec::new();
    let mut first_error = None;
    let mut seen_bib_keys: HashSet<String> = HashSet::new();
    let bib_source = is_bib
        .then(|| fs::read_to_string(ctx.project_root.join(source_rel_path.trim().replace('\\', "/"))).ok())
        .flatten();
    for line in lo..=hi {
        if let Some(bib_text) = bib_source.as_deref()
            && let Some(key) = bib_key_at_line_in_text(bib_text, line)
            && !seen_bib_keys.insert(key)
        {
            continue;
        }
        let col = if line == lo { column } else { 1 };
        let rects = match lookup(line..=line, col) {
            Ok(rects) => rects,
            Err(err) => {
                first_error.get_or_insert(err);
                continue;
            }
        };
        for r in rects {
            let page = *primary_page.get_or_insert(r.page);
            if r.page == page {
                collected.push(r);
            }
        }
    }
    if collected.is_empty() && let Some(err) = first_error {
        return Err(err);
    }
    Ok(merge_line_rects(collected))
}

/// Inverse search: map `(1-based page, x_bp, y_bp)` (PDF points from top-left) to a source line.
pub fn inverse_search(
    ctx: &SyncTexContext,
    page: u32,
    x: f64,
    y: f64,
) -> Result<SyncTexTarget, String> {
    if page == 0 || !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
        return Err("Invalid PDF coordinates for inverse SyncTeX search.".to_string());
    }
    if !ctx.has_map() {
        return Err("No SyncTeX data found. Compile the LaTeX document first.".to_string());
    }
    let parsed = records::load_synctex_cached(&ctx.synctex_map);
    let (raw_input, mut line) = parsed
        .as_deref()
        .and_then(|p| records::source_at_cached(p, page, (x, y), |_| true))
        .map(|(input, line, _)| (input, line))
        .or_else(|| {
            run_synctex_cli(
                ctx,
                &[
                    "edit".into(),
                    "-o".into(),
                    format!("{page}:{x:.3}:{y:.3}:{}", ctx.pdf_path.display()),
                ],
            )
            .ok()
            .and_then(|out| parse_synctex_edit(&out))
        })
        .ok_or_else(|| "No LaTeX source location found for this PDF position.".to_string())?;

    let canonical_root = canonicalize_soft(&ctx.project_root);
    let canonical_base = canonicalize_soft(&ctx.compile_dir);
    let inputs = Inputs::from_parsed(parsed.as_deref(), &ctx.compile_dir, &ctx.pdf_path);
    let mut resolved = canonicalize_soft(&inputs.path(&raw_input));

    // Redirect package cache files (e.g. `_minted/` or `svg-inkscape/`) back to the nearest
    // project `.tex` source record on the same page.
    if is_package_cache_file(&canonical_root, &resolved) {
        if let Some((fallback_name, fallback_line, _)) = parsed.as_deref().and_then(|p| {
            records::source_at_cached(p, page, (x, y), |name| {
                let path = canonicalize_soft(&inputs.path(name));
                path.starts_with(&canonical_root) && !is_package_cache_file(&canonical_root, &path)
            })
        }) {
            resolved = canonicalize_soft(&inputs.path(&fallback_name));
            line = fallback_line;
        }
    }

    // Redirect generated `.bbl` clicks back to the editable `.bib` entry inside the project.
    if resolved
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("bbl"))
    {
        if let Some(bib_target) = bib_target_for_bbl(&canonical_root, &canonical_base, &resolved, line) {
            return Ok(bib_target);
        }
    }

    let relative = resolved
        .strip_prefix(&canonical_root)
        .map_err(|_| "SyncTeX resolved to a file outside this project.".to_string())?;

    let snapped_line = fs::read_to_string(&resolved)
        .map_or(line, |source| paragraph_line(&source, line));

    Ok(SyncTexTarget {
        path: relative.to_string_lossy().replace('\\', "/"),
        line: snapped_line,
    })
}

/// Resolve PDF pages for a list of `(project_rel_path, 1-based line)` headings in one pass.
pub fn resolve_heading_pages(
    ctx: &SyncTexContext,
    headings: &[(String, u32)],
) -> Vec<Option<u32>> {
    let Some(parsed) = records::load_synctex_cached(&ctx.synctex_map) else {
        return vec![None; headings.len()];
    };
    let inputs = Inputs::from_parsed(Some(parsed.as_ref()), &ctx.compile_dir, &ctx.pdf_path);
    let targets: Vec<(PathBuf, usize, u32)> = headings
        .iter()
        .enumerate()
        .map(|(idx, (rel, line))| (canonicalize_soft(&ctx.project_root.join(rel)), idx, *line))
        .collect();
    records::heading_pages_cached(&parsed, headings.len(), |input| {
        let candidate = canonicalize_soft(&inputs.path(input));
        targets
            .iter()
            .filter(|(p, _, _)| *p == candidate)
            .map(|(_, idx, line)| (*idx, *line))
            .collect()
    })
}

/// Snap a blank line returned by TeX at the end of a paragraph up to the nearest non-blank line.
pub fn paragraph_line(source: &str, line: u32) -> u32 {
    let lines: Vec<&str> = source.lines().collect();
    let blank = |n: u32| {
        lines
            .get(n as usize - 1)
            .is_none_or(|text| text.trim().is_empty())
    };
    if line == 0 || line as usize > lines.len() || !blank(line) {
        return line;
    }
    (1..line)
        .rev()
        .find(|n| !blank(*n))
        .or_else(|| (line + 1..=lines.len() as u32).find(|n| !blank(*n)))
        .unwrap_or(line)
}

fn run_synctex_cli(ctx: &SyncTexContext, args: &[String]) -> Result<String, String> {
    let mut cmd = tex_env::command("synctex");
    cmd.current_dir(&ctx.compile_dir).args(args);
    let pdf_dir = ctx.pdf_path.parent();
    if let Some(map_dir) = ctx.synctex_map.parent() {
        if Some(map_dir) != pdf_dir {
            cmd.arg("-d").arg(map_dir);
        }
    }
    let output = cmd
        .output()
        .map_err(|err| format!("Failed to start `synctex`: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("No SyncTeX available") {
            return Err("No SyncTeX data available for this PDF.".to_string());
        }
        return Err(stderr
            .lines()
            .take_while(|l| !l.trim_start().starts_with("usage:"))
            .collect::<Vec<_>>()
            .join(" "));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn parse_synctex_edit(output: &str) -> Option<(String, u32)> {
    let input = output
        .lines()
        .find_map(|l| l.strip_prefix("Input:"))
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let line = field::<u32>(output, "Line:").filter(|v| *v > 0)?;
    Some((input.to_string(), line))
}

fn all_synctex_view_targets<'a>(
    output: &str,
    corrections: impl FnOnce(u32) -> &'a [records::Correction],
) -> Result<Vec<PdfSyncTarget>, String> {
    let mut results = Vec::new();
    for block in output.split("SyncTeX result begin").skip(1) {
        let body = block.split("SyncTeX result end").next().unwrap_or(block);
        for record in body
            .split("\nOutput:")
            .filter(|record| !record.trim().is_empty())
        {
            results.push(view_result(record)?);
        }
    }
    let Some(page) = results
        .iter()
        .map(|r| r.target.page)
        .find(|p| *p != 0)
    else {
        return Ok(Vec::new());
    };
    results.retain(|r| r.target.page == page);
    let corrections = corrections(page);
    for result in results.iter_mut().filter(|r| r.boxed) {
        if let Some(corr) = corrections
            .iter()
            .find(|c| c.reported.same_box(&result.target))
        {
            result.target = corr.laid_out.clone();
        }
        result.target.y = result.target.y.max(0.0);
    }
    let boxed: Vec<PdfSyncTarget> = results
        .iter()
        .filter(|r| r.boxed)
        .map(|r| r.target.clone())
        .collect();
    if boxed.is_empty() {
        return Ok(vec![results[0].target.clone()]);
    }
    Ok(merge_line_rects(boxed))
}

/// Merge boxes that belong to the same visual line while preserving distinct wrapped lines,
/// and discard huge container boxes that swallow multiple already-present line boxes.
fn merge_line_rects(mut rects: Vec<PdfSyncTarget>) -> Vec<PdfSyncTarget> {
    if rects.is_empty() {
        return rects;
    }
    // Drop outer container boxes (e.g. whole paragraph vbox) if smaller line boxes exist inside.
    if rects.len() > 1 {
        let filtered: Vec<PdfSyncTarget> = rects
            .iter()
            .filter(|outer| {
                let enclosed = rects
                    .iter()
                    .filter(|inner| {
                        inner.area() < outer.area() * 0.75
                            && inner.x >= outer.x - 2.0
                            && inner.y >= outer.y - 2.0
                            && inner.x + inner.width <= outer.x + outer.width + 2.0
                            && inner.y + inner.height <= outer.y + outer.height + 2.0
                    })
                    .take(2)
                    .count();
                enclosed < 2
            })
            .cloned()
            .collect();
        if !filtered.is_empty() {
            rects = filtered;
        }
    }

    rects.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));

    let mut merged: Vec<PdfSyncTarget> = Vec::new();
    for rect in rects {
        if let Some(last) = merged.last_mut() {
            let y_top = last.y.max(rect.y);
            let y_bot = (last.y + last.height).min(rect.y + rect.height);
            let overlap = (y_bot - y_top).max(0.0);
            let min_h = last.height.min(rect.height).max(1.0);
            if last.page == rect.page && overlap >= min_h * 0.45 {
                let x0 = last.x.min(rect.x);
                let y0 = last.y.min(rect.y);
                let x1 = (last.x + last.width).max(rect.x + rect.width);
                let y1 = (last.y + last.height).max(rect.y + rect.height);
                last.x = x0;
                last.y = y0;
                last.width = x1 - x0;
                last.height = y1 - y0;
                continue;
            }
        }
        merged.push(rect);
    }
    merged
}

struct ViewResult {
    target: PdfSyncTarget,
    boxed: bool,
}

fn view_result(record: &str) -> Result<ViewResult, String> {
    let missing = |prefix: &str| format!("SyncTeX output is missing {prefix}");
    let page: u32 = field(record, "Page:").ok_or_else(|| missing("Page:"))?;
    let (h, v) = (coordinate(record, "h:"), coordinate(record, "v:"));
    let x = coordinate(record, "x:").or(h).ok_or_else(|| missing("x:"))?;
    let y = coordinate(record, "y:").or(v).ok_or_else(|| missing("y:"))?;
    let extent = |prefix: &str| coordinate(record, prefix).filter(|value| *value > 0.0);
    let (target, boxed) = match (h, v, extent("W:"), extent("H:")) {
        (Some(left), Some(baseline), Some(width), Some(height)) => (
            PdfSyncTarget {
                page,
                x: left,
                y: baseline - height,
                width,
                height,
            },
            true,
        ),
        _ => (
            PdfSyncTarget {
                page,
                x,
                y: (y - POINT_MARKER_HEIGHT).max(0.0),
                width: POINT_MARKER_WIDTH,
                height: POINT_MARKER_HEIGHT,
            },
            false,
        ),
    };
    Ok(ViewResult { target, boxed })
}

struct Inputs {
    base_dir: PathBuf,
    recorded_root: Option<PathBuf>,
}

impl Inputs {
    fn from_parsed(
        parsed: Option<&records::ParsedSyncTex>,
        base_dir: &Path,
        pdf: &Path,
    ) -> Self {
        let recorded_root = parsed.and_then(|p| {
            // Check pre-"Content:" header inputs first (main .tex is always in header),
            // then fall back to all inputs for rare non-standard maps.
            p.header_input_paths()
                .chain(p.all_input_paths())
                .map(|n| Path::new(n).components().collect::<PathBuf>())
                .find(|path| path.has_root() && path.file_stem() == pdf.file_stem())
                .and_then(|path| path.parent().map(Path::to_path_buf))
        });
        Self {
            base_dir: base_dir.to_path_buf(),
            recorded_root,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        let normalized: PathBuf = Path::new(name).components().collect();
        if let Some(recorded) = self.recorded_root.as_deref() {
            if let Ok(inside) = normalized.strip_prefix(recorded) {
                return self.base_dir.join(inside);
            }
        }
        if normalized.is_absolute() {
            normalized
        } else {
            self.base_dir.join(normalized)
        }
    }
}

#[allow(dead_code)]
fn input_names(synctex: &str) -> impl Iterator<Item = &str> {
    synctex
        .lines()
        .take_while(|line| *line != "Content:")
        .filter_map(|line| line.strip_prefix("Input:")?.split_once(':').map(|(_, p)| p))
}

fn recorded_name_in_parsed(
    parsed: &records::ParsedSyncTex,
    compile_dir: &Path,
    pdf: &Path,
    source_canonical: &Path,
) -> Option<String> {
    let inputs = Inputs::from_parsed(Some(parsed), compile_dir, pdf);
    parsed
        .all_input_paths()
        .filter(|name| Path::new(name).file_name() == source_canonical.file_name())
        .find(|name| canonicalize_soft(&inputs.path(name)) == source_canonical)
        .map(str::to_string)
}

fn is_package_cache_file(canonical_root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(canonical_root) else {
        return false;
    };
    let norm = rel.to_string_lossy().replace('\\', "/");
    norm.split('/').any(|seg| {
        seg == "_minted"
            || seg.starts_with("_minted-")
            || seg == "svg-inkscape"
            || seg == ".folio"
    })
}

fn bib_key_at_line_in_text(text: &str, line: u32) -> Option<String> {
    text.lines()
        .take(line.max(1) as usize)
        .filter_map(crate::index::bib_header)
        .last()
        .map(|cap| cap[2].to_string())
}

fn bib_key_at_line(bib_path: &Path, line: u32) -> Option<String> {
    let text = fs::read_to_string(bib_path).ok()?;
    bib_key_at_line_in_text(&text, line)
}

fn find_key_in_bbl(bbl_path: &Path, key: &str) -> Option<u32> {
    let text = fs::read_to_string(bbl_path).ok()?;
    let bibitem_needle = format!("{{{key}}}");
    let entry_needle = format!("\\entry{{{key}}}");
    for (idx, line) in text.lines().enumerate() {
        if (line.contains("\\bibitem") && line.contains(&bibitem_needle))
            || line.contains(&entry_needle)
        {
            return Some(idx as u32 + 1);
        }
    }
    None
}

fn bib_target_for_bbl(
    canonical_root: &Path,
    canonical_base: &Path,
    bbl_path: &Path,
    bbl_line: u32,
) -> Option<SyncTexTarget> {
    static BIBITEM_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\\(?:bibitem(?:\[[^\]]*\])?|entry)\{([^}]+)\}").unwrap()
    });
    let bbl_text = fs::read_to_string(bbl_path).ok()?;
    let key = bbl_text.lines()
        .take(bbl_line.max(1) as usize)
        .filter_map(|line| BIBITEM_RE.captures(line))
        .last()?;

    // Prefer `.bib` files inside the active document's compile directory before falling back
    // to the rest of the project (important for multi-paper repositories).
    if canonical_base != canonical_root {
        if let Some(found) = find_key_in_project_bibs(canonical_root, canonical_base, key[1].trim()) {
            return Some(found);
        }
    }
    find_key_in_project_bibs(canonical_root, canonical_root, key[1].trim())
}

fn find_key_in_project_bibs(
    canonical_root: &Path,
    dir: &Path,
    key: &str,
) -> Option<SyncTexTarget> {
    let Ok(entries) = fs::read_dir(dir) else {
        return None;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(file_type) = entry.file_type() else { continue };
        if file_type.is_dir() {
            if matches!(name.as_str(), ".git" | ".folio" | "node_modules" | "target") {
                continue;
            }
            if let Some(found) = find_key_in_project_bibs(canonical_root, &path, key) {
                return Some(found);
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("bib"))
        {
            if let Ok(text) = fs::read_to_string(&path) {
                for (idx, line) in text.lines().enumerate() {
                    if let Some(cap) = crate::index::bib_header(line) {
                        if &cap[2] == key {
                            let rel = canonicalize_soft(&path)
                                .strip_prefix(canonical_root)
                                .ok()?
                                .to_string_lossy()
                                .replace('\\', "/");
                            return Some(SyncTexTarget {
                                path: rel,
                                line: idx as u32 + 1,
                            });
                        }
                    }
                }
            }
        }
    }
    None
}

fn canonicalize_soft(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn field<T: FromStr>(block: &str, prefix: &str) -> Option<T> {
    block
        .lines()
        .find_map(|line| line.strip_prefix(prefix))?
        .trim()
        .parse()
        .ok()
}

fn coordinate(block: &str, prefix: &str) -> Option<f64> {
    field(block, prefix).filter(|v: &f64| v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_selection_includes_last_line_and_excludes_outside_boxes() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = SyncTexContext {
            project_root: tmp.path().into(),
            compile_dir: tmp.path().into(),
            pdf_path: tmp.path().join("main.pdf"),
            synctex_map: tmp.path().join("main.synctex"),
        };
        fs::write(tmp.path().join("main.tex"), "").unwrap();
        fs::write(&ctx.synctex_map, "Input:1:main.tex\n{1\nx1,1:0,1000000\nx1,2:0,3000000\nx1,55:0,5000000\nx1,56:0,7000000\n}1\n").unwrap();
        let hits = forward_search_lines(&ctx, "main.tex", 55, 2, 1).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits[0].y > 20.0 && hits[1].y > 50.0);
    }

    #[test]
    fn empty_bibliography_files_have_no_sync_target() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("empty.bbl");
        fs::write(&path, "").unwrap();
        assert!(bib_key_at_line(&path, 1).is_none());
        assert!(bib_target_for_bbl(tmp.path(), tmp.path(), &path, 1).is_none());
    }

    #[test]
    fn snaps_blank_line_up_to_preceding_paragraph() {
        let src = "First line.\nSecond line.\n\nNext paragraph.\n";
        assert_eq!(paragraph_line(src, 3), 2);
        assert_eq!(paragraph_line(src, 2), 2);
        assert_eq!(paragraph_line(src, 4), 4);
    }

    #[test]
    fn parses_synctex_view_output_and_keeps_all_wrapped_lines() {
        let output = "This is SyncTeX command line utility\n\
            SyncTeX result begin\n\
            Output:main.pdf\n\
            Page:2\n\
            x:120.0\n\
            y:300.0\n\
            h:72.0\n\
            v:350.0\n\
            W:450.0\n\
            H:80.0\n\
            before:\n\
            Output:main.pdf\n\
            Page:2\n\
            x:120.0\n\
            y:300.0\n\
            h:100.0\n\
            v:305.0\n\
            W:320.0\n\
            H:12.0\n\
            before:\n\
            Output:main.pdf\n\
            Page:2\n\
            x:120.0\n\
            y:318.0\n\
            h:100.0\n\
            v:320.0\n\
            W:320.0\n\
            H:12.0\n\
            before:\n\
            Output:main.pdf\n\
            Page:2\n\
            x:120.0\n\
            y:334.0\n\
            h:100.0\n\
            v:335.0\n\
            W:180.0\n\
            H:12.0\n\
            SyncTeX result end\n";
        let targets = all_synctex_view_targets(output, |_| &[]).unwrap();
        assert_eq!(targets.len(), 3);
        assert_eq!(targets[0].page, 2);
        assert!((targets[0].width - 320.0).abs() < 0.01);
        assert!((targets[2].width - 180.0).abs() < 0.01);
    }

    #[test]
    fn redirects_bbl_line_to_project_bib_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let root = canonicalize_soft(tmp.path());
        fs::write(
            root.join("refs.bib"),
            "@inproceedings{vaswani2017,\n  title={Attention Is All You Need},\n  year={2017}\n}\n",
        )
        .unwrap();
        let bbl = root.join("main.bbl");
        fs::write(
            &bbl,
            "\\begin{thebibliography}{1}\n\\bibitem{vaswani2017}\nA. Vaswani et al.\n\\end{thebibliography}\n",
        )
        .unwrap();
        let hit = bib_target_for_bbl(&root, &root, &bbl, 3).unwrap();
        assert_eq!(hit.path, "refs.bib");
        assert_eq!(hit.line, 1);
    }

    #[test]
    fn cached_synctex_handles_post_content_inputs_and_short_multiline_selection() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("chapters")).unwrap();
        fs::write(tmp.path().join("main.tex"), "main\n").unwrap();
        fs::write(tmp.path().join("chapters/ch2.tex"), "a\nb\nc\nd\n").unwrap();
        let ctx = SyncTexContext {
            project_root: tmp.path().into(),
            compile_dir: tmp.path().into(),
            pdf_path: tmp.path().join("main.pdf"),
            synctex_map: tmp.path().join("main.synctex"),
        };
        // Simulate TeX lazily emitting Input:2 after Content: on page 2.
        fs::write(
            &ctx.synctex_map,
            "SyncTeX Version:1\nInput:1:main.tex\nContent:\n{1\nx1,1:0,1000000\n}1\nInput:2:chapters/ch2.tex\n{2\n(2,2:1000000,2000000:2000000,786432,0\n)\n(2,3:1000000,3000000:2000000,786432,0\n)\n}2\n",
        )
        .unwrap();
        // Short multi-line selection (2..=3, delta=1) must resolve directly from cached parser.
        let hits = forward_search_lines(&ctx, "chapters/ch2.tex", 2, 3, 1).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].page, 2);
        assert_eq!(hits[1].page, 2);
        // Header-only input_names stops at Content:.
        let raw = records::read_synctex_file(&ctx.synctex_map).unwrap();
        assert_eq!(input_names(&raw).collect::<Vec<_>>(), vec!["main.tex"]);
        clear_synctex_cache();
    }

    #[test]
    fn subdirectory_paper_synctex_resolves_forward_inverse_and_headings() {
        let tmp = tempfile::tempdir().unwrap();
        let root = canonicalize_soft(tmp.path());
        let paper = root.join("ACL_Trace2Tower");
        fs::create_dir_all(paper.join("sections")).unwrap();
        fs::create_dir_all(root.join("AAAI_Other")).unwrap();
        fs::write(paper.join("main.tex"), "line1\nline2\nline3\n").unwrap();
        fs::write(paper.join("sections/method.tex"), "m1\nm2\nm3\n").unwrap();
        fs::write(
            root.join("AAAI_Other/references.bib"),
            "@article{shared2026,\n  title={Other}\n}\n",
        )
        .unwrap();
        fs::write(
            paper.join("references.bib"),
            "@article{shared2026,\n  title={ACL}\n}\n",
        )
        .unwrap();
        let bbl = tmp.path().join("work-main.bbl");
        fs::write(
            &bbl,
            "\\begin{thebibliography}{1}\n\\bibitem{shared2026}\nEntry\n\\end{thebibliography}\n",
        )
        .unwrap();

        let synctex_map = tmp.path().join("main.synctex");
        let main_recorded = format!("{}/./main.tex", paper.to_string_lossy().replace('\\', "/"));
        let sec_recorded = format!(
            "{}/./sections/method.tex",
            paper.to_string_lossy().replace('\\', "/")
        );
        fs::write(
            &synctex_map,
            format!(
                "SyncTeX Version:1\n\
                 Input:1:{main_recorded}\n\
                 Input:2:{sec_recorded}\n\
                 Content:\n\
                 {{1\n\
                 (1,2:1000000,2000000:2000000,786432,0\n\
                 )\n\
                 (1,3:1000000,3000000:2000000,786432,0\n\
                 )\n\
                 }}1\n\
                 {{2\n\
                 (2,2:1000000,4000000:2000000,786432,0\n\
                 )\n\
                 }}2\n"
            ),
        )
        .unwrap();

        let ctx = SyncTexContext {
            project_root: root.clone(),
            compile_dir: paper.clone(),
            pdf_path: tmp.path().join("main.pdf"),
            synctex_map,
        };

        let hits = forward_search_lines(&ctx, "ACL_Trace2Tower/main.tex", 2, 3, 1).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].page, 1);

        let inv = inverse_search(&ctx, 2, 20.0, 55.0).unwrap();
        assert_eq!(inv.path, "ACL_Trace2Tower/sections/method.tex");
        assert_eq!(inv.line, 2);

        let pages = resolve_heading_pages(
            &ctx,
            &[
                ("ACL_Trace2Tower/main.tex".into(), 2),
                ("ACL_Trace2Tower/sections/method.tex".into(), 2),
            ],
        );
        assert_eq!(pages, vec![Some(1), Some(2)]);

        let bib_hit = bib_target_for_bbl(&root, &paper, &bbl, 2).unwrap();
        assert_eq!(bib_hit.path, "ACL_Trace2Tower/references.bib");
        assert_eq!(bib_hit.line, 1);
        clear_synctex_cache();
    }
}
