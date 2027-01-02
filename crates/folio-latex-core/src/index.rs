//! Pure-Rust CS-focused LaTeX project semantic index.
//!
//! Scans `.tex` files in `\input`/`\include`/`\subfile` reading order, `.bib`
//! files, and `.aux` compiled label tables without requiring an external LSP.

use crate::root::{normalize_path, strip_tex_comment};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LabelKind {
    Figure,
    Table,
    Equation,
    Algorithm,
    Section,
    Reference,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heading {
    /// 0 = part, 1 = chapter, 2 = section, 3 = subsection, 4 = subsubsection, 5 = paragraph.
    pub level: u8,
    pub title: String,
    pub path: String,
    pub line: u32,
    pub pdf_page: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelEntry {
    pub label: String,
    pub kind: LabelKind,
    pub title: String,
    pub snippet: String,
    pub path: String,
    pub line: u32,
    pub image_path: Option<String>,
    pub compiled_number: Option<String>,
    pub compiled_page: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationEntry {
    pub key: String,
    pub entry_type: String,
    pub title: String,
    pub authors: String,
    pub year: String,
    pub venue: String,
    pub doi: Option<String>,
    pub arxiv_id: Option<String>,
    pub path: String,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroDef {
    pub name: String,
    pub arg_count: u8,
    pub body: String,
    pub path: String,
    pub line: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProjectIndex {
    pub headings: Vec<Heading>,
    pub labels: Vec<LabelEntry>,
    pub citations: Vec<CitationEntry>,
    pub macros: Vec<MacroDef>,
    pub graphics_paths: Vec<String>,
    /// Files discovered in reading order starting from the root `.tex`.
    pub included_files: Vec<String>,
}

static HEADING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\\(part|chapter|section|subsection|subsubsection|paragraph)\*?(?:\[[^\]]*\])?\{([^}]*)\}").unwrap()
});
static LABEL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\label\{([^}\s]+)\}").unwrap());
static CAPTION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\caption\*?(?:\[[^\]]*\])?\{([^}]*)\}").unwrap());
static GRAPHICS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\includegraphics(?:\[[^\]]*\])?\{([^}]+)\}").unwrap());
static GRAPHICSPATH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\graphicspath\{((?:\{[^}]+\}\s*)+)\}").unwrap());
static INPUT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\(?:input|include|subfile)\{([^}]+)\}").unwrap());
static NEWCMD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\\(newcommand|renewcommand|providecommand|DeclareMathOperator)(\*?)\s*(?:\{(\\[A-Za-z@]+)\}|(\\[A-Za-z@]+))\s*(?:\[(\d+)\])?(?:\[[^\]]*\])?\s*\{")
        .unwrap()
});
static BEGIN_ENV_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\begin\{([A-Za-z0-9*]+)\}").unwrap());
static END_ENV_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\end\{([A-Za-z0-9*]+)\}").unwrap());
static NEWLABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\\newlabel\{([^}]+)\}\{\{([^}]*)\}\{([^}]*)\}").unwrap()
});

/// Build a semantic index for a LaTeX project rooted at `project_root`.
pub fn scan_project(
    project_root: &Path,
    main_file: Option<&str>,
    work_dir: Option<&Path>,
) -> ProjectIndex {
    let mut index = ProjectIndex::default();
    let mut visited = HashSet::new();
    let mut macro_slots = HashMap::new();

    if let Some(main) = main_file.filter(|m| !m.is_empty()) {
        scan_tex_recursive(project_root, main, &mut visited, &mut macro_slots, &mut index, 0);
    }

    // Also pick up any `.tex` or `.bib` files in the project not yet visited.
    let mut extra_tex = Vec::new();
    let mut bib_files = Vec::new();
    collect_project_files(project_root, project_root, &mut extra_tex, &mut bib_files);
    extra_tex.sort();
    bib_files.sort();

    for tex in extra_tex {
        if !visited.contains(&tex) {
            scan_tex_recursive(project_root, &tex, &mut visited, &mut macro_slots, &mut index, 0);
        }
    }
    for bib in bib_files {
        if let Ok(text) = fs::read_to_string(project_root.join(&bib)) {
            index.citations.extend(parse_bib_entries(&bib, &text));
        }
    }

    // Attach compiled label numbers & PDF page numbers from `.aux` if available.
    if let Some(aux_map) = load_compiled_labels(project_root, main_file, work_dir) {
        for label in &mut index.labels {
            if let Some((num, page)) = aux_map.get(&label.label) {
                label.compiled_number = (!num.is_empty()).then(|| num.clone());
                label.compiled_page = (!page.is_empty()).then(|| page.clone());
            }
        }
    }

    index
}

/// Parse `\newlabel{key}{{number}{page}...}` entries from `.aux` files.
pub fn parse_aux_labels(aux_content: &str) -> HashMap<String, (String, String)> {
    let mut map = HashMap::new();
    for cap in NEWLABEL_RE.captures_iter(aux_content) {
        let key = cap[1].trim().to_string();
        let number = cap[2].trim().to_string();
        let page = cap[3].trim().to_string();
        if !key.ends_with("@cref") {
            map.insert(key, (number, page));
        }
    }
    map
}

fn load_compiled_labels(
    project_root: &Path,
    main_file: Option<&str>,
    work_dir: Option<&Path>,
) -> Option<HashMap<String, (String, String)>> {
    let stem = main_file
        .and_then(|m| Path::new(m).file_stem())
        .map(|s| s.to_string_lossy().into_owned())?;
    let mut candidates = Vec::new();
    if let Some(work) = work_dir {
        candidates.push(work.join(format!("{stem}.aux")));
    }
    if let Some(main) = main_file {
        candidates.push(project_root.join(main).with_extension("aux"));
    }
    // \include writes labels to separate .aux files named by \@input in the root aux.
    static AUX_INPUT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^[ \t]*\\@input\{([^}]+\.aux)\}").unwrap());
    let (main, content) = candidates.into_iter().find_map(|path| {
        fs::read_to_string(&path).ok().map(|content| (path, content))
    })?;
    let base = main.parent()?.canonicalize().ok()?;
    let mut seen = HashSet::from([main.canonicalize().ok()?]);
    let mut pending = vec![content];
    let mut labels = HashMap::new();
    while let Some(aux) = pending.pop() {
        labels.extend(parse_aux_labels(&aux));
        for cap in AUX_INPUT.captures_iter(&aux) {
            let rel = normalize_path(Path::new(&cap[1]));
            let Ok(path) = base.join(rel).canonicalize() else { continue };
            if path.starts_with(&base) && seen.insert(path.clone())
                && let Ok(child) = fs::read_to_string(path)
            {
                pending.push(child);
            }
        }
    }
    Some(labels)
}

fn scan_tex_recursive(
    project_root: &Path,
    rel_path: &str,
    visited: &mut HashSet<String>,
    macro_slots: &mut HashMap<String, usize>,
    index: &mut ProjectIndex,
    depth: usize,
) {
    let norm = normalize_path(Path::new(&rel_path.trim().replace('\\', "/")))
        .to_string_lossy()
        .replace('\\', "/");
    // Bound the call stack only. Deeper files are still indexed by the project walk.
    if depth >= 64 || !visited.insert(norm.clone()) {
        return;
    }
    let full = project_root.join(&norm);
    let Ok(text) = fs::read_to_string(&full) else {
        return;
    };
    index.included_files.push(norm.clone());

    let mut env_stack: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    let mut last_heading_title: Option<String> = None;

    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx as u32 + 1;
        let line = strip_tex_comment(raw_line);
        if line.trim().is_empty() {
            continue;
        }

        if let Some(cap) = GRAPHICSPATH_RE.captures(line) {
            for seg in cap[1].split('}') {
                let cleaned = seg.trim().trim_start_matches('{').trim();
                if !cleaned.is_empty() && !index.graphics_paths.iter().any(|p| p == cleaned) {
                    index.graphics_paths.push(cleaned.replace('\\', "/"));
                }
            }
        }

        for cap in BEGIN_ENV_RE.captures_iter(line) {
            env_stack.push((cap[1].to_string(), None, None));
        }

        if let Some(cap) = CAPTION_RE.captures(line) {
            if let Some(top) = env_stack.last_mut() {
                top.1 = Some(cap[1].trim().to_string());
            }
        }

        if let Some(cap) = GRAPHICS_RE.captures(line) {
            if let Some(top) = env_stack.last_mut() {
                top.2 = Some(cap[1].trim().replace('\\', "/"));
            }
        }

        if let Some(cap) = HEADING_RE.captures(line) {
            let level = match &cap[1] {
                "part" => 0,
                "chapter" => 1,
                "section" => 2,
                "subsection" => 3,
                "subsubsection" => 4,
                _ => 5,
            };
            let title = cap[2].trim().to_string();
            last_heading_title = Some(title.clone());
            index.headings.push(Heading {
                level,
                title,
                path: norm.clone(),
                line: line_no,
                pdf_page: None,
            });
        }

        for cap in LABEL_RE.captures_iter(line) {
            let label = cap[1].trim().to_string();
            let (kind, title, image_path) = classify_label(
                &label,
                &env_stack,
                last_heading_title.as_deref(),
            );
            index.labels.push(LabelEntry {
                label,
                kind,
                title,
                snippet: line.trim().to_string(),
                path: norm.clone(),
                line: line_no,
                image_path,
                compiled_number: None,
                compiled_page: None,
            });
        }

        let mut remaining = line;
        while let Some(cap) = NEWCMD_RE.captures(remaining) {
            let group = &remaining[cap.get(0).unwrap().end() - 1..];
            let Some(end) = group_end(group) else { break };
            remaining = &group[end..];
            let name = cap.get(3).or_else(|| cap.get(4)).unwrap().as_str();
            let body = group[1..end - 1].trim();
            let definition = MacroDef {
                name: name.to_string(),
                arg_count: cap.get(5).and_then(|m| m.as_str().parse().ok()).unwrap_or(0),
                body: if &cap[1] == "DeclareMathOperator" {
                    format!("\\operatorname{}{{{body}}}", &cap[2])
                } else {
                    body.to_string()
                },
                path: norm.clone(),
                line: line_no,
            };
            if let Some(&slot) = macro_slots.get(name) {
                if &cap[1] == "renewcommand" {
                    index.macros[slot] = definition;
                }
            } else {
                macro_slots.insert(name.to_owned(), index.macros.len());
                index.macros.push(definition);
            }
        }

        for cap in END_ENV_RE.captures_iter(line) {
            let closing = &cap[1];
            if let Some(pos) = env_stack.iter().rposition(|(name, _, _)| name == closing) {
                env_stack.truncate(pos);
            }
        }

        // Follow `\input`, `\include`, `\subfile` in reading order.
        for cap in INPUT_RE.captures_iter(line) {
            let target = cap[1].trim().replace('\\', "/");
            if let Some(resolved) = resolve_included_tex(project_root, &norm, &target) {
                scan_tex_recursive(project_root, &resolved, visited, macro_slots, index, depth + 1);
            }
        }
    }
}

fn classify_label(
    label: &str,
    env_stack: &[(String, Option<String>, Option<String>)],
    last_heading: Option<&str>,
) -> (LabelKind, String, Option<String>) {
    for (env, caption, image) in env_stack.iter().rev() {
        let base = env.trim_end_matches('*');
        let kind = match base {
            "figure" | "subfigure" | "wrapfigure" => Some(LabelKind::Figure),
            "table" | "subtable" | "longtable" | "wraptable" => Some(LabelKind::Table),
            "equation" | "align" | "gather" | "multline" | "eqnarray" => {
                Some(LabelKind::Equation)
            }
            "algorithm" | "algorithm2e" => Some(LabelKind::Algorithm),
            _ => None,
        };
        if let Some(kind) = kind {
            return (
                kind,
                caption.clone().unwrap_or_else(|| label.to_string()),
                image.clone(),
            );
        }
    }

    let lower = label.to_ascii_lowercase();
    if lower.starts_with("fig:") || lower.starts_with("fig_") {
        (LabelKind::Figure, label.to_string(), None)
    } else if lower.starts_with("tab:") || lower.starts_with("tbl:") {
        (LabelKind::Table, label.to_string(), None)
    } else if lower.starts_with("eq:") || lower.starts_with("eqn:") {
        (LabelKind::Equation, label.to_string(), None)
    } else if lower.starts_with("alg:") {
        (LabelKind::Algorithm, label.to_string(), None)
    } else if lower.starts_with("sec:") || lower.starts_with("subsec:") || lower.starts_with("ch:")
    {
        (
            LabelKind::Section,
            last_heading.unwrap_or(label).to_string(),
            None,
        )
    } else {
        (LabelKind::Reference, label.to_string(), None)
    }
}

pub(crate) fn resolve_included_tex(project_root: &Path, current_rel: &str, target: &str) -> Option<String> {
    for base in crate::root::input_dirs(current_rel) {
        let candidate = normalize_path(&base.join(target));
        if candidate.as_os_str().is_empty() {
            continue;
        }
        let rel = candidate.to_string_lossy().replace('\\', "/");
        if project_root.join(&candidate).is_file() {
            return Some(rel);
        }
        if !rel.to_ascii_lowercase().ends_with(".tex") {
            let tex = format!("{rel}.tex");
            if project_root.join(&tex).is_file() {
                return Some(tex);
            }
        }
    }
    None
}

fn collect_project_files(
    root: &Path,
    dir: &Path,
    tex_files: &mut Vec<String>,
    bib_files: &mut Vec<String>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(file_type) = entry.file_type() else { continue };
        if file_type.is_dir() {
            if matches!(
                name.as_str(),
                ".git" | ".folio" | "node_modules" | "target" | ".venv" | "build" | "dist"
            ) || name.starts_with("_minted")
            {
                continue;
            }
            collect_project_files(root, &path, tex_files, bib_files);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if ext.eq_ignore_ascii_case("tex") {
                tex_files.push(rel);
            } else if ext.eq_ignore_ascii_case("bib") {
                bib_files.push(rel);
            }
        }
    }
}

pub(crate) fn bib_header(line: &str) -> Option<regex::Captures<'_>> {
    static HEADER_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^\s*@([a-z]+)\s*[\{(]\s*([^,\s]+)\s*,").unwrap());
    let cap = HEADER_RE.captures(line)?;
    (!matches!(cap[1].to_ascii_lowercase().as_str(), "comment" | "preamble" | "string"))
        .then_some(cap)
}

/// Lightweight BibTeX parser extracting entry metadata and 1-based start line.
pub fn parse_bib_entries(rel_path: &str, text: &str) -> Vec<CitationEntry> {
    static FIELD_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^([a-z0-9_-]+)\s*=\s*").unwrap());

    let mut entries = Vec::new();
    let mut offset = 0;
    for (idx, line) in text.split_inclusive('\n').enumerate() {
        let start = offset;
        offset += line.len();
        let Some(cap) = bib_header(line) else { continue };
        let mut entry = CitationEntry {
            key: cap[2].to_string(),
            entry_type: cap[1].to_ascii_lowercase(),
            title: String::new(),
            authors: String::new(),
            year: String::new(),
            venue: String::new(),
            doi: None,
            arxiv_id: None,
            path: rel_path.to_string(),
            line: idx as u32 + 1,
        };
        let mut rest = &text[start + cap.get(0).unwrap().end()..];
        loop {
            rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
            if rest.starts_with('%') {
                rest = rest.split_once('\n').map_or("", |(_, tail)| tail);
                continue;
            }
            let Some(cap) = FIELD_RE.captures(rest) else { break };
            let field = cap[1].to_ascii_lowercase();
            rest = &rest[cap.get(0).unwrap().end()..];
            let end = match rest.as_bytes().first() {
                Some(b'{' | b'"') => {
                    let Some(end) = group_end(rest) else { break };
                    end
                }
                _ => rest.find([',', '}', ')', '\n']).unwrap_or(rest.len()),
            };
            let value = clean_bib_value(&rest[..end]);
            rest = &rest[end..];
            match field.as_str() {
                "title" => entry.title = value,
                "author" => entry.authors = value,
                "year" => entry.year = value,
                "booktitle" | "journal" | "journaltitle" => {
                    if entry.arxiv_id.is_none()
                        && let Some(id) = crate::bib::extract_arxiv_id_from_text(&value)
                    {
                        entry.arxiv_id = Some(id);
                    }
                    if entry.venue.is_empty() {
                        entry.venue = value;
                    }
                }
                "doi" => {
                    entry.doi = crate::bib::normalize_doi_key(&value)
                        .or_else(|| (!value.is_empty()).then_some(value));
                    if entry.arxiv_id.is_none()
                        && let Some(doi) = entry.doi.as_deref()
                        && let Some(id) = crate::bib::extract_arxiv_id_from_text(doi)
                    {
                        entry.arxiv_id = Some(id);
                    }
                }
                "eprint" => {
                    entry.arxiv_id = crate::bib::normalize_arxiv_key(&value)
                        .or_else(|| (!value.is_empty()).then_some(value));
                }
                "url" | "note" | "howpublished" | "volume" => {
                    if entry.arxiv_id.is_none()
                        && let Some(id) = crate::bib::extract_arxiv_id_from_text(&value)
                    {
                        entry.arxiv_id = Some(id);
                    }
                }
                _ => {}
            }
        }
        entries.push(entry);
    }
    entries
}

// Byte just after a braced or quoted value, including nested TeX groups.
pub(crate) fn group_end(raw: &str) -> Option<usize> {
    let quoted = raw.starts_with('"');
    let mut depth = usize::from(!quoted);
    let mut bytes = raw.bytes().enumerate().skip(1);
    while let Some((i, b)) = bytes.next() {
        match b {
            b'\\' => { bytes.next(); }
            b'{' => depth += 1,
            b'}' => {
                depth = depth.checked_sub(1)?;
                if !quoted && depth == 0 {
                    return Some(i + 1);
                }
            }
            b'"' if quoted && depth == 0 => return Some(i + 1),
            _ => {}
        }
    }
    None
}

fn clean_bib_value(raw: &str) -> String {
    let mut s = raw.trim().trim_end_matches(',').trim();
    while s.starts_with(['{', '"']) && group_end(s) == Some(s.len()) {
        s = &s[1..s.len() - 1];
    }
    s.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_compact_and_multiline_bib_fields_without_crossing_entries() {
        let text = "@book(a, title={A {B}, C}, author=\"Li, Wu\", year=2026)\n\
                    @comment{ignored, title={Wrong}}\n\
                    @article{b,\n title={First\nsecond}, journal=\"J\"}\n\
                    @article{partial, title=\"";
        let entries = parse_bib_entries("refs.bib", text);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].title, "A {B}, C");
        assert_eq!(entries[0].authors, "Li, Wu");
        assert_eq!(entries[0].year, "2026");
        assert_eq!(entries[1].line, 3);
        assert_eq!(entries[1].title, "First\nsecond");
        assert_eq!(entries[1].venue, "J");
        assert_eq!(entries[2].title, "");
    }

    #[test]
    fn resolves_relative_includes_and_effective_macro_definitions_in_reading_order() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub/main.tex"), "\\newcommand{\\f}{old}\n\\input{../defs.v2}").unwrap();
        fs::write(root.join("defs.v2.tex"),
            r"\renewcommand{\f}[1]{\mathbf{#1}}\DeclareMathOperator{\op}{op}").unwrap();
        let idx = scan_project(root, Some("sub/main.tex"), None);
        assert_eq!(idx.included_files, ["sub/main.tex", "defs.v2.tex"]);
        assert_eq!(idx.macros.len(), 2);
        assert_eq!(idx.macros[0].path, "defs.v2.tex");
        assert_eq!(crate::editing::expand_macros(r"\f{x}\op", &idx.macros),
            r"\mathbf{x}\operatorname{op}");
    }

    #[test]
    fn scans_multi_file_cs_paper_labels_macros_bib_and_aux() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("sections")).unwrap();
        fs::write(
            root.join("main.tex"),
            "\\documentclass{article}\n\
             \\graphicspath{{figures/}}\n\
             \\newcommand{\\method}{FolioNet}\n\
             \\DeclareMathOperator{\\argmax}{arg\\,max}\n\
             \\begin{document}\n\
             \\section{Introduction}\\label{sec:intro}\n\
             \\input{sections/method}\n\
             \\end{document}\n",
        )
        .unwrap();
        fs::write(
            root.join("sections/method.tex"),
            "\\subsection{Architecture}\\label{sec:arch}\n\
             \\begin{figure}[t]\n\
               \\includegraphics[width=\\linewidth]{arch.pdf}\n\
               \\caption{Overview of \\method.}\n\
               \\label{fig:arch}\n\
             \\end{figure}\n\
             \\begin{algorithm}\n\
               \\caption{Training Loop}\n\
               \\label{alg:train}\n\
             \\end{algorithm}\n",
        )
        .unwrap();
        fs::write(
            root.join("refs.bib"),
            "@inproceedings{he2016,\n\
               title={Deep Residual Learning for Image Recognition},\n\
               author={Kaiming He and Xiangyu Zhang},\n\
               booktitle={CVPR},\n\
               year={2016},\n\
             }\n",
        )
        .unwrap();
        let work = root.join("work");
        fs::create_dir_all(&work).unwrap();
        fs::write(
            work.join("main.aux"),
            "\\newlabel{sec:intro}{{1}{1}}\n\\@input{chapter.aux}\n",
        )
        .unwrap();
        fs::write(
            work.join("chapter.aux"),
            "\\newlabel{fig:arch}{{1}{2}}\n\\@input{main.aux}\n",
        )
        .unwrap();

        let idx = scan_project(root, Some("main.tex"), Some(&work));
        assert_eq!(idx.headings.len(), 2);
        assert_eq!(idx.headings[0].title, "Introduction");
        assert_eq!(idx.headings[1].path, "sections/method.tex");
        assert_eq!(idx.graphics_paths, vec!["figures/"]);
        assert_eq!(idx.macros.len(), 2);
        assert_eq!(idx.citations.len(), 1);
        assert_eq!(idx.citations[0].key, "he2016");
        assert_eq!(idx.citations[0].venue, "CVPR");

        let fig = idx.labels.iter().find(|l| l.label == "fig:arch").unwrap();
        assert_eq!(fig.kind, LabelKind::Figure);
        assert_eq!(fig.image_path.as_deref(), Some("arch.pdf"));
        assert_eq!(fig.compiled_number.as_deref(), Some("1"));
        assert_eq!(fig.compiled_page.as_deref(), Some("2"));

        let alg = idx.labels.iter().find(|l| l.label == "alg:train").unwrap();
        assert_eq!(alg.kind, LabelKind::Algorithm);
    }
}
