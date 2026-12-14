//! AI streaming presentation primitives: adaptive pacer, unit stepping,
//! progressive unclosed-Markdown closure, OKLab/OKLCH color helpers, and
//! deterministic Decode substitute selection.

use gpui_kit::{Rgba, SharedString, StyledText, TextStyle};
use std::borrow::Cow;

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

/// Progressively closes unclosed Markdown inline/fence constructs and trims
/// half-typed trailing markers so streamed text renders cleanly without
/// flashing raw syntax characters.
pub(super) fn close_streaming_markdown(input: &str) -> Cow<'_, str> {
    if input.is_empty() {
        return Cow::Borrowed(input);
    }

    // 1. Track fenced code blocks line-by-line.
    let mut in_fence: Option<(char, usize)> = None;
    let mut fence_header_start: Option<usize> = None;
    let mut fence_has_body_line = false;
    let mut line_start = 0usize;

    for raw_line in input.split_inclusive('\n') {
        let trimmed = raw_line.trim_start_matches(' ');
        let has_newline = raw_line.ends_with('\n');
        let line_no_nl = raw_line.trim_end_matches(['\r', '\n']);

        if let Some((fence_ch, fence_len)) = in_fence {
            let close_trimmed = line_no_nl.trim_start_matches(' ');
            let count = close_trimmed.chars().take_while(|&c| c == fence_ch).count();
            if count >= fence_len && close_trimmed[count * fence_ch.len_utf8()..].trim().is_empty()
            {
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
            return Cow::Owned(input[..cut].trim_end_matches('\n').to_owned());
        }
        let mut out = String::with_capacity(input.len() + fence_len + 2);
        out.push_str(input);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        for _ in 0..fence_len {
            out.push(fence_ch);
        }
        return Cow::Owned(out);
    }

    // 2. Hide a half-typed Markdown table header row before its separator arrives.
    let mut working = input;
    if let Some(last_nl) = working.rfind('\n') {
        let last_line = working[last_nl + 1..].trim_start();
        let prev_block = &working[..last_nl];
        let prev_line = prev_block
            .rsplit('\n')
            .next()
            .unwrap_or("")
            .trim_start();
        if last_line.starts_with('|') && !prev_line.starts_with('|') && !is_table_separator(last_line)
        {
            working = &working[..last_nl];
        } else if is_partial_table_separator(last_line) && prev_line.starts_with('|') {
            // Wait until the separator line has at least one complete column delimiter.
            if let Some(prev_nl) = prev_block.rfind('\n') {
                working = &working[..prev_nl];
            } else {
                working = "";
            }
        }
    } else if working.trim_start().starts_with('|') {
        working = "";
    }

    // 3. Inline code / bold / italic closure on the trailing paragraph.
    let para_start = working.rfind("\n\n").map(|i| i + 2).unwrap_or(0);
    let tail = &working[para_start..];
    let mut in_code = false;
    let mut code_open_pos = 0usize;
    let mut bold_open_pos: Option<usize> = None;
    let mut italic_open_pos: Option<usize> = None;

    let bytes = tail.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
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
            i += 1;
            continue;
        }
        if in_code {
            i += 1;
            continue;
        }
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
        if working.len() == input.len() {
            return Cow::Borrowed(input);
        }
        return Cow::Owned(working.to_owned());
    }

    let mut out = working.to_owned();
    if in_code {
        let abs_open = para_start + code_open_pos;
        if abs_open + 1 == out.len() {
            out.truncate(abs_open);
        } else {
            out.push('`');
        }
        return Cow::Owned(out);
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

    Cow::Owned(out)
}

fn is_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.contains('-')
        && trimmed
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn is_partial_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty()
        && trimmed.starts_with('|')
        && !is_table_separator(trimmed)
        && trimmed
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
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
/// Decode overlay. Characters past the 7-char tail collapse into one `TextRun`.
pub(super) fn build_decode_styled_text(
    visible: &str,
    front_chars: f32,
    base_style: &TextStyle,
    tick: u64,
    is_dark: bool,
) -> StyledText {
    let total_chars = visible.chars().count();
    let first_decode_char = (front_chars - DECODE_TAIL_CHARS as f32).floor().max(0.0) as usize;
    if first_decode_char >= total_chars {
        return StyledText::new(SharedString::from(visible.to_owned()))
            .with_runs(vec![base_style.to_run(visible.len())]);
    }

    let mut rendered = String::with_capacity(visible.len() + 16);
    let mut runs = Vec::with_capacity((total_chars - first_decode_char).min(16) + 1);
    let mut stable_bytes = 0usize;

    for (char_ix, ch) in visible.chars().enumerate() {
        if char_ix < first_decode_char {
            rendered.push(ch);
            stable_bytes += ch.len_utf8();
            continue;
        }
        if stable_bytes > 0 {
            runs.push(base_style.to_run(stable_bytes));
            stable_bytes = 0;
        }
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
    if stable_bytes > 0 {
        runs.push(base_style.to_run(stable_bytes));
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
        assert_eq!(close_streaming_markdown("```rust\nlet x = 1;"), "```rust\nlet x = 1;\n```");
        assert_eq!(close_streaming_markdown("intro\n```rust"), "intro");
    }

    #[test]
    fn decode_matches_width_class() {
        let narrow = decode_glyph('i', 3, 1);
        assert!(DECODE_NARROW.contains(&narrow));
        let regular = decode_glyph('m', 3, 1);
        assert!(DECODE_REGULAR.contains(&regular));
        let cjk = decode_glyph('汉', 3, 1);
        assert!(DECODE_CJK.contains(&cjk));
    }
}
