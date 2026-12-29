//! Multi-language outline & line-range slice extractor for Folio's quick_outline and read_slices.
//!
//! Covers Markdown (.md/.mdx), LaTeX (.tex/.sty/.cls), TypeScript/JavaScript, Rust, Python, Go,
//! C/C++/Java/C#/Kotlin/Swift, HTML/Vue/Svelte, CSS/SCSS/Less, Shell, JSON, and YAML.
//! Reuses one file snapshot and line index across outline and multiple slices of the same file.

use crate::{
    ToolExecutionOutput,
    shared::{
        DEFAULT_MAX_CHARS, MAX_FILE_READ_BYTES, MAX_INLINE_BYTES, ResolvedPath,
        fit_sections_to_budget, read_utf8_text_file, resolve_inside_project, slice_safe_chars,
        truncate_to_budget,
    },
};
use rayon::prelude::*;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

const MAX_OUTLINES: usize = 40;
const MAX_LINE_RANGES: usize = 30;
const MAX_SINGLE_SLICE_LINES: usize = 400;

#[derive(Debug)]
pub enum OutlineExecError {
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct Symbol {
    pub kind: String,
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
    pub depth: usize,
    pub fixed_end: bool,
}

fn find_brace_end(lines: &[&str], start_idx: usize) -> usize {
    let mut depth: i32 = 0;
    let mut seen_open = false;
    let mut in_block_comment = false;
    let max_scan = lines.len().min(start_idx + 1500);
    for (i, line) in lines.iter().enumerate().take(max_scan).skip(start_idx) {
        let chars: Vec<char> = line.chars().collect();
        let mut in_single = false;
        let mut in_double = false;
        let mut in_backtick = false;
        let mut escape = false;
        let mut last_code = '\0';
        let mut j = 0;
        while j < chars.len() {
            let ch = chars[j];
            let next = chars.get(j + 1).copied();
            if in_block_comment {
                if ch == '*' && next == Some('/') {
                    in_block_comment = false;
                    j += 2;
                    continue;
                }
                j += 1;
                continue;
            }
            if escape {
                escape = false;
                j += 1;
                continue;
            }
            if in_single {
                if ch == '\\' {
                    escape = true;
                } else if ch == '\'' {
                    in_single = false;
                }
                j += 1;
                continue;
            }
            if in_double {
                if ch == '\\' {
                    escape = true;
                } else if ch == '"' {
                    in_double = false;
                }
                j += 1;
                continue;
            }
            if in_backtick {
                if ch == '\\' {
                    escape = true;
                } else if ch == '`' {
                    in_backtick = false;
                }
                j += 1;
                continue;
            }
            if ch == '/' && next == Some('/') {
                break;
            }
            if ch == '/' && next == Some('*') {
                in_block_comment = true;
                j += 2;
                continue;
            }
            if ch == '"' {
                in_double = true;
                j += 1;
                continue;
            }
            if ch == '`' {
                in_backtick = true;
                j += 1;
                continue;
            }
            if ch == '\'' && (next == Some('\\') || chars.get(j + 2) == Some(&'\'')) {
                in_single = true;
                j += 1;
                continue;
            }
            if ch == '{' {
                depth += 1;
                seen_open = true;
                last_code = '{';
            } else if ch == '}' {
                depth -= 1;
                last_code = '}';
            } else if !ch.is_whitespace() {
                last_code = ch;
            }
            j += 1;
        }
        if seen_open && depth <= 0 {
            return i + 1;
        }
        if !seen_open && last_code == ';' {
            return i + 1;
        }
        if !seen_open && i > start_idx + 25 {
            return start_idx + 1;
        }
    }
    if seen_open {
        lines.len().min(max_scan)
    } else {
        start_idx + 1
    }
}

fn close_hierarchical_sections(mut symbols: Vec<Symbol>, total_lines: usize) -> Vec<Symbol> {
    let len = symbols.len();
    for i in 0..len {
        if symbols[i].fixed_end {
            continue;
        }
        let mut end_line = total_lines;
        for j in (i + 1)..len {
            if symbols[j].depth <= symbols[i].depth {
                end_line = symbols[i].start_line.max(symbols[j].start_line.saturating_sub(1));
                break;
            }
        }
        symbols[i].end_line = end_line;
    }
    symbols
}

fn extract_markdown_symbols(lines: &[&str]) -> Vec<Symbol> {
    static FENCE_RE: OnceLock<Regex> = OnceLock::new();
    static HEADING_RE: OnceLock<Regex> = OnceLock::new();
    let fence_re = FENCE_RE.get_or_init(|| Regex::new(r"^[ \t]{0,3}(`{3,}|~{3,})").unwrap());
    let heading_re = HEADING_RE.get_or_init(|| Regex::new(r"^(#{1,6})\s+(.+?)\s*#*\s*$").unwrap());

    let mut symbols = Vec::new();
    let mut idx = 0usize;
    if lines.first().map(|l| l.trim()) == Some("---") {
        for j in 1..lines.len().min(200) {
            let t = lines[j].trim();
            if t == "---" || t == "..." {
                symbols.push(Symbol {
                    kind: "frontmatter".to_owned(),
                    name: "YAML frontmatter".to_owned(),
                    start_line: 1,
                    end_line: j + 1,
                    depth: 0,
                    fixed_end: true,
                });
                idx = j + 1;
                break;
            }
        }
    }

    let mut fence: Option<(u8, usize)> = None;
    for (i, line) in lines.iter().enumerate().skip(idx) {
        if let Some(cap) = fence_re.captures(line) {
            let token = cap.get(1).unwrap().as_str();
            let marker = token.as_bytes()[0];
            let len = token.len();
            match fence {
                None => fence = Some((marker, len)),
                Some((m, l)) if m == marker && len >= l => fence = None,
                _ => {}
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        if let Some(cap) = heading_re.captures(line) {
            let level = cap.get(1).unwrap().as_str().len();
            let title = cap.get(2).unwrap().as_str().trim();
            symbols.push(Symbol {
                kind: format!("h{level}"),
                name: slice_safe_chars(title, 96).to_owned(),
                start_line: i + 1,
                end_line: i + 1,
                depth: level - 1,
                fixed_end: false,
            });
        }
    }
    close_hierarchical_sections(symbols, lines.len())
}

fn latex_section_level(cmd: &str) -> Option<usize> {
    match cmd {
        "part" => Some(0),
        "chapter" => Some(1),
        "section" => Some(2),
        "subsection" => Some(3),
        "subsubsection" => Some(4),
        "paragraph" => Some(5),
        "subparagraph" => Some(6),
        _ => None,
    }
}

fn is_latex_env_kind(env: &str) -> bool {
    matches!(
        env,
        "abstract"
            | "theorem"
            | "lemma"
            | "proposition"
            | "corollary"
            | "definition"
            | "remark"
            | "example"
            | "proof"
            | "table"
            | "figure"
            | "algorithm"
    )
}

fn strip_latex_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'%' && (i == 0 || bytes[i - 1] != b'\\') {
            return &line[..i];
        }
    }
    line
}

fn extract_latex_symbols(lines: &[&str]) -> Vec<Symbol> {
    static VERB_RE: OnceLock<Regex> = OnceLock::new();
    static SECTION_RE: OnceLock<Regex> = OnceLock::new();
    static BEGIN_RE: OnceLock<Regex> = OnceLock::new();
    static END_RE: OnceLock<Regex> = OnceLock::new();

    let verb_re =
        VERB_RE.get_or_init(|| Regex::new(r"\\begin\{(verbatim\*?|lstlisting|minted)\}").unwrap());
    let section_re = SECTION_RE.get_or_init(|| {
        Regex::new(r"\\(part|chapter|section|subsection|subsubsection|paragraph|subparagraph)\*?\s*(?:\[[^\]]*\])?\s*\{([^}]*)\}").unwrap()
    });
    let begin_re =
        BEGIN_RE.get_or_init(|| Regex::new(r"\\begin\{([A-Za-z0-9*]+)\}(?:\[([^\]]*)\])?").unwrap());
    let end_re = END_RE.get_or_init(|| Regex::new(r"\\end\{([A-Za-z0-9*]+)\}").unwrap());

    struct RawLatex {
        kind: String,
        name: String,
        start_line: usize,
        end_line: usize,
        raw_level: Option<usize>,
        env_raw: Option<String>,
    }

    let mut raw: Vec<RawLatex> = Vec::new();
    let mut in_verbatim: Option<String> = None;
    let mut open_envs: Vec<usize> = Vec::new();

    for (i, line) in lines.iter().enumerate() {
        let code = strip_latex_comment(line);
        if code.trim().is_empty() {
            continue;
        }
        if let Some(ref verb) = in_verbatim {
            if code.contains(&format!("\\end{{{verb}}}")) {
                in_verbatim = None;
            }
            continue;
        }
        if let Some(cap) = verb_re.captures(code) {
            let env_name = cap.get(1).unwrap().as_str();
            if !code.contains(&format!("\\end{{{env_name}}}")) {
                in_verbatim = Some(env_name.to_owned());
            }
            continue;
        }
        if let Some(cap) = section_re.captures(code) {
            let cmd = cap.get(1).unwrap().as_str();
            let title = cap.get(2).unwrap().as_str().trim();
            let display = if title.is_empty() { "(untitled)" } else { title };
            raw.push(RawLatex {
                kind: cmd.to_owned(),
                name: slice_safe_chars(display, 96).to_owned(),
                start_line: i + 1,
                end_line: i + 1,
                raw_level: latex_section_level(cmd),
                env_raw: None,
            });
            continue;
        }
        if let Some(cap) = begin_re.captures(code) {
            let env_raw = cap.get(1).unwrap().as_str();
            let env = env_raw.trim_end_matches('*');
            if is_latex_env_kind(env) {
                let name = match cap.get(2) {
                    Some(opt) => format!("{env}: {}", slice_safe_chars(opt.as_str().trim(), 72)),
                    None => env.to_owned(),
                };
                let entry_idx = raw.len();
                raw.push(RawLatex {
                    kind: "env".to_owned(),
                    name,
                    start_line: i + 1,
                    end_line: i + 1,
                    raw_level: None,
                    env_raw: Some(env_raw.to_owned()),
                });
                if !code.contains(&format!("\\end{{{env_raw}}}")) {
                    open_envs.push(entry_idx);
                }
            }
            continue;
        }
        if let Some(cap) = end_re.captures(code) {
            let end_name = cap.get(1).unwrap().as_str();
            for k in (0..open_envs.len()).rev() {
                let idx = open_envs[k];
                if raw[idx].env_raw.as_deref() == Some(end_name) {
                    raw[idx].end_line = i + 1;
                    open_envs.remove(k);
                    break;
                }
            }
        }
    }

    let min_level = raw.iter().filter_map(|s| s.raw_level).min().unwrap_or(0);
    let mut last_section_depth = 0usize;
    let symbols: Vec<Symbol> = raw
        .into_iter()
        .map(|item| {
            if let Some(level) = item.raw_level {
                let depth = level.saturating_sub(min_level);
                last_section_depth = depth;
                Symbol {
                    kind: item.kind,
                    name: item.name,
                    start_line: item.start_line,
                    end_line: item.end_line,
                    depth,
                    fixed_end: false,
                }
            } else {
                Symbol {
                    kind: item.kind,
                    name: item.name,
                    start_line: item.start_line,
                    end_line: item.end_line,
                    depth: (last_section_depth + 1).min(5),
                    fixed_end: true,
                }
            }
        })
        .collect();
    close_hierarchical_sections(symbols, lines.len())
}

fn extract_ts_js_symbols(lines: &[&str]) -> Vec<Symbol> {
    static TOP: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    static TEST_RE: OnceLock<Regex> = OnceLock::new();
    static METHOD_RE: OnceLock<Regex> = OnceLock::new();

    let top = TOP.get_or_init(|| {
        vec![
            (Regex::new(r"^(?:export\s+(?:default\s+)?)?(?:declare\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][\w$]*)").unwrap(), "class"),
            (Regex::new(r"^(?:export\s+)?(?:declare\s+)?interface\s+([A-Za-z_$][\w$]*)").unwrap(), "interface"),
            (Regex::new(r"^(?:export\s+)?(?:declare\s+)?type\s+([A-Za-z_$][\w$]*)\s*(?:<[^>]*>)?\s*=").unwrap(), "type"),
            (Regex::new(r"^(?:export\s+)?(?:declare\s+)?(?:const\s+)?enum\s+([A-Za-z_$][\w$]*)").unwrap(), "enum"),
            (Regex::new(r"^(?:export\s+(?:default\s+)?)?(?:declare\s+)?(?:async\s+)?function\*?\s+([A-Za-z_$][\w$]*)").unwrap(), "function"),
            (Regex::new(r"^(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(?:async\s+)?(?:function\b|\([^)]*\)\s*(?::[^=]+)?=>|[A-Za-z_$][\w$]*\s*=>)").unwrap(), "function"),
        ]
    });
    let test_re = TEST_RE.get_or_init(|| {
        Regex::new(r#"^(?:describe|suite|it|test)(?:\.(?:only|skip))?\s*\(\s*['"`]([^'"`]+)['"`]"#).unwrap()
    });
    let method_re = METHOD_RE.get_or_init(|| {
        Regex::new(r"^([ \t]{2,4})(?:(?:public|private|protected|static|readonly|override|abstract|async|get|set)\s+)*([A-Za-z_$][\w$]*)\s*(?:<[^>]*>)?\s*\(").unwrap()
    });

    let mut symbols = Vec::new();
    let mut class_end: isize = -1;
    let mut in_block_comment = false;

    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if in_block_comment {
            if trimmed.contains("*/") {
                in_block_comment = false;
            }
            continue;
        }
        if trimmed.starts_with("/*") {
            if !trimmed.contains("*/") {
                in_block_comment = true;
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('*') {
            continue;
        }
        if !line.starts_with(' ') && !line.starts_with('\t') {
            let mut matched = false;
            for (re, kind) in top {
                if let Some(cap) = re.captures(line) {
                    let end_line = find_brace_end(lines, i);
                    symbols.push(Symbol {
                        kind: (*kind).to_owned(),
                        name: cap.get(1).unwrap().as_str().to_owned(),
                        start_line: i + 1,
                        end_line,
                        depth: 0,
                        fixed_end: true,
                    });
                    if *kind == "class" {
                        class_end = end_line as isize;
                    }
                    matched = true;
                    break;
                }
            }
            if !matched {
                if let Some(cap) = test_re.captures(line) {
                    symbols.push(Symbol {
                        kind: "test".to_owned(),
                        name: slice_safe_chars(cap.get(1).unwrap().as_str(), 72).to_owned(),
                        start_line: i + 1,
                        end_line: find_brace_end(lines, i),
                        depth: 0,
                        fixed_end: true,
                    });
                }
            }
        } else if (i as isize) + 1 <= class_end {
            if let Some(cap) = method_re.captures(line) {
                let name = cap.get(2).unwrap().as_str();
                if !matches!(
                    name,
                    "if" | "for"
                        | "while"
                        | "switch"
                        | "catch"
                        | "else"
                        | "try"
                        | "return"
                        | "new"
                        | "throw"
                        | "await"
                        | "super"
                        | "typeof"
                        | "delete"
                ) {
                    symbols.push(Symbol {
                        kind: "method".to_owned(),
                        name: name.to_owned(),
                        start_line: i + 1,
                        end_line: find_brace_end(lines, i),
                        depth: 1,
                        fixed_end: true,
                    });
                }
            }
        }
    }
    symbols
}

fn extract_rust_symbols(lines: &[&str]) -> Vec<Symbol> {
    static TOP: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    static NESTED_FN: OnceLock<Regex> = OnceLock::new();
    static WHERE_RE: OnceLock<Regex> = OnceLock::new();

    let top = TOP.get_or_init(|| {
        vec![
            (Regex::new(r"^(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_]\w*)").unwrap(), "mod"),
            (Regex::new(r"^(?:pub(?:\([^)]*\))?\s+)?struct\s+([A-Za-z_]\w*)").unwrap(), "struct"),
            (Regex::new(r"^(?:pub(?:\([^)]*\))?\s+)?enum\s+([A-Za-z_]\w*)").unwrap(), "enum"),
            (Regex::new(r"^(?:pub(?:\([^)]*\))?\s+)?(?:unsafe\s+)?trait\s+([A-Za-z_]\w*)").unwrap(), "trait"),
            (Regex::new(r"^(?:pub(?:\([^)]*\))?\s+)?type\s+([A-Za-z_]\w*)").unwrap(), "type"),
            (Regex::new(r"^(?:unsafe\s+)?impl(?:<[^>]*>)?\s+([^{]+)").unwrap(), "impl"),
            (Regex::new(r#"^(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+"[^"]+"\s+)?fn\s+([A-Za-z_]\w*)"#).unwrap(), "fn"),
            (Regex::new(r"^(?:pub(?:\([^)]*\))?\s+)?macro_rules!\s+([A-Za-z_]\w*)").unwrap(), "macro"),
        ]
    });
    let nested_fn = NESTED_FN.get_or_init(|| {
        Regex::new(r"^([ \t]{2,8})(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+([A-Za-z_]\w*)").unwrap()
    });
    let where_re = WHERE_RE.get_or_init(|| Regex::new(r"\s+where\b.*$").unwrap());

    let mut symbols = Vec::new();
    let mut container_end: isize = -1;

    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with("#[") {
            continue;
        }
        if !line.starts_with(' ') && !line.starts_with('\t') {
            for (re, kind) in top {
                if let Some(cap) = re.captures(line) {
                    let end_line = find_brace_end(lines, i);
                    let raw_name = cap.get(1).unwrap().as_str();
                    let name = if *kind == "impl" {
                        let cleaned = where_re.replace(raw_name, "");
                        slice_safe_chars(cleaned.trim(), 72).to_owned()
                    } else {
                        raw_name.to_owned()
                    };
                    symbols.push(Symbol {
                        kind: (*kind).to_owned(),
                        name,
                        start_line: i + 1,
                        end_line,
                        depth: 0,
                        fixed_end: true,
                    });
                    if matches!(*kind, "impl" | "trait" | "mod") {
                        container_end = end_line as isize;
                    }
                    break;
                }
            }
        } else if (i as isize) + 1 <= container_end {
            if let Some(cap) = nested_fn.captures(line) {
                symbols.push(Symbol {
                    kind: "fn".to_owned(),
                    name: cap.get(2).unwrap().as_str().to_owned(),
                    start_line: i + 1,
                    end_line: find_brace_end(lines, i),
                    depth: 1,
                    fixed_end: true,
                });
            }
        }
    }
    symbols
}

fn extract_python_symbols(lines: &[&str]) -> Vec<Symbol> {
    static DEF_RE: OnceLock<Regex> = OnceLock::new();
    let def_re = DEF_RE.get_or_init(|| {
        Regex::new(r"^([ \t]*)(?:async\s+)?(def|class)\s+([A-Za-z_]\w*)").unwrap()
    });

    let indent_len = |line: &str| -> usize {
        let mut count = 0usize;
        for ch in line.chars() {
            match ch {
                ' ' => count += 1,
                '\t' => count += 4,
                _ => break,
            }
        }
        count
    };

    let mut symbols = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(cap) = def_re.captures(line) else {
            continue;
        };
        let indent = indent_len(cap.get(1).unwrap().as_str());
        if indent > 4 {
            continue;
        }
        let mut end_line = i + 1;
        for (j, next) in lines.iter().enumerate().skip(i + 1) {
            let t = next.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            if indent_len(next) <= indent {
                break;
            }
            end_line = j + 1;
        }
        let kw = cap.get(2).unwrap().as_str();
        let kind = if kw == "class" {
            "class"
        } else if indent > 0 {
            "method"
        } else {
            "def"
        };
        symbols.push(Symbol {
            kind: kind.to_owned(),
            name: cap.get(3).unwrap().as_str().to_owned(),
            start_line: i + 1,
            end_line,
            depth: usize::from(indent > 0),
            fixed_end: true,
        });
    }
    symbols
}

fn extract_go_symbols(lines: &[&str]) -> Vec<Symbol> {
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    static TY_RE: OnceLock<Regex> = OnceLock::new();
    let fn_re = FN_RE.get_or_init(|| Regex::new(r"^func\s+(?:\([^)]*\)\s*)?([A-Za-z_]\w*)\s*\(").unwrap());
    let ty_re = TY_RE.get_or_init(|| Regex::new(r"^type\s+([A-Za-z_]\w*)\s+(struct|interface)\b").unwrap());

    let mut symbols = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some(cap) = fn_re.captures(line) {
            symbols.push(Symbol {
                kind: "func".to_owned(),
                name: cap.get(1).unwrap().as_str().to_owned(),
                start_line: i + 1,
                end_line: find_brace_end(lines, i),
                depth: 0,
                fixed_end: true,
            });
            continue;
        }
        if let Some(cap) = ty_re.captures(line) {
            symbols.push(Symbol {
                kind: cap.get(2).unwrap().as_str().to_owned(),
                name: cap.get(1).unwrap().as_str().to_owned(),
                start_line: i + 1,
                end_line: find_brace_end(lines, i),
                depth: 0,
                fixed_end: true,
            });
        }
    }
    symbols
}

fn extract_c_like_symbols(lines: &[&str]) -> Vec<Symbol> {
    static TY_RE: OnceLock<Regex> = OnceLock::new();
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    let ty_re = TY_RE.get_or_init(|| {
        Regex::new(r"^(?:(?:public|private|protected|internal|abstract|final|static|sealed|data)\s+)*(class|interface|struct|enum|namespace)\s+([A-Za-z_]\w*)").unwrap()
    });
    let fn_re = FN_RE.get_or_init(|| {
        Regex::new(r"^[ \t]{0,4}(?:(?:public|private|protected|static|virtual|override|async|inline|const|extern)\s+)*[A-Za-z_][\w:<>*&\s]*?\s+([A-Za-z_]\w*)\s*\([^;]*\)\s*(?:const\s*)?\{").unwrap()
    });

    let mut symbols = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some(cap) = ty_re.captures(line) {
            symbols.push(Symbol {
                kind: cap.get(1).unwrap().as_str().to_owned(),
                name: cap.get(2).unwrap().as_str().to_owned(),
                start_line: i + 1,
                end_line: find_brace_end(lines, i),
                depth: 0,
                fixed_end: true,
            });
            continue;
        }
        if let Some(cap) = fn_re.captures(line) {
            let name = cap.get(1).unwrap().as_str();
            if !matches!(name, "if" | "for" | "while" | "switch" | "catch") {
                let depth = usize::from(line.starts_with(' ') || line.starts_with('\t'));
                symbols.push(Symbol {
                    kind: if depth > 0 { "method" } else { "fn" }.to_owned(),
                    name: name.to_owned(),
                    start_line: i + 1,
                    end_line: find_brace_end(lines, i),
                    depth,
                    fixed_end: true,
                });
            }
        }
    }
    symbols
}

fn extract_css_symbols(lines: &[&str]) -> Vec<Symbol> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"^(@media[^\{]+|@keyframes\s+[^\s\{]+|[.#a-zA-Z][^\{\n]{0,80})\s*\{").unwrap()
    });

    let mut symbols = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some(cap) = re.captures(line) {
            let selector = cap.get(1).unwrap().as_str();
            symbols.push(Symbol {
                kind: if selector.starts_with('@') { "at-rule" } else { "rule" }.to_owned(),
                name: slice_safe_chars(selector.trim(), 72).to_owned(),
                start_line: i + 1,
                end_line: find_brace_end(lines, i),
                depth: 0,
                fixed_end: true,
            });
        }
    }
    symbols
}

fn extract_html_symbols(lines: &[&str]) -> Vec<Symbol> {
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    static ID_RE: OnceLock<Regex> = OnceLock::new();
    let tag_re = TAG_RE.get_or_init(|| {
        Regex::new(r"(?i)^[ \t]*<(header|nav|main|section|article|aside|footer|template|script|style)\b([^>]*)>").unwrap()
    });
    let id_re = ID_RE.get_or_init(|| Regex::new(r#"(?i)\bid=["']([^"']+)["']"#).unwrap());

    let mut symbols = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some(cap) = tag_re.captures(line) {
            let tag = cap.get(1).unwrap().as_str();
            let attrs = cap.get(2).unwrap().as_str();
            let name = match id_re.captures(attrs) {
                Some(id_cap) => format!("<{tag}#{}>", id_cap.get(1).unwrap().as_str()),
                None => format!("<{tag}>"),
            };
            symbols.push(Symbol {
                kind: tag.to_lowercase(),
                name,
                start_line: i + 1,
                end_line: i + 1,
                depth: 0,
                fixed_end: true,
            });
        }
    }
    symbols
}

fn extract_json_yaml_symbols(lines: &[&str], is_json: bool) -> Vec<Symbol> {
    static JSON_RE: OnceLock<Regex> = OnceLock::new();
    static YAML_RE: OnceLock<Regex> = OnceLock::new();
    let re = if is_json {
        JSON_RE.get_or_init(|| Regex::new(r#"^([ \t]{2})"([^"]+)"\s*:"#).unwrap())
    } else {
        YAML_RE.get_or_init(|| Regex::new(r"^([A-Za-z0-9_.-]+)\s*:").unwrap())
    };

    let mut symbols = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some(cap) = re.captures(line) {
            let key = if is_json {
                cap.get(2).unwrap().as_str()
            } else {
                cap.get(1).unwrap().as_str()
            };
            symbols.push(Symbol {
                kind: "key".to_owned(),
                name: key.to_owned(),
                start_line: i + 1,
                end_line: i + 1,
                depth: 0,
                fixed_end: false,
            });
        }
    }
    close_hierarchical_sections(symbols, lines.len())
}

fn extract_shell_symbols(lines: &[&str]) -> Vec<Symbol> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^(?:function\s+)?([A-Za-z_][\w-]*)\s*\(\s*\)\s*\{").unwrap());

    let mut symbols = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some(cap) = re.captures(line) {
            symbols.push(Symbol {
                kind: "fn".to_owned(),
                name: cap.get(1).unwrap().as_str().to_owned(),
                start_line: i + 1,
                end_line: find_brace_end(lines, i),
                depth: 0,
                fixed_end: true,
            });
        }
    }
    symbols
}

pub fn extract_symbols_for_file(file_path: &str, lines: &[&str]) -> Vec<Symbol> {
    let ext = Path::new(file_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| format!(".{}", s.to_lowercase()))
        .unwrap_or_default();
    match ext.as_str() {
        ".md" | ".mdx" => extract_markdown_symbols(lines),
        ".tex" | ".sty" | ".cls" => extract_latex_symbols(lines),
        ".ts" | ".tsx" | ".mts" | ".cts" | ".js" | ".jsx" | ".mjs" | ".cjs" => {
            extract_ts_js_symbols(lines)
        }
        ".rs" => extract_rust_symbols(lines),
        ".py" | ".pyi" => extract_python_symbols(lines),
        ".go" => extract_go_symbols(lines),
        ".c" | ".cc" | ".cpp" | ".h" | ".hpp" | ".java" | ".kt" | ".kts" | ".cs" | ".swift" => {
            extract_c_like_symbols(lines)
        }
        ".css" | ".scss" | ".less" => extract_css_symbols(lines),
        ".html" | ".htm" | ".vue" | ".svelte" => extract_html_symbols(lines),
        ".json" | ".jsonc" => extract_json_yaml_symbols(lines, true),
        ".yaml" | ".yml" => extract_json_yaml_symbols(lines, false),
        ".sh" | ".bash" | ".zsh" | ".ps1" => extract_shell_symbols(lines),
        _ => extract_ts_js_symbols(lines),
    }
}

fn format_symbol_line(s: &Symbol) -> String {
    let indent = "  ".repeat(s.depth.min(5));
    let span = if s.end_line > s.start_line {
        format!("L{}-L{}", s.start_line, s.end_line)
    } else {
        format!("L{}", s.start_line)
    };
    format!("{indent}{span} [{}] {}", s.kind, s.name)
}

fn pack_outline_lines(header: &str, symbols: &[Symbol], max_bytes: usize) -> String {
    if symbols.is_empty() {
        return format!("{header}\n(no outline symbols detected)");
    }
    let all_lines: Vec<String> = symbols.iter().map(format_symbol_line).collect();
    let full = format!("{header}\n{}", all_lines.join("\n"));
    if full.len() <= max_bytes {
        return full;
    }

    let depths: BTreeSet<usize> = symbols.iter().map(|s| s.depth).collect();
    let mut selected = BTreeSet::new();
    let mut used_bytes = header.len() + 64;
    for depth in depths {
        for (i, sym) in symbols.iter().enumerate() {
            if sym.depth != depth {
                continue;
            }
            let line_bytes = all_lines[i].len() + 1;
            if used_bytes + line_bytes <= max_bytes {
                selected.insert(i);
                used_bytes += line_bytes;
            }
        }
    }
    let omitted = symbols.len().saturating_sub(selected.len());
    let body: Vec<&str> = selected.iter().map(|&i| all_lines[i].as_str()).collect();
    let footer = if omitted > 0 {
        format!("\n... (+{omitted} more symbols omitted)")
    } else {
        String::new()
    };
    format!("{header}\n{}{footer}", body.join("\n"))
}

fn normalize_crlf(raw: &str) -> std::borrow::Cow<'_, str> {
    if memchr::memchr(b'\r', raw.as_bytes()).is_some() {
        std::borrow::Cow::Owned(raw.replace("\r\n", "\n"))
    } else {
        std::borrow::Cow::Borrowed(raw)
    }
}

fn outline_single_file(target: &ResolvedPath, lines: &[&str], per_file_cap: usize) -> String {
    let symbols = extract_symbols_for_file(&target.rel_path, lines);
    let header = format!("## Outline: {} ({} lines)", target.rel_path, lines.len());
    pack_outline_lines(&header, &symbols, per_file_cap)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuickOutlineInput {
    #[serde(default)]
    paths: Vec<String>,
    max_chars: Option<usize>,
}

pub fn execute_quick_outline(
    project_root: &Path,
    input: &Value,
    cancel: &AtomicBool,
) -> Result<ToolExecutionOutput, OutlineExecError> {
    if cancel.load(Ordering::Acquire) {
        return Err(OutlineExecError::Cancelled);
    }
    let parsed: QuickOutlineInput = match serde_json::from_value(input.clone()) {
        Ok(v) => v,
        Err(_) => {
            return Ok(ToolExecutionOutput {
                text: "Error: 'paths' must be a non-empty array of file paths.".to_owned(),
                is_error: true,
                details: Some(json!({ "fileCount": 0 })),
            });
        }
    };
    if parsed.paths.is_empty() {
        return Ok(ToolExecutionOutput {
            text: "Error: 'paths' must be a non-empty array of file paths.".to_owned(),
            is_error: true,
            details: Some(json!({ "fileCount": 0 })),
        });
    }
    if parsed.paths.len() > MAX_OUTLINES {
        return Ok(ToolExecutionOutput {
            text: format!("Error: 'paths' supports at most {MAX_OUTLINES} files per call."),
            is_error: true,
            details: Some(json!({ "fileCount": parsed.paths.len() })),
        });
    }

    let max_chars = parsed
        .max_chars
        .unwrap_or(DEFAULT_MAX_CHARS)
        .clamp(1000, MAX_INLINE_BYTES);
    let per_file_cap = (max_chars / parsed.paths.len().clamp(1, 10)).max(400);
    let failed = AtomicBool::new(false);

    let results: Vec<Result<String, OutlineExecError>> = parsed
        .paths
        .par_iter()
        .map(|p| {
            if cancel.load(Ordering::Acquire) {
                return Err(OutlineExecError::Cancelled);
            }
            match resolve_inside_project(project_root, p, false) {
                Ok(target) => match read_utf8_text_file(&target.canonical_path, MAX_FILE_READ_BYTES)
                {
                    Ok(loaded) => {
                        let norm = normalize_crlf(&loaded.raw);
                        let line_refs: Vec<&str> = norm.split('\n').collect();
                        Ok(outline_single_file(&target, &line_refs, per_file_cap))
                    }
                    Err(err) => {
                        failed.store(true, Ordering::Relaxed);
                        Ok(format!("## Outline: {p}\nError: {err}"))
                    }
                },
                Err(err) => {
                    failed.store(true, Ordering::Relaxed);
                    Ok(format!("## Outline: {p}\nError: {err}"))
                }
            }
        })
        .collect();

    let mut sections = Vec::with_capacity(results.len());
    for item in results {
        sections.push(item?);
    }

    let text = fit_sections_to_budget(&sections, max_chars, max_chars.min(MAX_INLINE_BYTES), "\n\n");
    Ok(ToolExecutionOutput {
        text,
        is_error: failed.load(Ordering::Relaxed),
        details: Some(json!({ "fileCount": parsed.paths.len() })),
    })
}

#[derive(Debug, Clone)]
struct LineRangeSpec {
    file_path: String,
    start_line: usize,
    end_line: usize,
}

fn parse_line_range_spec(spec: &str) -> Result<LineRangeSpec, String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^(.*):(\d+)(?:-(\d+))?$").unwrap());
    let trimmed = spec.trim();
    let Some(cap) = re.captures(trimmed) else {
        return Err(format!(
            "Invalid line range '{trimmed}'. Use 'path:start-end' (e.g. 'notes/intro.md:1-60')"
        ));
    };
    let file_path = cap.get(1).unwrap().as_str();
    if file_path.is_empty() {
        return Err(format!(
            "Invalid line range '{trimmed}'. Use 'path:start-end' (e.g. 'notes/intro.md:1-60')"
        ));
    }
    let start: usize = cap
        .get(2)
        .unwrap()
        .as_str()
        .parse()
        .map_err(|_| format!("Invalid line bounds in '{trimmed}'"))?;
    let end: usize = match cap.get(3) {
        Some(m) => m
            .as_str()
            .parse()
            .map_err(|_| format!("Invalid line bounds in '{trimmed}'"))?,
        None => start,
    };
    if start < 1 || end < start {
        return Err(format!("Invalid line bounds in '{trimmed}'"));
    }
    Ok(LineRangeSpec {
        file_path: file_path.to_owned(),
        start_line: start,
        end_line: end,
    })
}

fn read_single_slice(target: &ResolvedPath, lines: &[&str], spec: &LineRangeSpec) -> Result<String, String> {
    if spec.start_line > lines.len() {
        return Err(format!(
            "Start line {} exceeds {} lines",
            spec.start_line,
            lines.len()
        ));
    }
    let capped_end = spec
        .end_line
        .min(spec.start_line + MAX_SINGLE_SLICE_LINES - 1)
        .min(lines.len());
    let mut numbered = Vec::with_capacity(capped_end - spec.start_line + 1);
    for ln in spec.start_line..=capped_end {
        numbered.push(format!("{ln}: {}", lines[ln - 1]));
    }
    let extra = if spec.end_line > capped_end && capped_end < lines.len() {
        format!(
            "\n... (capped at {MAX_SINGLE_SLICE_LINES} lines per slice; file has {} lines)",
            lines.len()
        )
    } else {
        String::new()
    };
    Ok(format!(
        "## Slice: {}:{}-{} (of {} lines)\n{}{extra}",
        target.rel_path,
        spec.start_line,
        capped_end,
        lines.len(),
        numbered.join("\n")
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadSlicesInput {
    #[serde(default)]
    outlines: Vec<String>,
    #[serde(default)]
    line_ranges: Vec<String>,
    max_chars: Option<usize>,
}

pub fn execute_read_slices(
    project_root: &Path,
    input: &Value,
    cancel: &AtomicBool,
) -> Result<ToolExecutionOutput, OutlineExecError> {
    if cancel.load(Ordering::Acquire) {
        return Err(OutlineExecError::Cancelled);
    }
    let parsed: ReadSlicesInput = match serde_json::from_value(input.clone()) {
        Ok(v) => v,
        Err(_) => {
            return Ok(ToolExecutionOutput {
                text: "Error: provide at least one entry in 'outlines' or 'lineRanges'.".to_owned(),
                is_error: true,
                details: Some(json!({ "outlineCount": 0, "sliceCount": 0 })),
            });
        }
    };
    if parsed.outlines.is_empty() && parsed.line_ranges.is_empty() {
        return Ok(ToolExecutionOutput {
            text: "Error: provide at least one entry in 'outlines' or 'lineRanges'.".to_owned(),
            is_error: true,
            details: Some(json!({ "outlineCount": 0, "sliceCount": 0 })),
        });
    }
    if parsed.outlines.len() > MAX_OUTLINES {
        return Ok(ToolExecutionOutput {
            text: format!("Error: 'outlines' supports at most {MAX_OUTLINES} files per call."),
            is_error: true,
            details: Some(json!({
                "outlineCount": parsed.outlines.len(),
                "sliceCount": parsed.line_ranges.len(),
            })),
        });
    }
    if parsed.line_ranges.len() > MAX_LINE_RANGES {
        return Ok(ToolExecutionOutput {
            text: format!("Error: 'lineRanges' supports at most {MAX_LINE_RANGES} entries per call."),
            is_error: true,
            details: Some(json!({
                "outlineCount": parsed.outlines.len(),
                "sliceCount": parsed.line_ranges.len(),
            })),
        });
    }

    let max_chars = parsed
        .max_chars
        .unwrap_or(DEFAULT_MAX_CHARS)
        .clamp(1000, MAX_INLINE_BYTES);
    let total_entries = parsed.outlines.len() + parsed.line_ranges.len();
    let per_outline_cap = (max_chars / total_entries.max(1)).max(400);

    let mut combined: Vec<String> = vec![String::new(); total_entries];
    let mut failed = false;

    struct GroupEntry {
        index: usize,
        range: Option<LineRangeSpec>,
        label: String,
    }
    struct FileGroup {
        target: ResolvedPath,
        entries: Vec<GroupEntry>,
    }

    let mut groups: HashMap<PathBuf, FileGroup> = HashMap::new();

    for (index, spec) in parsed
        .outlines
        .iter()
        .chain(parsed.line_ranges.iter())
        .enumerate()
    {
        if cancel.load(Ordering::Acquire) {
            return Err(OutlineExecError::Cancelled);
        }
        let is_outline = index < parsed.outlines.len();
        let label = format!("{}: {spec}", if is_outline { "Outline" } else { "Slice" });
        let parsed_entry: Result<(ResolvedPath, Option<LineRangeSpec>), String> = if is_outline {
            resolve_inside_project(project_root, spec, false).map(|t| (t, None))
        } else {
            parse_line_range_spec(spec).and_then(|r| {
                resolve_inside_project(project_root, &r.file_path, false).map(|t| (t, Some(r)))
            })
        };
        match parsed_entry {
            Ok((target, range)) => {
                groups
                    .entry(target.canonical_path.clone())
                    .or_insert_with(|| FileGroup {
                        target,
                        entries: Vec::new(),
                    })
                    .entries
                    .push(GroupEntry {
                        index,
                        range,
                        label,
                    });
            }
            Err(err) => {
                failed = true;
                combined[index] = format!("## {label}\nError: {err}");
            }
        }
    }

    // Read each canonical file ONCE in parallel and serve every outline & slice from that single snapshot!
    let group_list: Vec<FileGroup> = groups.into_values().collect();
    let group_outputs: Vec<Result<Vec<(usize, String, bool)>, OutlineExecError>> = group_list
        .par_iter()
        .map(|group| {
            if cancel.load(Ordering::Acquire) {
                return Err(OutlineExecError::Cancelled);
            }
            let loaded = read_utf8_text_file(&group.target.canonical_path, MAX_FILE_READ_BYTES);
            let mut out = Vec::with_capacity(group.entries.len());
            match loaded {
                Ok(file) => {
                    let norm = normalize_crlf(&file.raw);
                    let line_refs: Vec<&str> = norm.split('\n').collect();
                    for entry in &group.entries {
                        if let Some(ref range) = entry.range {
                            match read_single_slice(&group.target, &line_refs, range) {
                                Ok(section) => out.push((entry.index, section, false)),
                                Err(err) => out.push((
                                    entry.index,
                                    format!("## {}\nError: {err}", entry.label),
                                    true,
                                )),
                            }
                        } else {
                            out.push((
                                entry.index,
                                outline_single_file(&group.target, &line_refs, per_outline_cap),
                                false,
                            ));
                        }
                    }
                }
                Err(err) => {
                    for entry in &group.entries {
                        out.push((
                            entry.index,
                            format!("## {}\nError: {err}", entry.label),
                            true,
                        ));
                    }
                }
            }
            Ok(out)
        })
        .collect();

    for group_res in group_outputs {
        for (idx, section, is_err) in group_res? {
            if is_err {
                failed = true;
            }
            combined[idx] = section;
        }
    }

    let budget = max_chars.min(MAX_INLINE_BYTES);
    let fitted = fit_sections_to_budget(&combined, max_chars, budget, "\n\n");
    let (text, _) = truncate_to_budget(&fitted, max_chars, budget, "");

    Ok(ToolExecutionOutput {
        text,
        is_error: failed,
        details: Some(json!({
            "outlineCount": parsed.outlines.len(),
            "sliceCount": parsed.line_ranges.len(),
        })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn quick_outline_and_read_slices_extract_markdown_latex_rust_and_ranges() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("doc.md"),
            [
                "---",
                "title: 测试",
                "tags: [demo]",
                "---",
                "# 第一章",
                "正文",
                "```md",
                "# 代码块里的假标题",
                "```",
                "## 第一节",
                "内容",
            ]
            .join("\n"),
        )
        .unwrap();

        fs::write(
            root.join("paper.tex"),
            [
                "\\documentclass{article}",
                "% \\section{注释里的标题}",
                "\\begin{document}",
                "\\section{引言}",
                "\\begin{theorem}[主定理]",
                "E = mc^2",
                "\\end{theorem}",
                "\\begin{verbatim}",
                "\\section{verbatim 假标题}",
                "\\end{verbatim}",
                "\\subsection*{相关工作}",
                "\\end{document}",
            ]
            .join("\n"),
        )
        .unwrap();

        let cancel = AtomicBool::new(false);
        let outline = execute_quick_outline(
            root,
            &json!({ "paths": ["doc.md", "paper.tex"] }),
            &cancel,
        )
        .unwrap();
        assert!(!outline.is_error, "{}", outline.text);
        assert!(outline.text.contains("L1-L4 [frontmatter]"));
        assert!(outline.text.contains("L5-L11 [h1] 第一章"));
        assert!(outline.text.contains("L10-L11 [h2] 第一节"));
        assert!(!outline.text.contains("代码块里的假标题"));
        assert!(outline.text.contains("L4-L12 [section] 引言"));
        assert!(outline.text.contains("L5-L7 [env] theorem: 主定理"));
        assert!(outline.text.contains("L11-L12 [subsection] 相关工作"));
        assert!(!outline.text.contains("注释里的标题"));
        assert!(!outline.text.contains("verbatim 假标题"));

        let slices = execute_read_slices(
            root,
            &json!({
                "outlines": ["doc.md"],
                "lineRanges": ["paper.tex:4-7", "./doc.md:5-6", "doc.md:99"]
            }),
            &cancel,
        )
        .unwrap();
        assert!(slices.is_error);
        assert!(slices.text.contains("## Outline: doc.md"));
        assert!(slices.text.contains("## Slice: paper.tex:4-7"));
        assert!(slices.text.contains("6: E = mc^2"));
        assert!(slices.text.contains("5: # 第一章"));
        assert!(slices.text.contains("Error: Start line 99"));
    }
}
