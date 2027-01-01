//! Pure-Rust LaTeX symbol navigation: Go to Definition (F12 / Ctrl+Click),
//! Hover cards, Find All References (Shift+F12), and Cross-File Safe Rename (F2).

use crate::UiLang;
use crate::index::{LabelKind, ProjectIndex, bib_header, resolve_included_tex};
use crate::root::strip_tex_comment;
use regex::Regex;
use std::borrow::Cow;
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
            let resolved = resolve_included_tex(project_root, current_rel, &target)?;
            Some(DefinitionTarget {
                path: resolved,
                line: 1,
                origin_range: range,
            })
        }
        SymbolAtCursor::GraphicsFile { target, range } => {
            let resolved = resolve_graphics_target(project_root, current_rel, &target, &index.graphics_paths)?;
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
    hover_info_localized(project_root, "", text, offset, index, UiLang::En)
}

/// Localized Markdown hover card info without italic styling.
pub fn hover_info_localized(
    project_root: &Path,
    current_rel: &str,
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
            let resolved = resolve_graphics_target(project_root, current_rel, &target, &index.graphics_paths);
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
    let (kind, symbol) = rename_target(text, offset)?;
    let mut occurrences = Vec::new();
    for (rel, is_bib, content) in reference_files(project_root, kind, project_files, open_buffers) {
        if let Ok(content) = content {
            scan_occurrences_in_file(&content, kind, is_bib, |key, byte_range, line, preview, is_definition| {
                if key == symbol {
                    occurrences.push(SymbolOccurrence {
                        path: rel.to_string(),
                        line,
                        byte_range,
                        preview: preview.trim().to_string(),
                        is_definition,
                    });
                }
            });
        }
    }

    occurrences.sort_by(|a, b| {
        b.is_definition
            .cmp(&a.is_definition)
            .then(a.path.cmp(&b.path))
            .then(a.line.cmp(&b.line))
    });

    Some(ReferenceSearchResult { kind, symbol, occurrences })
}

fn rename_target(text: &str, offset: usize) -> Option<(RenameableKind, String)> {
    Some(match symbol_at_offset(text, offset)? {
        SymbolAtCursor::LabelDef { label, .. } | SymbolAtCursor::LabelRef { label, .. } => {
            (RenameableKind::Label, label)
        }
        SymbolAtCursor::Citation { key, .. } => (RenameableKind::CitationKey, key),
        _ => return None,
    })
}

fn reference_files<'a>(
    project_root: &'a Path,
    kind: RenameableKind,
    project_files: &'a [String],
    open_buffers: &'a BTreeMap<String, String>,
) -> impl Iterator<Item = (&'a str, bool, std::io::Result<Cow<'a, str>>)> {
    project_files.iter().filter_map(move |rel| {
        let lower = rel.to_ascii_lowercase();
        let is_tex = lower.ends_with(".tex") || lower.ends_with(".ltx");
        let is_bib = lower.ends_with(".bib");
        if !is_tex && !(kind == RenameableKind::CitationKey && is_bib) {
            return None;
        }
        let content = if let Some(buf) = open_buffers.get(rel) {
            Ok(Cow::Borrowed(buf.as_str()))
        } else {
            fs::read_to_string(project_root.join(rel)).map(Cow::Owned)
        };
        Some((rel.as_str(), is_bib, content))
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
    let (kind, symbol) = rename_target(text, offset)
        .ok_or_else(|| "Place the cursor on a \\label, \\ref, or \\cite key to rename.".to_string())?;
    if symbol == new_name {
        return Ok(Vec::new());
    }

    let mut plans = Vec::new();
    let mut matches = Vec::new();
    for (rel, is_bib, content) in reference_files(project_root, kind, project_files, open_buffers) {
        let original = content.map_err(|e| format!("Failed to read {rel}: {e}"))?;
        let mut conflict = false;
        scan_occurrences_in_file(&original, kind, is_bib, |key, range, _, _, definition| {
            if key == symbol {
                matches.push(range);
            } else if definition && key == new_name {
                conflict = true;
            }
        });
        if conflict {
            return Err(format!("'{new_name}' is already defined in {rel}."));
        }
        if matches.is_empty() {
            continue;
        }
        matches.sort_unstable_by_key(|range| range.start);
        let count = matches.len();
        let mut updated = String::with_capacity(original.len());
        let mut start = 0;
        for range in matches.drain(..) {
            updated.push_str(&original[start..range.start]);
            updated.push_str(new_name);
            start = range.end;
        }
        updated.push_str(&original[start..]);
        plans.push(FileRenamePlan {
            path: rel.to_owned(),
            updated_content: updated,
            replacements: count,
        });
    }
    plans.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(plans)
}

fn scan_occurrences_in_file(
    content: &str,
    kind: RenameableKind,
    is_bib: bool,
    mut visit: impl FnMut(&str, Range<usize>, u32, &str, bool),
) {
    let mut line_offset = 0usize;
    for (idx, raw_line) in content.split_inclusive('\n').enumerate() {
        let line_no = idx as u32 + 1;
        let line_trimmed = raw_line.trim_end_matches(&['\r', '\n'][..]);
        let mut emit = |part: &str, base: usize, definition| {
            let key = part.trim();
            if !key.is_empty() {
                let start = line_offset + base + (part.len() - part.trim_start().len());
                visit(key, start..start + key.len(), line_no, line_trimmed, definition);
            }
        };
        if is_bib {
            if let Some(cap) = bib_header(line_trimmed) {
                let key = cap.get(2).unwrap();
                emit(key.as_str(), key.start(), true);
            }
        } else {
            let code = strip_tex_comment(line_trimmed);
            let references = match kind {
                RenameableKind::Label => {
                    for cap in LABEL_CMD_RE.captures_iter(code) {
                        let inner = cap.get(1).unwrap();
                        emit(inner.as_str(), inner.start(), true);
                    }
                    &REF_CMD_RE
                }
                RenameableKind::CitationKey => &CITE_CMD_RE,
            };
            for cap in references.captures_iter(code) {
                let inner = cap.get(1).unwrap();
                let mut cursor = inner.start();
                for part in inner.as_str().split(',') {
                    emit(part, cursor, false);
                    cursor += part.len() + 1;
                }
            }
        }
        line_offset += raw_line.len();
    }
}

pub fn resolve_graphics_target(
    project_root: &Path,
    current_rel: &str,
    target: &str,
    graphics_paths: &[String],
) -> Option<String> {
    let exts = ["", ".pdf", ".png", ".jpg", ".jpeg", ".svg", ".eps", ".webp"];
    for root in std::iter::once("").chain(graphics_paths.iter().map(String::as_str)) {
        let prefix = root.trim_end_matches('/');
        for ext in exts {
            let candidate = if prefix.is_empty() {
                format!("{target}{ext}")
            } else {
                format!("{prefix}/{target}{ext}")
            };
            for base in crate::root::input_dirs(current_rel) {
                let norm = crate::root::normalize_path(&base.join(&candidate));
                if !norm.as_os_str().is_empty() && project_root.join(&norm).is_file() {
                    return Some(norm.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_uses_unsaved_keys_and_rejects_conflicts_or_unreadable_sources() {
        let tmp = tempfile::tempdir().unwrap();
        let text = "中\\cite{a, old} % \\cite{old}\r\n";
        let files: [String; 2] = ["main.tex".into(), "refs.bib".into()];
        let mut buffers = BTreeMap::from([
            (files[0].clone(), text.to_string()),
            (files[1].clone(), "@book(old, title={old})\n@article{taken,}".into()),
        ]);
        let pos = text.find("old").unwrap();
        let plans = plan_rename(tmp.path(), text, pos, "new", &files, &buffers).unwrap();
        assert_eq!(plans[0].updated_content, "中\\cite{a, new} % \\cite{old}\r\n");
        assert_eq!(plans[1].updated_content, "@book(new, title={old})\n@article{taken,}");
        assert!(plan_rename(tmp.path(), text, pos, "taken", &files, &buffers).is_err());
        buffers.remove("refs.bib");
        assert!(plan_rename(tmp.path(), text, pos, "new", &files, &buffers).is_err());
    }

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
