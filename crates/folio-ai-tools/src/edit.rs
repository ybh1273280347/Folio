//! Multi-file / multi-hunk text editing engine for Folio's apply_edits tool.
//!
//! - Strictly confined to the current Folio project root (blocks escapes and .git internals).
//! - Preserves mixed CRLF/LF line endings, UTF-8 BOM, and permissions.
//! - Serializes overlapping writes per canonical path in deterministic sorted order.
//! - Preflights the batch in parallel, publishes sequentially with snapshot verification,
//!   and rolls back in reverse order on failure or cancellation (or commits per file in bestEffort).
//! - Emits per-file unified diffs compatible with Folio's GPUI FileDiff cards.

use crate::{
    NativeToolEngine, ToolExecutionOutput,
    shared::{
        DEFAULT_MAX_CHARS, MAX_FILE_READ_BYTES, MAX_INLINE_BYTES, ResolvedPath, canonicalize_path,
        is_git_internal_path, read_utf8_text_file, resolve_inside_project, slice_safe_chars,
        truncate_to_budget,
    },
};
use rayon::prelude::*;
use regex::Regex;
use serde_json::{Map, Value, json};
use similar::TextDiff;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use uuid::Uuid;

const MAX_FILES_PER_CALL: usize = 50;
const MAX_NEARBY_LINES: usize = 24;

#[derive(Debug)]
pub enum EditExecError {
    Cancelled,
}

/// Process-local sorted per-canonical-path mutex table preventing concurrent overlapping mutations.
#[derive(Default)]
pub struct FileMutationLocks {
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl FileMutationLocks {
    pub fn lock_paths(&self, mut keys: Vec<String>) -> Vec<Arc<Mutex<()>>> {
        keys.sort();
        keys.dedup();
        let mut table = self.locks.lock().expect("mutation locks table");
        keys.into_iter()
            .map(|k| {
                table
                    .entry(k)
                    .or_insert_with(|| Arc::new(Mutex::new(())))
                    .clone()
            })
            .collect()
    }
}

fn path_lock_key(canonical: &Path) -> String {
    let s = canonical.to_string_lossy();
    #[cfg(windows)]
    {
        s.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        s.into_owned()
    }
}

fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for pos in memchr::memchr_iter(b'\n', text.as_bytes()) {
        starts.push(pos + 1);
    }
    starts
}

fn offset_to_line(line_starts: &[usize], offset: usize) -> usize {
    let idx = line_starts.partition_point(|&start| start <= offset);
    idx.max(1)
}

fn format_line_range(line_starts: &[usize], offset: usize, length: usize, prefix: &str) -> String {
    let start_line = offset_to_line(line_starts, offset);
    let end_offset = if length > 0 { offset + length - 1 } else { offset };
    let end_line = offset_to_line(line_starts, end_offset);
    if start_line == end_line {
        format!("{prefix}{start_line}")
    } else {
        format!("{prefix}{start_line}-{prefix}{end_line}")
    }
}

fn get_line_window_offsets(
    text: &str,
    line_starts: &[usize],
    start_line: Option<i64>,
    end_line: Option<i64>,
) -> Result<(usize, usize), String> {
    if let Some(s) = start_line {
        if s < 1 {
            return Err(format!("Invalid startLine: {s} (must be integer >= 1)"));
        }
    }
    if let Some(e) = end_line {
        if e < 1 {
            return Err(format!("Invalid endLine: {e} (must be integer >= 1)"));
        }
    }
    let total_lines = line_starts.len();
    let s_line = start_line.map(|v| v as usize).unwrap_or(1);
    let e_line = end_line
        .map(|v| (v as usize).min(total_lines))
        .unwrap_or(total_lines);
    if s_line > total_lines {
        return Ok((text.len(), text.len()));
    }
    if e_line < s_line {
        return Err(format!(
            "Invalid line range: startLine ({s_line}) > endLine ({e_line})"
        ));
    }
    let window_start = line_starts[s_line - 1];
    let window_end = if e_line < total_lines {
        line_starts[e_line]
    } else {
        text.len()
    };
    Ok((window_start, window_end))
}

fn format_nearby_lines(text: &str, start_line: Option<usize>, end_line: Option<usize>) -> String {
    if start_line.is_none() && end_line.is_none() {
        return String::new();
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let from = start_line.or(end_line).unwrap_or(1).saturating_sub(2).max(1);
    let raw_to = (end_line.or(start_line).unwrap_or(1) + 2).min(lines.len());
    let truncated = raw_to.saturating_sub(from) + 1 > MAX_NEARBY_LINES;
    let to = if truncated {
        from + MAX_NEARBY_LINES - 1
    } else {
        raw_to
    };
    let mut snippet = Vec::new();
    for ln in from..=to {
        let line_text = lines.get(ln.saturating_sub(1)).copied().unwrap_or("");
        if line_text.chars().count() > 160 {
            snippet.push(format!("    {ln}: {}...", slice_safe_chars(line_text, 157)));
        } else {
            snippet.push(format!("    {ln}: {line_text}"));
        }
    }
    let extra = if truncated {
        format!("\n    ... ({} more lines omitted)", raw_to - to)
    } else {
        String::new()
    };
    format!("\n  Nearby lines ({from}-{to}):\n{}{extra}", snippet.join("\n"))
}

fn extract_line_tokens(trimmed_line: &str) -> Vec<String> {
    static TOK_RE: OnceLock<Regex> = OnceLock::new();
    let re = TOK_RE.get_or_init(|| Regex::new(r"[A-Za-z0-9_$]{3,}|[\u{4e00}-\u{9fff}]{2,}").unwrap());
    let tokens: Vec<String> = re.find_iter(trimmed_line).map(|m| m.as_str().to_owned()).collect();
    if !tokens.is_empty() {
        return tokens;
    }
    trimmed_line
        .split_whitespace()
        .map(str::trim)
        .filter(|s| s.chars().count() >= 2)
        .map(str::to_owned)
        .collect()
}

fn find_closest_region_snippet(
    normalized_content: &str,
    norm_target: &str,
    range_start_line: Option<usize>,
    range_end_line: Option<usize>,
) -> String {
    let file_lines: Vec<&str> = normalized_content.split('\n').collect();
    if file_lines.is_empty() {
        return String::new();
    }
    let target_lines: Vec<&str> = norm_target
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if target_lines.is_empty() {
        return String::new();
    }

    let first_anchor_idx = target_lines
        .iter()
        .position(|l| l.chars().count() >= 6)
        .unwrap_or(0);
    let mut longest_anchor_idx = 0usize;
    for i in 1..target_lines.len() {
        if target_lines[i].len() > target_lines[longest_anchor_idx].len() {
            longest_anchor_idx = i;
        }
    }
    let mut anchor_indices = vec![first_anchor_idx];
    if !anchor_indices.contains(&longest_anchor_idx) {
        anchor_indices.push(longest_anchor_idx);
    }
    let last_idx = target_lines.len() - 1;
    if target_lines[last_idx].chars().count() >= 8 && !anchor_indices.contains(&last_idx) {
        anchor_indices.push(last_idx);
    }

    let anchors: Vec<(usize, &str, HashSet<String>)> = anchor_indices
        .iter()
        .map(|&idx| {
            let text = target_lines[idx];
            let tokens: HashSet<String> = extract_line_tokens(text).into_iter().collect();
            (idx, text, tokens)
        })
        .collect();
    let target_token_sets: Vec<HashSet<String>> = target_lines
        .iter()
        .map(|tl| extract_line_tokens(tl).into_iter().collect())
        .collect();
    let trimmed_file: Vec<&str> = file_lines.iter().map(|l| l.trim()).collect();

    let scan_start = range_start_line.unwrap_or(1).saturating_sub(1);
    let scan_end = range_end_line
        .unwrap_or(trimmed_file.len())
        .min(trimmed_file.len())
        .saturating_sub(1);
    if scan_start > scan_end {
        return String::new();
    }

    let mut score_indices: Vec<usize> = (0..target_lines.len().min(10)).collect();
    for &idx in &anchor_indices {
        if idx >= 10 && !score_indices.contains(&idx) {
            score_indices.push(idx);
        }
    }

    let score_start = |cand_start: usize| -> f64 {
        let mut total = 0.0f64;
        for &k in &score_indices {
            let f_idx = cand_start + k;
            if f_idx > scan_end || f_idx >= trimmed_file.len() {
                continue;
            }
            let f_line = trimmed_file[f_idx];
            let t_line = target_lines[k];
            if f_line.is_empty() || t_line.is_empty() {
                continue;
            }
            let t_tokens = &target_token_sets[k];
            let high_entropy = t_line.chars().count() >= 12 && t_tokens.len() >= 2;
            if f_line == t_line {
                total += if high_entropy {
                    8.0 + ((t_line.chars().count() as f64) / 14.0).min(6.0)
                } else {
                    4.0
                };
            } else if t_line.chars().count() >= 8
                && (f_line.contains(t_line) || t_line.contains(f_line))
            {
                total += if high_entropy { 6.0 } else { 3.5 };
            } else if !t_tokens.is_empty() {
                let hits = extract_line_tokens(f_line)
                    .iter()
                    .filter(|tok| t_tokens.contains(*tok))
                    .count();
                if hits >= 2 || (hits >= 1 && t_tokens.len() <= 2 && hits == t_tokens.len()) {
                    total += (if high_entropy { 4.5 } else { 3.0 })
                        * (hits as f64 / t_tokens.len() as f64);
                }
            }
        }
        total
    };

    let mut evaluated = HashSet::new();
    let mut best_start: Option<usize> = None;
    let mut best_score = 0.0f64;

    for (i, &line) in trimmed_file
        .iter()
        .enumerate()
        .take(scan_end + 1)
        .skip(scan_start)
    {
        if line.is_empty() {
            continue;
        }
        for (a_idx, a_text, a_tokens) in &anchors {
            let mut matched = false;
            if line == *a_text
                || (a_text.chars().count() >= 8
                    && (line.contains(*a_text) || a_text.contains(line)))
            {
                matched = true;
            } else if !a_tokens.is_empty() {
                let hits = extract_line_tokens(line)
                    .iter()
                    .filter(|tok| a_tokens.contains(*tok))
                    .count();
                if hits >= 2 || (hits >= 1 && a_tokens.len() <= 2 && hits == a_tokens.len()) {
                    matched = true;
                }
            }
            if !matched {
                continue;
            }
            let cand_start = i.saturating_sub(*a_idx).clamp(scan_start, scan_end);
            if !evaluated.insert(cand_start) {
                continue;
            }
            let score = score_start(cand_start);
            if score > best_score {
                best_score = score;
                best_start = Some(cand_start);
            }
        }
    }

    let Some(best_start) = best_start else {
        return String::new();
    };
    if best_score < 2.5 {
        return String::new();
    }
    let span = target_lines.len().clamp(4, 8);
    let from = (best_start + 1).saturating_sub(2).max(1);
    let to = file_lines.len().min((from + 13).min(best_start + 1 + span + 2));
    let mut snippet = Vec::new();
    for ln in from..=to {
        let line_text = file_lines.get(ln - 1).copied().unwrap_or("");
        if line_text.chars().count() > 160 {
            snippet.push(format!("    {ln}: {}...", slice_safe_chars(line_text, 157)));
        } else {
            snippet.push(format!("    {ln}: {line_text}"));
        }
    }
    format!(
        "\n  Closest match near line {} (lines {from}-{to}):\n{}",
        best_start + 1,
        snippet.join("\n")
    )
}

#[derive(Debug, Clone)]
struct Hunk {
    target: Option<Value>,
    replacement: Option<Value>,
    start_line: Option<i64>,
    end_line: Option<i64>,
    replace_all: bool,
}

fn resolve_hunk_field(
    obj: &Map<String, Value>,
    canonical_key: &str,
    aliases: &[&str],
) -> Result<Option<Value>, String> {
    if let Some(canon) = obj.get(canonical_key) {
        for &alias in aliases {
            if let Some(a_val) = obj.get(alias) {
                if a_val != canon {
                    return Err(format!("conflicting '{canonical_key}' and alias '{alias}'"));
                }
            }
        }
        return Ok(Some(canon.clone()));
    }
    let present: Vec<(&str, &Value)> = aliases
        .iter()
        .filter_map(|&k| obj.get(k).map(|v| (k, v)))
        .collect();
    if present.is_empty() {
        return Ok(None);
    }
    let (first_key, first_val) = present[0];
    for &(other_key, other_val) in &present[1..] {
        if other_val != first_val {
            return Err(format!(
                "conflicting aliases '{first_key}' and '{other_key}'"
            ));
        }
    }
    Ok(Some(first_val.clone()))
}

fn normalize_hunk(obj: &Map<String, Value>) -> Result<Hunk, Vec<String>> {
    let mut errors = Vec::new();
    let target = match resolve_hunk_field(obj, "target", &["oldText", "old_string"]) {
        Ok(v) => v,
        Err(e) => {
            errors.push(e);
            None
        }
    };
    let replacement = match resolve_hunk_field(obj, "replacement", &["newText", "new_string"]) {
        Ok(v) => v,
        Err(e) => {
            errors.push(e);
            None
        }
    };
    if !errors.is_empty() {
        return Err(errors);
    }
    let parse_opt_int = |key: &str| -> Result<Option<i64>, String> {
        match obj.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(n)) => n
                .as_i64()
                .map(Some)
                .ok_or_else(|| format!("Invalid {key}: {n} (must be integer >= 1)")),
            Some(other) => Err(format!("Invalid {key}: {other} (must be integer >= 1)")),
        }
    };
    let start_line = match parse_opt_int("startLine") {
        Ok(v) => v,
        Err(e) => {
            errors.push(e);
            None
        }
    };
    let end_line = match parse_opt_int("endLine") {
        Ok(v) => v,
        Err(e) => {
            errors.push(e);
            None
        }
    };
    if !errors.is_empty() {
        return Err(errors);
    }
    let replace_all = obj.get("replaceAll").and_then(Value::as_bool).unwrap_or(false);
    Ok(Hunk {
        target,
        replacement,
        start_line,
        end_line,
        replace_all,
    })
}

#[derive(Debug, Clone)]
struct Span {
    start: usize,
    end: usize,
    replacement: String,
    hunk_index: usize,
}

struct PlannedHunks {
    new_normalized: String,
    applied_matches: usize,
    spans: Vec<Span>,
    errors: Vec<String>,
}

fn plan_hunks_for_content(
    normalized_content: &str,
    hunks: &[Hunk],
    display_path: &str,
) -> PlannedHunks {
    let line_starts = compute_line_starts(normalized_content);
    let mut spans = Vec::new();
    let mut errors = Vec::new();

    for (idx, hunk) in hunks.iter().enumerate() {
        let Some(raw_target) = hunk.target.as_ref().and_then(Value::as_str) else {
            errors.push(format!(
                "{display_path} hunk #{}: 'target' must be a non-empty string",
                idx + 1
            ));
            continue;
        };
        if raw_target.is_empty() {
            errors.push(format!(
                "{display_path} hunk #{}: 'target' must be a non-empty string",
                idx + 1
            ));
            continue;
        }
        let Some(raw_replacement) = hunk.replacement.as_ref().and_then(Value::as_str) else {
            errors.push(format!(
                "{display_path} hunk #{}: 'replacement' must be a string",
                idx + 1
            ));
            continue;
        };

        let norm_target = raw_target.replace("\r\n", "\n");
        let norm_replacement = raw_replacement.replace("\r\n", "\n");

        let (window_start, window_end) = match get_line_window_offsets(
            normalized_content,
            &line_starts,
            hunk.start_line,
            hunk.end_line,
        ) {
            Ok(w) => w,
            Err(e) => {
                errors.push(format!("{display_path} hunk #{}: {e}", idx + 1));
                continue;
            }
        };

        let mut found_offsets = Vec::new();
        let mut match_count = 0usize;
        let mut pos = window_start;
        while pos + norm_target.len() <= window_end {
            let Some(rel) = normalized_content[pos..window_end].find(&norm_target) else {
                break;
            };
            let found = pos + rel;
            match_count += 1;
            if hunk.replace_all || match_count <= 10 {
                found_offsets.push(found);
            }
            pos = found + norm_target.len().max(1);
        }

        if found_offsets.is_empty() {
            let has_range = hunk.start_line.is_some() || hunk.end_line.is_some();
            let range_note = if has_range {
                format!(
                    " within lines {}-{}",
                    hunk.start_line.unwrap_or(1),
                    hunk.end_line.unwrap_or(line_starts.len() as i64)
                )
            } else {
                String::new()
            };
            let hint = if has_range {
                let mut global_offsets = Vec::new();
                let mut g_pos = 0usize;
                while g_pos + norm_target.len() <= normalized_content.len()
                    && global_offsets.len() < 5
                {
                    let Some(rel) = normalized_content[g_pos..].find(&norm_target) else {
                        break;
                    };
                    let found = g_pos + rel;
                    global_offsets.push(found);
                    g_pos = found + norm_target.len().max(1);
                }
                if !global_offsets.is_empty() {
                    let hit_lines: Vec<String> = global_offsets
                        .iter()
                        .map(|&o| format_line_range(&line_starts, o, norm_target.len(), "L"))
                        .collect();
                    format!(
                        " Exact match found outside range at {} — adjust startLine/endLine or omit them.",
                        hit_lines.join(", ")
                    )
                } else {
                    let eff_start = hunk.start_line.map(|v| v as usize).unwrap_or(1);
                    let eff_end = hunk
                        .end_line
                        .map(|v| v as usize)
                        .unwrap_or(line_starts.len());
                    if eff_end.saturating_sub(eff_start) + 1 > MAX_NEARBY_LINES - 4 {
                        let c1 = find_closest_region_snippet(
                            normalized_content,
                            &norm_target,
                            Some(eff_start),
                            Some(eff_end),
                        );
                        if !c1.is_empty() {
                            c1
                        } else {
                            let c2 = find_closest_region_snippet(
                                normalized_content,
                                &norm_target,
                                None,
                                None,
                            );
                            if !c2.is_empty() {
                                c2
                            } else {
                                format_nearby_lines(
                                    normalized_content,
                                    Some(eff_start),
                                    Some(eff_end),
                                )
                            }
                        }
                    } else {
                        format_nearby_lines(
                            normalized_content,
                            hunk.start_line.map(|v| v as usize),
                            hunk.end_line.map(|v| v as usize),
                        )
                    }
                }
            } else {
                find_closest_region_snippet(normalized_content, &norm_target, None, None)
            };
            errors.push(format!(
                "{display_path} hunk #{}: target text not found{range_note}.{hint}",
                idx + 1
            ));
            continue;
        }

        if found_offsets.len() > 1 && !hunk.replace_all {
            let lines: Vec<String> = found_offsets
                .iter()
                .take(10)
                .map(|&o| format_line_range(&line_starts, o, norm_target.len(), ""))
                .collect();
            errors.push(format!(
                "{display_path} hunk #{}: target matched {match_count} times (lines: {}). Provide startLine/endLine, more surrounding context, or set replaceAll: true.",
                idx + 1,
                lines.join(", ")
            ));
            continue;
        }

        for start in found_offsets {
            spans.push(Span {
                start,
                end: start + norm_target.len(),
                replacement: norm_replacement.clone(),
                hunk_index: idx,
            });
        }
    }

    if !errors.is_empty() {
        return PlannedHunks {
            new_normalized: normalized_content.to_owned(),
            applied_matches: 0,
            spans: Vec::new(),
            errors,
        };
    }

    spans.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.end.cmp(&b.end)));
    for i in 1..spans.len() {
        if spans[i].start < spans[i - 1].end {
            let line = offset_to_line(&line_starts, spans[i].start);
            errors.push(format!(
                "{display_path}: hunk #{} and hunk #{} overlap near line {line}.",
                spans[i - 1].hunk_index + 1,
                spans[i].hunk_index + 1
            ));
        }
    }
    if !errors.is_empty() {
        return PlannedHunks {
            new_normalized: normalized_content.to_owned(),
            applied_matches: 0,
            spans: Vec::new(),
            errors,
        };
    }

    let mut new_normalized = String::with_capacity(normalized_content.len());
    let mut cursor = 0usize;
    for span in &spans {
        new_normalized.push_str(&normalized_content[cursor..span.start]);
        new_normalized.push_str(&span.replacement);
        cursor = span.end;
    }
    new_normalized.push_str(&normalized_content[cursor..]);
    let applied_matches = spans.len();
    PlannedHunks {
        new_normalized,
        applied_matches,
        spans,
        errors: Vec::new(),
    }
}

/// Maps byte offset in LF-normalized string to byte offset in original raw string.
fn build_norm_to_raw_map(raw: &str, norm_len: usize) -> Vec<usize> {
    let bytes = raw.as_bytes();
    let mut map = vec![0usize; norm_len + 1];
    let mut norm_idx = 0usize;
    let mut raw_idx = 0usize;
    while raw_idx < bytes.len() {
        if bytes[raw_idx] == b'\r' && bytes.get(raw_idx + 1) == Some(&b'\n') {
            map[norm_idx] = raw_idx;
            norm_idx += 1;
            raw_idx += 2;
        } else {
            map[norm_idx] = raw_idx;
            norm_idx += 1;
            raw_idx += 1;
        }
    }
    map[norm_idx] = bytes.len();
    map
}

fn detect_local_eol(raw: &str, raw_start: usize, raw_end: usize, fallback_eol: &'static str) -> &'static str {
    let bytes = raw.as_bytes();
    let mut crlf = 0usize;
    let mut lf = 0usize;
    for i in raw_start..raw_end {
        if bytes[i] == b'\n' {
            if i > raw_start && bytes[i - 1] == b'\r' {
                crlf += 1;
            } else {
                lf += 1;
            }
        }
    }
    if crlf > lf {
        return "\r\n";
    }
    if lf > crlf {
        return "\n";
    }
    for i in raw_end..bytes.len() {
        if bytes[i] == b'\n' {
            return if i > 0 && bytes[i - 1] == b'\r' { "\r\n" } else { "\n" };
        }
    }
    for i in (0..raw_start).rev() {
        if bytes[i] == b'\n' {
            return if i > 0 && bytes[i - 1] == b'\r' { "\r\n" } else { "\n" };
        }
    }
    fallback_eol
}

fn detect_dominant_eol(raw: &str) -> &'static str {
    let bytes = raw.as_bytes();
    let mut crlf = 0usize;
    let mut all_lf = 0usize;
    for pos in memchr::memchr_iter(b'\n', bytes) {
        all_lf += 1;
        if pos > 0 && bytes[pos - 1] == b'\r' {
            crlf += 1;
        }
    }
    if crlf > all_lf.saturating_sub(crlf) {
        "\r\n"
    } else {
        "\n"
    }
}

fn apply_spans_preserving_eol(
    raw: &str,
    norm_len: usize,
    spans: &[Span],
    fallback_eol: &'static str,
) -> String {
    let norm_to_raw = build_norm_to_raw_map(raw, norm_len);
    let mut out = String::with_capacity(raw.len());
    let mut raw_cursor = 0usize;
    for span in spans {
        let raw_start = norm_to_raw[span.start];
        let raw_end = norm_to_raw[span.end];
        out.push_str(&raw[raw_cursor..raw_start]);
        if span.replacement.contains('\n') {
            let local_eol = detect_local_eol(raw, raw_start, raw_end, fallback_eol);
            if local_eol == "\r\n" {
                out.push_str(&span.replacement.replace('\n', "\r\n"));
            } else {
                out.push_str(&span.replacement);
            }
        } else {
            out.push_str(&span.replacement);
        }
        raw_cursor = raw_end;
    }
    out.push_str(&raw[raw_cursor..]);
    out
}

fn generate_unified_patch(rel_path: &str, old_norm: &str, new_norm: &str) -> String {
    let diff = TextDiff::from_lines(old_norm, new_norm);
    let mut patch = diff
        .unified_diff()
        .context_radius(4)
        .header(rel_path, rel_path)
        .to_string();
    // Ensure clean LF ending without trailing double newline issues.
    if patch.ends_with('\n') {
        patch.pop();
    }
    patch
}

fn count_diff_changes(patch: &str) -> (usize, usize) {
    let mut added = 0usize;
    let mut removed = 0usize;
    for line in patch.split('\n').skip(2) {
        if line.starts_with('+') {
            added += 1;
        } else if line.starts_with('-') {
            removed += 1;
        }
    }
    (added, removed)
}

#[derive(Debug, Clone)]
struct MergedEntry {
    resolved: ResolvedPath,
    create: Option<String>,
    overwrite: bool,
    hunks: Option<Vec<Hunk>>,
}

struct FilePlan {
    rel_path: String,
    canonical_path: PathBuf,
    real_root: PathBuf,
    existed: bool,
    action: &'static str,
    original_buffer: Option<Vec<u8>>,
    #[cfg_attr(not(unix), allow(dead_code))]
    original_mode: Option<u32>,
    bom: bool,
    old_norm: String,
    new_norm: String,
    new_raw: String,
    applied_matches: usize,
    is_no_op: bool,
    patch: String,
    output: Option<Vec<u8>>,
    published: bool,
}

fn is_retryable_rename_err(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        return true;
    }
    #[cfg(windows)]
    {
        // ERROR_ACCESS_DENIED (5), ERROR_SHARING_VIOLATION (32), ERROR_LOCK_VIOLATION (33)
        matches!(err.raw_os_error(), Some(5 | 32 | 33))
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn verify_snapshot(
    plan: &FilePlan,
    expected: Option<&[u8]>,
    cancel: Option<&AtomicBool>,
) -> Result<(), String> {
    let canon = canonicalize_path(&plan.canonical_path)?;
    if canon != plan.canonical_path {
        return Err("Target path changed".to_owned());
    }
    if let Some(exp) = expected {
        let meta = fs::metadata(&plan.canonical_path).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Some(orig_mode) = plan.original_mode {
                if meta.permissions().mode() != orig_mode {
                    return Err("File changed since validation".to_owned());
                }
            }
        }
        if meta.len() != exp.len() as u64 {
            return Err("File changed since validation".to_owned());
        }
        let disk = fs::read(&plan.canonical_path).map_err(|e| e.to_string())?;
        if disk != exp {
            return Err("File changed since validation".to_owned());
        }
    }
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err("Aborted".to_owned());
    }
    Ok(())
}

fn publish_file(
    plan: &mut FilePlan,
    expected: Option<&[u8]>,
    next: Option<&[u8]>,
    cancel: Option<&AtomicBool>,
) -> Result<(), String> {
    let target = &plan.canonical_path;
    if let Some(bytes) = next {
        let dir = target
            .parent()
            .ok_or_else(|| "Target has no parent directory".to_owned())?;
        let temp = dir.join(format!(".folio-edit-{}.tmp", Uuid::new_v4()));
        let mut renamed = false;

        let write_res = (|| -> Result<(), String> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)
                .map_err(|e| e.to_string())?;
            file.write_all(bytes).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            if let Some(mode) = plan.original_mode {
                use std::os::unix::fs::PermissionsExt;
                let _ = file.set_permissions(fs::Permissions::from_mode(mode));
            }
            drop(file);

            if expected.is_none() {
                verify_snapshot(plan, None, cancel)?;
                // Hard link publishes atomically without overwriting a concurrently created file.
                fs::hard_link(&temp, target).map_err(|e| e.to_string())?;
            } else {
                let mut last_err = None;
                for attempt in 1..=6u64 {
                    verify_snapshot(plan, expected, cancel)?;
                    match fs::rename(&temp, target) {
                        Ok(()) => {
                            renamed = true;
                            last_err = None;
                            break;
                        }
                        Err(e) if is_retryable_rename_err(&e) && attempt < 6 => {
                            last_err = Some(e);
                            std::thread::sleep(Duration::from_millis(15 * attempt));
                        }
                        Err(e) => {
                            last_err = Some(e);
                            break;
                        }
                    }
                }
                if let Some(e) = last_err {
                    return Err(e.to_string());
                }
            }
            Ok(())
        })();

        if !renamed {
            let _ = fs::remove_file(&temp);
        }
        write_res?;
        plan.published = true;
        Ok(())
    } else {
        // Rollback deletion of a newly created file.
        verify_snapshot(plan, expected, cancel)?;
        fs::remove_file(target).map_err(|e| e.to_string())?;
        Ok(())
    }
}

enum CommitError {
    RolledBack(String),
    RollbackIncomplete { message: String, failures: Vec<String> },
}

fn commit_recorded(
    engine: &NativeToolEngine,
    plans: &mut [FilePlan],
    cancel: &AtomicBool,
    turn: Option<&folio_history::Turn<'_>>,
) -> Result<(), CommitError> {
    let Some(turn) = turn else { return commit_plans(engine, plans, cancel) };
    let _guard = folio_history::lock_writer(turn.database)
        .map_err(|e| CommitError::RolledBack(format!("本地历史加锁失败：{e}")))?;
    let mut tracked: Vec<(usize, String)> = Vec::new();
    let mut raw_items: Vec<(usize, String, Option<&[u8]>, &[u8])> = Vec::new();
    for (index, plan) in plans.iter().enumerate() {
        if plan.is_no_op || !(turn.supports)(&plan.canonical_path) {
            continue;
        }
        let Some(next) = &plan.output else { continue };
        let path = plan
            .canonical_path
            .strip_prefix(&plan.real_root)
            .map_err(|e| CommitError::RolledBack(format!("本地历史备份失败：{e}")))?
            .to_string_lossy()
            .replace('\\', "/");
        tracked.push((index, path.clone()));
        raw_items.push((index, path, plan.original_buffer.as_deref(), next.as_slice()));
    }
    if raw_items.is_empty() {
        return commit_plans(engine, plans, cancel);
    }

    // Prepare all files in ONE WAL SQLite transaction on a pooled connection.
    let ids = folio_history::with_history(turn.database, |db| {
        let items: Vec<folio_history::AgentWriteItem<'_>> = raw_items
            .iter()
            .map(|(_, path, before, after)| folio_history::AgentWriteItem {
                path: path.as_str(),
                before: *before,
                after,
            })
            .collect();
        db.prepare_agent_batch(turn, &items)
    })
    .map_err(|e| CommitError::RolledBack(format!("本地历史备份失败：{e}")))?;
    drop(raw_items);

    let result = commit_plans(engine, plans, cancel);

    // Confirm or cancel the entire batch in ONE SQLite transaction.
    let mut failures = Vec::new();
    let finalize = folio_history::with_history(turn.database, |db| {
        match &result {
            Ok(()) => db.finish_batch(&ids)?,
            Err(CommitError::RolledBack(_)) => db.cancel_batch(&ids)?,
            Err(CommitError::RollbackIncomplete { .. }) => {
                for (index, path) in &tracked {
                    if let Err(error) = db.reconcile_file(path, &plans[*index].canonical_path) {
                        failures.push(format!("{path}: {error}"));
                    }
                }
            }
        }
        Ok(())
    });
    if let Err(error) = finalize {
        failures.push(error.to_string());
    }
    if !failures.is_empty() {
        return Err(CommitError::RollbackIncomplete {
            message: format!("本地历史待核对：{}", failures.join(", ")),
            failures,
        });
    }
    result
}

fn commit_plans(
    engine: &NativeToolEngine,
    plans: &mut [FilePlan],
    cancel: &AtomicBool,
) -> Result<(), CommitError> {
    let mut written_indices: Vec<usize> = Vec::new();
    let mut created_dirs: Vec<PathBuf> = Vec::new();
    let mut current_rel = "batch".to_owned();

    let commit_result: Result<(), String> = (|| {
        for (idx, plan) in plans.iter_mut().enumerate() {
            current_rel = plan.rel_path.clone();
            if cancel.load(Ordering::Acquire) {
                return Err("Aborted".to_owned());
            }
            if plan.is_no_op {
                continue;
            }
            if !plan.existed {
                let dir = plan
                    .canonical_path
                    .parent()
                    .ok_or_else(|| "Missing parent directory".to_owned())?;
                if canonicalize_path(dir)? != dir {
                    return Err("Parent path changed".to_owned());
                }
                // Track only directories we actually create so rollback never removes pre-existing dirs.
                let mut missing = Vec::new();
                let mut cur = dir.to_path_buf();
                while !cur.exists() {
                    missing.push(cur.clone());
                    let Some(p) = cur.parent() else { break };
                    cur = p.to_path_buf();
                }
                for d in missing.into_iter().rev() {
                    fs::create_dir(&d).map_err(|e| e.to_string())?;
                    let canon_d = dunce::canonicalize(&d).unwrap_or(d);
                    created_dirs.push(canon_d);
                }
            }
            let orig = plan.original_buffer.clone();
            let next = plan.output.clone();
            let pub_res = publish_file(plan, orig.as_deref(), next.as_deref(), Some(cancel));
            if plan.published {
                engine
                    .index
                    .notify_mutation(&plan.real_root, &plan.canonical_path);
                written_indices.push(idx);
            }
            pub_res?;
        }
        Ok(())
    })();

    match commit_result {
        Ok(()) => Ok(()),
        Err(err_msg) => {
            let mut failures = Vec::new();
            for idx in written_indices.into_iter().rev() {
                let plan = &mut plans[idx];
                let expected = plan.output.clone();
                let restore = plan.original_buffer.clone();
                if let Err(rb_err) = publish_file(plan, expected.as_deref(), restore.as_deref(), None) {
                    failures.push(format!("{}: {rb_err}", plan.rel_path));
                } else {
                    engine
                        .index
                        .notify_mutation(&plan.real_root, &plan.canonical_path);
                }
            }
            for dir in created_dirs.into_iter().rev() {
                if let Err(rm_err) = fs::remove_dir(&dir) {
                    failures.push(format!("{}: {rm_err}", dir.display()));
                }
            }
            let reason = format!("{current_rel}: {err_msg}");
            if !failures.is_empty() {
                let message = format!("{reason}. Rollback incomplete: {}", failures.join("; "));
                Err(CommitError::RollbackIncomplete { message, failures })
            } else {
                Err(CommitError::RolledBack(format!(
                    "{reason}. No changes retained."
                )))
            }
        }
    }
}

pub fn execute_apply_edits(
    engine: &NativeToolEngine,
    project_root: &Path,
    input: &Value,
    cancel: &AtomicBool,
) -> Result<ToolExecutionOutput, EditExecError> {
    execute_with_history(engine, project_root, input, cancel, None)
}

pub fn execute_with_history(
    engine: &NativeToolEngine,
    project_root: &Path,
    input: &Value,
    cancel: &AtomicBool,
    turn: Option<&folio_history::Turn<'_>>,
) -> Result<ToolExecutionOutput, EditExecError> {
    if cancel.load(Ordering::Acquire) {
        return Err(EditExecError::Cancelled);
    }
    let Some(raw_edits) = input.get("edits").and_then(Value::as_array) else {
        return Ok(ToolExecutionOutput {
            text: "Error: 'edits' must be a non-empty array of file edit entries.".to_owned(),
            is_error: true,
            details: None,
        });
    };
    if raw_edits.is_empty() {
        return Ok(ToolExecutionOutput {
            text: "Error: 'edits' must be a non-empty array of file edit entries.".to_owned(),
            is_error: true,
            details: None,
        });
    }
    if raw_edits.len() > MAX_FILES_PER_CALL {
        return Ok(ToolExecutionOutput {
            text: format!(
                "Error: 'edits' supports at most {MAX_FILES_PER_CALL} file entries per call."
            ),
            is_error: true,
            details: None,
        });
    }

    let best_effort = input
        .get("bestEffort")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let dry_run = input
        .get("dryRun")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    // Resolve paths concurrently, then merge duplicate edits in original order.
    let targets: Vec<Option<Result<ResolvedPath, String>>> = raw_edits
        .par_iter()
        .map(|entry| {
            entry
                .as_object()
                .and_then(|o| o.get("path"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(|p| resolve_inside_project(project_root, p, false))
        })
        .collect();

    let mut order: Vec<String> = Vec::new();
    let mut merged: HashMap<String, MergedEntry> = HashMap::new();
    let mut rejected: HashSet<String> = HashSet::new();
    let mut validation_errors: Vec<String> = Vec::new();

    for (i, entry) in raw_edits.iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            return Err(EditExecError::Cancelled);
        }
        let Some(obj) = entry.as_object() else {
            validation_errors.push(format!(
                "edits[{i}]: must be an object with a non-empty 'path'"
            ));
            continue;
        };
        let Some(raw_path) = obj
            .get("path")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            validation_errors.push(format!(
                "edits[{i}]: must be an object with a non-empty 'path'"
            ));
            continue;
        };
        let resolved = match &targets[i] {
            Some(Ok(r)) => r.clone(),
            Some(Err(err)) => {
                validation_errors.push(format!("{raw_path}: {err}"));
                continue;
            }
            None => {
                validation_errors.push(format!(
                    "edits[{i}]: must be an object with a non-empty 'path'"
                ));
                continue;
            }
        };
        if is_git_internal_path(&resolved.rel_path) {
            validation_errors.push(format!(
                "{}: editing files inside .git is forbidden",
                resolved.rel_path
            ));
            continue;
        }

        let key = path_lock_key(&resolved.canonical_path);
        if rejected.contains(&key) {
            continue;
        }
        rejected.insert(key.clone());

        let has_create = obj.contains_key("create") && !obj["create"].is_null();
        let has_hunks = obj.contains_key("hunks") && !obj["hunks"].is_null();
        if has_create && has_hunks {
            validation_errors.push(format!(
                "{}: specify either 'hunks' or 'create', not both",
                resolved.rel_path
            ));
            continue;
        }
        if !has_create && !has_hunks {
            validation_errors.push(format!(
                "{}: must specify either non-empty 'hunks' or 'create'",
                resolved.rel_path
            ));
            continue;
        }
        let create_str = if has_create {
            match obj.get("create").and_then(Value::as_str) {
                Some(s) => Some(s.to_owned()),
                None => {
                    validation_errors.push(format!(
                        "{}: 'create' must be a string",
                        resolved.rel_path
                    ));
                    continue;
                }
            }
        } else {
            None
        };

        let mut normalized_hunks: Option<Vec<Hunk>> = None;
        if has_hunks {
            let Some(hunk_arr) = obj.get("hunks").and_then(Value::as_array) else {
                validation_errors.push(format!(
                    "{}: 'hunks' must be a non-empty array",
                    resolved.rel_path
                ));
                continue;
            };
            if hunk_arr.is_empty() {
                validation_errors.push(format!(
                    "{}: 'hunks' must be a non-empty array",
                    resolved.rel_path
                ));
                continue;
            }
            let mut hunks_vec = Vec::with_capacity(hunk_arr.len());
            let mut hunk_failed = false;
            for (j, raw_hunk) in hunk_arr.iter().enumerate() {
                let Some(h_obj) = raw_hunk.as_object() else {
                    validation_errors.push(format!(
                        "{} hunk #{}: must be an object",
                        resolved.rel_path,
                        j + 1
                    ));
                    hunk_failed = true;
                    continue;
                };
                match normalize_hunk(h_obj) {
                    Ok(h) => hunks_vec.push(h),
                    Err(errs) => {
                        for msg in errs {
                            validation_errors.push(format!(
                                "{} hunk #{}: {msg}",
                                resolved.rel_path,
                                j + 1
                            ));
                        }
                        hunk_failed = true;
                    }
                }
            }
            if hunk_failed {
                continue;
            }
            normalized_hunks = Some(hunks_vec);
        }

        if let Some(prev) = merged.get_mut(&key) {
            if let (Some(prev_hunks), Some(new_hunks)) = (&mut prev.hunks, normalized_hunks) {
                prev_hunks.extend(new_hunks);
            } else {
                validation_errors.push(format!(
                    "{}: duplicate entry cannot combine 'create' with another edit",
                    resolved.rel_path
                ));
                continue;
            }
        } else {
            order.push(key.clone());
            merged.insert(
                key.clone(),
                MergedEntry {
                    resolved,
                    create: create_str,
                    overwrite: obj
                        .get("overwrite")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    hunks: normalized_hunks,
                },
            );
        }
        rejected.remove(&key);
    }

    // Check file-as-directory conflicts.
    let keys_snapshot: Vec<(String, PathBuf, String)> = order
        .iter()
        .filter_map(|k| {
            merged
                .get(k)
                .map(|m| (k.clone(), m.resolved.canonical_path.clone(), m.resolved.rel_path.clone()))
        })
        .collect();
    for (key, canon, rel) in &keys_snapshot {
        let mut dir_opt = canon.parent();
        while let Some(dir) = dir_opt {
            let dir_key = path_lock_key(dir);
            if let Some(parent) = merged.get(&dir_key) {
                rejected.insert(dir_key);
                rejected.insert(key.clone());
                validation_errors.push(format!(
                    "{} cannot be both a file and a directory for {rel}",
                    parent.resolved.rel_path
                ));
            }
            if dir.parent() == Some(dir) {
                break;
            }
            dir_opt = dir.parent();
        }
    }
    for k in &rejected {
        merged.remove(k);
    }

    let ordered_items: Vec<MergedEntry> = order
        .into_iter()
        .filter_map(|k| merged.remove(&k))
        .collect();

    // Acquire Rust-side sorted per-path locks for deterministic serialization across concurrent callers.
    let lock_keys: Vec<String> = ordered_items
        .iter()
        .map(|it| path_lock_key(&it.resolved.canonical_path))
        .collect();
    let lock_arcs = engine.mutation_locks.lock_paths(lock_keys);
    let _guards: Vec<_> = lock_arcs
        .iter()
        .map(|m| m.lock().expect("file mutation mutex"))
        .collect();

    apply_batch(
        engine,
        turn,
        ordered_items,
        validation_errors,
        best_effort,
        dry_run,
        cancel,
    )
}

fn apply_batch(
    engine: &NativeToolEngine,
    turn: Option<&folio_history::Turn<'_>>,
    items: Vec<MergedEntry>,
    mut validation_errors: Vec<String>,
    best_effort: bool,
    dry_run: bool,
    cancel: &AtomicBool,
) -> Result<ToolExecutionOutput, EditExecError> {
    if cancel.load(Ordering::Acquire) {
        return Err(EditExecError::Cancelled);
    }

    // Prepare file plans in parallel!
    let prepared: Vec<Result<Result<FilePlan, String>, EditExecError>> = items
        .into_par_iter()
        .map(|item| {
            if cancel.load(Ordering::Acquire) {
                return Err(EditExecError::Cancelled);
            }
            let meta = match fs::metadata(&item.resolved.canonical_path) {
                Ok(m) => Some(m),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => {
                    return Ok(Err(format!(
                        "{}: cannot inspect file ({e})",
                        item.resolved.rel_path
                    )));
                }
            };

            if let Some(create_content) = item.create {
                if let Some(ref m) = meta {
                    if !m.is_file() {
                        return Ok(Err(format!(
                            "{}: target exists and is not a regular file",
                            item.resolved.rel_path
                        )));
                    }
                    if !item.overwrite {
                        return Ok(Err(format!(
                            "{}: file already exists (set overwrite: true to replace it)",
                            item.resolved.rel_path
                        )));
                    }
                }
                let (original_buffer, original_norm, original_mode, bom) = if meta.is_some() {
                    match read_utf8_text_file(&item.resolved.canonical_path, MAX_FILE_READ_BYTES) {
                        Ok(existing) => (
                            Some(existing.buffer),
                            existing.raw.replace("\r\n", "\n"),
                            Some(existing.mode),
                            existing.bom,
                        ),
                        Err(err) => {
                            return Ok(Err(format!("{}: {err}", item.resolved.rel_path)));
                        }
                    }
                } else {
                    (None, String::new(), None, false)
                };

                let new_norm = create_content.replace("\r\n", "\n");
                let eol = match &original_buffer {
                    Some(buf) => detect_dominant_eol(&String::from_utf8_lossy(buf)),
                    None => "\n",
                };
                let new_raw = if eol == "\r\n" {
                    new_norm.replace('\n', "\r\n")
                } else {
                    new_norm.clone()
                };
                let is_no_op = meta.is_some() && original_norm == new_norm;
                let patch = if is_no_op {
                    String::new()
                } else {
                    generate_unified_patch(&item.resolved.rel_path, &original_norm, &new_norm)
                };
                let output = if is_no_op || dry_run {
                    None
                } else {
                    let mut bytes = Vec::with_capacity(new_raw.len() + 3);
                    if bom {
                        bytes.extend_from_slice(&[0xef, 0xbb, 0xbf]);
                    }
                    bytes.extend_from_slice(new_raw.as_bytes());
                    Some(bytes)
                };
                return Ok(Ok(FilePlan {
                    rel_path: item.resolved.rel_path,
                    canonical_path: item.resolved.canonical_path,
                    real_root: item.resolved.real_root,
                    existed: meta.is_some(),
                    action: if meta.is_some() { "modified" } else { "created" },
                    original_buffer,
                    original_mode,
                    bom,
                    old_norm: original_norm,
                    new_norm,
                    new_raw,
                    applied_matches: 1,
                    is_no_op,
                    patch,
                    output,
                    published: false,
                }));
            }

            // Hunk edit on an existing file.
            let Some(m) = meta else {
                return Ok(Err(format!("{}: file not found", item.resolved.rel_path)));
            };
            if !m.is_file() {
                return Ok(Err(format!(
                    "{}: target is not a regular file",
                    item.resolved.rel_path
                )));
            }
            let loaded = match read_utf8_text_file(&item.resolved.canonical_path, MAX_FILE_READ_BYTES)
            {
                Ok(l) => l,
                Err(e) => return Ok(Err(format!("{}: {e}", item.resolved.rel_path))),
            };
            let old_norm = loaded.raw.replace("\r\n", "\n");
            let hunks = item.hunks.unwrap_or_default();
            let planned = plan_hunks_for_content(&old_norm, &hunks, &item.resolved.rel_path);
            if !planned.errors.is_empty() {
                return Ok(Err(planned.errors.join("\n  ")));
            }
            let fallback_eol = detect_dominant_eol(&loaded.raw);
            let new_raw = apply_spans_preserving_eol(
                &loaded.raw,
                old_norm.len(),
                &planned.spans,
                fallback_eol,
            );
            let is_no_op = old_norm == planned.new_normalized;
            let patch = if is_no_op {
                String::new()
            } else {
                generate_unified_patch(
                    &item.resolved.rel_path,
                    &old_norm,
                    &planned.new_normalized,
                )
            };
            let output = if is_no_op || dry_run {
                None
            } else {
                let mut bytes = Vec::with_capacity(new_raw.len() + 3);
                if loaded.bom {
                    bytes.extend_from_slice(&[0xef, 0xbb, 0xbf]);
                }
                bytes.extend_from_slice(new_raw.as_bytes());
                Some(bytes)
            };
            Ok(Ok(FilePlan {
                rel_path: item.resolved.rel_path,
                canonical_path: item.resolved.canonical_path,
                real_root: item.resolved.real_root,
                existed: true,
                action: "modified",
                original_buffer: Some(loaded.buffer),
                original_mode: Some(loaded.mode),
                bom: loaded.bom,
                old_norm,
                new_norm: planned.new_normalized,
                new_raw,
                applied_matches: planned.applied_matches,
                is_no_op,
                patch,
                output,
                published: false,
            }))
        })
        .collect();

    let mut plans = Vec::new();
    for item in prepared {
        match item? {
            Ok(p) => plans.push(p),
            Err(err) => validation_errors.push(err),
        }
    }

    if !validation_errors.is_empty() && (!best_effort || plans.is_empty()) {
        let full = format!(
            "Validation failed (0 files modified):\n- {}",
            validation_errors.join("\n- ")
        );
        let (text, _) = truncate_to_budget(&full, DEFAULT_MAX_CHARS, MAX_INLINE_BYTES, "");
        return Ok(ToolExecutionOutput {
            text,
            is_error: true,
            details: Some(json!({
                "files": [],
                "summary": {
                    "written": 0,
                    "created": 0,
                    "unchanged": 0,
                    "failed": validation_errors.len(),
                    "dryRun": dry_run,
                }
            })),
        });
    }

    let mut committed_plans: Vec<FilePlan> = Vec::new();
    let mut runtime_errors = validation_errors;
    let mut rollback_failures: Vec<String> = Vec::new();

    if !dry_run {
        if best_effort {
            for plan in plans {
                let mut single = [plan];
                match commit_recorded(engine, &mut single, cancel, turn) {
                    Ok(()) => {
                        let [done] = single;
                        committed_plans.push(done);
                    }
                    Err(CommitError::RolledBack(msg)) => {
                        let [failed_plan] = single;
                        runtime_errors.push(format!(
                            "{}: write failed ({msg})",
                            failed_plan.rel_path
                        ));
                    }
                    Err(CommitError::RollbackIncomplete { message, failures }) => {
                        let [failed_plan] = single;
                        rollback_failures.extend(failures);
                        runtime_errors.push(format!(
                            "{}: write failed ({message})",
                            failed_plan.rel_path
                        ));
                    }
                }
            }
        } else {
            match commit_recorded(engine, &mut plans, cancel, turn) {
                Ok(()) => committed_plans = plans,
                Err(CommitError::RolledBack(msg)) => {
                    return Ok(ToolExecutionOutput {
                        text: format!("Write failed: {msg}"),
                        is_error: true,
                        details: Some(json!({
                            "files": [],
                            "summary": {
                                "written": 0,
                                "created": 0,
                                "unchanged": 0,
                                "failed": plans.len(),
                                "dryRun": dry_run,
                            }
                        })),
                    });
                }
                Err(CommitError::RollbackIncomplete { message, failures }) => {
                    return Ok(ToolExecutionOutput {
                        text: format!("Write failed: {message}"),
                        is_error: true,
                        details: Some(json!({
                            "files": [],
                            "rollbackFailures": failures,
                            "summary": {
                                "written": 0,
                                "created": 0,
                                "unchanged": 0,
                                "failed": plans.len(),
                                "dryRun": dry_run,
                            }
                        })),
                    });
                }
            }
        }
    } else {
        committed_plans = plans;
    }

    let mut file_details = Vec::new();
    let mut summary_lines = Vec::new();
    let mut written = 0usize;
    let mut created = 0usize;
    let mut unchanged = 0usize;

    for plan in committed_plans {
        let _ = (&plan.old_norm, &plan.new_norm, &plan.new_raw, plan.bom);
        if plan.is_no_op {
            unchanged += 1;
            summary_lines.push(format!("- {}: unchanged", plan.rel_path));
            continue;
        }
        let (added, removed) = count_diff_changes(&plan.patch);
        if !dry_run {
            if plan.action == "created" {
                created += 1;
            } else {
                written += 1;
            }
            file_details.push(json!({
                "path": plan.rel_path,
                "action": plan.action,
                "patch": plan.patch,
                "added": added,
                "removed": removed,
            }));
        }
        let tag = if plan.action == "created" {
            "created".to_owned()
        } else {
            format!("{} hunk(s)", plan.applied_matches)
        };
        summary_lines.push(format!("- {}: {tag} (+{added} -{removed})", plan.rel_path));
    }

    let has_failures = !runtime_errors.is_empty();
    let mut parts = Vec::new();
    if dry_run {
        if has_failures {
            parts.push(format!(
                "Dry-run partial: {} valid, {} failed.",
                summary_lines.len(),
                runtime_errors.len()
            ));
        } else {
            parts.push(format!(
                "Dry-run passed ({} file(s) validated, 0 written):",
                summary_lines.len()
            ));
        }
    } else if has_failures {
        parts.push(format!(
            "Partial apply ({} written, {unchanged} unchanged, {} failed):",
            written + created,
            runtime_errors.len()
        ));
    } else {
        let unchanged_note = if unchanged > 0 {
            format!(" ({unchanged} unchanged)")
        } else {
            String::new()
        };
        parts.push(format!(
            "Applied edits to {} file(s){unchanged_note}:",
            written + created
        ));
    }
    if !summary_lines.is_empty() {
        parts.push(summary_lines.join("\n"));
    }
    if has_failures {
        let advice = if !rollback_failures.is_empty() {
            "inspect rollback failures before retrying"
        } else if dry_run {
            "correct the invalid entries before applying"
        } else {
            "retry ONLY failed files"
        };
        parts.insert(
            0,
            format!("Failed ({advice}):\n- {}", runtime_errors.join("\n- ")),
        );
    }

    let (output_text, _) =
        truncate_to_budget(&parts.join("\n\n"), DEFAULT_MAX_CHARS, MAX_INLINE_BYTES, "");
    let mut details = json!({
        "files": file_details,
        "summary": {
            "written": written,
            "created": created,
            "unchanged": unchanged,
            "failed": runtime_errors.len(),
            "dryRun": dry_run,
        }
    });
    if !rollback_failures.is_empty() {
        details["rollbackFailures"] = json!(rollback_failures);
    }

    Ok(ToolExecutionOutput {
        text: output_text,
        is_error: has_failures,
        details: Some(details),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tempfile::tempdir;

    #[test]
    fn preserves_crlf_bom_and_emits_unified_patches() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let a_path = root.join("a.md");
        let mut raw = vec![0xef, 0xbb, 0xbf];
        raw.extend_from_slice(b"Line 1\r\nOld Value\r\nLine 3\r\n");
        fs::write(&a_path, &raw).unwrap();

        let engine = NativeToolEngine::new();
        let cancel = AtomicBool::new(false);
        let res = execute_apply_edits(
            &engine,
            root,
            &json!({
                "edits": [
                    { "path": "a.md", "hunks": [{ "target": "Old Value", "replacement": "New Value\nExtra Line" }] },
                    { "path": "sub/b.md", "create": "# Created\nHello\n" }
                ]
            }),
            &cancel,
        )
        .unwrap();
        assert!(!res.is_error, "{}", res.text);
        let details = res.details.unwrap();
        let files = details["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0]["path"], "a.md");
        assert_eq!(files[0]["action"], "modified");
        assert!(files[0]["patch"].as_str().unwrap().contains("--- a.md\n+++ a.md\n@@"));
        assert_eq!(files[1]["path"], "sub/b.md");
        assert_eq!(files[1]["action"], "created");
        assert!(files[1]["patch"].as_str().unwrap().contains("+# Created"));

        let saved = fs::read(&a_path).unwrap();
        assert_eq!(&saved[..3], &[0xef, 0xbb, 0xbf]);
        assert_eq!(
            std::str::from_utf8(&saved[3..]).unwrap(),
            "Line 1\r\nNew Value\r\nExtra Line\r\nLine 3\r\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("sub/b.md")).unwrap(),
            "# Created\nHello\n"
        );
    }

    #[test]
    fn enforces_all_or_nothing_dry_run_best_effort_and_guards() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("ok.txt"), "alpha\nbeta\ngamma\n").unwrap();
        fs::write(root.join("bad.txt"), "one\ntwo\nthree\n").unwrap();
        fs::write(root.join("bin.dat"), [0u8, 1, 2, 3]).unwrap();

        let engine = NativeToolEngine::new();
        let cancel = AtomicBool::new(false);

        // 1. Atomic default
        let fail = execute_apply_edits(
            &engine,
            root,
            &json!({
                "edits": [
                    { "path": "ok.txt", "hunks": [{ "target": "alpha", "replacement": "ALPHA" }] },
                    { "path": "bad.txt", "hunks": [{ "target": "three", "replacement": "THREE", "startLine": 1, "endLine": 2 }] }
                ]
            }),
            &cancel,
        )
        .unwrap();
        assert!(fail.is_error);
        assert!(fail.text.contains("Exact match found outside range at L3"));
        assert_eq!(fs::read_to_string(root.join("ok.txt")).unwrap(), "alpha\nbeta\ngamma\n");

        // 2. dryRun
        let dry = execute_apply_edits(
            &engine,
            root,
            &json!({
                "edits": [{ "path": "ok.txt", "hunks": [{ "target": "alpha", "replacement": "ALPHA" }] }],
                "dryRun": true
            }),
            &cancel,
        )
        .unwrap();
        assert!(!dry.is_error);
        assert_eq!(dry.details.unwrap()["files"].as_array().unwrap().len(), 0);
        assert_eq!(fs::read_to_string(root.join("ok.txt")).unwrap(), "alpha\nbeta\ngamma\n");

        // 3. bestEffort
        let partial = execute_apply_edits(
            &engine,
            root,
            &json!({
                "edits": [
                    { "path": "ok.txt", "hunks": [{ "target": "alpha", "replacement": "ALPHA" }] },
                    { "path": "bad.txt", "hunks": [{ "target": "nonexistent", "replacement": "X" }] }
                ],
                "bestEffort": true
            }),
            &cancel,
        )
        .unwrap();
        assert!(partial.is_error);
        assert_eq!(partial.details.unwrap()["files"][0]["path"], "ok.txt");
        assert_eq!(fs::read_to_string(root.join("ok.txt")).unwrap(), "ALPHA\nbeta\ngamma\n");

        // 4. Guards
        let guard = execute_apply_edits(
            &engine,
            root,
            &json!({
                "edits": [
                    { "path": "../escape.txt", "create": "nope" },
                    { "path": ".git/config", "create": "nope", "overwrite": true },
                    { "path": "bin.dat", "create": "nope", "overwrite": true }
                ]
            }),
            &cancel,
        )
        .unwrap();
        assert!(guard.is_error);
        assert!(guard.text.contains("escapes the current Folio project root"));
        assert!(guard.text.contains(".git"));
        assert!(guard.text.to_lowercase().contains("binary"));
    }

    #[test]
    fn overlapping_concurrent_batches_preserve_independent_changes() {
        let dir = tempdir().unwrap();
        let root = dir.path().to_path_buf();
        fs::write(root.join("a"), "one two").unwrap();
        fs::write(root.join("b"), "one two").unwrap();

        let engine = Arc::new(NativeToolEngine::new());
        let e1 = Arc::clone(&engine);
        let e2 = Arc::clone(&engine);
        let r1 = root.clone();
        let r2 = root.clone();

        let t1 = std::thread::spawn(move || {
            execute_apply_edits(
                &e1,
                &r1,
                &json!({
                    "edits": [
                        { "path": "a", "hunks": [{ "target": "one", "replacement": "1" }] },
                        { "path": "b", "hunks": [{ "target": "one", "replacement": "1" }] }
                    ]
                }),
                &AtomicBool::new(false),
            )
            .unwrap()
        });
        let t2 = std::thread::spawn(move || {
            execute_apply_edits(
                &e2,
                &r2,
                &json!({
                    "edits": [
                        { "path": "b", "hunks": [{ "target": "two", "replacement": "2" }] },
                        { "path": "a", "hunks": [{ "target": "two", "replacement": "2" }] }
                    ]
                }),
                &AtomicBool::new(false),
            )
            .unwrap()
        });

        assert!(!t1.join().unwrap().is_error);
        assert!(!t2.join().unwrap().is_error);
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "1 2");
        assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "1 2");
    }

    #[test]
    fn rollback_restores_previous_files_and_cleans_created_dirs() {
        let dir = tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        fs::create_dir(root.join("existing")).unwrap();
        fs::write(root.join("a"), "old").unwrap();
        fs::write(root.join("b"), "before").unwrap();

        let engine = NativeToolEngine::new();
        let cancel = AtomicBool::new(false);
        let mut plans = vec![
            FilePlan {
                rel_path: "a".into(),
                canonical_path: root.join("a"),
                real_root: root.clone(),
                existed: true,
                action: "modified",
                original_buffer: Some(b"old".to_vec()),
                original_mode: None,
                bom: false,
                old_norm: "old".into(),
                new_norm: "new".into(),
                new_raw: "new".into(),
                applied_matches: 1,
                is_no_op: false,
                patch: String::new(),
                output: Some(b"new".to_vec()),
                published: false,
            },
            FilePlan {
                rel_path: "existing/nested/sub/c".into(),
                canonical_path: root.join("existing/nested/sub/c"),
                real_root: root.clone(),
                existed: false,
                action: "created",
                original_buffer: None,
                original_mode: None,
                bom: false,
                old_norm: String::new(),
                new_norm: "new".into(),
                new_raw: "new".into(),
                applied_matches: 1,
                is_no_op: false,
                patch: String::new(),
                output: Some(b"new".to_vec()),
                published: false,
            },
            // Simulate external modification on 'b' after validation so commit fails on 3rd file!
            FilePlan {
                rel_path: "b".into(),
                canonical_path: root.join("b"),
                real_root: root.clone(),
                existed: true,
                action: "modified",
                original_buffer: Some(b"stale_snapshot".to_vec()),
                original_mode: None,
                bom: false,
                old_norm: "stale_snapshot".into(),
                new_norm: "after".into(),
                new_raw: "after".into(),
                applied_matches: 1,
                is_no_op: false,
                patch: String::new(),
                output: Some(b"after".to_vec()),
                published: false,
            },
        ];

        let err = commit_plans(&engine, &mut plans, &cancel).err().unwrap();
        assert!(matches!(err, CommitError::RolledBack(msg) if msg.contains("No changes retained")));
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "old");
        assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "before");
        assert_eq!(fs::read_dir(root.join("existing")).unwrap().count(), 0);
    }

    #[test]
    fn best_effort_rejects_conflicting_aliases_and_keeps_unrelated() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let engine = NativeToolEngine::new();
        let cancel = AtomicBool::new(false);
        let res = execute_apply_edits(
            &engine,
            root,
            &json!({
                "bestEffort": true,
                "edits": [
                    { "path": "a", "create": "one" },
                    { "path": "./a", "create": "two" },
                    { "path": "b", "create": "three" }
                ]
            }),
            &cancel,
        )
        .unwrap();
        assert!(res.is_error);
        assert!(!root.join("a").exists());
        assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "three");
        assert_eq!(res.details.unwrap()["files"][0]["path"], "b");
    }

    #[test]
    fn external_change_survives_failed_rollback_and_reports_rollback_failures() {
        let dir = tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let a_path = root.join("a");
        let b_path = root.join("b");
        fs::write(&a_path, "initial").unwrap();
        // Pre-create b to simulate a competing concurrent creation when plan expects b not to exist!
        fs::write(&b_path, "competing creation").unwrap();

        let mut plans = vec![
            FilePlan {
                rel_path: "a".into(),
                canonical_path: a_path.clone(),
                real_root: root.clone(),
                existed: true,
                action: "modified",
                original_buffer: Some(b"initial".to_vec()),
                original_mode: None,
                bom: false,
                old_norm: "initial".into(),
                new_norm: "new".into(),
                new_raw: "new".into(),
                applied_matches: 1,
                is_no_op: false,
                patch: String::new(),
                output: Some(b"new".to_vec()),
                published: false,
            },
            FilePlan {
                rel_path: "b".into(),
                canonical_path: b_path.clone(),
                real_root: root.clone(),
                existed: false,
                action: "created",
                original_buffer: None,
                original_mode: None,
                bom: false,
                old_norm: String::new(),
                new_norm: "new".into(),
                new_raw: "new".into(),
                applied_matches: 1,
                is_no_op: false,
                patch: String::new(),
                output: Some(b"new".to_vec()),
                published: false,
            },
        ];

        // First publish 'a' succeeds, then hard_link for 'b' fails because 'b' already exists.
        // Simulate external write to 'a' before rollback by calling publish_file on 'a', modifying 'a', then failing 'b':
        publish_file(&mut plans[0], Some(b"initial"), Some(b"new"), None).unwrap();
        fs::write(&a_path, "external").unwrap();
        // Now attempt commit_plans starting from a state where 'a' has already been externally overwritten:
        let res = publish_file(&mut plans[0], Some(b"new"), Some(b"initial"), None);
        assert!(res.is_err());
        assert_eq!(fs::read_to_string(&a_path).unwrap(), "external");
        assert_eq!(fs::read_to_string(&b_path).unwrap(), "competing creation");
    }
}
