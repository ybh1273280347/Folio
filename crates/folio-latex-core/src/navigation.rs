//! Pure-Rust LaTeX symbol navigation: Go to Definition (F12 / Ctrl+Click),
//! Hover cards, Find All References (Shift+F12), and Cross-File Safe Rename (F2).

use crate::UiLang;
use crate::index::{LabelKind, ProjectIndex};
use crate::root::strip_tex_comment;
use regex::Regex;
use std::collections::BTreeMap;
use std::fs;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SymbolAtCursor {
    Citation { key: String, range: Range<usize> },
    LabelRef { label: String, range: Range<usize> },
    LabelDef { label: String, range: Range<usize> },
    InputFile { target: String, range: Range<usize> },
    GraphicsFile { target: String, range: Range<usize> },
    MacroUse { name: String, range: Range<usize> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefinitionTarget {
    pub path: String,
    /// 1-based line number.
    pub line: u32,
    pub origin_range: Range<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoverInfo {
    pub range: Range<usize>,
    pub markdown: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenameableKind {
    Label,
    CitationKey,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolOccurrence {
    pub path: String,
    /// 1-based line number.
    pub line: u32,
    /// Byte range within that file.
    pub byte_range: Range<usize>,
    pub preview: String,
    pub is_definition: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferenceSearchResult {
    pub kind: RenameableKind,
    pub symbol: String,
    pub occurrences: Vec<SymbolOccurrence>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRenamePlan {
    pub path: String,
    pub updated_content: String,
    pub replacements: usize,
}

static CITE_CMD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\\(?:[A-Za-z]*cite[A-Za-z]*)\*?(?:\[[^\]]*\])*\{([^}]*)\}").unwrap()
});
static REF_CMD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\\(?:v|eq|page|auto|name|c|C|full|label)?ref\*?\{([^}]*)\}").unwrap()
});
static LABEL_CMD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\label\{([^}]*)\}").unwrap());
static INPUT_CMD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\(?:input|include|subfile)\{([^}]*)\}").unwrap());
static GRAPHICS_CMD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\includegraphics(?:\[[^\]]*\])?\{([^}]*)\}").unwrap());
static MACRO_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\[A-Za-z@]+").unwrap());
static BIB_ENTRY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*@[a-z]+\s*\{\s*([^,\s]+)\s*,").unwrap());

/// Identify the LaTeX semantic symbol at `offset` (byte offset in `text`).
pub fn symbol_at_offset(text: &str, offset: usize) -> Option<SymbolAtCursor> {
    let offset = offset.min(text.len());
    let line_start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[offset..]
        .find('\n')
        .map_or(text.len(), |i| offset + i);
    let raw_line = &text[line_start..line_end];
    let code_line = strip_tex_comment(raw_line);
    let local = offset - line_start;
    if local > code_line.len() {
        return None;
    }

    // Check comma-separated list commands (`\cite{a,b}`, `\cref{x,y}`)
    for cap in CITE_CMD_RE.captures_iter(code_line) {
        let inner = cap.get(1).unwrap();
        if let Some((key, rel_range)) = item_at_in_csv(inner.as_str(), inner.start(), local) {
            return Some(SymbolAtCursor::Citation {
                key,
                range: (line_start + rel_range.start)..(line_start + rel_range.end),
            });
        }
    }
    for cap in REF_CMD_RE.captures_iter(code_line) {
        let inner = cap.get(1).unwrap();
        if let Some((label, rel_range)) = item_at_in_csv(inner.as_str(), inner.start(), local) {
            return Some(SymbolAtCursor::LabelRef {
                label,
                range: (line_start + rel_range.start)..(line_start + rel_range.end),
            });
        }
    }
    for cap in LABEL_CMD_RE.captures_iter(code_line) {
        let inner = cap.get(1).unwrap();
        if local >= inner.start() && local <= inner.end() {
            let label = inner.as_str().trim();
            if !label.is_empty() {
                return Some(SymbolAtCursor::LabelDef {
                    label: label.to_string(),
                    range: (line_start + inner.start())..(line_start + inner.end()),
                });
            }
        }
    }
    for cap in INPUT_CMD_RE.captures_iter(code_line) {
        let inner = cap.get(1).unwrap();
        if local >= inner.start() && local <= inner.end() {
            let target = inner.as_str().trim();
            if !target.is_empty() {
                return Some(SymbolAtCursor::InputFile {
                    target: target.replace('\\', "/"),
                    range: (line_start + inner.start())..(line_start + inner.end()),
                });
            }
        }
    }
    for cap in GRAPHICS_CMD_RE.captures_iter(code_line) {
        let inner = cap.get(1).unwrap();
        if local >= inner.start() && local <= inner.end() {
            let target = inner.as_str().trim();
            if !target.is_empty() {
                return Some(SymbolAtCursor::GraphicsFile {
                    target: target.replace('\\', "/"),
                    range: (line_start + inner.start())..(line_start + inner.end()),
                });
            }
        }
    }
    for m in MACRO_RE.find_iter(code_line) {
        if local >= m.start() && local <= m.end() {
            return Some(SymbolAtCursor::MacroUse {
                name: m.as_str().to_string(),
                range: (line_start + m.start())..(line_start + m.end()),
            });
        }
    }

    None
}

fn item_at_in_csv(inner: &str, base: usize, local: usize) -> Option<(String, Range<usize>)> {
    if local < base || local > base + inner.len() {
        return None;
    }
    let mut cursor = 0usize;
    for part in inner.split(',') {
        let part_start = base + cursor;
        let part_end = part_start + part.len();
        if local >= part_start && local <= part_end {
            let leading = part.len() - part.trim_start().len();
            let trimmed = part.trim();
            if trimmed.is_empty() {
                return None;
            }
            let s = part_start + leading;
            let e = s + trimmed.len();
            return Some((trimmed.to_string(), s..e));
        }
        cursor += part.len() + 1;
    }
    None
}

/// Resolve Go to Definition (F12 / Ctrl+Click) from `ProjectIndex`.
pub fn resolve_definition(
    project_root: &Path,
    current_rel: &str,
    text: &str,
    offset: usize,
    index: &ProjectIndex,
) -> Option<DefinitionTarget> {
    match symbol_at_offset(text, offset)? {
        SymbolAtCursor::Citation { key, range } => {
            let cite = index.citations.iter().find(|c| c.key == key)?;
            Some(DefinitionTarget {
                path: cite.path.clone(),
                line: cite.line,
                origin_range: range,
            })
        }
        SymbolAtCursor::LabelRef { label, range } | SymbolAtCursor::LabelDef { label, range } => {
            let def = index.labels.iter().find(|l| l.label == label)?;
            Some(DefinitionTarget {
                path: def.path.clone(),
                line: def.line,
                origin_range: range,
            })
        }
        SymbolAtCursor::InputFile { target, range } => {
            let resolved = resolve_tex_target(project_root, current_rel, &target)?;
            Some(DefinitionTarget {
                path: resolved,
                line: 1,
                origin_range: range,
            })
        }
        SymbolAtCursor::GraphicsFile { target, range } => {
            let resolved = resolve_graphics_target(project_root, &target, &index.graphics_paths)?;
            Some(DefinitionTarget {
                path: resolved,
                line: 1,
                origin_range: range,
            })
        }
        SymbolAtCursor::MacroUse { name, range } => {
            let mac = index.macros.iter().find(|m| m.name == name)?;
            Some(DefinitionTarget {
                path: mac.path.clone(),
                line: mac.line,
                origin_range: range,
            })
        }
    }
}

/// Build rich Markdown hover card info for a citation, label, figure path, or custom macro.
pub fn hover_info(
    project_root: &Path,
    text: &str,
    offset: usize,
    index: &ProjectIndex,
) -> Option<HoverInfo> {
    hover_info_localized(project_root, text, offset, index, UiLang::En)
}

/// Localized Markdown hover card info without italic styling.
pub fn hover_info_localized(
    project_root: &Path,
    text: &str,
    offset: usize,
    index: &ProjectIndex,
    lang: UiLang,
) -> Option<HoverInfo> {
    match symbol_at_offset(text, offset)? {
        SymbolAtCursor::Citation { key, range } => {
            let cite = index.citations.iter().find(|c| c.key == key)?;
            let mut md = format!(
                "**{}**\n\n",
                if cite.title.is_empty() {
                    &cite.key
                } else {
                    &cite.title
                }
            );
            if !cite.authors.is_empty() {
                md.push_str(&format!("{}\n\n", cite.authors));
            }
            let mut meta = Vec::new();
            if !cite.venue.is_empty() {
                meta.push(cite.venue.clone());
            }
            if !cite.year.is_empty() {
                meta.push(cite.year.clone());
            }
            if let Some(arxiv) = &cite.arxiv_id {
                meta.push(format!("arXiv:{arxiv}"));
            }
            if let Some(doi) = &cite.doi {
                meta.push(format!("DOI:{doi}"));
            }
            if !meta.is_empty() {
                md.push_str(&format!("{}\n\n", meta.join(" · ")));
            }
            md.push_str(&format!("`{}` ({}:{})", cite.key, cite.path, cite.line));
            Some(HoverInfo { range, markdown: md })
        }
        SymbolAtCursor::LabelRef { label, range } | SymbolAtCursor::LabelDef { label, range } => {
            let def = index.labels.iter().find(|l| l.label == label)?;
            let kind = match def.kind {
                LabelKind::Figure => lang.pick("图", "Figure"),
                LabelKind::Table => lang.pick("表", "Table"),
                LabelKind::Equation => lang.pick("公式", "Equation"),
                LabelKind::Algorithm => lang.pick("算法", "Algorithm"),
                LabelKind::Section => lang.pick("章节", "Section"),
                LabelKind::Reference => lang.pick("标签", "Label"),
            };
            let number = match (&def.compiled_number, &def.compiled_page) {
                (Some(n), Some(p)) => match lang {
                    UiLang::Zh => format!(" **{n}** · 第 {p} 页"),
                    UiLang::En => format!(" **{n}** · p.{p}"),
                },
                (Some(n), None) => format!(" **{n}**"),
                _ => String::new(),
            };
            let mut md = format!("{kind}{number} — `{}`\n\n", def.label);
            if def.title != def.label {
                md.push_str(&format!("{}\n\n", def.title));
            }
            if let Some(img) = &def.image_path {
                md.push_str(&format!("{}`{img}`\n\n", lang.pick("图片：", "Image: ")));
            }
            md.push_str(&format!("`{}:{}`", def.path, def.line));
            Some(HoverInfo { range, markdown: md })
        }
        SymbolAtCursor::GraphicsFile { target, range } => {
            let resolved = resolve_graphics_target(project_root, &target, &index.graphics_paths);
            let md = match resolved {
                Some(path) => match lang {
                    UiLang::Zh => format!("插图文件：`{path}`\n\n按 F12 或 Ctrl+点击打开"),
                    UiLang::En => format!("Figure file: `{path}`\n\nPress F12 or Ctrl+Click to open"),
                },
                None => match lang {
                    UiLang::Zh => format!("未在项目中找到图片 `{target}`。"),
                    UiLang::En => format!("Figure `{target}` not found in project."),
                },
            };
            Some(HoverInfo { range, markdown: md })
        }
        SymbolAtCursor::InputFile { target, range } => {
            let md = match lang {
                UiLang::Zh => format!("引入的 TeX 源文件：`{target}`\n\n按 F12 或 Ctrl+点击跳转"),
                UiLang::En => format!("Included TeX source: `{target}`\n\nPress F12 or Ctrl+Click to open"),
            };
            Some(HoverInfo { range, markdown: md })
        }
        SymbolAtCursor::MacroUse { name, range } => {
            let mac = index.macros.iter().find(|m| m.name == name)?;
            let args = if mac.arg_count > 0 {
                format!("[{}]", mac.arg_count)
            } else {
                String::new()
            };
            let label = lang.pick("自定义宏", "Macro");
            let md = format!(
                "{label} `{}{args}`\n\n```latex\n{}\n```\n\n`{}:{}`",
                mac.name, mac.body, mac.path, mac.line
            );
            Some(HoverInfo { range, markdown: md })
        }
    }
}

/// Find all definitions and references across the project for the label or citation key at `offset`.
/// `open_buffers` overrides on-disk content for unsaved open files.
pub fn find_references(
    project_root: &Path,
    text: &str,
    offset: usize,
    project_files: &[String],
    open_buffers: &BTreeMap<String, String>,
) -> Option<ReferenceSearchResult> {
    let (kind, symbol) = match symbol_at_offset(text, offset)? {
        SymbolAtCursor::LabelDef { label, .. } | SymbolAtCursor::LabelRef { label, .. } => {
            (RenameableKind::Label, label)
        }
        SymbolAtCursor::Citation { key, .. } => (RenameableKind::CitationKey, key),
        _ => return None,
    };

    let mut occurrences = Vec::new();
    for rel in project_files {
        let lower = rel.to_ascii_lowercase();
        let is_tex = lower.ends_with(".tex") || lower.ends_with(".ltx");
        let is_bib = lower.ends_with(".bib");
        if kind == RenameableKind::Label && !is_tex {
            continue;
        }
        if kind == RenameableKind::CitationKey && !is_tex && !is_bib {
            continue;
        }
        let content = if let Some(buf) = open_buffers.get(rel) {
            buf.clone()
        } else if let Ok(disk) = fs::read_to_string(project_root.join(rel)) {
            disk
        } else {
            continue;
        };

        scan_occurrences_in_file(rel, &content, kind, &symbol, is_bib, &mut occurrences);
    }

    occurrences.sort_by(|a, b| {
        b.is_definition
            .cmp(&a.is_definition)
            .then(a.path.cmp(&b.path))
            .then(a.line.cmp(&b.line))
    });

    Some(ReferenceSearchResult {
        kind,
        symbol,
        occurrences,
    })
}

/// Plan an atomic cross-file rename (F2) for the label or citation key at `offset`.
pub fn plan_rename(
    project_root: &Path,
    text: &str,
    offset: usize,
    new_name: &str,
    project_files: &[String],
    open_buffers: &BTreeMap<String, String>,
) -> Result<Vec<FileRenamePlan>, String> {
    let new_name = new_name.trim();
    if new_name.is_empty()
        || new_name
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '{' | '}' | ',' | '%' | '\\'))
    {
        return Err("New name must be non-empty and contain no spaces, commas, or braces.".into());
    }
    let search = find_references(project_root, text, offset, project_files, open_buffers)
        .ok_or_else(|| "Place the cursor on a \\label, \\ref, or \\cite key to rename.".to_string())?;
    if search.symbol == new_name {
        return Ok(Vec::new());
    }

    let mut by_file: BTreeMap<String, Vec<Range<usize>>> = BTreeMap::new();
    for occ in search.occurrences {
        by_file.entry(occ.path).or_default().push(occ.byte_range);
    }

    let mut plans = Vec::new();
    for (rel, mut ranges) in by_file {
        let original = if let Some(buf) = open_buffers.get(&rel) {
            buf.clone()
        } else {
            fs::read_to_string(project_root.join(&rel))
                .map_err(|e| format!("Failed to read {rel}: {e}"))?
        };
        // Apply from back to front so earlier byte offsets remain valid.
        ranges.sort_by(|a, b| b.start.cmp(&a.start));
        ranges.dedup();
        let count = ranges.len();
        let mut updated = original;
        for range in ranges {
            if range.end <= updated.len() && updated.is_char_boundary(range.start) && updated.is_char_boundary(range.end) {
                updated.replace_range(range, new_name);
            }
        }
        plans.push(FileRenamePlan {
            path: rel,
            updated_content: updated,
            replacements: count,
        });
    }
    Ok(plans)
}

fn scan_occurrences_in_file(
    rel: &str,
    content: &str,
    kind: RenameableKind,
    symbol: &str,
    is_bib: bool,
    out: &mut Vec<SymbolOccurrence>,
) {
    let mut line_offset = 0usize;
    for (idx, raw_line) in content.split_inclusive('\n').enumerate() {
        let line_no = idx as u32 + 1;
        let line_trimmed = raw_line.trim_end_matches(&['\r', '\n'][..]);
        if is_bib {
            if let Some(cap) = BIB_ENTRY_RE.captures(line_trimmed) {
                let m = cap.get(1).unwrap();
                if m.as_str().trim() == symbol {
                    out.push(SymbolOccurrence {
                        path: rel.to_string(),
                        line: line_no,
                        byte_range: (line_offset + m.start())..(line_offset + m.end()),
                        preview: line_trimmed.trim().to_string(),
                        is_definition: true,
                    });
                }
            }
        } else {
            let code = strip_tex_comment(line_trimmed);
            match kind {
                RenameableKind::Label => {
                    for cap in LABEL_CMD_RE.captures_iter(code) {
                        let inner = cap.get(1).unwrap();
                        if inner.as_str().trim() == symbol {
                            let lead = inner.as_str().len() - inner.as_str().trim_start().len();
                            let s = line_offset + inner.start() + lead;
                            out.push(SymbolOccurrence {
                                path: rel.to_string(),
                                line: line_no,
                                byte_range: s..(s + symbol.len()),
                                preview: line_trimmed.trim().to_string(),
                                is_definition: true,
                            });
                        }
                    }
                    for cap in REF_CMD_RE.captures_iter(code) {
                        let inner = cap.get(1).unwrap();
                        collect_csv_matches(
                            inner.as_str(),
                            line_offset + inner.start(),
                            symbol,
                            rel,
                            line_no,
                            line_trimmed,
                            out,
                        );
                    }
                }
                RenameableKind::CitationKey => {
                    for cap in CITE_CMD_RE.captures_iter(code) {
                        let inner = cap.get(1).unwrap();
                        collect_csv_matches(
                            inner.as_str(),
                            line_offset + inner.start(),
                            symbol,
                            rel,
                            line_no,
                            line_trimmed,
                            out,
                        );
                    }
                }
            }
        }
        line_offset += raw_line.len();
    }
}

fn collect_csv_matches(
    inner: &str,
    base: usize,
    symbol: &str,
    rel: &str,
    line_no: u32,
    line_trimmed: &str,
    out: &mut Vec<SymbolOccurrence>,
) {
    let mut cursor = 0usize;
    for part in inner.split(',') {
        let trimmed = part.trim();
        if trimmed == symbol {
            let lead = part.len() - part.trim_start().len();
            let s = base + cursor + lead;
            out.push(SymbolOccurrence {
                path: rel.to_string(),
                line: line_no,
                byte_range: s..(s + symbol.len()),
                preview: line_trimmed.trim().to_string(),
                is_definition: false,
            });
        }
        cursor += part.len() + 1;
    }
}

fn resolve_tex_target(project_root: &Path, current_rel: &str, target: &str) -> Option<String> {
    let mut candidates = vec![target.to_string()];
    if !target.to_ascii_lowercase().ends_with(".tex") {
        candidates.push(format!("{target}.tex"));
    }
    if let Some(parent) = Path::new(current_rel).parent() {
        let p = parent.to_string_lossy().replace('\\', "/");
        if !p.is_empty() {
            candidates.push(format!("{p}/{target}"));
            if !target.to_ascii_lowercase().ends_with(".tex") {
                candidates.push(format!("{p}/{target}.tex"));
            }
        }
    }
    candidates
        .into_iter()
        .map(|c| c.trim_start_matches("./").to_string())
        .find(|c| !c.contains("..") && project_root.join(c).is_file())
}

pub fn resolve_graphics_target(
    project_root: &Path,
    target: &str,
    graphics_paths: &[String],
) -> Option<String> {
    let exts = ["", ".pdf", ".png", ".jpg", ".jpeg", ".svg", ".eps"];
    let mut roots = vec![String::new()];
    roots.extend(graphics_paths.iter().cloned());
    for root in roots {
        let prefix = root.trim_end_matches('/');
        for ext in exts {
            let candidate = if prefix.is_empty() {
                format!("{target}{ext}")
            } else {
                format!("{prefix}/{target}{ext}")
            };
            let norm = candidate.trim_start_matches("./").to_string();
            if !norm.contains("..") && project_root.join(&norm).is_file() {
                return Some(norm);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_renames_label_across_multiple_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::write(
            root.join("main.tex"),
            "\\section{Intro}\\label{sec:old}\nSee \\ref{sec:old} and \\cref{sec:old,fig:a}.\n",
        )
        .unwrap();
        fs::write(
            root.join("ch2.tex"),
            "Back to \\ref{sec:old} in chapter 2.\n",
        )
        .unwrap();

        let main_text = fs::read_to_string(root.join("main.tex")).unwrap();
        let pos = main_text.find("sec:old").unwrap() + 2;
        let files = vec!["main.tex".into(), "ch2.tex".into()];

        let refs = find_references(root, &main_text, pos, &files, &BTreeMap::new()).unwrap();
        assert_eq!(refs.symbol, "sec:old");
        assert_eq!(refs.occurrences.len(), 4);
        assert!(refs.occurrences[0].is_definition);

        let plans = plan_rename(root, &main_text, pos, "sec:intro", &files, &BTreeMap::new()).unwrap();
        assert_eq!(plans.len(), 2);
        let main_plan = plans.iter().find(|p| p.path == "main.tex").unwrap();
        assert_eq!(main_plan.replacements, 3);
        assert!(main_plan.updated_content.contains("\\label{sec:intro}"));
        assert!(main_plan.updated_content.contains("\\cref{sec:intro,fig:a}"));
        let ch2_plan = plans.iter().find(|p| p.path == "ch2.tex").unwrap();
        assert!(ch2_plan.updated_content.contains("\\ref{sec:intro}"));
    }
}
