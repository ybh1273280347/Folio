//! Shared path boundary, UTF-8/binary detection, budgeting, glob matching, and fuzzy ranking.

use regex::{Regex, RegexBuilder};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

pub const DEFAULT_MAX_CHARS: usize = 16_000;
pub const MAX_INLINE_BYTES: usize = 24_000;
pub const MAX_FILE_READ_BYTES: usize = 8 * 1024 * 1024;

pub const DEFAULT_IGNORE_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".folio",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".cache",
    ".turbo",
    ".venv",
    "venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".idea",
    ".vscode",
];

pub fn is_ignored_dir_name(name: &str) -> bool {
    DEFAULT_IGNORE_DIRS.contains(&name)
}

pub fn to_posix_path(value: &str) -> String {
    value.replace('\\', "/")
}

#[derive(Debug, Clone)]
pub struct ResolvedPath {
    pub abs_path: PathBuf,
    pub canonical_path: PathBuf,
    pub rel_path: String,
    pub real_root: PathBuf,
}

fn normalize_for_boundary(path: &Path) -> String {
    let text = path.to_string_lossy();
    let trimmed = text.trim_end_matches(['\\', '/']);
    #[cfg(windows)]
    {
        trimmed.replace('/', "\\").to_lowercase()
    }
    #[cfg(not(windows))]
    {
        trimmed.to_owned()
    }
}

/// Canonicalize `abs_path`, walking up missing trailing segments while rejecting dangling symlinks.
pub fn canonicalize_path(abs_path: &Path) -> Result<PathBuf, String> {
    let mut trailing: Vec<std::ffi::OsString> = Vec::new();
    let mut current = normalize_lexical(abs_path);
    loop {
        match dunce::canonicalize(&current) {
            Ok(mut base) => {
                for part in trailing.into_iter().rev() {
                    base.push(part);
                }
                return Ok(base);
            }
            Err(err) => {
                let parent = current.parent().map(Path::to_path_buf);
                if err.kind() != std::io::ErrorKind::NotFound || parent.as_deref() == Some(current.as_path()) || parent.is_none() {
                    return Err(err.to_string());
                }
                // A dangling symlink fails canonicalize with NotFound, yet symlink_metadata succeeds.
                match fs::symlink_metadata(&current) {
                    Ok(_) => return Err(format!("Cannot resolve existing path: {}", current.display())),
                    Err(stat_err) if stat_err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(stat_err) => return Err(stat_err.to_string()),
                }
                let Some(file_name) = current.file_name().map(std::ffi::OsStr::to_os_string) else {
                    return Err(err.to_string());
                };
                trailing.push(file_name);
                current = parent.expect("checked above");
            }
        }
    }
}

/// Lexical path normalization (resolving `.` and `..` without touching the filesystem).
fn normalize_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolve `input_path` against `project_root` and ensure its canonical path stays inside `real_root`.
pub fn resolve_inside_project(
    project_root: &Path,
    input_path: &str,
    allow_root: bool,
) -> Result<ResolvedPath, String> {
    let clean = input_path.trim();
    if clean.is_empty() {
        return Err("Path must be a non-empty string".to_owned());
    }
    let real_root = dunce::canonicalize(project_root).map_err(|e| e.to_string())?;
    let input = Path::new(clean);
    let candidate = if input.is_absolute() {
        normalize_lexical(input)
    } else {
        normalize_lexical(&real_root.join(input))
    };
    let canonical_target = canonicalize_path(&candidate)?;

    let norm_root = normalize_for_boundary(&real_root);
    let norm_target = normalize_for_boundary(&canonical_target);
    let is_root = norm_target == norm_root;
    let sep = std::path::MAIN_SEPARATOR;
    let inside = is_root
        || (norm_target.len() > norm_root.len()
            && norm_target.starts_with(&norm_root)
            && norm_target.as_bytes()[norm_root.len()] == sep as u8);
    if !inside {
        return Err(format!("Path escapes the current Folio project root: {clean}"));
    }
    if is_root && !allow_root {
        return Err(format!(
            "Path cannot be the project root directory itself: {clean}"
        ));
    }

    let rel_posix = if is_root {
        ".".to_owned()
    } else {
        let stripped = canonical_target
            .strip_prefix(&real_root)
            .ok()
            .map(|p| to_posix_path(&p.to_string_lossy()))
            .unwrap_or_else(|| {
                // Case-insensitive drive/folder mismatch fallback on Windows.
                let raw = canonical_target.to_string_lossy();
                let root_len = real_root.to_string_lossy().trim_end_matches(['\\', '/']).len();
                let suffix = raw.get(root_len..).unwrap_or("").trim_start_matches(['\\', '/']);
                to_posix_path(suffix)
            });
        if stripped.is_empty() {
            ".".to_owned()
        } else {
            stripped
        }
    };

    Ok(ResolvedPath {
        abs_path: candidate,
        canonical_path: canonical_target,
        rel_path: rel_posix,
        real_root,
    })
}

pub fn is_git_internal_path(file_path: &str) -> bool {
    for raw_seg in file_path.split(['/', '\\']) {
        if raw_seg.is_empty() {
            continue;
        }
        let mut seg = raw_seg.to_lowercase();
        #[cfg(windows)]
        {
            seg = seg.trim_end_matches(['.', ' ']).to_owned();
            if let Some(colon) = seg.find(':') {
                seg.truncate(colon);
            }
            seg = seg.trim_end_matches(['.', ' ']).to_owned();
        }
        if seg == ".git" {
            return true;
        }
    }
    false
}

pub fn detect_utf16_bom(buf: &[u8]) -> Option<&'static str> {
    if buf.len() >= 2 {
        if buf[0] == 0xff && buf[1] == 0xfe {
            if buf.len() >= 4 && buf[2] == 0x00 && buf[3] == 0x00 {
                return Some("UTF-32LE");
            }
            return Some("UTF-16LE");
        }
        if buf[0] == 0xfe && buf[1] == 0xff {
            return Some("UTF-16BE");
        }
    }
    None
}

pub fn is_likely_binary(buf: &[u8]) -> bool {
    if buf.is_empty() {
        return false;
    }
    let sample_len = buf.len().min(8192);
    let sample = &buf[..sample_len];
    if memchr::memchr(0, sample).is_some() {
        return true;
    }
    let mut suspicious = 0usize;
    for &b in sample {
        if b < 7 || (b > 14 && b < 32 && b != 27) {
            suspicious += 1;
        }
    }
    (suspicious as f64) / (sample_len as f64) > 0.15
}

pub fn has_utf8_bom(buf: &[u8]) -> bool {
    buf.len() >= 3 && buf[0] == 0xef && buf[1] == 0xbb && buf[2] == 0xbf
}

#[derive(Debug, Clone)]
pub struct Utf8TextFile {
    pub buffer: Vec<u8>,
    pub raw: String,
    pub bom: bool,
    pub size: u64,
    pub mode: u32,
}

pub fn read_utf8_text_file(file_path: &Path, max_bytes: usize) -> Result<Utf8TextFile, String> {
    let meta = fs::metadata(file_path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Not a regular file".to_owned());
    }
    let size = meta.len();
    if size > max_bytes as u64 {
        return Err(format!(
            "File exceeds {} MB limit ({size} bytes)",
            max_bytes / (1024 * 1024)
        ));
    }
    let buffer = fs::read(file_path).map_err(|e| e.to_string())?;
    if let Some(utf16) = detect_utf16_bom(&buffer) {
        return Err(format!(
            "Unsupported text encoding ({utf16}; convert to UTF-8 first)"
        ));
    }
    if is_likely_binary(&buffer) {
        return Err("Binary file is not supported".to_owned());
    }
    let bom = has_utf8_bom(&buffer);
    let slice = if bom { &buffer[3..] } else { &buffer[..] };
    let raw = std::str::from_utf8(slice)
        .map_err(|_| "File is not valid UTF-8 text".to_owned())?
        .to_owned();
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode()
    };
    #[cfg(not(unix))]
    let mode = 0o666;
    Ok(Utf8TextFile {
        buffer,
        raw,
        bom,
        size,
        mode,
    })
}

/// Slice a UTF-8 string to at most `max_chars` Unicode scalar values.
pub fn slice_safe_chars(text: &str, max_chars: usize) -> &str {
    if max_chars == 0 {
        return "";
    }
    match text.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => &text[..byte_idx],
        None => text,
    }
}

/// Slice a UTF-8 string to at most `max_bytes` UTF-8 bytes without splitting a character.
pub fn slice_safe_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    if max_bytes == 0 {
        return "";
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub fn truncate_to_budget(
    text: &str,
    max_chars: usize,
    max_bytes: usize,
    suffix: &str,
) -> (String, bool) {
    let effective_chars = max_chars.min(max_bytes).max(256);
    let effective_bytes = max_bytes.max(256);
    let char_count = text.chars().count();
    if char_count <= effective_chars && text.len() <= effective_bytes {
        return (text.to_owned(), false);
    }
    let notice = if suffix.is_empty() {
        "\n... [output truncated to stay within inline budget]"
    } else {
        suffix
    };
    let avail_chars = effective_chars.saturating_sub(notice.chars().count()).max(64);
    let avail_bytes = effective_bytes.saturating_sub(notice.len()).max(64);
    let mut clipped = slice_safe_chars(text, avail_chars);
    clipped = slice_safe_bytes(clipped, avail_bytes);
    if let Some(last_nl) = clipped.rfind('\n') {
        if last_nl * 10 > clipped.len() * 6 {
            clipped = &clipped[..last_nl];
        }
    }
    (format!("{clipped}{notice}"), true)
}

/// Water-filling fair budget distributor across multiple sections.
pub fn fit_sections_to_budget(
    sections: &[String],
    max_chars: usize,
    max_bytes: usize,
    separator: &str,
) -> String {
    if sections.is_empty() {
        return String::new();
    }
    let joined = sections.join(separator);
    if joined.chars().count() <= max_chars && joined.len() <= max_bytes {
        return joined;
    }
    let sep_count = sections.len().saturating_sub(1);
    let sep_chars = separator.chars().count() * sep_count;
    let sep_bytes = separator.len() * sep_count;
    let avail_bytes = max_bytes.saturating_sub(sep_bytes).max(256);
    let avail_chars = max_chars.saturating_sub(sep_chars).max(256);

    let sizes: Vec<usize> = sections.iter().map(|s| s.len()).collect();
    let mut budgets = vec![0usize; sections.len()];
    let mut pending: HashSet<usize> = (0..sections.len()).collect();
    let mut remaining_bytes = avail_bytes;

    while !pending.is_empty() {
        let share = remaining_bytes / pending.len();
        let mut progressed = false;
        let snapshot: Vec<usize> = pending.iter().copied().collect();
        for idx in snapshot {
            if sizes[idx] <= share {
                budgets[idx] = sizes[idx];
                remaining_bytes = remaining_bytes.saturating_sub(sizes[idx]);
                pending.remove(&idx);
                progressed = true;
            }
        }
        if !progressed {
            let equal = (remaining_bytes / pending.len()).max(120);
            for idx in pending {
                budgets[idx] = equal;
            }
            break;
        }
    }

    let fitted: Vec<String> = sections
        .iter()
        .enumerate()
        .map(|(idx, section)| {
            let b = budgets[idx];
            if section.len() <= b {
                section.clone()
            } else {
                truncate_to_budget(section, b, b, "\n... [section truncated]").0
            }
        })
        .collect();

    truncate_to_budget(&fitted.join(separator), avail_chars + sep_chars, max_bytes, "").0
}

/// Compile a glob pattern supporting `*`, `**`, `?`, and `{a,b}` brace alternation.
pub fn glob_to_regex(glob_pattern: &str, case_sensitive: bool) -> Result<Regex, String> {
    let normalized = to_posix_path(glob_pattern.trim());
    let expanded = expand_braces(&normalized);
    let parts: Vec<String> = expanded.iter().map(|p| compile_single_glob(p)).collect();
    let source = format!("^(?:{})$", parts.join("|"));
    RegexBuilder::new(&source)
        .case_insensitive(!case_sensitive)
        .build()
        .map_err(|e| format!("invalid glob '{glob_pattern}': {e}"))
}

fn expand_braces(pattern: &str) -> Vec<String> {
    let Some(open) = pattern.find('{') else {
        return vec![pattern.to_owned()];
    };
    let bytes = pattern.as_bytes();
    let mut depth = 0usize;
    let mut close = None;
    for (i, &b) in bytes.iter().enumerate().skip(open) {
        if b == b'{' {
            depth += 1;
        } else if b == b'}' {
            depth -= 1;
            if depth == 0 {
                close = Some(i);
                break;
            }
        }
    }
    let Some(close) = close else {
        return vec![pattern.to_owned()];
    };
    let prefix = &pattern[..open];
    let suffix = &pattern[close + 1..];
    let body = &pattern[open + 1..close];
    let mut alternatives = Vec::new();
    let mut cur = String::new();
    let mut nested = 0usize;
    for ch in body.chars() {
        if ch == '{' {
            nested += 1;
        } else if ch == '}' {
            nested = nested.saturating_sub(1);
        }
        if ch == ',' && nested == 0 {
            alternatives.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    alternatives.push(cur);
    let mut out = Vec::new();
    for alt in alternatives {
        let combined = format!("{prefix}{alt}{suffix}");
        for rest in expand_braces(&combined) {
            out.push(rest);
            if out.len() >= 64 {
                return out;
            }
        }
    }
    out
}

fn compile_single_glob(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len() * 2);
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '*' {
            if chars.get(i + 1) == Some(&'*') {
                if chars.get(i + 2) == Some(&'/') {
                    out.push_str("(?:.*/)?");
                    i += 3;
                    continue;
                } else {
                    out.push_str(".*");
                    i += 2;
                    continue;
                }
            } else {
                out.push_str("[^/]*");
            }
        } else if ch == '?' {
            out.push_str("[^/]");
        } else if "\\^$.|+()[]{}".contains(ch) {
            out.push('\\');
            out.push(ch);
        } else {
            out.push(ch);
        }
        i += 1;
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub path: String,
    pub score: i64,
}

#[derive(Debug, Clone)]
pub struct FuzzyRankResult {
    pub matches: Vec<FuzzyMatch>,
    pub total_matched: usize,
}

fn subsequence_cost(needle: &[char], haystack: &[char]) -> Option<i64> {
    if needle.is_empty() {
        return None;
    }
    if haystack.len() >= needle.len() {
        let max_start = haystack.len() - needle.len();
        for start in 0..=max_start {
            if &haystack[start..start + needle.len()] == needle {
                return Some(if start == 0 {
                    -100
                } else {
                    -60 + (start.min(25) as i64)
                });
            }
        }
    }
    let mut cursor = 0usize;
    let mut first: Option<usize> = None;
    let mut last = 0usize;
    for &ch in needle {
        while cursor < haystack.len() && haystack[cursor] != ch {
            cursor += 1;
        }
        if cursor == haystack.len() {
            return None;
        }
        if first.is_none() {
            first = Some(cursor);
        }
        last = cursor;
        cursor += 1;
    }
    let first = first?;
    let gap = (last + 1).saturating_sub(first + needle.len()) as i64;
    Some(gap - if first == 0 { 20 } else { 0 })
}

fn score_subsequence(needle: &[char], target: &[char]) -> i64 {
    match subsequence_cost(needle, target) {
        None => -1,
        Some(cost) => (1000 - cost).max(1),
    }
}

pub fn rank_fuzzy_paths(query: &str, candidates: &[String], max_results: usize) -> FuzzyRankResult {
    let trimmed = query.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return FuzzyRankResult {
            matches: Vec::new(),
            total_matched: 0,
        };
    }
    let tokens: Vec<(String, Vec<char>, bool)> = trimmed
        .split_whitespace()
        .filter(|s| !s.is_empty())
        .map(|t| {
            let lower = t.to_lowercase();
            let chars: Vec<char> = lower.chars().collect();
            let has_slash = t.contains('/');
            (lower, chars, has_slash)
        })
        .collect();

    let mut scored = Vec::new();
    for candidate in candidates {
        let lower_full = candidate.to_lowercase();
        let full_chars: Vec<char> = lower_full.chars().collect();
        let slash = lower_full.rfind('/');
        let base_lower = match slash {
            Some(pos) => &lower_full[pos + 1..],
            None => lower_full.as_str(),
        };
        let base_chars: Vec<char> = base_lower.chars().collect();

        let mut total = 0i64;
        let mut ok = true;
        for (tok_lower, tok_chars, has_slash) in &tokens {
            let full_score = score_subsequence(tok_chars, &full_chars);
            if full_score < 0 {
                ok = false;
                break;
            }
            let base_score = if !has_slash {
                score_subsequence(tok_chars, &base_chars)
            } else {
                -1
            };
            if base_score >= 0 {
                total += full_score.max(base_score + 45);
            } else {
                total += full_score;
            }
            if base_lower == tok_lower {
                total += 60;
            }
        }
        if ok {
            scored.push(FuzzyMatch {
                path: candidate.clone(),
                score: total,
            });
        }
    }

    scored.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.path.len().cmp(&b.path.len()))
            .then_with(|| a.path.cmp(&b.path))
    });
    let total_matched = scored.len();
    scored.truncate(max_results);
    FuzzyRankResult {
        matches: scored,
        total_matched,
    }
}
