//! Concurrent batch_search engine: text, regex, glob, fuzzy path, and read-only git queries.
//!
//! Shares directory listing and performs single-pass parallel file reading across
//! all text/regex queries targeting the same directory, avoiding subprocess overhead
//! and repeated disk scans.

use crate::{
    NativeToolEngine, ToolExecutionOutput,
    index::{FileEntry, WalkError},
    shared::{
        DEFAULT_MAX_CHARS, MAX_INLINE_BYTES, ResolvedPath, fit_sections_to_budget, glob_to_regex,
        is_likely_binary, rank_fuzzy_paths, resolve_inside_project,
    },
};
use memchr::memmem;
use rayon::prelude::*;
use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_QUERIES: usize = 20;
const MAX_CONTEXT_LINES: usize = 10;
const MAX_TEXT_FILE_BYTES: u64 = 2 * 1024 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(12);
const GIT_MAX_STDOUT: usize = 512 * 1024;
const GIT_MAX_STDERR: usize = 64 * 1024;

#[derive(Debug)]
pub enum SearchExecError {
    Cancelled,
    Fatal(String),
}

impl From<WalkError> for SearchExecError {
    fn from(_: WalkError) -> Self {
        Self::Cancelled
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchSearchInput {
    #[serde(default)]
    queries: Vec<SearchQuery>,
    max_chars: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchQuery {
    #[serde(rename = "type")]
    kind: String,
    pattern: String,
    path: Option<String>,
    glob: Option<String>,
    file_type: Option<String>,
    case_sensitive: Option<bool>,
    multiline: Option<bool>,
    context_lines: Option<usize>,
    output_mode: Option<String>,
    sort_by: Option<String>,
    max_results: Option<usize>,
}

const READONLY_GIT_SUBCOMMANDS: &[&str] = &[
    "status", "diff", "log", "show", "branch", "rev-parse", "ls-files", "blame", "shortlog",
    "describe", "tag", "remote",
];

const FORBIDDEN_GIT_GLOBAL_FLAGS: &[&str] = &[
    "-c",
    "--config",
    "--config-env",
    "--exec-path",
    "--ext-diff",
    "--textconv",
    "--output",
    "--exec",
    "--upload-pack",
    "--git-dir",
    "--work-tree",
];

const ALLOWED_BRANCH_BOOL_FLAGS: &[&str] = &[
    "--all",
    "--remotes",
    "--verbose",
    "--list",
    "--show-current",
    "--no-abbrev",
    "--no-color",
    "--ignore-case",
    "--omit-empty",
    "--no-column",
    "--quiet",
];
const ALLOWED_BRANCH_EQ_OPT_FLAGS: &[&str] = &["--abbrev", "--color", "--column"];
const ALLOWED_BRANCH_COMMIT_OPT_FLAGS: &[&str] = &["--merged", "--no-merged"];
const ALLOWED_BRANCH_COMMIT_VAL_FLAGS: &[&str] = &["--contains", "--no-contains", "--points-at"];
const ALLOWED_BRANCH_VAL_FLAGS: &[&str] = &[
    "--contains",
    "--no-contains",
    "--points-at",
    "--sort",
    "--format",
];
const ALLOWED_BRANCH_SHORT: &[char] = &['a', 'r', 'v', 'l', 'q', 'i'];

const ALLOWED_TAG_BOOL_FLAGS: &[&str] = &[
    "--list",
    "--no-color",
    "--ignore-case",
    "--omit-empty",
    "--no-column",
];
const ALLOWED_TAG_EQ_OPT_FLAGS: &[&str] = &["--color", "--column"];
const ALLOWED_TAG_COMMIT_OPT_FLAGS: &[&str] = &["--merged", "--no-merged"];
const ALLOWED_TAG_COMMIT_VAL_FLAGS: &[&str] = &["--contains", "--no-contains", "--points-at"];
const ALLOWED_TAG_VAL_FLAGS: &[&str] = &[
    "--contains",
    "--no-contains",
    "--points-at",
    "--sort",
    "--format",
];
const ALLOWED_TAG_SHORT: &[char] = &['l', 'i'];
const ALLOWED_REMOTE_SUBCOMMANDS: &[&str] = &["show", "get-url"];

fn file_type_globs(file_type: Option<&str>) -> Option<Vec<String>> {
    let raw = file_type?.trim().trim_start_matches('.').to_lowercase();
    if raw.is_empty() {
        return None;
    }
    let slice: &[&str] = match raw.as_str() {
        "md" | "markdown" => &["*.md", "*.mdx"],
        "tex" | "latex" => &["*.tex", "*.sty", "*.cls", "*.bib"],
        "bib" => &["*.bib"],
        "canvas" => &["*.canvas"],
        "drawio" => &["*.drawio"],
        "base" => &["*.base"],
        "ts" | "typescript" => &["*.ts", "*.tsx", "*.mts", "*.cts"],
        "js" | "javascript" => &["*.js", "*.jsx", "*.mjs", "*.cjs"],
        "rs" | "rust" => &["*.rs"],
        "py" | "python" => &["*.py", "*.pyi"],
        "go" => &["*.go"],
        "json" => &["*.json", "*.jsonc"],
        "yaml" | "yml" => &["*.yaml", "*.yml"],
        "toml" => &["*.toml"],
        "html" => &["*.html", "*.htm"],
        "css" => &["*.css", "*.scss", "*.less"],
        "c" => &["*.c", "*.h"],
        "cpp" => &["*.cpp", "*.cc", "*.cxx", "*.hpp", "*.hh", "*.h"],
        "java" => &["*.java"],
        "sh" => &["*.sh", "*.bash", "*.zsh"],
        "ps1" => &["*.ps1", "*.psm1"],
        "txt" => &["*.txt"],
        _ => return Some(vec![format!("*.{raw}")]),
    };
    Some(slice.iter().map(|s| (*s).to_owned()).collect())
}

fn tokenize_git_args(input: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escape = false;
    for ch in input.chars() {
        if escape {
            current.push(ch);
            escape = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escape = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            continue;
        }
        if ch.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(ch);
    }
    if quote.is_some() {
        return Err("Unterminated quote in git query".to_owned());
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    Ok(tokens)
}

struct ListOnlySpec<'a> {
    bool_flags: &'a [&'a str],
    eq_opt_flags: &'a [&'a str],
    commit_opt_flags: &'a [&'a str],
    commit_val_flags: &'a [&'a str],
    val_flags: &'a [&'a str],
    short_chars: &'a [char],
    allow_dash_n: bool,
}

fn validate_list_only_git_subcommand(
    name: &str,
    rest: &[String],
    spec: &ListOnlySpec<'_>,
) -> Result<(), String> {
    let mut allows_positionals = false;
    let mut expect_value = false;
    let mut expect_commit = false;
    for arg in rest {
        if expect_value {
            expect_value = false;
            continue;
        }
        if expect_commit {
            expect_commit = false;
            if arg.starts_with('-') {
                return Err(format!("Expected commit ref after flag (got '{arg}')"));
            }
            continue;
        }
        if arg == "--" {
            if !allows_positionals {
                return Err(format!(
                    "Positional {name} arguments require --list in read-only mode"
                ));
            }
            break;
        }
        if arg.starts_with("--") {
            let (flag, has_eq) = match arg.find('=') {
                Some(eq) => (&arg[..eq], true),
                None => (arg.as_str(), false),
            };
            if has_eq {
                if !spec.val_flags.contains(&flag)
                    && !spec.eq_opt_flags.contains(&flag)
                    && !spec.commit_opt_flags.contains(&flag)
                {
                    return Err(format!(
                        "Flag '{arg}' is not allowed in read-only git {name} query"
                    ));
                }
            } else if spec.commit_val_flags.contains(&flag) || spec.commit_opt_flags.contains(&flag)
            {
                expect_commit = true;
                allows_positionals = true;
            } else if spec.val_flags.contains(&flag) {
                expect_value = true;
            } else if !spec.bool_flags.contains(&flag) && !spec.eq_opt_flags.contains(&flag) {
                return Err(format!(
                    "Flag '{arg}' is not allowed in read-only git {name} query"
                ));
            }
            if flag == "--list"
                || spec.commit_opt_flags.contains(&flag)
                || spec.commit_val_flags.contains(&flag)
            {
                allows_positionals = true;
            }
        } else if arg.starts_with('-') && arg.len() > 1 {
            let is_dash_n = spec.allow_dash_n
                && arg
                    .strip_prefix("-n")
                    .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()));
            if is_dash_n {
                allows_positionals = true;
            } else {
                for ch in arg[1..].chars() {
                    if !spec.short_chars.contains(&ch) {
                        return Err(format!(
                            "Flag '{arg}' is not allowed in read-only git {name} query"
                        ));
                    }
                    if ch == 'l' {
                        allows_positionals = true;
                    }
                }
            }
        } else if !allows_positionals {
            return Err(format!(
                "Positional {name} argument '{arg}' requires --list in read-only mode"
            ));
        }
    }
    Ok(())
}

pub fn validate_readonly_git_args(pattern: &str) -> Result<Vec<String>, String> {
    let raw_tokens = tokenize_git_args(pattern.trim())?;
    let tokens = if raw_tokens.first().map(String::as_str) == Some("git") {
        &raw_tokens[1..]
    } else {
        &raw_tokens[..]
    };
    if tokens.is_empty() {
        return Err(
            "Empty git query. Example: 'status --short' or 'log -n 5 --oneline'".to_owned(),
        );
    }
    let subcmd = &tokens[0];
    if subcmd.starts_with('-') {
        return Err(format!(
            "Git query must start with a read-only subcommand (got '{subcmd}')"
        ));
    }
    if !READONLY_GIT_SUBCOMMANDS.contains(&subcmd.as_str()) {
        return Err(format!(
            "Git subcommand '{subcmd}' is not allowed (read-only only: {})",
            READONLY_GIT_SUBCOMMANDS.join(", ")
        ));
    }
    let rest = &tokens[1..];
    for arg in rest {
        if matches!(arg.as_str(), "&&" | "||" | ";" | "|") {
            return Err(format!(
                "Shell operator '{arg}' is not supported in git queries; split into separate queries"
            ));
        }
        let flag_name = match arg.find('=') {
            Some(eq) => &arg[..eq],
            None => arg.as_str(),
        };
        if FORBIDDEN_GIT_GLOBAL_FLAGS.contains(&flag_name)
            || (flag_name.starts_with("--")
                && flag_name.len() > 2
                && "--output".starts_with(flag_name))
            || flag_name == "--ext"
            || flag_name.starts_with("--ext-")
            || flag_name.starts_with("--textc")
            || (arg.starts_with("-c") && arg.len() > 2)
        {
            return Err(format!("Flag '{arg}' is not allowed in read-only git query"));
        }
    }
    match subcmd.as_str() {
        "status" => {
            for arg in rest {
                if arg == "--" {
                    break;
                }
                if arg.starts_with("--") {
                    let flag_name = match arg.find('=') {
                        Some(eq) => &arg[..eq],
                        None => arg.as_str(),
                    };
                    if flag_name.starts_with("--v") {
                        return Err(format!(
                            "Flag '{arg}' is not allowed in read-only git status query"
                        ));
                    }
                } else if arg.starts_with('-') && arg.len() > 1 {
                    for ch in arg[1..].chars() {
                        if ch == 'u' || ch == 'M' {
                            break;
                        }
                        if ch == 'v' {
                            return Err(format!(
                                "Flag '{arg}' is not allowed in read-only git status query"
                            ));
                        }
                    }
                }
            }
        }
        "branch" => {
            validate_list_only_git_subcommand(
                "branch",
                rest,
                &ListOnlySpec {
                    bool_flags: ALLOWED_BRANCH_BOOL_FLAGS,
                    eq_opt_flags: ALLOWED_BRANCH_EQ_OPT_FLAGS,
                    commit_opt_flags: ALLOWED_BRANCH_COMMIT_OPT_FLAGS,
                    commit_val_flags: ALLOWED_BRANCH_COMMIT_VAL_FLAGS,
                    val_flags: ALLOWED_BRANCH_VAL_FLAGS,
                    short_chars: ALLOWED_BRANCH_SHORT,
                    allow_dash_n: false,
                },
            )?;
        }
        "tag" => {
            validate_list_only_git_subcommand(
                "tag",
                rest,
                &ListOnlySpec {
                    bool_flags: ALLOWED_TAG_BOOL_FLAGS,
                    eq_opt_flags: ALLOWED_TAG_EQ_OPT_FLAGS,
                    commit_opt_flags: ALLOWED_TAG_COMMIT_OPT_FLAGS,
                    commit_val_flags: ALLOWED_TAG_COMMIT_VAL_FLAGS,
                    val_flags: ALLOWED_TAG_VAL_FLAGS,
                    short_chars: ALLOWED_TAG_SHORT,
                    allow_dash_n: true,
                },
            )?;
        }
        "remote" => {
            let mut remote_subcmd: Option<&str> = None;
            for arg in rest {
                if remote_subcmd.is_none() {
                    if arg == "-v" || arg == "--verbose" {
                        continue;
                    }
                    if arg.starts_with('-') {
                        return Err(format!(
                            "Flag '{arg}' is not allowed in read-only git remote query"
                        ));
                    }
                    if !ALLOWED_REMOTE_SUBCOMMANDS.contains(&arg.as_str()) {
                        return Err(format!(
                            "Mutating git remote subcommand '{arg}' is not allowed"
                        ));
                    }
                    remote_subcmd = Some(arg.as_str());
                } else if arg.starts_with('-') {
                    let ok_flag = (remote_subcmd == Some("show") && arg == "-n")
                        || (remote_subcmd == Some("get-url")
                            && (arg == "--push" || arg == "--all"));
                    if !ok_flag {
                        return Err(format!(
                            "Flag '{arg}' is not allowed for read-only git remote {}",
                            remote_subcmd.unwrap_or("")
                        ));
                    }
                } else if arg.contains("://")
                    || arg.contains(':')
                    || arg.contains('/')
                    || arg.contains('\\')
                {
                    return Err(format!(
                        "Remote target '{arg}' must be a configured remote name, not a URL or path"
                    ));
                }
            }
        }
        _ => {}
    }

    let mut out = Vec::with_capacity(rest.len() + 2);
    out.push("--no-pager".to_owned());
    out.push(subcmd.clone());
    out.extend(rest.iter().cloned());
    Ok(out)
}

fn posix_basename(rel: &str) -> &str {
    match rel.rfind('/') {
        Some(pos) => &rel[pos + 1..],
        None => rel,
    }
}

fn matches_file_filters(
    rel_posix: &str,
    glob_re: Option<&Regex>,
    type_res: Option<&[Regex]>,
) -> bool {
    let base = posix_basename(rel_posix);
    if let Some(re) = glob_re {
        if !re.is_match(rel_posix) && !re.is_match(base) {
            return false;
        }
    }
    if let Some(res) = type_res {
        if !res.iter().any(|re| re.is_match(rel_posix) || re.is_match(base)) {
            return false;
        }
    }
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputMode {
    Content,
    FilesWithMatches,
    Count,
}

enum TextMatcher {
    LiteralCaseSensitive(memmem::Finder<'static>),
    Regex(Regex),
}

struct CompiledTextQuery {
    query_idx: usize,
    output_mode: OutputMode,
    max_results: usize,
    context_lines: usize,
    multiline: bool,
    matcher: TextMatcher,
    glob_re: Option<Regex>,
    type_res: Option<Vec<Regex>>,
}

impl CompiledTextQuery {
    fn compile(query_idx: usize, query: &SearchQuery) -> Result<Self, String> {
        let case_sensitive = query.case_sensitive.unwrap_or(true);
        let output_mode = match query.output_mode.as_deref().unwrap_or("content") {
            "files_with_matches" => OutputMode::FilesWithMatches,
            "count" => OutputMode::Count,
            _ => OutputMode::Content,
        };
        let max_results = query.max_results.unwrap_or(40).clamp(1, 200);
        let context_lines = query.context_lines.unwrap_or(0).min(MAX_CONTEXT_LINES);
        let multiline = query.multiline.unwrap_or(false);
        let is_literal = query.kind == "text";

        let matcher = if is_literal && case_sensitive && !multiline && !query.pattern.contains('\n')
        {
            TextMatcher::LiteralCaseSensitive(memmem::Finder::new(query.pattern.as_bytes()).into_owned())
        } else {
            let source = if is_literal {
                regex::escape(&query.pattern)
            } else {
                query.pattern.clone()
            };
            let re = RegexBuilder::new(&source)
                .case_insensitive(!case_sensitive)
                .dot_matches_new_line(multiline)
                .multi_line(!multiline)
                .build()
                .map_err(|e| format!("invalid regex '{}': {e}", query.pattern))?;
            TextMatcher::Regex(re)
        };

        let glob_re = match &query.glob {
            Some(g) => Some(glob_to_regex(g, !cfg!(windows))?),
            None => None,
        };
        let type_res = match file_type_globs(query.file_type.as_deref()) {
            Some(globs) => {
                let mut res = Vec::with_capacity(globs.len());
                for g in globs {
                    res.push(glob_to_regex(&g, false)?);
                }
                Some(res)
            }
            None => None,
        };

        Ok(Self {
            query_idx,
            output_mode,
            max_results,
            context_lines,
            multiline,
            matcher,
            glob_re,
            type_res,
        })
    }

    fn matches_path(&self, rel: &str) -> bool {
        matches_file_filters(rel, self.glob_re.as_ref(), self.type_res.as_deref())
    }

    fn scan_file(&self, rel: &str, text: &str) -> Option<Vec<String>> {
        if self.multiline {
            let TextMatcher::Regex(re) = &self.matcher else {
                return None;
            };
            let mut count = 0usize;
            let mut snippets = Vec::new();
            for m in re.find_iter(text) {
                count += 1;
                if self.output_mode == OutputMode::Content && snippets.len() < 10 {
                    let line_no = memchr::memchr_iter(b'\n', &text.as_bytes()[..m.start()]).count() + 1;
                    let matched = m.as_str().replace('\n', "\\n");
                    let preview = crate::shared::slice_safe_chars(&matched, 160);
                    snippets.push(format!("{rel}:{line_no}:{preview}"));
                }
            }
            if count == 0 {
                return None;
            }
            return Some(match self.output_mode {
                OutputMode::FilesWithMatches => vec![rel.to_owned()],
                OutputMode::Count => vec![format!("{rel}:{count}")],
                OutputMode::Content => snippets,
            });
        }

        // Single-line mode: fast precheck on whole text before splitting into lines!
        match &self.matcher {
            TextMatcher::LiteralCaseSensitive(finder) => {
                if finder.find(text.as_bytes()).is_none() {
                    return None;
                }
                if self.output_mode == OutputMode::FilesWithMatches {
                    return Some(vec![rel.to_owned()]);
                }
            }
            TextMatcher::Regex(re) => {
                if !re.is_match(text) {
                    return None;
                }
                if self.output_mode == OutputMode::FilesWithMatches {
                    return Some(vec![rel.to_owned()]);
                }
            }
        }

        let lines: Vec<&str> = text.split('\n').collect();
        let mut matched_idx = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let hit = match &self.matcher {
                TextMatcher::LiteralCaseSensitive(finder) => finder.find(line.as_bytes()).is_some(),
                TextMatcher::Regex(re) => re.is_match(line),
            };
            if hit {
                matched_idx.push(i);
            }
        }
        if matched_idx.is_empty() {
            return None;
        }

        match self.output_mode {
            OutputMode::FilesWithMatches => Some(vec![rel.to_owned()]),
            OutputMode::Count => Some(vec![format!("{rel}:{}", matched_idx.len())]),
            OutputMode::Content => {
                let mut included = BTreeSet::new();
                let mut taken = 0usize;
                for idx in matched_idx {
                    if taken >= self.max_results {
                        break;
                    }
                    let from = idx.saturating_sub(self.context_lines);
                    let to = (idx + self.context_lines).min(lines.len().saturating_sub(1));
                    for k in from..=to {
                        included.insert(k);
                    }
                    taken += 1;
                }
                let out = included
                    .into_iter()
                    .map(|k| format!("{rel}:{}:{}", k + 1, lines[k]))
                    .collect();
                Some(out)
            }
        }
    }
}

fn read_text_for_search(abs: &Path, known_size: Option<u64>) -> Option<String> {
    if let Some(sz) = known_size {
        if sz > MAX_TEXT_FILE_BYTES {
            return None;
        }
    } else {
        let meta = fs::metadata(abs).ok()?;
        if !meta.is_file() || meta.len() > MAX_TEXT_FILE_BYTES {
            return None;
        }
    }
    let bytes = fs::read(abs).ok()?;
    if bytes.len() as u64 > MAX_TEXT_FILE_BYTES || is_likely_binary(&bytes) {
        return None;
    }
    let text = match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    };
    if memchr::memchr(b'\r', text.as_bytes()).is_some() {
        Some(text.replace("\r\n", "\n"))
    } else {
        Some(text)
    }
}

fn format_text_query_results(q: &CompiledTextQuery, mut rows: Vec<(String, Vec<String>)>) -> String {
    if rows.is_empty() {
        return "(no matches)".to_owned();
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let mut flat = Vec::new();
    for (_, lines) in rows {
        flat.extend(lines);
    }
    if flat.is_empty() {
        return "(no matches)".to_owned();
    }
    if matches!(q.output_mode, OutputMode::FilesWithMatches | OutputMode::Count) {
        let total = flat.len();
        let shown: Vec<&str> = flat.iter().take(q.max_results).map(String::as_str).collect();
        if total > q.max_results {
            format!("{}\n... (+{} more files)", shown.join("\n"), total - q.max_results)
        } else {
            shown.join("\n")
        }
    } else {
        let max_lines = if q.context_lines > 0 {
            (q.max_results * (q.context_lines * 2 + 2)).max(q.max_results)
        } else {
            q.max_results
        };
        let total = flat.len();
        let shown: Vec<&str> = flat.iter().take(max_lines).map(String::as_str).collect();
        if total > max_lines {
            format!("{}\n... (+{} more lines)", shown.join("\n"), total - max_lines)
        } else {
            shown.join("\n")
        }
    }
}

fn run_glob_query(query: &SearchQuery, target: &ResolvedPath, files: &[FileEntry]) -> Result<String, String> {
    let max_results = query.max_results.unwrap_or(40).clamp(1, 200);
    let sort_by = query.sort_by.as_deref().unwrap_or("path");
    let raw_pat = query.pattern.trim();
    let pattern = if !raw_pat.chars().any(|c| "*?[]{}".contains(c)) && !raw_pat.contains('/') {
        format!("**/*{raw_pat}*")
    } else if !raw_pat.contains('/') && !raw_pat.starts_with("**") {
        format!("**/{raw_pat}")
    } else {
        raw_pat.to_owned()
    };
    let case_sensitive = query.case_sensitive.unwrap_or(!cfg!(windows));
    let re = glob_to_regex(&pattern, case_sensitive)?;

    let mut matched: Vec<(String, u128)> = files
        .iter()
        .filter_map(|f| {
            let rel = if target.rel_path == "." {
                f.rel.clone()
            } else {
                format!("{}/{}", target.rel_path, f.rel)
            };
            if re.is_match(&rel) || re.is_match(posix_basename(&rel)) {
                Some((rel, f.mtime_ns))
            } else {
                None
            }
        })
        .collect();

    if sort_by == "mtime" {
        matched.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    } else {
        matched.sort_by(|a, b| a.0.cmp(&b.0));
    }

    if matched.is_empty() {
        return Ok("(no matches)".to_owned());
    }
    let total = matched.len();
    let shown: Vec<&str> = matched.iter().take(max_results).map(|(r, _)| r.as_str()).collect();
    if total > max_results {
        Ok(format!("{}\n... (+{} more files)", shown.join("\n"), total - max_results))
    } else {
        Ok(shown.join("\n"))
    }
}

fn run_fuzzy_query(query: &SearchQuery, target: &ResolvedPath, files: &[FileEntry]) -> Result<String, String> {
    let max_results = query.max_results.unwrap_or(40).clamp(1, 200);
    let glob_re = match &query.glob {
        Some(g) => Some(glob_to_regex(g, !cfg!(windows))?),
        None => None,
    };
    let type_res = match file_type_globs(query.file_type.as_deref()) {
        Some(globs) => {
            let mut res = Vec::with_capacity(globs.len());
            for g in globs {
                res.push(glob_to_regex(&g, false)?);
            }
            Some(res)
        }
        None => None,
    };

    let candidates: Vec<String> = files
        .iter()
        .map(|f| {
            if target.rel_path == "." {
                f.rel.clone()
            } else {
                format!("{}/{}", target.rel_path, f.rel)
            }
        })
        .filter(|rel| matches_file_filters(rel, glob_re.as_ref(), type_res.as_deref()))
        .collect();

    let ranked = rank_fuzzy_paths(&query.pattern, &candidates, max_results);
    if ranked.matches.is_empty() {
        return Ok("(no matches)".to_owned());
    }
    let shown: Vec<&str> = ranked.matches.iter().map(|m| m.path.as_str()).collect();
    if ranked.total_matched > ranked.matches.len() {
        Ok(format!(
            "{}\n... (+{} more fuzzy matches)",
            shown.join("\n"),
            ranked.total_matched - ranked.matches.len()
        ))
    } else {
        Ok(shown.join("\n"))
    }
}

fn read_capped(mut reader: impl Read, cap: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    while let Ok(n) = reader.read(&mut buf) {
        if n == 0 {
            break;
        }
        if out.len() < cap {
            let take = (cap - out.len()).min(n);
            out.extend_from_slice(&buf[..take]);
        }
    }
    out
}

fn run_git_query(
    query: &SearchQuery,
    target: &ResolvedPath,
    cancel: &AtomicBool,
) -> Result<String, SearchExecError> {
    if cancel.load(Ordering::Acquire) {
        return Err(SearchExecError::Cancelled);
    }
    let git_args = validate_readonly_git_args(&query.pattern).map_err(SearchExecError::Fatal)?;
    let mut cmd = Command::new("git");
    cmd.arg("--no-optional-locks")
        .args(&git_args)
        .current_dir(&target.canonical_path)
        .env_remove("FOLIO_AI_SETTINGS")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| SearchExecError::Fatal(format!("failed to invoke git: {e}")))?;

    let stdout_pipe = child.stdout.take().expect("piped stdout");
    let stderr_pipe = child.stderr.take().expect("piped stderr");
    let stdout_handle = std::thread::spawn(move || read_capped(stdout_pipe, GIT_MAX_STDOUT));
    let stderr_handle = std::thread::spawn(move || read_capped(stderr_pipe, GIT_MAX_STDERR));

    let started = Instant::now();
    let status = loop {
        if cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SearchExecError::Cancelled);
        }
        if started.elapsed() > GIT_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SearchExecError::Fatal("git command timed out".to_owned()));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => {
                let _ = child.kill();
                return Err(SearchExecError::Fatal(e.to_string()));
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let stderr = String::from_utf8_lossy(&stderr_bytes);

    if !status.success() {
        let trimmed = stderr.trim();
        let msg = if trimmed.is_empty() {
            format!("git exited with code {}", status.code().unwrap_or(-1))
        } else {
            trimmed.to_owned()
        };
        return Err(SearchExecError::Fatal(msg));
    }
    let trimmed = stdout.trim_end();
    if trimmed.is_empty() {
        Ok("(empty output)".to_owned())
    } else {
        Ok(trimmed.to_owned())
    }
}

pub fn execute_batch_search(
    engine: &NativeToolEngine,
    project_root: &Path,
    input: &Value,
    cancel: &AtomicBool,
) -> Result<ToolExecutionOutput, SearchExecError> {
    if cancel.load(Ordering::Acquire) {
        return Err(SearchExecError::Cancelled);
    }
    let parsed: BatchSearchInput = match serde_json::from_value(input.clone()) {
        Ok(v) => v,
        Err(_) => {
            return Ok(ToolExecutionOutput {
                text: "Error: 'queries' must be a non-empty array.".to_owned(),
                is_error: true,
                details: Some(json!({ "queryCount": 0 })),
            });
        }
    };
    if parsed.queries.is_empty() {
        return Ok(ToolExecutionOutput {
            text: "Error: 'queries' must be a non-empty array.".to_owned(),
            is_error: true,
            details: Some(json!({ "queryCount": 0 })),
        });
    }
    if parsed.queries.len() > MAX_QUERIES {
        return Ok(ToolExecutionOutput {
            text: format!("Error: 'queries' supports at most {MAX_QUERIES} entries per call."),
            is_error: true,
            details: Some(json!({ "queryCount": parsed.queries.len() })),
        });
    }

    let max_chars = parsed
        .max_chars
        .unwrap_or(DEFAULT_MAX_CHARS)
        .clamp(1000, MAX_INLINE_BYTES);
    let query_count = parsed.queries.len();

    let mut headers = Vec::with_capacity(query_count);
    let mut resolved: Vec<Result<ResolvedPath, String>> = Vec::with_capacity(query_count);
    for (idx, q) in parsed.queries.iter().enumerate() {
        let scope_note = match &q.path {
            Some(p) if !p.is_empty() => format!(" (in {p})"),
            _ => String::new(),
        };
        headers.push(format!(
            "## Query {} [{}] {}{}",
            idx + 1,
            q.kind,
            q.pattern,
            scope_note
        ));
        let path_arg = q.path.as_deref().unwrap_or(".");
        resolved.push(resolve_inside_project(project_root, path_arg, true));
    }

    let mut bodies: Vec<Option<Result<String, String>>> = vec![None; query_count];
    // Cache directory walks within this batch call so multiple queries share the exact same snapshot.
    let mut batch_walks: HashMap<PathBuf, Arc<Vec<FileEntry>>> = HashMap::new();

    // Group directory-scoped text/regex queries by resolved canonical target directory for single-pass scanning!
    let mut text_dir_groups: HashMap<PathBuf, (ResolvedPath, Vec<CompiledTextQuery>)> =
        HashMap::new();
    let mut single_file_text_queries: Vec<(ResolvedPath, CompiledTextQuery)> = Vec::new();
    let mut git_queries: Vec<(usize, ResolvedPath)> = Vec::new();
    let mut path_queries: Vec<(usize, ResolvedPath)> = Vec::new();

    for (idx, q) in parsed.queries.iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            return Err(SearchExecError::Cancelled);
        }
        let target = match &resolved[idx] {
            Ok(t) => t.clone(),
            Err(err) => {
                bodies[idx] = Some(Err(err.clone()));
                continue;
            }
        };
        match q.kind.as_str() {
            "text" | "regex" => {
                let compiled = match CompiledTextQuery::compile(idx, q) {
                    Ok(c) => c,
                    Err(e) => {
                        bodies[idx] = Some(Err(e));
                        continue;
                    }
                };
                match fs::metadata(&target.canonical_path) {
                    Ok(meta) if meta.is_file() => {
                        single_file_text_queries.push((target, compiled));
                    }
                    Ok(meta) if meta.is_dir() => {
                        text_dir_groups
                            .entry(target.canonical_path.clone())
                            .or_insert_with(|| (target, Vec::new()))
                            .1
                            .push(compiled);
                    }
                    _ => {
                        bodies[idx] = Some(Err(format!(
                            "path not found: {}",
                            q.path.as_deref().unwrap_or(".")
                        )));
                    }
                }
            }
            "glob" | "fuzzy" => {
                path_queries.push((idx, target));
            }
            "git" => {
                git_queries.push((idx, target));
            }
            other => {
                bodies[idx] = Some(Err(format!("unsupported query type '{other}'")));
            }
        }
    }

    // 1. Run path queries (glob/fuzzy), sharing directory snapshots.
    for (idx, target) in path_queries {
        if cancel.load(Ordering::Acquire) {
            return Err(SearchExecError::Cancelled);
        }
        let q = &parsed.queries[idx];
        let include_mtime = q.kind == "glob" && q.sort_by.as_deref() == Some("mtime");
        let files = if let Some(cached) = batch_walks.get(&target.canonical_path) {
            Arc::clone(cached)
        } else {
            let walk = engine.index.list_files(
                &target.real_root,
                &target.canonical_path,
                include_mtime,
                cancel,
            )?;
            batch_walks.insert(target.canonical_path.clone(), Arc::clone(&walk.files));
            walk.files
        };
        let res = if q.kind == "glob" {
            run_glob_query(q, &target, &files)
        } else {
            run_fuzzy_query(q, &target, &files)
        };
        bodies[idx] = Some(res);
    }

    // 2. Run single-file text/regex queries.
    for (target, compiled) in single_file_text_queries {
        if cancel.load(Ordering::Acquire) {
            return Err(SearchExecError::Cancelled);
        }
        let res = match read_text_for_search(&target.canonical_path, None) {
            Some(text) => match compiled.scan_file(&target.rel_path, &text) {
                Some(lines) => format_text_query_results(&compiled, vec![(target.rel_path, lines)]),
                None => "(no matches)".to_owned(),
            },
            None => "(no matches)".to_owned(),
        };
        bodies[compiled.query_idx] = Some(Ok(res));
    }

    // 3. Run directory-scoped text/regex queries in ONE parallel pass per directory!
    for (dir_path, (target, group)) in text_dir_groups {
        if cancel.load(Ordering::Acquire) {
            return Err(SearchExecError::Cancelled);
        }
        let files = if let Some(cached) = batch_walks.get(&dir_path) {
            Arc::clone(cached)
        } else {
            let walk = engine
                .index
                .list_files(&target.real_root, &dir_path, false, cancel)?;
            batch_walks.insert(dir_path.clone(), Arc::clone(&walk.files));
            walk.files
        };

        let collectors: Vec<Mutex<Vec<(String, Vec<String>)>>> =
            (0..group.len()).map(|_| Mutex::new(Vec::new())).collect();

        let prefix = if target.rel_path == "." {
            None
        } else {
            Some(target.rel_path.as_str())
        };

        files.par_iter().for_each(|file| {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            if file.size > MAX_TEXT_FILE_BYTES {
                return;
            }
            let rel: Cow<'_, str> = match prefix {
                None => Cow::Borrowed(file.rel.as_str()),
                Some(p) => Cow::Owned(format!("{p}/{}", file.rel)),
            };

            let matching_indices: Vec<usize> = group
                .iter()
                .enumerate()
                .filter_map(|(gi, q)| q.matches_path(&rel).then_some(gi))
                .collect();
            if matching_indices.is_empty() {
                return;
            }

            let Some(text) = read_text_for_search(&file.abs, Some(file.size)) else {
                return;
            };

            for gi in matching_indices {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(lines) = group[gi].scan_file(&rel, &text) {
                    collectors[gi]
                        .lock()
                        .expect("collector lock")
                        .push((rel.as_ref().to_owned(), lines));
                }
            }
        });

        if cancel.load(Ordering::Acquire) {
            return Err(SearchExecError::Cancelled);
        }

        for (compiled, collector) in group.into_iter().zip(collectors.into_iter()) {
            let rows = collector.into_inner().expect("collector lock");
            let formatted = format_text_query_results(&compiled, rows);
            bodies[compiled.query_idx] = Some(Ok(formatted));
        }
    }

    // 4. Run git queries (concurrently up to 4 if multiple).
    if !git_queries.is_empty() {
        let git_results: Vec<(usize, Result<String, SearchExecError>)> = git_queries
            .par_iter()
            .map(|(idx, target)| (*idx, run_git_query(&parsed.queries[*idx], target, cancel)))
            .collect();
        for (idx, res) in git_results {
            match res {
                Ok(text) => bodies[idx] = Some(Ok(text)),
                Err(SearchExecError::Cancelled) => return Err(SearchExecError::Cancelled),
                Err(SearchExecError::Fatal(msg)) => bodies[idx] = Some(Err(msg)),
            }
        }
    }

    let mut failed = false;
    let mut sections = Vec::with_capacity(query_count);
    for (idx, body) in bodies.into_iter().enumerate() {
        match body {
            Some(Ok(text)) => sections.push(format!("{}\n{}", headers[idx], text)),
            Some(Err(err)) => {
                failed = true;
                sections.push(format!("{}\nError: {err}", headers[idx]));
            }
            None => {
                failed = true;
                sections.push(format!("{}\nError: internal missing query result", headers[idx]));
            }
        }
    }

    let text = fit_sections_to_budget(&sections, max_chars, max_chars.min(MAX_INLINE_BYTES), "\n\n");
    Ok(ToolExecutionOutput {
        text,
        is_error: failed,
        details: Some(json!({ "queryCount": query_count })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::WalkSource;
    use tempfile::tempdir;

    #[test]
    fn batch_search_handles_text_regex_glob_mtime_fuzzy_cjk_and_git() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("notes")).unwrap();
        fs::create_dir_all(root.join("paper")).unwrap();
        fs::write(
            root.join("notes/数据结构笔记.md"),
            "# 树\n红黑树插入复杂度 O(log n)\n",
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(25));
        fs::write(
            root.join("paper/main.tex"),
            "\\section{Intro}\nHello Folio Batch\n",
        )
        .unwrap();

        let status = Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap();
        assert!(status.success());

        let engine = NativeToolEngine::new();
        let cancel = AtomicBool::new(false);
        let res = execute_batch_search(
            &engine,
            root,
            &json!({
                "queries": [
                    { "type": "text", "pattern": "红黑树", "fileType": "md" },
                    { "type": "regex", "pattern": "Hello\\s+Folio", "outputMode": "files_with_matches" },
                    { "type": "glob", "pattern": "**/*", "sortBy": "mtime" },
                    { "type": "fuzzy", "pattern": "结构 笔记" },
                    { "type": "git", "pattern": "status --short" }
                ]
            }),
            &cancel,
        )
        .unwrap();
        assert!(!res.is_error, "{}", res.text);
        assert!(res.text.contains("Query 1 [text]"));
        assert!(res.text.contains("数据结构笔记.md"));
        assert!(res.text.contains("paper/main.tex"));
        let pos_main = res.text.find("Query 3 [glob]").unwrap();
        let q3 = &res.text[pos_main..];
        assert!(
            q3.find("paper/main.tex").unwrap() < q3.find("notes/数据结构笔记.md").unwrap(),
            "mtime sort order mismatch: {q3}"
        );
    }

    #[test]
    fn validates_readonly_git_and_blocks_escapes() {
        assert!(validate_readonly_git_args("commit -m nope").is_err());
        assert!(validate_readonly_git_args("clean -fd").is_err());
        assert!(validate_readonly_git_args("branch new-branch").is_err());
        assert!(validate_readonly_git_args("status && rm -rf .").is_err());
        assert!(validate_readonly_git_args("diff --ext-diff").is_err());
        assert!(validate_readonly_git_args("diff --out=report.txt").is_err());
        assert!(validate_readonly_git_args("branch --list").is_ok());

        let dir = tempdir().unwrap();
        let engine = NativeToolEngine::new();
        let cancel = AtomicBool::new(false);
        let res = execute_batch_search(
            &engine,
            dir.path(),
            &json!({ "queries": [{ "type": "text", "pattern": "abc", "path": ".." }] }),
            &cancel,
        )
        .unwrap();
        assert!(res.is_error);
        assert!(res.text.contains("escapes the current Folio project root"));
    }

    #[test]
    fn index_covers_hidden_and_non_editor_files_handles_incomplete_and_external_mutations() {
        let dir = tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git/config"), "ignored").unwrap();
        fs::write(root.join(".env"), "SECRET_KEY=1").unwrap();
        fs::write(root.join("lib.rs"), "pub fn alpha() {}\n").unwrap();

        let engine = NativeToolEngine::new();
        let cancel = AtomicBool::new(false);

        // 1. Incomplete index falls back to direct walk and returns complete filesystem truth.
        engine.index.set_building_for_test(&root);
        let fallback = engine.index.list_files(&root, &root, true, &cancel).unwrap();
        assert_eq!(fallback.source, WalkSource::DirectFallbackIncompleteIndex);
        let rels: Vec<&str> = fallback.files.iter().map(|f| f.rel.as_str()).collect();
        assert!(rels.contains(&".env"));
        assert!(rels.contains(&"lib.rs"));
        assert!(!rels.iter().any(|r| r.starts_with(".git/")));

        // 2. Cold walk populates index, second call hits warm index.
        engine.index.clear_project(&root);
        let cold = engine.index.list_files(&root, &root, true, &cancel).unwrap();
        assert_eq!(cold.source, WalkSource::ColdWalk);
        let warm = engine.index.list_files(&root, &root, true, &cancel).unwrap();
        assert_eq!(warm.source, WalkSource::WarmIndex);
        engine.index.notify_mutation(&root, &root.join(".git/config"));
        let refreshed = engine.index.list_files(&root, &root, true, &cancel).unwrap();
        assert!(!refreshed.files.iter().any(|file| file.rel.starts_with(".git/")));

        // 3. Immediate external create & delete is reflected with zero sleep!
        fs::write(root.join("created.md"), "fresh_needle").unwrap();
        fs::remove_file(root.join("lib.rs")).unwrap();
        let res = execute_batch_search(
            &engine,
            &root,
            &json!({
                "queries": [
                    { "type": "text", "pattern": "fresh_needle", "outputMode": "files_with_matches" },
                    { "type": "glob", "pattern": "*", "sortBy": "path" }
                ]
            }),
            &cancel,
        )
        .unwrap();
        assert!(!res.is_error, "{}", res.text);
        assert!(res.text.contains("created.md"));
        assert!(!res.text.contains("lib.rs"));
    }

    #[test]
    fn preserves_literal_backslashes_for_exact_edits() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("paper.tex"), "\\section{Folio}").unwrap();
        let engine = NativeToolEngine::new();
        let cancel = AtomicBool::new(false);
        let res = execute_batch_search(
            &engine,
            dir.path(),
            &json!({ "queries": [{ "type": "text", "pattern": "Folio", "path": "paper.tex" }] }),
            &cancel,
        )
        .unwrap();
        assert!(!res.is_error);
        assert!(res.text.contains("paper.tex:1:\\section{Folio}"));
    }
}
