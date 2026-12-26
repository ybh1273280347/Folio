//! Pure-Rust CS-focused LaTeX project semantic index.
//!
//! Scans `.tex` files in `\input`/`\include`/`\subfile` reading order, `.bib`
//! files, and `.aux` compiled label tables without requiring an external LSP.

use crate::root::strip_tex_comment;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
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
    Regex::new(r"\\(?:re|provide)?newcommand\*?\{\\([A-Za-z@]+)\}(?:\[(\d+)\])?(?:\[[^\]]*\])?\{(.+)\}")
        .unwrap()
});
static MATHOP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\\DeclareMathOperator\*?\{\\([A-Za-z@]+)\}\{([^}]+)\}").unwrap()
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

    if let Some(main) = main_file.filter(|m| !m.is_empty()) {
        scan_tex_recursive(project_root, main, &mut visited, &mut index);
    }

    // Also pick up any `.tex` or `.bib` files in the project not yet visited.
    let mut extra_tex = Vec::new();
    let mut bib_files = Vec::new();
    collect_project_files(project_root, project_root, &mut extra_tex, &mut bib_files);
    extra_tex.sort();
    bib_files.sort();

    for tex in extra_tex {
        if !visited.contains(&tex) {
            scan_tex_recursive(project_root, &tex, &mut visited, &mut index);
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
    for candidate in candidates {
        if let Ok(content) = fs::read_to_string(&candidate) {
            return Some(parse_aux_labels(&content));
        }
    }
    None
}

fn scan_tex_recursive(
    project_root: &Path,
    rel_path: &str,
    visited: &mut HashSet<String>,
    index: &mut ProjectIndex,
) {
    let norm = rel_path
        .trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string();
    if visited.len() >= 500 || !visited.insert(norm.clone()) {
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

        if let Some(cap) = NEWCMD_RE.captures(line) {
            let name = format!("\\{}", &cap[1]);
            let arg_count = cap.get(2).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
            index.macros.push(MacroDef {
                name,
                arg_count,
                body: cap[3].trim().to_string(),
                path: norm.clone(),
                line: line_no,
            });
        } else if let Some(cap) = MATHOP_RE.captures(line) {
            index.macros.push(MacroDef {
                name: format!("\\{}", &cap[1]),
                arg_count: 0,
                body: format!("\\operatorname{{{}}}", cap[2].trim()),
                path: norm.clone(),
                line: line_no,
            });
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
                scan_tex_recursive(project_root, &resolved, visited, index);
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

fn resolve_included_tex(project_root: &Path, current_rel: &str, target: &str) -> Option<String> {
    let mut candidates = Vec::new();
    let direct = PathBuf::from(target);
    candidates.push(direct.clone());
    if direct.extension().is_none() {
        candidates.push(direct.with_extension("tex"));
    }
    if let Some(parent) = Path::new(current_rel).parent() {
        if !parent.as_os_str().is_empty() {
            let rel = parent.join(target);
            candidates.push(rel.clone());
            if rel.extension().is_none() {
                candidates.push(rel.with_extension("tex"));
            }
        }
    }
    for candidate in candidates {
        let norm = candidate
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches("./")
            .to_string();
        if !norm.contains("..") && project_root.join(&norm).is_file() {
            return Some(norm);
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
        if path.is_dir() {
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

/// Lightweight BibTeX parser extracting entry metadata and 1-based start line.
pub fn parse_bib_entries(rel_path: &str, text: &str) -> Vec<CitationEntry> {
    static HEADER_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^\s*@([a-z]+)\s*\{\s*([^,\s]+)\s*,").unwrap());
    static FIELD_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^\s*([a-z0-9_-]+)\s*=\s*(.+?)\s*,?\s*$").unwrap());

    let mut entries = Vec::new();
    let mut current: Option<CitationEntry> = None;

    for (idx, line) in text.lines().enumerate() {
        let line_no = idx as u32 + 1;
        if let Some(cap) = HEADER_RE.captures(line) {
            let entry_type = cap[1].to_ascii_lowercase();
            if matches!(entry_type.as_str(), "comment" | "preamble" | "string") {
                continue;
            }
            if let Some(prev) = current.take() {
                entries.push(prev);
            }
            current = Some(CitationEntry {
                key: cap[2].trim().to_string(),
                entry_type,
                title: String::new(),
                authors: String::new(),
                year: String::new(),
                venue: String::new(),
                doi: None,
                arxiv_id: None,
                path: rel_path.to_string(),
                line: line_no,
            });
            continue;
        }
        let Some(entry) = current.as_mut() else {
            continue;
        };
        if let Some(cap) = FIELD_RE.captures(line) {
            let field = cap[1].to_ascii_lowercase();
            let value = clean_bib_value(&cap[2]);
            match field.as_str() {
                "title" => entry.title = value,
                "author" => entry.authors = value,
                "year" => entry.year = value,
                "booktitle" | "journal" | "journaltitle" => {
                    if entry.venue.is_empty() {
                        entry.venue = value;
                    }
                }
                "doi" => entry.doi = (!value.is_empty()).then_some(value),
                "eprint" => entry.arxiv_id = (!value.is_empty()).then_some(value),
                _ => {}
            }
        }
    }
    if let Some(last) = current {
        entries.push(last);
    }
    entries
}

fn clean_bib_value(raw: &str) -> String {
    let mut s = raw.trim().trim_end_matches(',').trim();
    while (s.starts_with('{') && s.ends_with('}')) || (s.starts_with('"') && s.ends_with('"')) {
        s = &s[1..s.len() - 1];
    }
    s.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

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
            "\\newlabel{sec:intro}{{1}{1}}\n\\newlabel{fig:arch}{{1}{2}}\n",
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
