//! TeX root document and `% !TEX` magic comment detection.

use crate::LatexEngine;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Parsed `% !TEX ...` directives from the top of a `.tex` file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MagicDirectives {
    /// Value of `% !TEX root = ...`, normalized relative to the project root if possible.
    pub root: Option<String>,
    /// Engine specified by `% !TEX program = ...` or `% !TEX TS-program = ...`.
    pub program: Option<LatexEngine>,
}

/// Inspect the leading comment header (first 25 lines) of `source` for `% !TEX` directives.
pub fn parse_magic_directives(source: &str) -> MagicDirectives {
    let mut directives = MagicDirectives::default();
    for line in source.lines().take(25) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix('%') else {
            // Stop at the first non-comment line (like `\documentclass`).
            break;
        };
        let rest = rest.trim_start();
        let Some(after_bang) = rest
            .strip_prefix("!TEX")
            .or_else(|| rest.strip_prefix("!TeX"))
            .or_else(|| rest.strip_prefix("!tex"))
        else {
            continue;
        };
        let Some((key, value)) = after_bang.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.as_str() {
            "root" => directives.root = Some(value.replace('\\', "/")),
            "program" | "ts-program" => {
                directives.program = LatexEngine::from_name(value);
            }
            _ => {}
        }
    }
    directives
}

/// Returns true if `source` contains a non-commented `\documentclass`.
pub fn has_documentclass(source: &str) -> bool {
    for line in source.lines() {
        let code = strip_tex_comment(line);
        if code.contains("\\documentclass") {
            return true;
        }
    }
    false
}

/// Resolve the compile root `.tex` file for an open file inside `project_root`.
///
/// Priority:
/// 1. `% !TEX root = ...` magic comment in `open_file` (resolved relative to `open_file`'s folder).
/// 2. If `open_file` itself has `\documentclass`, use `open_file` (handles standalone figures,
///    `rebuttal.tex`, or multi-paper repos).
/// 3. Configured project `configured_main` if present and exists on disk.
/// 4. Auto-discover `main.tex`, `paper.tex`, or the first `.tex` containing `\documentclass`.
pub fn resolve_compile_root(
    project_root: &Path,
    open_file: Option<&str>,
    configured_main: Option<&str>,
    candidate_tex_files: &[String],
) -> Option<String> {
    if let Some(open) = open_file.filter(|p| p.to_ascii_lowercase().ends_with(".tex")) {
        let full = project_root.join(open);
        if let Ok(text) = fs::read_to_string(&full) {
            let magic = parse_magic_directives(&text);
            if let Some(raw_root) = magic.root {
                if let Some(resolved) = resolve_relative_tex(project_root, open, &raw_root) {
                    return Some(resolved);
                }
            }
            if has_documentclass(&text) {
                return Some(normalize_rel(open));
            }
        }
    }

    if let Some(main) = configured_main.filter(|m| !m.is_empty()) {
        if project_root.join(main).is_file() {
            return Some(normalize_rel(main));
        }
    }

    // Prefer conventional top-level names first.
    for preferred in ["main.tex", "paper.tex", "thesis.tex", "root.tex"] {
        if candidate_tex_files
            .iter()
            .any(|p| p.eq_ignore_ascii_case(preferred))
        {
            if let Some(found) = candidate_tex_files
                .iter()
                .find(|p| p.eq_ignore_ascii_case(preferred))
            {
                return Some(normalize_rel(found));
            }
        }
    }

    // Otherwise find any `.tex` file containing `\documentclass` (shallowest path first).
    let mut sorted: Vec<&String> = candidate_tex_files.iter().collect();
    sorted.sort_by_key(|p| (p.matches('/').count(), p.len()));
    for candidate in sorted {
        let full = project_root.join(candidate);
        if let Ok(text) = fs::read_to_string(&full) {
            if has_documentclass(&text) {
                return Some(normalize_rel(candidate));
            }
        }
    }
    None
}

fn resolve_relative_tex(project_root: &Path, from_rel: &str, target: &str) -> Option<String> {
    let base = Path::new(from_rel).parent().unwrap_or(Path::new(""));
    let joined = normalize_path(&base.join(target));
    if joined.as_os_str().is_empty() {
        return None;
    }
    let candidate = project_root.join(&joined);
    if candidate.is_file() {
        return Some(joined.to_string_lossy().replace('\\', "/"));
    }
    let with_ext = candidate.with_extension("tex");
    if with_ext.is_file() {
        return Some(
            joined
                .with_extension("tex")
                .to_string_lossy()
                .replace('\\', "/"),
        );
    }
    None
}

/// Project-relative search order, starting at the paper and stopping at the
/// workspace boundary. Standalone documents already use their folder as root.
pub(crate) fn input_dirs(source: &str) -> std::path::Ancestors<'_> {
    Path::new(source).parent().filter(|dir| dir.is_relative())
        .unwrap_or(Path::new("")).ancestors()
}

pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return PathBuf::new();
                }
            }
            Component::Normal(part) => out.push(part),
            Component::RootDir | Component::Prefix(_) => return PathBuf::new(),
        }
    }
    out
}

fn normalize_rel(path: &str) -> String {
    path.trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string()
}

pub(crate) fn strip_tex_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'%' {
            return &line[..i];
        }
        i += 1;
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_magic_root_and_program() {
        let src = "% !TEX root = ../main.tex\n% !TEX program = pdflatex\n\\section{Intro}\n";
        let magic = parse_magic_directives(src);
        assert_eq!(magic.root.as_deref(), Some("../main.tex"));
        assert_eq!(magic.program, Some(LatexEngine::Pdflatex));
    }

    #[test]
    fn resolves_magic_root_for_chapter_and_standalone_for_rebuttal() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("sections")).unwrap();
        fs::write(root.join("main.tex"), "\\documentclass{article}\n\\begin{document}\\end{document}\n").unwrap();
        fs::write(
            root.join("sections/intro.tex"),
            "% !TEX root = ../main.tex\n\\section{Intro}\n",
        )
        .unwrap();
        fs::write(
            root.join("rebuttal.tex"),
            "\\documentclass{article}\n\\begin{document}Reply\\end{document}\n",
        )
        .unwrap();

        let files = vec![
            "main.tex".into(),
            "sections/intro.tex".into(),
            "rebuttal.tex".into(),
        ];
        assert_eq!(
            resolve_compile_root(root, Some("sections/intro.tex"), Some("main.tex"), &files),
            Some("main.tex".into())
        );
        assert_eq!(
            resolve_compile_root(root, Some("rebuttal.tex"), Some("main.tex"), &files),
            Some("rebuttal.tex".into())
        );
    }
}
