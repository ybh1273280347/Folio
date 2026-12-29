//! Structured PDF page layout analysis inspired by `textglide`:
//! - Background watermark and marginal vertical stamp classification
//! - Recursive XY-Cut column discovery (with multi-span spanning-band detection)
//! - Baseline-first line clustering with deferred tall math delimiters and operator limits
//! - Paragraph segmentation and column-sticky geometric caret hit-testing
//!
//! All coordinates are normalized `0.0..=1.0` in top-left-origin page space (`NormRect`).

use std::collections::{HashMap, HashSet};

use super::text::{NormPoint, NormRect};

#[inline]
pub(crate) fn overlap_1d(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}

#[inline]
pub(crate) fn overlap_len(a: f32, len_a: f32, b: f32, len_b: f32) -> f32 {
    overlap_1d(a, a + len_a, b, b + len_b)
}

#[inline]
pub(crate) fn is_valid_rect(r: NormRect) -> bool {
    r.x.is_finite()
        && r.y.is_finite()
        && r.w.is_finite()
        && r.h.is_finite()
        && r.w > 0.0
        && r.h > 0.0
}

#[inline]
pub(crate) fn union_rect(a: NormRect, b: NormRect) -> NormRect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = a.right().max(b.right());
    let bottom = a.bottom().max(b.bottom());
    NormRect {
        x,
        y,
        w: (right - x).max(0.0),
        h: (bottom - y).max(0.0),
    }
}

pub(crate) fn union_rects<'a>(rects: impl IntoIterator<Item = NormRect>) -> NormRect {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for r in rects {
        if r.x < min_x {
            min_x = r.x;
        }
        if r.y < min_y {
            min_y = r.y;
        }
        let rx = r.right();
        let by = r.bottom();
        if rx > max_x {
            max_x = rx;
        }
        if by > max_y {
            max_y = by;
        }
    }
    if !min_x.is_finite() {
        return NormRect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        };
    }
    NormRect {
        x: min_x,
        y: min_y,
        w: (max_x - min_x).max(0.0),
        h: (max_y - min_y).max(0.0),
    }
}

#[inline]
pub(crate) fn box_axis_delta(rect: NormRect, p: NormPoint) -> (f32, f32) {
    let dx = (rect.x - p.x).max(p.x - rect.right()).max(0.0);
    let dy = (rect.y - p.y).max(p.y - rect.bottom()).max(0.0);
    (dx, dy)
}

/// Spatial Y-bucket grid for O(local) obstacle checks across highlight grouping,
/// vector ink hugging, and silhouette bridge validation.
pub(crate) struct ObstacleGrid {
    buckets: HashMap<i32, Vec<NormRect>>,
    bucket_size: f32,
}

impl ObstacleGrid {
    pub(crate) fn pixels(rects: &[NormRect], w: f32, h: f32, bucket: f32) -> Self {
        let pixels: Vec<_> = rects.iter().map(|r| NormRect {
            x: r.x * w, y: r.y * h, w: r.w * w, h: r.h * h,
        }).collect();
        Self::new(&pixels, bucket)
    }

    pub(crate) fn new(obstacles: &[NormRect], bucket_size: f32) -> Self {
        let bucket_size = bucket_size.max(1e-4);
        let mut buckets: HashMap<i32, Vec<NormRect>> = HashMap::new();
        for &o in obstacles {
            if !is_valid_rect(o) {
                continue;
            }
            let b0 = (o.y / bucket_size).floor() as i32;
            let b1 = (o.bottom() / bucket_size).floor() as i32;
            for b in b0..=b1 {
                buckets.entry(b).or_default().push(o);
            }
        }
        Self {
            buckets,
            bucket_size,
        }
    }

    /// True if `r` overlaps zero obstacles beyond `tol` on both axes.
    pub(crate) fn is_clear(&self, r: NormRect, tol: f32) -> bool {
        self.is_clear_xy(r, tol, tol)
    }

    pub(crate) fn is_clear_xy(&self, r: NormRect, tx: f32, ty: f32) -> bool {
        if self.buckets.is_empty() {
            return true;
        }
        let b0 = (r.y / self.bucket_size).floor() as i32;
        let b1 = (r.bottom() / self.bucket_size).floor() as i32;
        for b in b0..=b1 {
            let Some(list) = self.buckets.get(&b) else {
                continue;
            };
            for &o in list {
                if overlap_len(r.x, r.w, o.x, o.w) > tx && overlap_len(r.y, r.h, o.y, o.h) > ty {
                    return false;
                }
            }
        }
        true
    }
}

/// Raw glyph or text run emitted by PDF interpretation before layout analysis.
#[derive(Clone, Debug)]
pub(crate) struct RawRun {
    pub(crate) text: String,
    pub(crate) rect: NormRect,
    /// Baseline rotation angle in degrees `[0, 360)`.
    pub(crate) angle: f32,
    /// True if an explicit whitespace glyph immediately preceded this run in PDF order.
    pub(crate) explicit_space_before: bool,
    pub(crate) rtl: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BracketSide {
    Open,
    Close,
}

/// Positioned glyph/run assigned to its visual reading-order column, paragraph, and line.
#[derive(Clone, Debug)]
pub(crate) struct LayoutRun {
    pub(crate) run_index: usize,
    pub(crate) text: String,
    pub(crate) rect: NormRect,
    pub(crate) vertical: bool,
    pub(crate) is_background: bool,
    pub(crate) hanging: bool,
    pub(crate) space_before: bool,
    pub(crate) block_id: usize,
    pub(crate) paragraph_id: usize,
    pub(crate) line_id: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct LogicalLine {
    pub(crate) paragraph_id: usize,
    pub(crate) vertical: bool,
    pub(crate) rect: NormRect,
    pub(crate) run_indices: Vec<usize>,
    pub(crate) has_tall_math: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct LayoutBlock {
    pub(crate) block_id: usize,
    pub(crate) rect: NormRect,
    pub(crate) line_ids: Vec<usize>,
    pub(crate) run_indices: Vec<usize>,
    pub(crate) is_background: bool,
}

/// Normalized Y intervals, in reading order within each band.
#[derive(Clone, Debug)]
pub(crate) struct Bands(Vec<Vec<usize>>);

impl Bands {
    fn bucket(y: f32) -> usize {
        ((y * 64.) as usize).min(63)
    }

    fn new(rects: impl Iterator<Item = NormRect>, pad: f32) -> Self {
        let mut bands = vec![Vec::new(); 64];
        for (id, r) in rects.enumerate() {
            for band in &mut bands[Self::bucket(r.y - pad)..=Self::bucket(r.bottom() + pad)] {
                band.push(id);
            }
        }
        Self(bands)
    }

    pub(crate) fn at(&self, y: f32) -> &[usize] {
        &self.0[Self::bucket(y)]
    }

    pub(crate) fn between(&self, top: f32, bottom: f32) -> impl Iterator<Item = usize> + '_ {
        self.0[Self::bucket(top)..=Self::bucket(bottom)].iter().flatten().copied()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PageLayout {
    pub(crate) run_bands: Bands,
    pub(crate) ink_bands: Bands,
    line_bands: Bands,
    pub(crate) runs: Vec<LayoutRun>,
    pub(crate) lines: Vec<LogicalLine>,
    pub(crate) blocks: Vec<LayoutBlock>,
    pub(crate) median_em: f32,
    /// Compact vector paths collected from the PDF content stream (brackets, radicals, bars).
    pub(crate) vector_ink: Vec<NormRect>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ResolvedCaret {
    pub(crate) run_index: usize,
    pub(crate) block_id: usize,
    pub(crate) line_id: usize,
}

#[derive(Clone)]
struct InternalRun {
    id: usize,
    text: String,
    rect: NormRect,
    angle: f32,
    vertical: bool,
    rotated: bool,
    is_background: bool,
    hanging: bool,
    bracket: Option<BracketSide>,
    explicit_space_before: bool,
    rtl: bool,
    rows: Option<Vec<Vec<InternalRun>>>,
    axis: Option<f32>,
}

fn median(values: &[f32], fallback: f32) -> f32 {
    if values.is_empty() {
        return fallback;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    sorted[sorted.len() / 2]
}

fn is_single_math_delim(text: &str) -> bool {
    !text.is_empty()
        && text.chars().all(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '(' | ')'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '|'
                        | '⟨'
                        | '⟩'
                        | '∫'
                        | '∑'
                        | '∏'
                        | '√'
                        | '⌈'
                        | '⌉'
                        | '⌊'
                        | '⌋'
                )
        })
}

fn bracket_side(text: &str) -> Option<BracketSide> {
    let trimmed = text.trim();
    if trimmed.chars().count() != 1 {
        return None;
    }
    match trimmed.chars().next()? {
        '(' | '[' | '{' | '⟨' | '⌈' | '⌊' => Some(BracketSide::Open),
        ')' | ']' | '}' | '⟩' | '⌉' | '⌋' => Some(BracketSide::Close),
        _ => None,
    }
}

fn is_limit_operator(text: &str) -> bool {
    let trimmed = text.trim();
    let Some(c) = trimmed.chars().next() else {
        return false;
    };
    trimmed.chars().count() == 1
        && matches!(
            c,
            '∑' | '∏' | '∐' | '⋂' | '⋃' | '⋀' | '⋁' | '⨄' | '⨆' | '⨀' | '⨁' | '⨂'
        )
}

fn is_sentence_end(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | ':' | '"' | '\'' | ')' | ']' | '。' | '！' | '？')
}

fn is_break_punct(c: char) -> bool {
    matches!(c, ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}')
}

/// Detect genuine background watermarks without falsely flagging chapter headings,
/// rotated diagram labels, or tall math delimiters.
fn classify_background_runs(runs: &mut [InternalRun], median_em: f32) {
    let normal_horizontal: Vec<NormRect> = runs
        .iter()
        .filter(|r| !r.vertical && !r.rotated)
        .map(|r| r.rect)
        .collect();
    let vertical_count = runs.iter().filter(|r| r.vertical && !r.rotated).count();
    let is_vertical_body_page = (vertical_count as f32) > (normal_horizontal.len() as f32) * 1.5;
    let body_box = (!normal_horizontal.is_empty()).then(|| union_rects(normal_horizontal.iter().copied()));

    // Normal body-height horizontal rects for giant watermark overlap checks.
    let body_lines: Vec<NormRect> = runs
        .iter()
        .filter(|r| !r.vertical && !r.rotated && r.rect.h <= median_em * 2.0)
        .map(|r| r.rect)
        .collect();

    for run in runs.iter_mut() {
        if is_single_math_delim(&run.text) {
            run.is_background = false;
            continue;
        }

        let max_dim = run.rect.w.max(run.rect.h);
        let em = if run.vertical { run.rect.w } else { run.rect.h };

        // 1. Large diagonal watermark (e.g. tilted "CONFIDENTIAL" behind body prose).
        if run.rotated && (max_dim > 0.34 || em > median_em * 3.5) {
            let overlaps_body = normal_horizontal
                .iter()
                .filter(|other| {
                    overlap_1d(run.rect.x, run.rect.right(), other.x, other.right()) > 0.0
                        && overlap_1d(run.rect.y, run.rect.bottom(), other.y, other.bottom()) > 0.0
                })
                .count();
            if max_dim > 0.42 || overlaps_body >= 2 {
                run.is_background = true;
                continue;
            }
        }

        // 2. Giant horizontal watermark sitting directly behind multiple normal body runs.
        if !run.vertical && !run.rotated && em > median_em * 3.8 && run.text.trim().chars().count() <= 24 {
            let overlaps_body = body_lines
                .iter()
                .filter(|other| {
                    overlap_1d(run.rect.x, run.rect.right(), other.x, other.right()) > other.w * 0.2
                        && overlap_1d(run.rect.y, run.rect.bottom(), other.y, other.bottom())
                            > other.h * 0.3
                })
                .count();
            if overlaps_body >= 2 {
                run.is_background = true;
                continue;
            }
        }

        // 3. Narrow marginal stamp outside horizontal body extent (e.g. arXiv left-margin stamp).
        if !is_vertical_body_page
            && run.vertical
            && let Some(bb) = body_box
            && (run.rect.right() < bb.x - median_em * 0.5 || run.rect.x > bb.right() + median_em * 0.5)
        {
            run.is_background = true;
            continue;
        }

        run.is_background = false;
    }
}

fn find_horizontal_cut(runs: &[InternalRun], median_em: f32) -> Option<f32> {
    if runs.len() < 2 {
        return None;
    }
    let mut intervals: Vec<(f32, f32)> = runs.iter().map(|r| (r.rect.y, r.rect.bottom())).collect();
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut merged: Vec<(f32, f32)> = Vec::new();
    for (s, e) in intervals {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }
    if merged.len() < 2 {
        return None;
    }

    let min_gap = (median_em * 1.45).max(0.014);
    let mut best_cut = None;
    let mut best_gap = min_gap;
    for pair in merged.windows(2) {
        let gap = pair[1].0 - pair[0].1;
        if gap > best_gap {
            best_gap = gap;
            best_cut = Some((pair[0].1 + pair[1].0) * 0.5);
        }
    }
    best_cut
}

fn find_column_cut(runs: &[InternalRun], median_em: f32) -> Option<f32> {
    if runs.len() < 6 {
        return None;
    }
    let bounds = union_rects(runs.iter().map(|r| r.rect));
    if bounds.h < median_em * 3.8 || bounds.w < 0.42 {
        return None;
    }

    let mut intervals: Vec<(f32, f32)> = runs.iter().map(|r| (r.rect.x, r.rect.right())).collect();
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut merged: Vec<(f32, f32)> = Vec::new();
    for (s, e) in intervals {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }
    if merged.len() < 2 {
        return None;
    }

    let min_gutter = (median_em * 1.35).max(0.016);
    let mut best_cut = None;
    let mut best_score = 0.0_f32;

    for pair in merged.windows(2) {
        let gutter_left = pair[0].1;
        let gutter_right = pair[1].0;
        let gap = gutter_right - gutter_left;
        if gap < min_gutter {
            continue;
        }
        let cut_x = (gutter_left + gutter_right) * 0.5;
        let mut left_count = 0usize;
        let mut right_count = 0usize;
        let mut left_box: Option<NormRect> = None;
        let mut right_box: Option<NormRect> = None;

        for r in runs {
            if r.rect.right() <= cut_x {
                left_count += 1;
                left_box = Some(left_box.map_or(r.rect, |b| union_rect(b, r.rect)));
            } else if r.rect.x >= cut_x {
                right_count += 1;
                right_box = Some(right_box.map_or(r.rect, |b| union_rect(b, r.rect)));
            }
        }
        if left_count < 3 || right_count < 3 {
            continue;
        }
        let (Some(lb), Some(rb)) = (left_box, right_box) else {
            continue;
        };
        if lb.w < 0.16 || rb.w < 0.16 {
            continue;
        }
        if lb.h < median_em * 2.5 || rb.h < median_em * 2.5 {
            continue;
        }
        let y_overlap = overlap_1d(lb.y, lb.bottom(), rb.y, rb.bottom());
        if y_overlap < median_em * 2.0 {
            continue;
        }
        let balance = lb.w.min(rb.w) / lb.w.max(rb.w);
        let score = gap * (0.5 + balance);
        if score > best_score {
            best_score = score;
            best_cut = Some(cut_x);
        }
    }

    best_cut
}

struct ProvisionalLine {
    box_rect: NormRect,
    indices: Vec<usize>,
}

fn build_provisional_lines(runs: &[InternalRun], median_em: f32) -> Vec<ProvisionalLine> {
    let mut order: Vec<usize> = (0..runs.len()).collect();
    order.sort_by(|&a, &b| {
        runs[a]
            .rect
            .y
            .total_cmp(&runs[b].rect.y)
            .then_with(|| runs[a].rect.x.total_cmp(&runs[b].rect.x))
    });

    struct LineAcc {
        y0: f32,
        y1: f32,
        indices: Vec<usize>,
    }

    let mut lines: Vec<LineAcc> = Vec::new();
    for idx in order {
        let r = runs[idx].rect;
        let y0 = r.y;
        let y1 = r.bottom();
        let mid = (y0 + y1) * 0.5;
        let mut matched: Option<usize> = None;
        for i in (0..lines.len()).rev() {
            let l = &lines[i];
            if y0 > l.y1 + median_em * 0.5 {
                break;
            }
            let ov = overlap_1d(l.y0, l.y1, y0, y1);
            let min_h = (y1 - y0).min(l.y1 - l.y0);
            if ov >= min_h * 0.45 || (mid - (l.y0 + l.y1) * 0.5).abs() <= median_em * 0.35 {
                matched = Some(i);
                break;
            }
        }
        if let Some(mi) = matched {
            let l = &mut lines[mi];
            l.indices.push(idx);
            if y1 - y0 <= median_em * 2.0 {
                l.y0 = l.y0.min(y0);
                l.y1 = l.y1.max(y1);
            }
        } else {
            lines.push(LineAcc {
                y0,
                y1,
                indices: vec![idx],
            });
        }
    }

    lines
        .into_iter()
        .map(|l| {
            let box_rect = union_rects(l.indices.iter().map(|&i| runs[i].rect));
            ProvisionalLine {
                box_rect,
                indices: l.indices,
            }
        })
        .collect()
}

fn line_spans_across(runs: &[InternalRun], indices: &[usize], cut_x: f32, median_em: f32) -> bool {
    if indices.is_empty() {
        return false;
    }
    let mut sorted: Vec<NormRect> = indices.iter().map(|&i| runs[i].rect).collect();
    sorted.sort_by(|a, b| a.x.total_cmp(&b.x));
    let max_intra_line_gap = (median_em * 1.4).max(0.016);
    let mut cur_left = sorted[0].x;
    let mut cur_right = sorted[0].right();

    for r in &sorted[1..] {
        if r.x - cur_right <= max_intra_line_gap {
            cur_right = cur_right.max(r.right());
        } else {
            if cur_left < cut_x && cur_right > cut_x {
                return true;
            }
            cur_left = r.x;
            cur_right = r.right();
        }
    }
    cur_left < cut_x && cur_right > cut_x
}

/// Recursive XY-Cut with provisional-line spanning-band discovery.
/// Emits blocks in exact visual reading order.
fn xy_cut_partition(runs: Vec<InternalRun>, median_em: f32, depth: usize) -> Vec<Vec<InternalRun>> {
    if runs.len() <= 1 || depth > 8 {
        return if runs.is_empty() { vec![] } else { vec![runs] };
    }

    // 1. Direct column cut when columns run cleanly across the entire region.
    if let Some(cut_x) = find_column_cut(&runs, median_em) {
        let mut left = Vec::new();
        let mut right = Vec::new();
        let mut straddles = false;
        for r in &runs {
            if r.rect.right() <= cut_x {
                left.push(r.clone());
            } else if r.rect.x >= cut_x {
                right.push(r.clone());
            } else {
                straddles = true;
                break;
            }
        }
        if !straddles && !left.is_empty() && !right.is_empty() {
            let mut out = xy_cut_partition(left, median_em, depth + 1);
            out.extend(xy_cut_partition(right, median_em, depth + 1));
            return out;
        }
    }

    // 2. Provisional-line spanning discovery for full-width titles, abstracts, figures, footers.
    let region_box = union_rects(runs.iter().map(|r| r.rect));
    let prov_lines = build_provisional_lines(&runs, median_em);
    let approx_center = region_box.x + region_box.w * 0.5;

    let mut non_spanning = Vec::new();
    for pl in &prov_lines {
        if !line_spans_across(&runs, &pl.indices, approx_center, median_em) {
            for &idx in &pl.indices {
                non_spanning.push(runs[idx].clone());
            }
        }
    }

    if let Some(latent_cut) = find_column_cut(&non_spanning, median_em) {
        let mut spanning_boxes: Vec<NormRect> = prov_lines
            .iter()
            .filter(|pl| line_spans_across(&runs, &pl.indices, latent_cut, median_em))
            .map(|pl| pl.box_rect)
            .collect();

        if !spanning_boxes.is_empty() && spanning_boxes.len() < prov_lines.len() {
            spanning_boxes.sort_by(|a, b| a.y.total_cmp(&b.y));
            let mut span_bands: Vec<(f32, f32)> = Vec::new();
            for sb in spanning_boxes {
                if let Some(last) = span_bands.last_mut()
                    && sb.y <= last.1 + median_em * 0.9
                {
                    last.1 = last.1.max(sb.bottom());
                } else {
                    span_bands.push((sb.y, sb.bottom()));
                }
            }

            let mut zones: Vec<Vec<InternalRun>> = Vec::new();
            let mut cursor_y = f32::NEG_INFINITY;
            for (band_top, band_bottom) in span_bands {
                let before: Vec<InternalRun> = runs
                    .iter()
                    .filter(|r| {
                        let cy = r.rect.center_y();
                        cy >= cursor_y && cy < band_top
                    })
                    .cloned()
                    .collect();
                if !before.is_empty() {
                    zones.push(before);
                }
                let inside: Vec<InternalRun> = runs
                    .iter()
                    .filter(|r| {
                        let cy = r.rect.center_y();
                        cy >= band_top && cy <= band_bottom
                    })
                    .cloned()
                    .collect();
                if !inside.is_empty() {
                    zones.push(inside);
                }
                cursor_y = band_bottom + 1e-6;
            }
            let after: Vec<InternalRun> = runs
                .iter()
                .filter(|r| r.rect.center_y() >= cursor_y)
                .cloned()
                .collect();
            if !after.is_empty() {
                zones.push(after);
            }

            if zones.len() > 1 {
                return zones
                    .into_iter()
                    .flat_map(|z| xy_cut_partition(z, median_em, depth + 1))
                    .collect();
            }
        }
    }

    // 3. Fallback horizontal cut for cleanly separated stacked sections.
    if let Some(h_cut) = find_horizontal_cut(&runs, median_em) {
        let mut top = Vec::new();
        let mut bot = Vec::new();
        for r in &runs {
            if r.rect.center_y() < h_cut {
                top.push(r.clone());
            } else {
                bot.push(r.clone());
            }
        }
        if !top.is_empty() && !bot.is_empty() {
            let top_has_col = find_column_cut(&top, median_em).is_some();
            let bot_has_col = find_column_cut(&bot, median_em).is_some();
            if top_has_col || bot_has_col || depth < 2 {
                let mut out = xy_cut_partition(top, median_em, depth + 1);
                out.extend(xy_cut_partition(bot, median_em, depth + 1));
                return out;
            }
        }
    }

    vec![runs]
}

/// Baseline-first line clustering:
/// 1. Cluster normal-sized runs first so tall matrix parentheses/integrals never collapse
///    a multi-row matrix into one line.
/// 2. Attach tall delimiters/operators afterward to the overlapping row with closest centerline.
fn cluster_block_lines(
    block_runs: Vec<InternalRun>,
    median_em: f32,
    vertical: bool,
) -> Vec<Vec<InternalRun>> {
    if block_runs.is_empty() {
        return Vec::new();
    }

    let cross_size = |r: &InternalRun| if vertical { r.rect.w } else { r.rect.h };
    let is_tall = |r: &InternalRun| r.hanging || cross_size(r) > median_em * 2.1;

    let mut normal_runs = Vec::new();
    let mut tall_runs = Vec::new();
    for r in block_runs {
        if is_tall(&r) {
            tall_runs.push(r);
        } else {
            normal_runs.push(r);
        }
    }

    let (mut primary, deferred) = if normal_runs.is_empty() {
        (tall_runs, Vec::new())
    } else {
        (normal_runs, tall_runs)
    };

    primary.sort_by(|a, b| {
        if vertical {
            a.rect
                .x
                .total_cmp(&b.rect.x)
                .then_with(|| a.rect.y.total_cmp(&b.rect.y))
        } else {
            a.rect
                .y
                .total_cmp(&b.rect.y)
                .then_with(|| a.rect.x.total_cmp(&b.rect.x))
        }
    });

    struct LineCluster {
        runs: Vec<InternalRun>,
        cross_start: f32,
        cross_end: f32,
        anchor_height: f32,
    }

    let mut clusters: Vec<LineCluster> = Vec::new();

    for run in primary {
        let c_start = if vertical { run.rect.x } else { run.rect.y };
        let c_end = if vertical {
            run.rect.right()
        } else {
            run.rect.bottom()
        };
        let c_size = (c_end - c_start).max(1e-5);
        let c_mid = (c_start + c_end) * 0.5;

        let mut best_idx: Option<usize> = None;
        let mut best_overlap = 0.0_f32;

        for idx in (0..clusters.len()).rev() {
            let cluster = &clusters[idx];
            if c_start > cluster.cross_end + median_em * 1.2 {
                break;
            }
            let ov = overlap_1d(cluster.cross_start, cluster.cross_end, c_start, c_end);
            let min_size = c_size.min(cluster.cross_end - cluster.cross_start).max(1e-5);
            let ratio = ov / min_size;
            let cluster_mid = (cluster.cross_start + cluster.cross_end) * 0.5;
            let center_delta = (c_mid - cluster_mid).abs();

            let same_line = ratio >= 0.42
                || center_delta <= (median_em * 0.32).max(cluster.anchor_height * 0.35);

            let inline_size = if vertical { run.rect.h } else { run.rect.w };
            let is_small_script = c_size < median_em * 0.85 && inline_size < median_em * 4.5;
            let mut is_attached_script = false;
            if !same_line
                && is_small_script
                && center_delta <= (median_em * 0.85).max(cluster.anchor_height * 0.88)
            {
                let inline_start = if vertical { run.rect.y } else { run.rect.x };
                let inline_end = if vertical {
                    run.rect.bottom()
                } else {
                    run.rect.right()
                };
                is_attached_script = cluster.runs.iter().any(|existing| {
                    let e_start = if vertical {
                        existing.rect.y
                    } else {
                        existing.rect.x
                    };
                    let e_end = if vertical {
                        existing.rect.bottom()
                    } else {
                        existing.rect.right()
                    };
                    (e_start - inline_end)
                        .max(inline_start - e_end)
                        .max(0.0)
                        <= median_em * 0.75
                });
            }

            let score = ov + if same_line { 1.0 } else { 0.0 };
            if (same_line || is_attached_script) && score > best_overlap {
                best_overlap = score;
                best_idx = Some(idx);
            }
        }

        if let Some(idx) = best_idx {
            let cluster = &mut clusters[idx];
            cluster.runs.push(run);
            if c_size <= median_em * 1.8 {
                cluster.cross_start = cluster.cross_start.min(c_start);
                cluster.cross_end = cluster.cross_end.max(c_end);
            }
        } else {
            clusters.push(LineCluster {
                runs: vec![run],
                cross_start: c_start,
                cross_end: c_end,
                anchor_height: c_size.min(median_em * 1.8),
            });
        }
    }

    // Attach deferred tall delimiters/operators to the overlapping row with closest centerline.
    if !deferred.is_empty() {
        let mut centerlines: Vec<f32> = clusters
            .iter()
            .map(|cluster| {
                let full: Vec<f32> = cluster
                    .runs
                    .iter()
                    .filter(|r| cross_size(r) >= median_em * 0.85)
                    .map(|r| (if vertical { r.rect.x } else { r.rect.y }) + cross_size(r) * 0.5)
                    .collect();
                if !full.is_empty() {
                    median(&full, 0.0)
                } else {
                    let all: Vec<f32> = cluster
                        .runs
                        .iter()
                        .map(|r| (if vertical { r.rect.x } else { r.rect.y }) + cross_size(r) * 0.5)
                        .collect();
                    median(&all, 0.0)
                }
            })
            .collect();

        for tall in deferred {
            let c_start = if vertical { tall.rect.x } else { tall.rect.y };
            let c_end = if vertical {
                tall.rect.right()
            } else {
                tall.rect.bottom()
            };
            let c_mid = tall.axis.unwrap_or((c_start + c_end) * 0.5);
            let mut best: Option<usize> = None;
            let mut best_dist = f32::INFINITY;

            for (i, cluster) in clusters.iter().enumerate() {
                if overlap_1d(cluster.cross_start, cluster.cross_end, c_start, c_end) <= 0.0 {
                    continue;
                }
                let dist = (centerlines[i] - c_mid).abs();
                if dist < best_dist {
                    best_dist = dist;
                    best = Some(i);
                }
            }

            if let Some(bi) = best {
                clusters[bi].runs.push(tall);
            } else {
                clusters.push(LineCluster {
                    runs: vec![tall],
                    cross_start: c_start,
                    cross_end: c_end,
                    anchor_height: median_em,
                });
                centerlines.push(c_mid);
            }
        }
    }

    clusters.sort_by(|a, b| a.cross_start.total_cmp(&b.cross_start));
    clusters
        .into_iter()
        .map(|mut cluster| {
            let rtl_majority = cluster.runs.iter().filter(|r| r.rtl).count() * 2 > cluster.runs.len();
            let is_270 = vertical
                && cluster
                    .runs
                    .iter()
                    .filter(|r| ((r.angle / 90.0).round() as i32).rem_euclid(4) == 3)
                    .count()
                    * 2
                    > cluster.runs.len();
            cluster.runs.sort_by(|a, b| {
                if vertical {
                    if is_270 {
                        b.rect
                            .y
                            .total_cmp(&a.rect.y)
                            .then_with(|| a.rect.x.total_cmp(&b.rect.x))
                    } else {
                        a.rect
                            .y
                            .total_cmp(&b.rect.y)
                            .then_with(|| a.rect.x.total_cmp(&b.rect.x))
                    }
                } else if rtl_majority {
                    b.rect
                        .x
                        .total_cmp(&a.rect.x)
                        .then_with(|| a.rect.y.total_cmp(&b.rect.y))
                } else {
                    a.rect
                        .x
                        .total_cmp(&b.rect.x)
                        .then_with(|| a.rect.y.total_cmp(&b.rect.y))
                }
            });
            cluster.runs
        })
        .collect()
}

struct BracketStack {
    rect: NormRect,
    runs: Vec<InternalRun>,
}

fn stack_brackets(runs: &[InternalRun], side: BracketSide, median_em: f32) -> Vec<BracketStack> {
    let mut pieces: Vec<&InternalRun> = runs
        .iter()
        .filter(|r| r.hanging && r.bracket == Some(side))
        .collect();
    pieces.sort_by(|a, b| a.rect.y.total_cmp(&b.rect.y));

    let mut stacks: Vec<BracketStack> = Vec::new();
    for run in pieces {
        let r = run.rect;
        if let Some(below) = stacks.iter_mut().find(|s| {
            (s.rect.x - r.x).abs() < r.w * 0.25 && (r.y - s.rect.bottom()).abs() < median_em * 0.4
        }) {
            below.rect = union_rect(below.rect, r);
            below.runs.push(run.clone());
        } else {
            stacks.push(BracketStack {
                rect: r,
                runs: vec![run.clone()],
            });
        }
    }
    stacks
}

/// Group multi-row fractions/matrices enclosed between two tall brackets into one stand-in run.
fn group_bracketed_rows(runs: Vec<InternalRun>, median_em: f32) -> Vec<InternalRun> {
    let mut closers = stack_brackets(&runs, BracketSide::Close, median_em);
    if closers.is_empty() {
        return runs;
    }
    let mut openers = stack_brackets(&runs, BracketSide::Open, median_em);
    openers.sort_by(|a, b| b.rect.x.total_cmp(&a.rect.x));

    let mut current = runs;
    for open in openers {
        let mut close_idx: Option<usize> = None;
        for (ci, c) in closers.iter().enumerate() {
            if c.rect.x < open.rect.right() - median_em * 0.3 {
                continue;
            }
            if (c.rect.y - open.rect.y).abs() > median_em * 0.3 {
                continue;
            }
            if (c.rect.h - open.rect.h).abs() > median_em * 0.3 {
                continue;
            }
            if close_idx.is_none_or(|prev| c.rect.x < closers[prev].rect.x) {
                close_idx = Some(ci);
            }
        }
        let Some(ci) = close_idx else {
            continue;
        };
        let close = closers.remove(ci);

        let box_rect = union_rect(open.rect, close.rect);
        let mut end_ids: HashSet<usize> = HashSet::new();
        for r in open.runs.iter().chain(close.runs.iter()) {
            end_ids.insert(r.id);
        }
        let inside: Vec<InternalRun> = current
            .iter()
            .filter(|r| {
                let cx = r.rect.x + r.rect.w * 0.5;
                let cy = r.rect.center_y();
                !end_ids.contains(&r.id)
                    && cx > box_rect.x
                    && cx < box_rect.right()
                    && cy > box_rect.y
                    && cy < box_rect.bottom()
            })
            .cloned()
            .collect();

        let rows = cluster_block_lines(inside.clone(), median_em, false);
        if rows.len() < 2 {
            continue;
        }

        let mut member_ids = end_ids;
        for r in &inside {
            member_ids.insert(r.id);
        }
        let group_rect = union_rects(
            open.runs
                .iter()
                .chain(close.runs.iter())
                .chain(inside.iter())
                .map(|r| r.rect),
        );
        let mut all_rows = Vec::with_capacity(rows.len() + 2);
        all_rows.push(open.runs.clone());
        all_rows.extend(rows);
        all_rows.push(close.runs);

        let mut group = open.runs[0].clone();
        group.bracket = None;
        group.rect = group_rect;
        group.rows = Some(all_rows);

        current.retain(|r| !member_ids.contains(&r.id));
        current.push(group);
    }

    current
}

fn limits_beside(
    operator: NormRect,
    below: bool,
    small_ids: &mut HashSet<usize>,
    runs: &[InternalRun],
    median_em: f32,
) -> Vec<InternalRun> {
    let mut limits: Vec<InternalRun> = Vec::new();
    let spread = |a: NormRect, b: NormRect| (a.x - b.right()).max(b.x - a.right());
    let mut edge = operator;

    loop {
        let mut row: Vec<usize> = runs
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                small_ids.contains(&r.id)
                    && spread(r.rect, operator) < 0.0
                    && (if below {
                        r.rect.y - edge.bottom()
                    } else {
                        edge.y - r.rect.bottom()
                    })
                    .abs()
                        < median_em * 0.45
            })
            .map(|(i, _)| i)
            .collect();
        if row.is_empty() {
            return limits;
        }
        let mut box_rect = union_rects(row.iter().map(|&i| runs[i].rect));
        let mut changed = true;
        while changed {
            changed = false;
            for (i, r) in runs.iter().enumerate() {
                if row.contains(&i) || r.hanging {
                    continue;
                }
                if overlap_1d(r.rect.y, r.rect.bottom(), box_rect.y, box_rect.bottom())
                    < r.rect.h * 0.3
                {
                    continue;
                }
                if spread(r.rect, box_rect) > operator.w * 0.1 {
                    continue;
                }
                if !small_ids.contains(&r.id) {
                    return limits;
                }
                row.push(i);
                box_rect = union_rect(box_rect, r.rect);
                changed = true;
            }
        }
        let box_mid = box_rect.x + box_rect.w * 0.5;
        let op_mid = operator.x + operator.w * 0.5;
        if (box_mid - op_mid).abs() > operator.w * 0.25 {
            return limits;
        }
        for &i in &row {
            small_ids.remove(&runs[i].id);
            limits.push(runs[i].clone());
        }
        edge = box_rect;
    }
}

/// Group big operators (∑, ∏, etc.) with their script-size limits above/below.
fn group_operator_limits(runs: Vec<InternalRun>, median_em: f32) -> Vec<InternalRun> {
    let operator_indices: Vec<usize> = runs
        .iter()
        .enumerate()
        .filter(|(_, r)| r.hanging && r.bracket.is_none() && is_limit_operator(&r.text))
        .map(|(i, _)| i)
        .collect();
    if operator_indices.is_empty() {
        return runs;
    }

    let mut small_ids: HashSet<usize> = runs
        .iter()
        .filter(|r| !r.hanging && r.rect.h < median_em * 0.85)
        .map(|r| r.id)
        .collect();

    struct OpLimits {
        op_id: usize,
        op_rect: NormRect,
        below: Vec<InternalRun>,
        above: Vec<InternalRun>,
    }

    let mut found = Vec::new();
    let mut all_limit_ids: HashSet<usize> = HashSet::new();
    for oi in operator_indices {
        let op = &runs[oi];
        let below = limits_beside(op.rect, true, &mut small_ids, &runs, median_em);
        let above = limits_beside(op.rect, false, &mut small_ids, &runs, median_em);
        for r in below.iter().chain(above.iter()) {
            all_limit_ids.insert(r.id);
        }
        found.push(OpLimits {
            op_id: op.id,
            op_rect: op.rect,
            below,
            above,
        });
    }

    let mut groups: HashMap<usize, InternalRun> = HashMap::new();
    let mut grouped_limit_ids: HashSet<usize> = HashSet::new();

    for entry in found {
        if entry.below.is_empty() && entry.above.is_empty() {
            continue;
        }
        let axis = entry.op_rect.center_y();
        let mut left = entry.op_rect.x;
        let mut right = entry.op_rect.right();
        let mut on_axis: Vec<NormRect> = runs
            .iter()
            .map(|r| r.rect)
            .filter(|r| r.y < axis && r.bottom() > axis)
            .collect();
        on_axis.sort_by(|a, b| a.x.total_cmp(&b.x));
        for r in &on_axis {
            if r.x < right + median_em * 1.4 {
                right = right.max(r.right());
            }
        }
        on_axis.sort_by(|a, b| b.right().total_cmp(&a.right()));
        for r in &on_axis {
            if r.right() > left - median_em * 1.4 {
                left = left.min(r.x);
            }
        }

        let limits_rects: Vec<NormRect> = entry
            .below
            .iter()
            .chain(entry.above.iter())
            .map(|r| r.rect)
            .collect();
        let interleaves = runs.iter().any(|r| {
            !r.hanging
                && !all_limit_ids.contains(&r.id)
                && r.rect.x < right + median_em
                && r.rect.right() > left - median_em
                && limits_rects.iter().any(|lr| {
                    overlap_1d(r.rect.y, r.rect.bottom(), lr.y, lr.bottom())
                        > r.rect.h.min(lr.h) * 0.4
                })
        });
        if interleaves {
            continue;
        }

        for r in entry.below.iter().chain(entry.above.iter()) {
            grouped_limit_ids.insert(r.id);
        }
        let Some(op_run) = runs.iter().find(|r| r.id == entry.op_id) else {
            continue;
        };
        let group_rect = union_rects(
            std::iter::once(op_run.rect).chain(limits_rects.iter().copied()),
        );
        let mut rows = vec![vec![op_run.clone()]];
        rows.extend(cluster_block_lines(entry.below, median_em, false));
        rows.extend(cluster_block_lines(entry.above, median_em, false));

        let mut group = op_run.clone();
        group.rect = group_rect;
        group.axis = Some(axis);
        group.rows = Some(rows);
        groups.insert(entry.op_id, group);
    }

    runs.into_iter()
        .filter(|r| !grouped_limit_ids.contains(&r.id))
        .map(|r| groups.remove(&r.id).unwrap_or(r))
        .collect()
}

fn expand_groups(runs: Vec<InternalRun>, row_starts: &mut HashSet<usize>) -> Vec<InternalRun> {
    let mut out = Vec::new();
    for run in runs {
        let Some(rows) = run.rows else {
            out.push(run);
            continue;
        };
        let first = if rows
            .first()
            .and_then(|r| r.first())
            .is_some_and(|r| r.bracket.is_some())
        {
            2
        } else {
            1
        };
        for (i, row) in rows.into_iter().enumerate() {
            let expanded = expand_groups(row, row_starts);
            if i >= first
                && expanded
                    .first()
                    .is_some_and(|r| r.bracket != Some(BracketSide::Close))
                && let Some(first_run) = expanded.first()
            {
                row_starts.insert(first_run.id);
            }
            out.extend(expanded);
        }
    }
    out
}

/// Build a structured [`PageLayout`] from raw glyph/text runs and optional vector-ink boxes.
pub(crate) fn build_page_layout(
    raw_runs: Vec<RawRun>,
    vector_ink: Vec<NormRect>,
    has_explicit_spaces: bool,
) -> PageLayout {
    let mut usable: Vec<InternalRun> = Vec::with_capacity(raw_runs.len());
    let mut raw_heights: Vec<f32> = Vec::with_capacity(raw_runs.len());

    for (idx, raw) in raw_runs.into_iter().enumerate() {
        if raw.text.trim().is_empty() || !is_valid_rect(raw.rect) {
            continue;
        }
        let angle = raw.angle.rem_euclid(360.0);
        let vertical = ((angle / 90.0).round() as i32).rem_euclid(2) != 0;
        let rotated = (angle % 90.0).abs() > 3.0 && (90.0 - (angle % 90.0)).abs() > 3.0;
        let em = if vertical { raw.rect.w } else { raw.rect.h };
        let bside = bracket_side(&raw.text);
        if !rotated && !vertical && em > 0.0 && !is_single_math_delim(&raw.text) {
            raw_heights.push(em);
        }
        usable.push(InternalRun {
            id: idx,
            text: raw.text,
            rect: raw.rect,
            angle,
            vertical,
            rotated,
            is_background: false,
            hanging: false,
            bracket: bside,
            explicit_space_before: raw.explicit_space_before,
            rtl: raw.rtl,
            rows: None,
            axis: None,
        });
    }

    let median_em = median(&raw_heights, 0.016).max(0.004);

    // Flag tall math delimiters / large operators as `hanging` so baseline clustering
    // and bracket/operator grouping treat them accurately.
    for run in &mut usable {
        let em = if run.vertical { run.rect.w } else { run.rect.h };
        if !run.vertical
            && !run.rotated
            && em > median_em * 1.65
            && (run.bracket.is_some() || is_limit_operator(&run.text) || is_single_math_delim(&run.text))
        {
            run.hanging = true;
        }
    }

    classify_background_runs(&mut usable, median_em);

    let mut horizontal_runs = Vec::new();
    let mut vertical_runs = Vec::new();
    let mut background_runs = Vec::new();
    for r in usable {
        if r.is_background {
            background_runs.push(r);
        } else if r.vertical {
            vertical_runs.push(r);
        } else {
            horizontal_runs.push(r);
        }
    }

    let foreground = group_bracketed_rows(
        group_operator_limits(horizontal_runs, median_em),
        median_em,
    );

    let mut ordered_blocks: Vec<(Vec<InternalRun>, bool, bool)> = Vec::new();
    for part in xy_cut_partition(foreground, median_em, 0) {
        ordered_blocks.push((part, false, false));
    }
    if !vertical_runs.is_empty() {
        ordered_blocks.push((vertical_runs, true, false));
    }
    if !background_runs.is_empty() {
        ordered_blocks.push((background_runs, false, true));
    }

    let mut final_runs: Vec<LayoutRun> = Vec::new();
    let mut lines: Vec<LogicalLine> = Vec::new();
    let mut next_paragraph_id: usize = 0;
    let mut blocks: Vec<LayoutBlock> = Vec::new();

    for (block_runs, is_vertical, is_background) in ordered_blocks {
        let block_id = blocks.len();
        let block_left = block_runs
            .iter()
            .map(|r| r.rect.x)
            .fold(f32::INFINITY, f32::min);
        let mut row_starts: HashSet<usize> = HashSet::new();
        let line_groups: Vec<Vec<InternalRun>> =
            cluster_block_lines(block_runs, median_em, is_vertical)
                .into_iter()
                .map(|line| expand_groups(line, &mut row_starts))
                .collect();

        let mut block_line_ids = Vec::new();
        let mut block_run_indices = Vec::new();

        let mut cur_para_line_ids: Vec<usize> = Vec::new();
        let mut cur_para_run_indices: Vec<usize> = Vec::new();
        let mut prev_line_rect: Option<NormRect> = None;
        let mut prev_line_text = String::new();
        let mut prev_line_tall = false;

        let flush_paragraph = |cur_para_line_ids: &mut Vec<usize>,
                               cur_para_run_indices: &mut Vec<usize>,
                               lines: &mut [LogicalLine],
                               final_runs: &mut [LayoutRun],
                               next_paragraph_id: &mut usize| {
            if cur_para_line_ids.is_empty() {
                return;
            }
            let paragraph_id = *next_paragraph_id;
            *next_paragraph_id += 1;
            for &lid in cur_para_line_ids.iter() {
                lines[lid].paragraph_id = paragraph_id;
            }
            for &ridx in cur_para_run_indices.iter() {
                final_runs[ridx].paragraph_id = paragraph_id;
            }
            cur_para_line_ids.clear();
            cur_para_run_indices.clear();
        };

        for line_runs in line_groups {
            if line_runs.is_empty() {
                continue;
            }
            let line_id = lines.len();
            let mut run_indices = Vec::with_capacity(line_runs.len());
            let mut stitched_text = String::new();
            let mut prev_run_rect: Option<NormRect> = None;
            let rtl_line = line_runs.iter().filter(|r| r.rtl).count() * 2 > line_runs.len();
            let line_tall = line_runs.iter().any(|r| r.hanging);

            for r in line_runs {
                let run_index = final_runs.len();
                let em = if is_vertical { r.rect.w } else { r.rect.h };

                let gap = if let Some(prev) = prev_run_rect {
                    if is_vertical {
                        let is_270 = ((r.angle / 90.0).round() as i32).rem_euclid(4) == 3;
                        if is_270 {
                            prev.y - r.rect.bottom()
                        } else {
                            r.rect.y - prev.bottom()
                        }
                    } else if rtl_line {
                        prev.x - r.rect.right()
                    } else {
                        r.rect.x - prev.right()
                    }
                } else {
                    0.0
                };

                let last_char = stitched_text.chars().last();
                let first_char = r.text.chars().next();
                let prev_ends_ws = last_char.is_some_and(char::is_whitespace);
                let next_starts_ws = first_char.is_some_and(char::is_whitespace);

                // Numeric comma guard: never turn "1," + "000" into "1, 000".
                let is_numeric_comma = last_char == Some(',')
                    && first_char.is_some_and(|c| c.is_ascii_digit())
                    && stitched_text
                        .chars()
                        .rev()
                        .nth(1)
                        .is_some_and(|c| c.is_ascii_digit());
                let prev_ends_break_punct =
                    !is_numeric_comma && last_char.is_some_and(is_break_punct);

                // Calibrate gap threshold for per-glyph extraction (hayro emits 1 glyph per run):
                // - When the page emits explicit whitespace glyphs, use them and keep a higher
                //   gap threshold (0.48 * em) so tracked/letter-spaced words stay whole.
                // - When the page has no explicit whitespace glyphs (e.g. pdfTeX), use 0.28 * em.
                let gap_thresh = if has_explicit_spaces {
                    (median_em * 0.45).max(em * 0.48)
                } else {
                    (median_em * 0.26).max(em * 0.28)
                };

                let space_before = !stitched_text.is_empty()
                    && !prev_ends_ws
                    && !next_starts_ws
                    && (r.explicit_space_before
                        || gap > gap_thresh
                        || row_starts.contains(&r.id)
                        || (prev_ends_break_punct
                            && first_char.is_some_and(char::is_alphabetic)
                            && gap > median_em * 0.14));

                if space_before {
                    stitched_text.push(' ');
                }
                stitched_text.push_str(&r.text);

                prev_run_rect = Some(r.rect);
                final_runs.push(LayoutRun {
                    run_index,
                    text: r.text,
                    rect: r.rect,
                    vertical: r.vertical,
                    is_background: r.is_background,
                    hanging: r.hanging,
                    space_before,
                    block_id,
                    paragraph_id: 0,
                    line_id,
                });
                run_indices.push(run_index);
                block_run_indices.push(run_index);
            }

            let line_rect = union_rects(run_indices.iter().map(|&idx| final_runs[idx].rect));

            if let Some(prev_rect) = prev_line_rect {
                let tall_line = prev_line_tall || line_tall;
                let line_height = median_em
                    .max(if tall_line { 0.0 } else { prev_rect.h })
                    .max(if tall_line { 0.0 } else { line_rect.h })
                    .max(0.006);
                let vertical_gap = if is_vertical {
                    line_rect.x - prev_rect.right()
                } else {
                    line_rect.y - prev_rect.bottom()
                };
                let trimmed_prev = prev_line_text.trim_end();
                let indent_start = !is_vertical
                    && line_rect.x - block_left >= median_em * 0.95
                    && prev_rect.x - block_left < median_em * 0.5
                    && trimmed_prev.chars().last().is_some_and(is_sentence_end);

                let after_display = !is_vertical
                    && prev_line_tall
                    && !line_tall
                    && prev_rect.x - block_left > median_em * 3.0
                    && line_rect.x - block_left < median_em * 0.5
                    && stitched_text
                        .trim_start()
                        .chars()
                        .next()
                        .is_some_and(char::is_uppercase);

                if vertical_gap > line_height * 0.78 || indent_start || after_display {
                    flush_paragraph(
                        &mut cur_para_line_ids,
                        &mut cur_para_run_indices,
                        &mut lines,
                        &mut final_runs,
                        &mut next_paragraph_id,
                    );
                }
            }

            lines.push(LogicalLine {
                paragraph_id: 0,
                vertical: is_vertical,
                rect: line_rect,
                run_indices: run_indices.clone(),
                has_tall_math: !is_vertical && line_tall,
            });
            block_line_ids.push(line_id);
            cur_para_line_ids.push(line_id);
            cur_para_run_indices.extend(run_indices);
            prev_line_rect = Some(line_rect);
            prev_line_text = stitched_text;
            prev_line_tall = line_tall;
        }

        flush_paragraph(
            &mut cur_para_line_ids,
            &mut cur_para_run_indices,
            &mut lines,
            &mut final_runs,
            &mut next_paragraph_id,
        );

        let block_rect = union_rects(block_run_indices.iter().map(|&idx| final_runs[idx].rect));
        blocks.push(LayoutBlock {
            block_id,
            rect: block_rect,
            line_ids: block_line_ids,
            run_indices: block_run_indices,
            is_background,
        });
    }

    PageLayout {
        run_bands: Bands::new(final_runs.iter().map(|r| r.rect), 0.),
        ink_bands: Bands::new(vector_ink.iter().copied(), 0.),
        line_bands: Bands::new(lines.iter().map(|line| line.rect), median_em * 0.25),
        runs: final_runs,
        lines,
        blocks,
        median_em,
        vector_ink,
    }
}

fn weighted_box_distance(rect: NormRect, p: NormPoint, cross_weight: f32, vertical: bool) -> f32 {
    let (dx, dy) = box_axis_delta(rect, p);
    if vertical {
        (dx * cross_weight).hypot(dy)
    } else {
        dx.hypot(dy * cross_weight)
    }
}

impl PageLayout {
    fn candidate_blocks_for_point(
        &self,
        local: NormPoint,
        preferred_block_id: Option<usize>,
    ) -> Vec<usize> {
        let foreground: Vec<usize> = self
            .blocks
            .iter()
            .filter(|b| !b.is_background && !b.run_indices.is_empty())
            .map(|b| b.block_id)
            .collect();
        if foreground.len() <= 1 {
            return self.blocks.iter().map(|b| b.block_id).collect();
        }

        let y_pad = self.median_em * 2.2;
        let in_band = |bid: usize| {
            let b = &self.blocks[bid];
            local.y >= b.rect.y - y_pad && local.y <= b.rect.bottom() + y_pad
        };

        // Stay in the focus column until the pointer reaches a neighbouring column's text edge.
        let mut candidates = foreground.clone();
        if let Some(pref_id) = preferred_block_id
            && let Some(focus_block) = self
                .blocks
                .get(pref_id)
                .filter(|b| !b.is_background && !b.run_indices.is_empty())
        {
            let f = focus_block.rect;
            let in_focus_column = |bid: usize| {
                let b = self.blocks[bid].rect;
                overlap_len(b.x, b.w, f.x, f.w) >= b.w.min(f.w) * 0.5
            };
            let others: Vec<usize> = foreground
                .iter()
                .copied()
                .filter(|&bid| !in_focus_column(bid))
                .collect();
            let level: Vec<usize> = others.iter().copied().filter(|&bid| in_band(bid)).collect();
            let neighbours = if !level.is_empty() { level } else { others };
            let reached = neighbours.iter().any(|&bid| {
                let b = self.blocks[bid].rect;
                if b.x > f.x {
                    local.x >= b.x
                } else {
                    local.x <= b.right()
                }
            });
            if !neighbours.is_empty() && !reached {
                candidates = foreground
                    .into_iter()
                    .filter(|&bid| in_focus_column(bid))
                    .collect();
            }
        }

        let band_blocks: Vec<usize> = candidates.iter().copied().filter(|&bid| in_band(bid)).collect();
        if band_blocks.len() >= 2 {
            let mut best_block = band_blocks[0];
            let mut best_score = f32::INFINITY;
            for bid in band_blocks {
                let (dx, dy) = box_axis_delta(self.blocks[bid].rect, local);
                let hysteresis = if preferred_block_id == Some(bid) {
                    -self.median_em * 0.25
                } else {
                    0.0
                };
                let score = dx * 3.2 + dy + hysteresis;
                if score < best_score {
                    best_score = score;
                    best_block = bid;
                }
            }
            return vec![best_block];
        }

        candidates
    }

    fn nearest_run_in_line(
        &self,
        line: &LogicalLine,
        local: NormPoint,
        allow_background: bool,
    ) -> Option<(usize, f32)> {
        let nearest = |accept: &dyn Fn(&LayoutRun) -> bool, row_weight: f32| -> Option<(usize, f32)> {
            let mut best: Option<(usize, f32)> = None;
            for &ri in &line.run_indices {
                let run = &self.runs[ri];
                if (run.is_background && !allow_background) || !accept(run) {
                    continue;
                }
                let (dx, dy) = box_axis_delta(run.rect, local);
                let dist = dx + dy * row_weight;
                if best.is_none_or(|(_, bd)| dist < bd) {
                    best = Some((ri, dist));
                }
            }
            best
        };

        let found = nearest(&|_| true, 0.5)?;
        if !line.has_tall_math {
            return Some(found);
        }

        let middle = |r: &LayoutRun| r.rect.x + r.rect.w * 0.5;

        // Between two tall brackets, prioritize the row under the pointer first.
        let mut left = f32::NEG_INFINITY;
        let mut right = f32::INFINITY;
        for &ri in &line.run_indices {
            let run = &self.runs[ri];
            if !run.hanging || local.y < run.rect.y || local.y > run.rect.bottom() {
                continue;
            }
            if run.rect.right() <= local.x {
                left = left.max(run.rect.right());
            } else if run.rect.x >= local.x {
                right = right.min(run.rect.x);
            }
        }
        if left > f32::NEG_INFINITY && right < f32::INFINITY
            && let Some((inside_ri, _)) =
                nearest(&|r| middle(r) > left && middle(r) < right, 3.0)
        {
            return Some((inside_ri, found.1));
        }

        let found_run = &self.runs[found.0];
        if !found_run.hanging {
            return Some(found);
        }

        // Next to a tall bracket, attach to whatever stands on the pointer's side.
        let rect = found_run.rect;
        let beside = if local.x > rect.right() {
            nearest(&|r| middle(r) > rect.right(), 0.5)
        } else if local.x < rect.x {
            nearest(&|r| middle(r) < rect.x, 0.5)
        } else {
            None
        };
        if let Some((bi, _)) = beside
            && !self.runs[bi].hanging
        {
            return Some((bi, found.1));
        }
        Some(found)
    }

    /// Resolve a normalized page coordinate to the best geometric caret,
    /// locking to visual lines and respecting column stickiness.
    pub(crate) fn resolve_caret(
        &self,
        local: NormPoint,
        preferred_block_id: Option<usize>,
        previous_line_id: Option<usize>,
        allow_background: bool,
    ) -> Option<ResolvedCaret> {
        if self.runs.is_empty() {
            return None;
        }

        // 1. Direct hit inside any foreground tight glyph box wins immediately.
        let mut direct_run: Option<usize> = None;
        let mut direct_area = f32::INFINITY;
        for &idx in self.run_bands.at(local.y) {
            let run = &self.runs[idx];
            if run.is_background {
                continue;
            }
            let r = run.rect;
            if local.x >= r.x && local.x <= r.right() && local.y >= r.y && local.y <= r.bottom() {
                let area = r.w * r.h;
                if area < direct_area {
                    direct_area = area;
                    direct_run = Some(run.run_index);
                }
            }
        }
        if let Some(ri) = direct_run {
            let run = &self.runs[ri];
            return Some(ResolvedCaret {
                run_index: ri,
                block_id: run.block_id,
                line_id: run.line_id,
            });
        }

        // 2. Column-aware geometric search for whitespace / margins / near-misses.
        let blocks = self.candidate_blocks_for_point(local, preferred_block_id);
        let prev_line = previous_line_id.and_then(|lid| self.lines.get(lid));
        let soft_line_retain = prev_line.is_some_and(|pl| {
            !pl.vertical
                && local.y >= pl.rect.y - pl.rect.h * 0.15
                && local.y <= pl.rect.bottom() + pl.rect.h * 0.15
        });

        // 2a. Lock to the horizontal visual line whose vertical band contains `local.y`.
        let band_pad = self.median_em * 0.25;
        let mut level: Vec<usize> = Vec::new();
        for &bid in &blocks {
            let block = &self.blocks[bid];
            if (block.is_background && !allow_background)
                || local.y < block.rect.y - band_pad || local.y > block.rect.bottom() + band_pad {
                continue;
            }
            for &lid in self.line_bands.at(local.y) {
                let line = &self.lines[lid];
                if line.vertical || line.run_indices.is_empty() || block.line_ids.binary_search(&lid).is_err() {
                    continue;
                }
                if local.y >= line.rect.y - band_pad && local.y <= line.rect.bottom() + band_pad {
                    level.push(lid);
                }
            }
        }

        let yields_to_equation = |lid: usize| {
            let line = &self.lines[lid];
            let own = box_axis_delta(line.rect, local).0;
            own > self.median_em
                && level.iter().any(|&tid| {
                    let tall = &self.lines[tid];
                    tall.rect.h > line.rect.h * 1.5
                        && tall.rect.y <= line.rect.y
                        && tall.rect.bottom() >= line.rect.bottom()
                        && tall.has_tall_math
                        && self
                            .nearest_run_in_line(tall, local, allow_background)
                            .is_some_and(|(_, d)| d < own)
                })
        };

        let mut best_band_line: Option<usize> = None;
        let mut best_band_contains = false;
        let mut best_band_score = f32::INFINITY;

        for &lid in &level {
            let line = &self.lines[lid];
            let dy_to_line = (line.rect.y - local.y)
                .max(local.y - line.rect.bottom())
                .max(0.0);
            let contains = dy_to_line == 0.0;
            if best_band_contains && !contains {
                continue;
            }
            let metric = if contains {
                (local.y - line.rect.center_y()).abs()
            } else {
                dy_to_line
            };
            let affinity = if soft_line_retain && previous_line_id == Some(lid) {
                0.92
            } else {
                1.0
            };
            let score = metric * affinity;
            if ((contains && !best_band_contains) || score < best_band_score)
                && !yields_to_equation(lid)
            {
                best_band_contains = contains;
                best_band_score = score;
                best_band_line = Some(lid);
            }
        }

        let mut best_run: Option<usize> = best_band_line.and_then(|lid| {
            self.nearest_run_in_line(&self.lines[lid], local, allow_background)
                .map(|(ri, _)| ri)
        });

        // 2b. Fallback for inter-paragraph vertical gap, vertical/rotated text, or sparse layout.
        if best_run.is_none() {
            let mut best_score = f32::INFINITY;
            for &bid in &blocks {
                let block = &self.blocks[bid];
                if block.is_background && !allow_background {
                    continue;
                }
                for &ri in &block.run_indices {
                    let run = &self.runs[ri];
                    let mut score = weighted_box_distance(run.rect, local, 3.8, run.vertical);
                    if soft_line_retain && previous_line_id == Some(run.line_id) {
                        score *= 0.72;
                    }
                    if score < best_score {
                        best_score = score;
                        best_run = Some(ri);
                    }
                }
            }
            if let Some(ri) = best_run {
                let line = &self.lines[self.runs[ri].line_id];
                if line.has_tall_math
                    && let Some((adjusted, _)) =
                        self.nearest_run_in_line(line, local, allow_background)
                {
                    best_run = Some(adjusted);
                }
            }
        }

        if best_run.is_none() {
            let mut best_score = f32::INFINITY;
            for run in &self.runs {
                if run.is_background && !allow_background {
                    continue;
                }
                let score = weighted_box_distance(run.rect, local, 3.8, run.vertical);
                if score < best_score {
                    best_score = score;
                    best_run = Some(run.run_index);
                }
            }
        }

        let ri = best_run?;
        let run = &self.runs[ri];
        Some(ResolvedCaret {
            run_index: ri,
            block_id: run.block_id,
            line_id: run.line_id,
        })
    }
}
