//! AI streaming presentation primitives: adaptive pacer, unit stepping,
//! progressive unclosed-Markdown closure, OKLab/OKLCH color helpers, and
//! deterministic Decode substitute selection.

use gpui_kit::{Rgba, SharedString, StyledText, TextStyle};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};

pub(super) const DEFAULT_STREAM_SPEED: f32 = 110.0;
pub(super) const STREAM_LAG_SECONDS: f32 = 0.4;
pub(super) const STREAM_RATE_SMOOTH: f32 = 5.0;
pub(super) const STREAM_FLUSH_SECONDS: f32 = 0.3;
pub(super) const MAX_FRAME_DT: f32 = 0.05;

pub(super) const SOFT_EDGE_CHARS: f32 = 18.0;
pub(super) const SOFT_EDGE_TINT: f32 = 0.85;
pub(super) const SOFT_EDGE_HUE_SPAN: f32 = 140.0;

pub(super) const DECODE_TAIL_CHARS: usize = 7;
pub(super) const DECODE_FLICKER_MS: u64 = 55;
pub(super) const DECODE_STRENGTH: f32 = 0.55;

pub(super) const BLUR_IN_DURATION_MS: u64 = 400;
pub(super) const REDUCED_MOTION_FADE_MS: u64 = 150;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReleaseUnit {
    Letter,
    Word,
}

#[derive(Clone, Debug)]
pub(super) struct StreamPacer {
    source: String,
    revealed_bytes: usize,
    revealed_chars: usize,
    front_chars: f32,
    rate: f32,
    flush_rate: Option<f32>,
    char_budget: f32,
    stream_ended: bool,
    unit: ReleaseUnit,
    tail_overshoot: f32,
    settled: bool,
    stable_close_end: Cell<usize>,
    math_cache: RefCell<markdown_editor::StreamingMath>,
}

impl StreamPacer {
    pub(super) fn new(unit: ReleaseUnit, tail_overshoot: f32) -> Self {
        Self {
            source: String::new(),
            revealed_bytes: 0,
            revealed_chars: 0,
            front_chars: 0.0,
            rate: DEFAULT_STREAM_SPEED * 0.4,
            flush_rate: None,
            char_budget: 0.0,
            stream_ended: false,
            unit,
            tail_overshoot,
            settled: false,
            stable_close_end: Cell::new(0),
            math_cache: RefCell::new(markdown_editor::StreamingMath::default()),
        }
    }

    pub(super) fn settled(text: &str, unit: ReleaseUnit, tail_overshoot: f32) -> Self {
        let chars = text.chars().count();
        Self {
            source: text.to_owned(),
            revealed_bytes: text.len(),
            revealed_chars: chars,
            front_chars: chars as f32 + tail_overshoot,
            rate: DEFAULT_STREAM_SPEED,
            flush_rate: None,
            char_budget: 0.0,
            stream_ended: true,
            unit,
            tail_overshoot,
            settled: true,
            stable_close_end: Cell::new(0),
            math_cache: RefCell::new(markdown_editor::StreamingMath::default()),
        }
    }

    /// Synchronize buffer contents from the latest session state.
    pub(super) fn sync_source(&mut self, full: &str, streaming: bool) {
        if self.settled && !streaming && self.source == full {
            return;
        }
        if !full.starts_with(&self.source) {
            // Replacement or truncation (e.g. final authoritative snapshot): preserve common prefix.
            let prefix = common_char_prefix_bytes(&self.source, full);
            self.revealed_bytes = self.revealed_bytes.min(prefix);
            self.revealed_chars = full[..self.revealed_bytes].chars().count();
            self.front_chars = self.front_chars.min(self.revealed_chars as f32);
            if self.stable_close_end.get() > prefix {
                self.stable_close_end.set(0);
            }
        }
        if self.source != full {
            self.source.clear();
            self.source.push_str(full);
            self.settled = false;
        }
        let was_ended = self.stream_ended;
        self.stream_ended = !streaming;
        if self.stream_ended && !was_ended {
            let backlog = self.source[self.revealed_bytes..].chars().count();
            self.flush_rate = Some(
                (backlog as f32 / STREAM_FLUSH_SECONDS)
                    .max(self.rate)
                    .max(DEFAULT_STREAM_SPEED * 1.2),
            );
        } else if !self.stream_ended {
            self.flush_rate = None;
        }
        if self.stream_ended && self.revealed_bytes >= self.source.len() && self.tail_overshoot <= 0.0 {
            self.front_chars = self.revealed_chars as f32;
            self.settled = true;
        }
    }

    /// Advance the visible frontier by one animation frame (`dt_secs`).
    /// Returns `true` while more animation frames are needed; `false` when completely idle.
    pub(super) fn advance(&mut self, dt_secs: f32, reduced_motion: bool) -> bool {
        if self.settled {
            return false;
        }
        let dt = dt_secs.clamp(0.0, MAX_FRAME_DT);
        let remaining = &self.source[self.revealed_bytes..];
        let backlog = remaining.chars().count();

        if backlog > 0 {
            if self.stream_ended {
                let target = self
                    .flush_rate
                    .unwrap_or_else(|| (backlog as f32 / STREAM_FLUSH_SECONDS).max(DEFAULT_STREAM_SPEED * 1.2));
                self.rate += (target - self.rate) * (dt * 12.0).min(1.0);
            } else {
                let target = (0.4 * DEFAULT_STREAM_SPEED).max(backlog as f32 / STREAM_LAG_SECONDS);
                self.rate += (target - self.rate) * (dt * STREAM_RATE_SMOOTH).min(1.0);
            }
            self.char_budget += self.rate * dt;

            while self.char_budget >= 1.0 && self.revealed_bytes < self.source.len() {
                let slice = &self.source[self.revealed_bytes..];
                let (step_bytes, step_chars) = next_unit_step(slice, self.unit);
                if step_bytes == 0 {
                    break;
                }
                self.revealed_bytes += step_bytes;
                self.revealed_chars += step_chars;
                self.char_budget -= step_chars as f32;
            }
            self.front_chars = self.revealed_chars as f32;
            return true;
        }

        // Buffer is drained.
        if !self.stream_ended {
            // Waiting for more chunks from the stream; no need to spin while idle,
            // unless we have a soft tail that still hasn't caught up.
            let target_front = self.revealed_chars as f32;
            if self.front_chars < target_front {
                self.front_chars = target_front;
            }
            return false;
        }

        if reduced_motion || self.tail_overshoot <= 0.0 {
            self.front_chars = self.revealed_chars as f32 + self.tail_overshoot;
            self.settled = true;
            return false;
        }

        let target_end = self.revealed_chars as f32 + self.tail_overshoot;
        let finish_rate = self.rate.max(DEFAULT_STREAM_SPEED * 0.8);
        self.front_chars = (self.front_chars + finish_rate * dt).min(target_end);
        if self.front_chars >= target_end - 0.001 {
            self.front_chars = target_end;
            self.settled = true;
            return false;
        }
        true
    }

    pub(super) fn visible_text(&self) -> &str {
        &self.source[..self.revealed_bytes]
    }

    pub(super) fn revealed_chars(&self) -> usize {
        self.revealed_chars
    }

    /// Returns the streaming-closed and math-normalized Markdown for `visible_text()`,
    /// reusing both the stable closing prefix and `StreamingMath`'s block checkpoint
    /// even when trailing inline closure (`**`, `*`, `` ` ``) shifts each word.
    pub(super) fn normalized_markdown(&self) -> SharedString {
        let visible = self.visible_text();
        if visible.is_empty() {
            return SharedString::default();
        }
        let mut stable = self.stable_close_end.get();
        if stable > visible.len() {
            stable = 0;
            self.stable_close_end.set(0);
        }
        let tail = &visible[stable..];
        let (closed_tail, next_stable_rel) = close_streaming_markdown_with_checkpoint(tail);
        if next_stable_rel > 0 {
            self.stable_close_end.set(stable + next_stable_rel);
        }

        let closed: Cow<'_, str> = if stable == 0 {
            closed_tail
        } else if matches!(closed_tail, Cow::Borrowed(s) if s.len() == tail.len()) {
            Cow::Borrowed(visible)
        } else if let Cow::Borrowed(s) = closed_tail {
            // `closed_tail` is a prefix of `tail`, so `visible[..stable + s.len()]` is zero-copy.
            Cow::Borrowed(&visible[..stable + s.len()])
        } else {
            let mut full = String::with_capacity(stable + closed_tail.len());
            full.push_str(&visible[..stable]);
            full.push_str(closed_tail.as_ref());
            Cow::Owned(full)
        };

        if closed.is_empty() {
            return SharedString::default();
        }
        let mut cache = self.math_cache.borrow_mut();
        if closed.as_ref() == cache.as_str() {
            return cache.normalized();
        }
        cache.update(closed.as_ref());
        cache.normalized()
    }

    pub(super) fn front_chars(&self) -> f32 {
        self.front_chars
    }

    pub(super) fn is_settled(&self) -> bool {
        self.settled
    }

    pub(super) fn is_draining(&self) -> bool {
        !self.settled && (self.revealed_bytes < self.source.len() || self.stream_ended)
    }
}

pub(super) fn is_cjk(c: char) -> bool {
    matches!(
        u32::from(c),
        0x3040..=0x30FF // Hiragana, Katakana
            | 0x3400..=0x4DBF // CJK Unified Ideographs Extension A
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0xAC00..=0xD7AF // Hangul syllables
            | 0xF900..=0xFAFF // CJK Compatibility Ideographs
            | 0x20000..=0x2FA1F // CJK Unified Ideographs Extensions B+
    )
}

fn is_cjk_closing_punct(c: char) -> bool {
    matches!(
        c,
        '。' | '，' | '、' | '；' | '：' | '！' | '？' | '）' | '】' | '》' | '”' | '’'
            | ')' | ']' | '}' | '.' | ',' | ';' | ':' | '!' | '?'
    )
}

/// Returns `(byte_len, char_count)` for the next release unit at the start of `s`.
pub(super) fn next_unit_step(s: &str, unit: ReleaseUnit) -> (usize, usize) {
    let mut chars = s.char_indices();
    let Some((_, first)) = chars.next() else {
        return (0, 0);
    };
    match unit {
        ReleaseUnit::Letter => (first.len_utf8(), 1),
        ReleaseUnit::Word => {
            if is_cjk(first) {
                let mut end = first.len_utf8();
                let mut count = 1usize;
                for (ix, ch) in chars {
                    if is_cjk_closing_punct(ch) {
                        end = ix + ch.len_utf8();
                        count += 1;
                    } else {
                        break;
                    }
                }
                return (end, count);
            }
            if first == ' ' || first == '\n' || first == '\t' {
                return (first.len_utf8(), 1);
            }
            let mut end = first.len_utf8();
            let mut count = 1usize;
            for (ix, ch) in chars {
                if is_cjk(ch) {
                    break;
                }
                end = ix + ch.len_utf8();
                count += 1;
                if ch == ' ' || ch == '\n' {
                    break;
                }
            }
            (end, count)
        }
    }
}

fn common_char_prefix_bytes(a: &str, b: &str) -> usize {
    let mut len = 0;
    for (ca, cb) in a.chars().zip(b.chars()) {
        if ca != cb {
            break;
        }
        len += ca.len_utf8();
    }
    len
}

/// Progressively closes unclosed Markdown inline constructs and hides
/// incomplete trailing blocks (opening/partial-closing fences, unclosed math,
/// incomplete table headers/separators/rows) so streamed text renders cleanly
/// without layout jitter while preserving prefix-monotonic incremental parsing.
#[allow(dead_code)]
pub(super) fn close_streaming_markdown(input: &str) -> Cow<'_, str> {
    close_streaming_markdown_with_checkpoint(input).0
}

fn close_streaming_markdown_with_checkpoint(input: &str) -> (Cow<'_, str>, usize) {
    if input.is_empty() {
        return (Cow::Borrowed(input), 0);
    }

    // 1. Track fenced code blocks line-by-line.
    let mut in_fence: Option<(char, usize)> = None;
    let mut fence_header_start: Option<usize> = None;
    let mut fence_has_body_line = false;
    let mut closed_fences: Vec<std::ops::Range<usize>> = Vec::new();
    let mut line_start = 0usize;
    let mut last_line_start = 0usize;
    let mut last_line_no_nl = "";
    let mut last_line_has_nl = false;

    for raw_line in input.split_inclusive('\n') {
        last_line_start = line_start;
        let trimmed = raw_line.trim_start_matches(' ');
        let has_newline = raw_line.ends_with('\n');
        let line_no_nl = raw_line.trim_end_matches(['\r', '\n']);
        last_line_no_nl = line_no_nl;
        last_line_has_nl = has_newline;

        if let Some((fence_ch, fence_len)) = in_fence {
            let close_trimmed = line_no_nl.trim_start_matches(' ');
            let count = close_trimmed.chars().take_while(|&c| c == fence_ch).count();
            if count >= fence_len && close_trimmed[count * fence_ch.len_utf8()..].trim().is_empty()
            {
                if let Some(start) = fence_header_start {
                    closed_fences.push(start..line_start + raw_line.len());
                }
                in_fence = None;
                fence_header_start = None;
                fence_has_body_line = false;
            } else if !line_no_nl.is_empty() || has_newline {
                fence_has_body_line = true;
            }
        } else {
            let trimmed_no_nl = trimmed.trim_end_matches(['\r', '\n']);
            let ticks = trimmed_no_nl.chars().take_while(|&c| c == '`').count();
            let tildes = trimmed_no_nl.chars().take_while(|&c| c == '~').count();
            if ticks >= 3 {
                in_fence = Some(('`', ticks));
                fence_header_start = Some(line_start);
                fence_has_body_line = false;
            } else if tildes >= 3 {
                in_fence = Some(('~', tildes));
                fence_header_start = Some(line_start);
                fence_has_body_line = false;
            }
        }
        line_start += raw_line.len();
    }

    if let Some((fence_ch, fence_len)) = in_fence {
        // If the opening fence has not received a full first code line yet, hide the incomplete header.
        if !fence_has_body_line {
            let cut = fence_header_start.unwrap_or(input.len());
            return (Cow::Borrowed(input[..cut].trim_end_matches('\n')), 0);
        }
        // Hide a half-typed closing fence (e.g. `` `` ``) so it doesn't flash as a code line and vanish.
        if !last_line_has_nl {
            let close_trimmed = last_line_no_nl.trim_start_matches(' ');
            let count = close_trimmed.chars().take_while(|&c| c == fence_ch).count();
            if count > 0
                && count < fence_len
                && close_trimmed[count * fence_ch.len_utf8()..].is_empty()
            {
                return (Cow::Borrowed(&input[..last_line_start]), 0);
            }
        }
        // Leave open fences unclosed: GFM parses them natively and TextViewState::append_open_fence
        // + StreamingMath can stay on their incremental fast paths.
        return (Cow::Borrowed(input), 0);
    }

    // 2. Hide unclosed math blocks / inline math ($$, \[, \(, $) until their closing delimiter arrives.
    let (mut working, stable_checkpoint) = truncate_unclosed_math_with_checkpoint(input, &closed_fences);

    // 3. Hide incomplete Markdown table headers, separators, and unfinished body rows.
    working = truncate_incomplete_table(working);
    let safe_checkpoint = if stable_checkpoint <= working.len() {
        stable_checkpoint
    } else {
        0
    };

    // 4. Inline code / bold / italic closure on the trailing paragraph.
    let para_start = working.rfind("\n\n").map(|i| i + 2).unwrap_or(0);
    let tail = &working[para_start..];
    let mut in_code = false;
    let mut code_open_pos = 0usize;
    let mut bold_open_pos: Option<usize> = None;
    let mut italic_open_pos: Option<usize> = None;
    let mut at_line_start = true;

    let bytes = tail.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            at_line_start = true;
            i += 1;
            continue;
        }
        if b == b'\\' && i + 1 < bytes.len() {
            // Skip closed \( ... \) or \[ ... \] math so `*` inside math doesn't toggle emphasis.
            if !in_code
                && let Some(end) = closed_math_end_at(tail, i)
            {
                at_line_start = false;
                i = end;
                continue;
            }
            at_line_start = false;
            i += 2;
            continue;
        }
        if b == b'`' {
            if in_code {
                in_code = false;
            } else {
                in_code = true;
                code_open_pos = i;
            }
            at_line_start = false;
            i += 1;
            continue;
        }
        if in_code {
            at_line_start = false;
            i += 1;
            continue;
        }
        if b == b'$'
            && let Some(end) = closed_math_end_at(tail, i)
        {
            at_line_start = false;
            i = end;
            continue;
        }
        if at_line_start {
            if matches!(b, b' ' | b'\t' | b'>') {
                i += 1;
                continue;
            }
            // Skip unordered list bullet `* ` and thematic break `***` at line start.
            if b == b'*' {
                if i + 1 < bytes.len() && matches!(bytes[i + 1], b' ' | b'\t') {
                    at_line_start = false;
                    i += 2;
                    continue;
                }
                let line_end = tail[i..]
                    .find('\n')
                    .map_or(bytes.len(), |rel| i + rel);
                let rest = tail[i..line_end].trim_end_matches(['\r', ' ', '\t']);
                if rest.len() >= 3 && rest.bytes().all(|c| matches!(c, b'*' | b' ' | b'\t')) {
                    at_line_start = false;
                    i = line_end;
                    continue;
                }
            }
        }
        at_line_start = false;
        if b == b'*' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                if bold_open_pos.is_some() {
                    bold_open_pos = None;
                } else {
                    bold_open_pos = Some(i);
                }
                i += 2;
                continue;
            } else {
                if italic_open_pos.is_some() {
                    italic_open_pos = None;
                } else {
                    italic_open_pos = Some(i);
                }
                i += 1;
                continue;
            }
        }
        i += 1;
    }

    if !in_code && bold_open_pos.is_none() && italic_open_pos.is_none() {
        return (Cow::Borrowed(working), safe_checkpoint);
    }

    let mut out = working.to_owned();
    if in_code {
        let abs_open = para_start + code_open_pos;
        if abs_open + 1 == out.len() {
            out.truncate(abs_open);
        } else {
            out.push('`');
        }
        return (Cow::Owned(out), safe_checkpoint);
    }

    // Close or strip dangling emphasis markers in reverse nesting order.
    let mut markers: Vec<(usize, &'static str)> = Vec::new();
    if let Some(pos) = bold_open_pos {
        markers.push((para_start + pos, "**"));
    }
    if let Some(pos) = italic_open_pos {
        markers.push((para_start + pos, "*"));
    }
    markers.sort_by(|a, b| b.0.cmp(&a.0));
    for (abs_pos, delim) in markers {
        if abs_pos + delim.len() >= out.len() {
            out.truncate(abs_pos);
        } else {
            out.push_str(delim);
        }
    }

    (Cow::Owned(out), safe_checkpoint)
}

fn is_escaped_at(source: &str, index: usize) -> bool {
    source.as_bytes()[..index]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count()
        % 2
        == 1
}

/// Returns the byte offset right after a closed math expression starting at `start`, if any.
fn closed_math_end_at(source: &str, start: usize) -> Option<usize> {
    if is_escaped_at(source, start) {
        return None;
    }
    let tail = &source[start..];
    let (open, close, single_dollar) = if tail.starts_with("$$") {
        ("$$", "$$", false)
    } else if tail.starts_with("\\\\[") {
        ("\\\\[", "\\\\]", false)
    } else if tail.starts_with("\\\\(") {
        ("\\\\(", "\\\\)", false)
    } else if tail.starts_with("\\[") {
        ("\\[", "\\]", false)
    } else if tail.starts_with("\\(") {
        ("\\(", "\\)", false)
    } else if tail.starts_with('$') {
        ("$", "$", true)
    } else {
        return None;
    };
    let body_start = start + open.len();
    if single_dollar
        && source[body_start..]
            .as_bytes()
            .first()
            .is_none_or(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
    {
        return None;
    }
    let search_area = if single_dollar {
        let line_end = source[body_start..]
            .find('\n')
            .map_or(source.len(), |rel| body_start + rel);
        &source[body_start..line_end]
    } else {
        &source[body_start..]
    };
    let end = search_area
        .match_indices(close)
        .map(|(rel, _)| body_start + rel)
        .find(|&offset| !is_escaped_at(source, offset))?;
    if source[body_start..end].trim().is_empty() {
        return None;
    }
    Some(end + close.len())
}

/// Heuristic: `$100 per month` or `$12.50 is` looks like currency rather than unclosed inline math.
fn looks_like_currency_tail(after_dollar: &str) -> bool {
    let bytes = after_dollar.as_bytes();
    if !bytes.first().is_some_and(u8::is_ascii_digit) {
        return false;
    }
    let mut i = 0;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || matches!(bytes[i], b',' | b'.')) {
        i += 1;
    }
    if i >= bytes.len() || !matches!(bytes[i], b' ' | b'\t') {
        return false;
    }
    let rest = after_dollar[i..].trim_start_matches([' ', '\t']);
    let Some(first) = rest.chars().next() else {
        return false;
    };
    // Currency followed by prose word (e.g. `$50 per`, `$50 元`), not a math operator (`+`, `-`, `=`, `\`).
    first.is_alphabetic() || is_cjk(first)
}

/// Truncates an unclosed display or inline math expression at the end of `input`,
/// skipping closed fenced code blocks and inline code spans. Also returns a safe
/// `\n\n` checkpoint offset where fences, inline code, and math are all closed.
fn truncate_unclosed_math_with_checkpoint<'a>(
    input: &'a str,
    closed_fences: &[std::ops::Range<usize>],
) -> (&'a str, usize) {
    struct OpenMath {
        start: usize,
        close: &'static str,
        display: bool,
        single_dollar: bool,
    }

    let bytes = input.as_bytes();
    let mut fence_idx = 0usize;
    let mut in_inline_code = false;
    let mut open_math: Option<OpenMath> = None;
    let mut stable_checkpoint = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        if let Some(fence) = closed_fences.get(fence_idx) {
            if i >= fence.end {
                fence_idx += 1;
                continue;
            }
            if i >= fence.start && open_math.is_none() && !in_inline_code {
                i = fence.end;
                fence_idx += 1;
                continue;
            }
        }

        if let Some(ref open) = open_math {
            if bytes[i..].starts_with(open.close.as_bytes()) && !is_escaped_at(input, i) {
                i += open.close.len();
                open_math = None;
                continue;
            }
            if open.single_dollar && bytes[i] == b'\n' {
                // Single `$` inline math does not span lines; treat as literal `$`.
                open_math = None;
                i += 1;
                continue;
            }
            i += 1;
            continue;
        }

        let b = bytes[i];
        if b == b'`' && !is_escaped_at(input, i) {
            in_inline_code = !in_inline_code;
            i += 1;
            continue;
        }
        if in_inline_code {
            i += 1;
            continue;
        }

        if b == b'\n' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            // Blank line outside fenced code, inline code, and open math: everything before
            // `i + 2` is closed. Keep at least the trailing non-empty block after `i + 2`
            // so table/opening-fence trimming can still strip the blank line right before them.
            let next_start = i + 2;
            if next_start < bytes.len() && bytes[next_start..].contains(&b'\n') {
                // Only advance once the block starting at `next_start` has at least one newline
                // and does not start with a pipe/fence/display-math opener that might trim back.
                let next_trim = input[next_start..].trim_start_matches([' ', '\t']);
                if !next_trim.starts_with(['|', '`', '~', '$', '\\']) {
                    stable_checkpoint = next_start;
                }
            }
            i += 2;
            continue;
        }

        if (b == b'$' || b == b'\\') && !is_escaped_at(input, i) {
            let tail = &input[i..];
            if tail.starts_with("$$") {
                open_math = Some(OpenMath {
                    start: i,
                    close: "$$",
                    display: true,
                    single_dollar: false,
                });
                i += 2;
                continue;
            } else if tail.starts_with("\\\\[") {
                open_math = Some(OpenMath {
                    start: i,
                    close: "\\\\]",
                    display: true,
                    single_dollar: false,
                });
                i += 3;
                continue;
            } else if tail.starts_with("\\\\(") {
                open_math = Some(OpenMath {
                    start: i,
                    close: "\\\\)",
                    display: false,
                    single_dollar: false,
                });
                i += 3;
                continue;
            } else if tail.starts_with("\\[") {
                open_math = Some(OpenMath {
                    start: i,
                    close: "\\]",
                    display: true,
                    single_dollar: false,
                });
                i += 2;
                continue;
            } else if tail.starts_with("\\(") {
                open_math = Some(OpenMath {
                    start: i,
                    close: "\\)",
                    display: false,
                    single_dollar: false,
                });
                i += 2;
                continue;
            } else if b == b'$' {
                let after = &input[i + 1..];
                let starts_ws = after
                    .as_bytes()
                    .first()
                    .is_some_and(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r'));
                if !starts_ws && !looks_like_currency_tail(after) {
                    open_math = Some(OpenMath {
                        start: i,
                        close: "$",
                        display: false,
                        single_dollar: true,
                    });
                }
                i += 1;
                continue;
            }
        }
        i += 1;
    }

    if let Some(open) = open_math {
        let cut = if open.display {
            // If the opening delimiter sits alone on its line (optionally after spaces / `>`),
            // trim back to before that line so no dangling prefix remains.
            let line_start = input[..open.start].rfind('\n').map_or(0, |p| p + 1);
            let before_on_line = &input[line_start..open.start];
            if before_on_line
                .bytes()
                .all(|b| matches!(b, b' ' | b'\t' | b'>'))
            {
                input[..line_start].trim_end_matches('\n')
            } else {
                &input[..open.start]
            }
        } else {
            &input[..open.start]
        };
        return (cut, stable_checkpoint.min(cut.len()));
    }

    // Avoid flashing a bare trailing `\` right before `[` or `(` arrives.
    if !in_inline_code
        && input.ends_with('\\')
        && !is_escaped_at(input, input.len() - 1)
    {
        let cut = &input[..input.len() - 1];
        return (cut, stable_checkpoint.min(cut.len()));
    }

    (input, stable_checkpoint)
}

/// Counts GFM pipe-table cells on a single line (respecting escaped `\|`).
fn count_table_cells(line: &str) -> usize {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = if inner.ends_with('|') && !is_escaped_at(inner, inner.len() - 1) {
        &inner[..inner.len() - 1]
    } else {
        inner
    };
    if inner.trim().is_empty() {
        return 0;
    }
    let bytes = inner.as_bytes();
    let mut cells = 1usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b'|' {
            cells += 1;
        }
        i += 1;
    }
    cells
}

fn is_separator_chars_only(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty()
        && trimmed
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

/// Returns true iff `line` is a valid GFM table separator row with `expected_cols` columns.
fn is_valid_table_separator(line: &str, expected_cols: usize) -> bool {
    if expected_cols == 0 || !is_separator_chars_only(line) {
        return false;
    }
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let mut cols = 0usize;
    for cell in inner.split('|') {
        let cell = cell.trim();
        let cell = cell.strip_prefix(':').unwrap_or(cell);
        let cell = cell.strip_suffix(':').unwrap_or(cell);
        if cell.is_empty() || !cell.bytes().all(|b| b == b'-') {
            return false;
        }
        cols += 1;
    }
    cols == expected_cols
}

/// Hides incomplete GFM table headers/separators and commits body rows only once complete (`\n`).
/// Scans backwards from EOF over only the trailing pipe-prefixed run (O(table_rows), zero full-doc Vec).
fn truncate_incomplete_table(working: &str) -> &str {
    if working.is_empty() {
        return working;
    }
    // A blank line at the end terminates any preceding table cleanly.
    if working.ends_with("\n\n") || working.ends_with("\r\n\r\n") {
        return working;
    }

    struct LineInfo<'a> {
        start: usize,
        trimmed: &'a str,
        has_nl: bool,
    }

    let mut run_rev: Vec<LineInfo<'_>> = Vec::new();
    let mut end = working.len();
    while end > 0 {
        let has_nl = working.as_bytes()[end - 1] == b'\n';
        let search_end = if has_nl { end - 1 } else { end };
        let start = working[..search_end].rfind('\n').map_or(0, |idx| idx + 1);
        let raw = &working[start..end];
        let trimmed = raw.trim_end_matches(['\r', '\n']).trim_start();
        if !trimmed.starts_with('|') {
            break;
        }
        run_rev.push(LineInfo {
            start,
            trimmed,
            has_nl,
        });
        end = start;
    }
    if run_rev.is_empty() {
        return working;
    }
    run_rev.reverse();
    let run = &run_rev;

    match run.len() {
        1 => {
            // Lone header row (either still typing or ended with a single `\n` waiting for separator).
            working[..run[0].start].trim_end_matches('\n')
        }
        2 => {
            let header_cols = count_table_cells(run[0].trimmed);
            let sep = &run[1];
            if sep.has_nl && is_valid_table_separator(sep.trimmed, header_cols) {
                working
            } else if !sep.has_nl || is_separator_chars_only(sep.trimmed) {
                working[..run[0].start].trim_end_matches('\n')
            } else {
                // Two completed pipe-prefixed lines where line 2 is not a separator: not a table.
                working
            }
        }
        _ => {
            let header_cols = count_table_cells(run[0].trimmed);
            if !is_valid_table_separator(run[1].trimmed, header_cols) {
                return working;
            }
            // Active table: commit body rows only once their trailing `\n` arrives.
            let last = run.last().expect("run has at least 3 lines");
            if !last.has_nl {
                &working[..last.start]
            } else {
                working
            }
        }
    }
}

/// Evaluates `cubic-bezier(0.0, 0.0, 0.2, 1.0)` for `t in [0, 1]`.
pub(super) fn ease_out_cubic_bezier(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 || t >= 1.0 {
        return t;
    }
    // Solve x(u) = 3*(1-u)^2*u*0 + 3*(1-u)*u^2*0.2 + u^3 = t via Newton-Raphson.
    let mut u = t;
    for _ in 0..5 {
        let x = 0.6 * (1.0 - u) * u * u + u * u * u;
        let dx = 1.2 * u + 1.2 * u * u;
        if dx.abs() < 1e-6 {
            break;
        }
        u = (u - (x - t) / dx).clamp(0.0, 1.0);
    }
    // y(u) = 3*(1-u)^2*u*0 + 3*(1-u)*u^2*1 + u^3 = 3*u^2 - 2*u^3
    (3.0 * u * u - 2.0 * u * u * u).clamp(0.0, 1.0)
}

/// Converts OKLCH (`l` in 0..1, `c` >= 0, `h_deg` in degrees) to sRGB `Rgba`.
pub(super) fn oklch_to_rgba(l: f32, c: f32, h_deg: f32, alpha: f32) -> Rgba {
    let h = h_deg.to_radians();
    let a = c * h.cos();
    let b = c * h.sin();
    oklab_to_rgba(l, a, b, alpha)
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn rgba_to_oklab(c: Rgba) -> (f32, f32, f32) {
    let r = srgb_to_linear(c.r);
    let g = srgb_to_linear(c.g);
    let b = srgb_to_linear(c.b);

    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();

    (
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    )
}

fn oklab_to_rgba(l: f32, a: f32, b: f32, alpha: f32) -> Rgba {
    let l_ = l + 0.3963377774 * a + 0.2158037573 * b;
    let m_ = l - 0.1055613458 * a - 0.0638541728 * b;
    let s_ = l - 0.0894841775 * a - 1.2914855480 * b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    let r = 4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3;
    let g = -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3;
    let bl = -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3;

    Rgba {
        r: linear_to_srgb(r),
        g: linear_to_srgb(g),
        b: linear_to_srgb(bl),
        a: alpha.clamp(0.0, 1.0),
    }
}

/// Mixes `base` toward `target` by `t in [0, 1]` in OKLab color space.
pub(super) fn mix_oklab(base: Rgba, target: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    let (l1, a1, b1) = rgba_to_oklab(base);
    let (l2, a2, b2) = rgba_to_oklab(target);
    oklab_to_rgba(
        l1 + (l2 - l1) * t,
        a1 + (a2 - a1) * t,
        b1 + (b2 - b1) * t,
        base.a + (target.a - base.a) * t,
    )
}

/// Computes the Soft edge color and opacity for a character at `distance` chars behind the front.
pub(super) fn soft_edge_color(base: Rgba, distance: f32, is_dark: bool) -> Rgba {
    let opacity = (distance / SOFT_EDGE_CHARS).clamp(0.0, 1.0);
    let u = (distance / (2.4 * SOFT_EDGE_CHARS)).clamp(0.0, 1.0);
    let hue = 300.0 + SOFT_EDGE_HUE_SPAN * (0.5 - u);
    let target = if is_dark {
        oklch_to_rgba(0.80, 0.15, hue, base.a)
    } else {
        oklch_to_rgba(0.62, 0.21, hue, base.a)
    };
    let mix_ratio = SOFT_EDGE_TINT * (1.0 - u * u);
    let mut mixed = mix_oklab(base, target, mix_ratio);
    mixed.a = base.a * opacity;
    mixed
}

const DECODE_REGULAR: &[char] = &[
    'a', 'c', 'e', 'n', 'o', 'r', 's', 'u', 'v', 'x', 'z', '0', '2', '3', '5', '6', '8', '9', '=',
    '+', '*',
];
const DECODE_NARROW: &[char] = &['i', 'l', '1', '!', ':', ';', '|', '.'];
const DECODE_CJK: &[char] = &[
    '一', '二', '三', '中', '文', '字', '数', '据', '流', '光', '影', '序', '构', '脉', '纹', '度',
];

fn is_narrow_decode_char(c: char) -> bool {
    matches!(
        c,
        'i' | 'j' | 'l' | 'f' | 't' | 'r' | 'I' | '1' | '!' | '.' | ',' | ';' | ':' | '\'' | '"'
            | '|' | '(' | ')' | '[' | ']' | '-'
    )
}

/// Deterministically selects a width-matched substitute glyph for Decode.
pub(super) fn decode_glyph(original: char, char_offset: usize, tick: u64) -> char {
    if original.is_whitespace() {
        return original;
    }
    let mut hash = (char_offset as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ tick.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    hash ^= hash >> 30;
    hash = hash.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    hash ^= hash >> 27;

    let table = if is_cjk(original) {
        DECODE_CJK
    } else if is_narrow_decode_char(original) {
        DECODE_NARROW
    } else {
        DECODE_REGULAR
    };
    table[(hash as usize) % table.len()]
}

pub(super) fn decode_color(distance: f32, is_dark: bool) -> Rgba {
    let t = (distance / DECODE_TAIL_CHARS as f32).clamp(0.0, 1.0);
    let hue = 300.0 + 120.0 * (0.5 - t);
    let alpha = DECODE_STRENGTH * (0.55 + 0.45 * t);
    if is_dark {
        oklch_to_rgba(0.80, 0.15, hue, alpha)
    } else {
        oklch_to_rgba(0.62, 0.21, hue, alpha)
    }
}

/// Builds a `StyledText` for monospace tool args/output with a trailing 7-char
/// Decode overlay. Copies the entire stable prefix in one contiguous memcpy and
/// iterates only the trailing decode window.
#[allow(dead_code)]
pub(super) fn build_decode_styled_text(
    visible: &str,
    front_chars: f32,
    base_style: &TextStyle,
    tick: u64,
    is_dark: bool,
) -> StyledText {
    let total_chars = if visible.is_ascii() {
        visible.len()
    } else {
        visible.as_bytes().iter().filter(|&&b| (b & 0xC0) != 0x80).count()
    };
    build_decode_styled_text_known_chars(visible, total_chars, front_chars, base_style, tick, is_dark)
}

pub(super) fn build_decode_styled_text_known_chars(
    visible: &str,
    total_chars: usize,
    front_chars: f32,
    base_style: &TextStyle,
    tick: u64,
    is_dark: bool,
) -> StyledText {
    let first_decode_char = (front_chars - DECODE_TAIL_CHARS as f32).floor().max(0.0) as usize;
    if first_decode_char >= total_chars {
        return StyledText::new(SharedString::from(visible.to_owned()))
            .with_runs(vec![base_style.to_run(visible.len())]);
    }

    let tail_chars = total_chars - first_decode_char;
    let split_byte = if visible.is_ascii() {
        first_decode_char
    } else if tail_chars <= total_chars / 2 {
        visible
            .char_indices()
            .rev()
            .nth(tail_chars - 1)
            .map_or(0, |(idx, _)| idx)
    } else {
        visible
            .char_indices()
            .nth(first_decode_char)
            .map_or(visible.len(), |(idx, _)| idx)
    };

    let mut rendered = String::with_capacity(visible.len() + 16);
    let mut runs = Vec::with_capacity(tail_chars.min(16) + 1);
    if split_byte > 0 {
        rendered.push_str(&visible[..split_byte]);
        runs.push(base_style.to_run(split_byte));
    }

    for (offset, ch) in visible[split_byte..].chars().enumerate() {
        let char_ix = first_decode_char + offset;
        let distance = (front_chars - char_ix as f32).max(0.0);
        if distance < DECODE_TAIL_CHARS as f32 && !ch.is_whitespace() {
            let sub = decode_glyph(ch, char_ix, tick);
            rendered.push(sub);
            let mut style = base_style.clone();
            style.color = decode_color(distance, is_dark).into();
            runs.push(style.to_run(sub.len_utf8()));
        } else {
            rendered.push(ch);
            runs.push(base_style.to_run(ch.len_utf8()));
        }
    }
    StyledText::new(SharedString::from(rendered)).with_runs(runs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_step_binds_cjk_with_closing_punctuation() {
        let s = "你好，世界！hello world";
        let (b1, c1) = next_unit_step(s, ReleaseUnit::Word);
        assert_eq!(&s[..b1], "你");
        assert_eq!(c1, 1);

        let s2 = &s[b1..];
        let (b2, c2) = next_unit_step(s2, ReleaseUnit::Word);
        assert_eq!(&s2[..b2], "好，");
        assert_eq!(c2, 2);

        let s3 = &s2[b2..];
        let (b3, _) = next_unit_step(s3, ReleaseUnit::Word);
        assert_eq!(&s3[..b3], "世");

        let s4 = &s3[b3..];
        let (b4, c4) = next_unit_step(s4, ReleaseUnit::Word);
        assert_eq!(&s4[..b4], "界！");
        assert_eq!(c4, 2);

        let s5 = &s4[b4..];
        let (b5, _) = next_unit_step(s5, ReleaseUnit::Word);
        assert_eq!(&s5[..b5], "hello ");
    }

    #[test]
    fn pacer_smooths_burst_and_finishes_within_flush_window() {
        let mut pacer = StreamPacer::new(ReleaseUnit::Letter, 0.0);
        let text = "a".repeat(200);
        pacer.sync_source(&text, true);

        // One 16ms frame should NOT dump all 200 chars at once.
        assert!(pacer.advance(0.016, false));
        assert!(pacer.visible_text().len() < 40);

        // End stream and advance ~0.5s in 16ms steps: must settle cleanly.
        pacer.sync_source(&text, false);
        let mut active = true;
        for _ in 0..40 {
            active = pacer.advance(0.016, false);
            if !active {
                break;
            }
        }
        assert!(!active);
        assert_eq!(pacer.visible_text(), text);
        assert!(pacer.is_settled());
    }

    #[test]
    fn unclosed_markdown_closes_inline_and_fences() {
        assert_eq!(close_streaming_markdown("hello **wor"), "hello **wor**");
        assert_eq!(close_streaming_markdown("hello **"), "hello ");
        assert_eq!(close_streaming_markdown("use `foo"), "use `foo`");
        assert_eq!(close_streaming_markdown("use `"), "use ");
        // Open code fences stay unclosed so incremental append_open_fence stays active.
        assert_eq!(
            close_streaming_markdown("```rust\nlet x = 1;"),
            "```rust\nlet x = 1;"
        );
        assert_eq!(close_streaming_markdown("intro\n```rust"), "intro");
        // Half-typed closing fence is hidden so it doesn't flash as a code line.
        assert_eq!(
            close_streaming_markdown("```rust\nlet x = 1;\n``"),
            "```rust\nlet x = 1;\n"
        );
    }

    #[test]
    fn streaming_markdown_hides_unclosed_math_and_keeps_closed_math() {
        // Unclosed display math ($$ and \[) is hidden until its closing delimiter arrives.
        assert_eq!(close_streaming_markdown("Formula:\n$$\na + b"), "Formula:");
        assert_eq!(close_streaming_markdown("Formula:\n$$\na + b\n$"), "Formula:");
        assert_eq!(
            close_streaming_markdown("Formula:\n$$\na + b\n$$"),
            "Formula:\n$$\na + b\n$$"
        );
        assert_eq!(close_streaming_markdown("Formula:\n\\[\nx^2"), "Formula:");
        assert_eq!(
            close_streaming_markdown("Formula:\n\\[\nx^2\n\\]"),
            "Formula:\n\\[\nx^2\n\\]"
        );

        // Unclosed inline math ($ and \() is hidden; closed math with `*` doesn't trigger italic.
        assert_eq!(close_streaming_markdown("Let $a * b"), "Let ");
        assert_eq!(close_streaming_markdown("Let $a * b$ be"), "Let $a * b$ be");
        assert_eq!(close_streaming_markdown("Let \\(x + y"), "Let ");
        assert_eq!(close_streaming_markdown("Let \\(x * y\\) ok"), "Let \\(x * y\\) ok");
        // Dangling trailing `\` before `[` or `(` is hidden.
        assert_eq!(close_streaming_markdown("Let \\"), "Let ");

        // Currency `$50 per` is not treated as unclosed math.
        assert_eq!(
            close_streaming_markdown("Costs $50 per month"),
            "Costs $50 per month"
        );

        // `$$` inside a closed code block does not open math.
        assert_eq!(
            close_streaming_markdown("```\n$$\n```\nnext"),
            "```\n$$\n```\nnext"
        );
    }

    #[test]
    fn streaming_markdown_releases_each_formula_when_its_delimiter_arrives() {
        assert_eq!(close_streaming_markdown("Before $x^2"), "Before ");
        assert_eq!(
            close_streaming_markdown("Before $x^2$ after"),
            "Before $x^2$ after"
        );
        assert_eq!(close_streaming_markdown("Before $$\nx^2"), "Before ");
        assert_eq!(
            close_streaming_markdown("Before $$\nx^2\n$$\nafter"),
            "Before $$\nx^2\n$$\nafter"
        );
        assert_eq!(
            close_streaming_markdown("Costs $50 per month"),
            "Costs $50 per month"
        );
    }

    #[test]
    fn streaming_markdown_handles_multibyte_utf8_inside_math() {
        let sample = concat!(
            "联合密度为\n\n$$\n",
            "f_{X,Y}(x,y)=\n",
            "\\begin{cases}\n",
            "\\dfrac14,& |x|<1,\\ |y|<1,\\\\[4pt]\n",
            "0,&\\text{其他}.\n",
            "\\end{cases}\n",
            "$$\n\n",
            "行内 $x \\text{ 且 } y$ 与 \\(中文\\) 及 \\[\\text{分段}\\] 完成。"
        );

        // Every UTF-8 prefix must close without panicking on non-ASCII bytes inside math.
        for (idx, ch) in sample.char_indices() {
            let prefix = &sample[..idx + ch.len_utf8()];
            let _ = close_streaming_markdown(prefix);
        }
        assert_eq!(close_streaming_markdown(sample), sample);
        assert_eq!(
            close_streaming_markdown("联合密度为\n\n$$\n0,&\\text{其他}"),
            "联合密度为"
        );

        // Drive the real word-stepping pacer + StreamingMath projection to settlement.
        let mut pacer = StreamPacer::new(ReleaseUnit::Word, 0.0);
        pacer.sync_source(sample, true);
        for _ in 0..400 {
            let _ = pacer.normalized_markdown();
            if !pacer.advance(0.016, false) {
                break;
            }
        }
        pacer.sync_source(sample, false);
        while pacer.advance(0.016, false) {
            let _ = pacer.normalized_markdown();
        }
        let final_md = pacer.normalized_markdown();
        assert!(final_md.contains("\\text{其他}"));
        assert!(final_md.contains("\\text{分段}"));
    }

    #[test]
    fn streaming_markdown_commits_tables_row_by_row_without_header_flash() {
        assert_eq!(close_streaming_markdown("Intro\n\n| A | B"), "Intro");
        // Trailing newline right after header must NOT flash the header as raw text.
        assert_eq!(close_streaming_markdown("Intro\n\n| A | B |\n"), "Intro");
        // Partial separator with fewer columns than header must stay hidden.
        assert_eq!(
            close_streaming_markdown("Intro\n\n| A | B |\n| --- |"),
            "Intro"
        );
        // Separator without trailing newline stays hidden until complete.
        assert_eq!(
            close_streaming_markdown("Intro\n\n| A | B |\n| --- | --- |"),
            "Intro"
        );
        // Complete separator with `\n` releases the table header cleanly.
        let header = "Intro\n\n| A | B |\n| --- | --- |\n";
        assert_eq!(close_streaming_markdown(header), header);
        // Partial body row stays hidden (exact same output as `header`).
        assert_eq!(
            close_streaming_markdown("Intro\n\n| A | B |\n| --- | --- |\n| 1 | 2"),
            header
        );
        // Completed body row commits all at once.
        let row1 = "Intro\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n";
        assert_eq!(close_streaming_markdown(row1), row1);
        // Next partial row stays hidden.
        assert_eq!(
            close_streaming_markdown("Intro\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n| 3"),
            row1
        );
    }

    #[test]
    fn streaming_markdown_ignores_unordered_list_bullets_for_italic() {
        assert_eq!(close_streaming_markdown("* first item"), "* first item");
        assert_eq!(
            close_streaming_markdown("* first\n* second"),
            "* first\n* second"
        );
        assert_eq!(close_streaming_markdown("***\ntext"), "***\ntext");
    }

    #[test]
    fn pacer_normalized_markdown_reuses_cached_projection() {
        let mut pacer = StreamPacer::new(ReleaseUnit::Letter, 0.0);
        pacer.sync_source("Intro\n\n| A | B |\n| --- | --- |\n| 1 | 2", true);
        // Reveal through header + separator + partial row; repeated calls share the exact SharedString.
        for _ in 0..40 {
            pacer.advance(0.016, false);
        }
        let first = pacer.normalized_markdown();
        let second = pacer.normalized_markdown();
        assert_eq!(first, second);
        assert_eq!(first.as_ptr(), second.as_ptr());
    }

    #[test]
    fn streaming_math_discards_a_retracted_paragraph_at_the_checkpoint() {
        let prefix = "推导 \\(x\\)\n\n";
        let mut math = markdown_editor::StreamingMath::from(format!("{prefix}旧段落"));
        assert!(math.normalized().ends_with("旧段落"));
        math.update(prefix);
        assert_eq!(math.normalized().as_ref(), markdown_editor::normalize_math(prefix));
    }

    #[test]
    fn pacer_checkpoint_matches_full_close_and_normalize_on_every_prefix() {
        let doc = concat!(
            "## 推导\n\n",
            "引入 `alpha` 和行内公式 \\(x^2 + 1\\)。\n\n",
            "```\n$$not math$$\n```\n\n",
            "| 列A | 列B |\n| --- | --- |\n| 1 | 2 |\n\n",
            "$$\n\\sum_{i=1}^n i = \\frac{n(n+1)}{2}\n$$\n\n",
            "最终给出 **流式粗体结论与行内 $a+b$ 校验** 结束。\n",
        );
        let mut pacer = StreamPacer::new(ReleaseUnit::Letter, 0.0);
        for (idx, ch) in doc.char_indices() {
            let cut = idx + ch.len_utf8();
            pacer.sync_source(&doc[..cut], true);
            while pacer.visible_text().len() < cut && pacer.advance(0.05, false) {}
            assert_eq!(pacer.visible_text().len(), cut);
            let actual = pacer.normalized_markdown();
            let expected_closed = close_streaming_markdown(&doc[..cut]);
            let expected = if expected_closed.is_empty() {
                String::new()
            } else {
                markdown_editor::normalize_math(expected_closed.as_ref())
            };
            assert_eq!(actual.as_ref(), expected.as_str(), "mismatch at byte {cut}");
        }

        // Also verify `StreamingMath::push_str` and `StreamingMath::update` directly across
        // callouts, display math, fenced code, and synthetic bold tails.
        let direct_doc = concat!(
            "# 推导\n\n",
            "引入 `alpha` 和行内公式 \\(x^2 + y^2 = 1\\)。\n\n",
            "\\[\n\\mathcal{L}(x, \\lambda) = f(x) + \\lambda g(x)\n\\]\n\n",
            "```tex\n\\[literal code\\]\n```\n\n",
            "> [!NOTE]\n> $$a + b$$\n> 注释完成。\n\n",
            "最后一段包含 **正在流式输出的粗体中文和公式 \\(z = 0\\)** 与结尾。\n",
        );
        let mut sm = markdown_editor::StreamingMath::default();
        let mut prev = 0;
        for (idx, ch) in direct_doc.char_indices() {
            let next = idx + ch.len_utf8();
            sm.push_str(&direct_doc[prev..next]);
            prev = next;
            assert_eq!(
                sm.normalized().as_ref(),
                markdown_editor::normalize_math(&direct_doc[..next]).as_str(),
                "StreamingMath push_str mismatch at byte {next}"
            );
        }
        let bold_start = direct_doc.rfind("**正在").unwrap();
        let bold_end = direct_doc.rfind("** 与结尾").unwrap();
        let mut sm2 = markdown_editor::StreamingMath::from(direct_doc[..bold_start + 2].to_owned());
        let _ = sm2.normalized();
        for (rel, ch) in direct_doc[bold_start + 2..bold_end].char_indices() {
            let end = bold_start + 2 + rel + ch.len_utf8();
            let synthetic = format!("{}**", &direct_doc[..end]);
            sm2.update(&synthetic);
            assert_eq!(
                sm2.normalized().as_ref(),
                markdown_editor::normalize_math(&synthetic).as_str(),
                "StreamingMath update mismatch at byte {end}"
            );
        }
        sm2.update(direct_doc);
        assert_eq!(
            sm2.normalized().as_ref(),
            markdown_editor::normalize_math(direct_doc).as_str()
        );
    }

    #[test]
    fn decode_matches_width_class() {
        let narrow = decode_glyph('i', 3, 1);
        assert!(DECODE_NARROW.contains(&narrow));
        let regular = decode_glyph('m', 3, 1);
        assert!(DECODE_REGULAR.contains(&regular));
        let cjk = decode_glyph('汉', 3, 1);
        assert!(DECODE_CJK.contains(&cjk));

        // Verify tail-only decode builder handles mixed UTF-8 + ASCII safely.
        let sample = format!("{}尾部中文测试abc123", "日志行 prefix line\n".repeat(40));
        let total_chars = sample.chars().count();
        let style = TextStyle::default();
        let _ = build_decode_styled_text(&sample, total_chars as f32 - 2.0, &style, 7, false);
        let _ = build_decode_styled_text_known_chars(
            &sample,
            total_chars,
            total_chars as f32 - 2.0,
            &style,
            7,
            true,
        );
    }
}
