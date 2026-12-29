//! Obstacle-safe highlight grouping, vector-ink hugging, and single-contour rounded
//! silhouette generation (adapted from `textglide`).
//!
//! Produces exact closed rounded polygon contours ready for GPUI `PathBuilder::fill()`
//! so multi-line and math selections paint as one uniform shape with zero overlap darkening.

use std::collections::HashMap;

use super::layout::{ObstacleGrid, is_valid_rect, overlap_1d, overlap_len, union_rect};
use super::text::NormRect;

#[derive(Clone, Copy, Debug)]
pub(crate) struct HighlightBoxInput {
    pub(crate) rect: NormRect,
    pub(crate) math_like: bool,
    pub(crate) block_id: Option<usize>,
}

/// Group selected glyph/run rectangles into clean, obstacle-safe highlight regions.
///
/// - Preserves `block_id` across both horizontal and vertical passes (never bridges across columns).
/// - Prevents delimiter contagion: `is_narrow_delimiter` clears once a merged region widens.
/// - Uses `ObstacleGrid` for O(local) obstacle checks on dense pages.
pub(crate) fn group_highlight_rects(
    selected: &[HighlightBoxInput],
    page_w: f32,
    page_h: f32,
    obstacle_grid: &ObstacleGrid,
    vertical: bool,
    reference_em_px: Option<f32>,
) -> Vec<NormRect> {
    if vertical {
        let transpose = |r: NormRect| NormRect {
            x: r.y,
            y: r.x,
            w: r.h,
            h: r.w,
        };
        let t_sel: Vec<HighlightBoxInput> = selected
            .iter()
            .map(|b| HighlightBoxInput {
                rect: transpose(b.rect),
                math_like: b.math_like,
                block_id: b.block_id,
            })
            .collect();
        return group_boxes(&t_sel, page_h, page_w, |r, tol| obstacle_grid.is_clear(transpose(r), tol), reference_em_px)
            .into_iter()
            .map(transpose)
            .collect();
    }

    group_boxes(selected, page_w, page_h, |r, tol| obstacle_grid.is_clear(r, tol), reference_em_px)
}

fn group_boxes(
    selected: &[HighlightBoxInput],
    page_w: f32,
    page_h: f32,
    clear: impl Fn(NormRect, f32) -> bool,
    reference_em_px: Option<f32>,
) -> Vec<NormRect> {
    if !(page_w > 0.0 && page_h > 0.0) {
        return Vec::new();
    }

    let to_px = |r: NormRect| NormRect {
        x: r.x * page_w,
        y: r.y * page_h,
        w: r.w * page_w,
        h: r.h * page_h,
    };

    let mut boxes: Vec<(NormRect, HighlightBoxInput)> = selected
        .iter()
        .filter(|b| is_valid_rect(b.rect))
        .map(|b| {
            (
                b.rect,
                HighlightBoxInput {
                    rect: to_px(b.rect),
                    math_like: b.math_like,
                    block_id: b.block_id,
                },
            )
        })
        .collect();
    if boxes.is_empty() {
        return Vec::new();
    }
    boxes.sort_by(|a, b| {
        a.1.rect
            .y
            .total_cmp(&b.1.rect.y)
            .then_with(|| a.1.rect.x.total_cmp(&b.1.rect.x))
    });


    let em = if let Some(ref_em) = reference_em_px
        && ref_em.is_finite()
        && ref_em > 0.0
    {
        ref_em.max(4.0)
    } else {
        let mut prose_heights: Vec<f32> = boxes
            .iter()
            .filter(|(_, b)| b.rect.w >= b.rect.h)
            .map(|(_, b)| b.rect.h)
            .collect();
        if prose_heights.is_empty() {
            prose_heights = boxes.iter().map(|(_, b)| b.rect.w.min(b.rect.h)).collect();
        }
        prose_heights.sort_by(|a, b| a.total_cmp(b));
        prose_heights[prose_heights.len() / 2].max(4.0)
    };

    let tol = (em * 0.08).max(0.25);
    let max_stack_gap = em * 1.25;

    #[derive(Clone, Copy)]
    struct Region {
        box_rect: NormRect,
        /// Preserved exact normalized rect when unmerged (avoids f32 scale roundtrip drift).
        orig_rect: Option<NormRect>,
        is_narrow_delimiter: bool,
        math_like: bool,
        block_id: Option<usize>,
    }

    let try_merge = |candidate: Region, next: Region, allow_stacks: bool| -> Option<Region> {
        if let (Some(cb), Some(nb)) = (candidate.block_id, next.block_id)
            && cb != nb
        {
            return None;
        }

        let a = candidate.box_rect;
        let b = next.box_rect;
        let gap_x = (a.x - b.right()).max(b.x - a.right()).max(0.0);
        let gap_y = (a.y - b.bottom()).max(b.y - a.bottom()).max(0.0);
        let x_overlap = overlap_len(a.x, a.w, b.x, b.w);
        let y_overlap = overlap_len(a.y, a.h, b.y, b.h);
        let min_width = a.w.min(b.w);
        let max_width = a.w.max(b.w);

        // 1. Adjacent on the same visual line.
        let same_block_known =
            candidate.block_id.is_some() && candidate.block_id == next.block_id;
        let max_gap_x = em
            * if candidate.is_narrow_delimiter || next.is_narrow_delimiter {
                2.6
            } else if same_block_known {
                3.2
            } else {
                1.3
            };
        let adjacent = y_overlap > tol && gap_x <= max_gap_x;
        if !adjacent && !allow_stacks {
            return None;
        }

        // 2. Stacked math components (fractions, scripts, narrow delimiters) — never prose lines.
        let narrow_math_stack = candidate.is_narrow_delimiter
            || next.is_narrow_delimiter
            || (candidate.math_like && next.math_like && max_width <= em * 3.2 && gap_y <= em * 0.65);

        let center_offset = ((a.x + a.w * 0.5) - (b.x + b.w * 0.5)).abs();
        let both_narrower_than_col = max_width < page_w * 0.34;
        let left_aligned_prose =
            (a.x - b.x).abs() < em * 0.35 && (a.right() - b.right()).abs() > em * 1.2;

        let wide_fraction_stack = !left_aligned_prose
            && both_narrower_than_col
            && x_overlap >= min_width * 0.55
            && gap_y > 0.0
            && gap_y <= em * 0.9
            && center_offset <= (em * 0.85).max(max_width * 0.14)
            && ((candidate.math_like && next.math_like)
                || (a.h <= em * 1.2
                    && b.h <= em * 1.2
                    && gap_y <= em * 0.65
                    && (a.x - b.x).abs() > em * 0.2));

        let stacked = (narrow_math_stack || wide_fraction_stack)
            && x_overlap > tol
            && gap_y <= max_stack_gap;
        if !adjacent && !stacked {
            return None;
        }

        let merged = union_rect(a, b);
        if !clear(merged, tol) {
            return None;
        }

        Some(Region {
            box_rect: merged,
            orig_rect: None,
            is_narrow_delimiter: (candidate.is_narrow_delimiter || next.is_narrow_delimiter)
                && merged.w <= em * 2.2,
            math_like: (candidate.math_like && next.math_like) || wide_fraction_stack,
            block_id: candidate.block_id.or(next.block_id),
        })
    };

    let merge_regions = |input: Vec<Region>, allow_stacks: bool| -> Vec<Region> {
        let reach = if allow_stacks { max_stack_gap } else { 0.0 };
        let mut done: Vec<Region> = Vec::new();
        let mut active: Vec<Region> = Vec::new();
        let mut since_retire = 0usize;

        for mut next in input {
            since_retire += 1;
            if since_retire >= 32 {
                since_retire = 0;
                let top = next.box_rect.y - reach;
                let mut i = 0;
                while i < active.len() {
                    if active[i].box_rect.bottom() < top {
                        done.push(active.swap_remove(i));
                    } else {
                        i += 1;
                    }
                }
            }

            let mut i = 0;
            while i < active.len() {
                if let Some(merged) = try_merge(active[i], next, allow_stacks) {
                    next = merged;
                    active.remove(i);
                    i = 0;
                } else {
                    i += 1;
                }
            }
            active.push(next);
        }

        done.extend(active);
        done.sort_by(|a, b| {
            a.box_rect
                .y
                .total_cmp(&b.box_rect.y)
                .then_with(|| a.box_rect.x.total_cmp(&b.box_rect.x))
        });
        done
    };

    let singles: Vec<Region> = boxes
        .into_iter()
        .map(|(orig, b)| {
            let is_narrow_delimiter = b.rect.h > em * 1.55 && b.rect.w < em * 1.6;
            let is_script_size = b.rect.h < em * 0.82 && b.rect.w <= em * 3.0;
            Region {
                box_rect: b.rect,
                orig_rect: Some(orig),
                is_narrow_delimiter,
                math_like: b.math_like || is_narrow_delimiter || is_script_size,
                block_id: b.block_id,
            }
        })
        .collect();

    // Merge whole lines first so half a prose line cannot look like a fraction denominator.
    let pass1 = merge_regions(singles, false);
    let regions = merge_regions(pass1, true);

    regions
        .into_iter()
        .map(|r| {
            r.orig_rect.unwrap_or(NormRect {
                x: r.box_rect.x / page_w,
                y: r.box_rect.y / page_h,
                w: r.box_rect.w / page_w,
                h: r.box_rect.h / page_h,
            })
        })
        .collect()
}

/// Expand grouped highlight rects horizontally to hug adjacent vector-drawn math brackets,
/// radicals, or bars collected directly from the PDF content stream (`hayro::Device::draw_path`).
///
/// Validates the full expanded footprint against `ObstacleGrid` and rejects tall table/page
/// rules that leak far above and below the selected cluster.
pub(crate) fn expand_rects_to_vector_ink(
    rects: Vec<NormRect>,
    vector_ink: &[NormRect],
    ink_bands: &super::layout::Bands,
    page_w: f32,
    page_h: f32,
    median_em: f32,
    obstacle_grid: &ObstacleGrid,
) -> Vec<NormRect> {
    if rects.is_empty() || vector_ink.is_empty() || !(page_w > 0.0 && page_h > 0.0) {
        return rects;
    }

    let em_px = (median_em * page_h).max(8.0);
    let max_gap_x = (em_px * 1.5).max(14.0) / page_w;
    let max_reach_x = (em_px * 2.6).max(26.0) / page_w;
    let pad_x = (em_px * 0.20).max(1.5) / page_w;
    let bound_leak_tol = (em_px * 0.55).max(5.0) / page_h;
    let cluster_gap = (em_px * 2.0) / page_h;

    let clear = |r: NormRect| obstacle_grid.is_clear_xy(NormRect {
        x: r.x * page_w, y: r.y * page_h, w: r.w * page_w, h: r.h * page_h,
    }, page_w * 1e-4, page_h * 1e-4);

    // Cluster vertically adjacent rects for border-leak bounds.
    let mut cluster_id = vec![usize::MAX; rects.len()];
    let mut cluster_bounds: Vec<(f32, f32)> = Vec::new();
    for i in 0..rects.len() {
        if cluster_id[i] != usize::MAX {
            continue;
        }
        let cid = cluster_bounds.len();
        let mut stack = vec![i];
        cluster_id[i] = cid;
        let mut c_top = rects[i].y;
        let mut c_bot = rects[i].bottom();
        while let Some(cur_idx) = stack.pop() {
            let cur = rects[cur_idx];
            for (j, other) in rects.iter().enumerate() {
                if cluster_id[j] != usize::MAX {
                    continue;
                }
                let y_gap = (cur.y - other.bottom()).max(other.y - cur.bottom()).max(0.0);
                if y_gap <= cluster_gap
                    && overlap_1d(cur.x, cur.right(), other.x, other.right()) > 0.0
                {
                    cluster_id[j] = cid;
                    c_top = c_top.min(other.y);
                    c_bot = c_bot.max(other.bottom());
                    stack.push(j);
                }
            }
        }
        cluster_bounds.push((c_top, c_bot));
    }

    rects
        .iter()
        .enumerate()
        .map(|(idx, &r)| {
            let (c_top, c_bot) = cluster_bounds[cluster_id[idx]];
            let mut new_x = r.x;
            let mut new_right = r.right();

            for index in ink_bands.between(r.y, r.bottom()) {
                let ink = vector_ink[index];
                // Must vertically cover a meaningful portion of this rect.
                let y_ov = overlap_1d(r.y, r.bottom(), ink.y, ink.bottom());
                if y_ov < r.h * 0.42 {
                    continue;
                }
                // Reject tall table/page borders that leak far above AND below the selection cluster.
                if ink.y < c_top - bound_leak_tol && ink.bottom() > c_bot + bound_leak_tol {
                    continue;
                }
                // Reject wide filled panels; allow narrow brackets or moderate radical/bar strokes.
                if ink.w > max_reach_x * 1.4 {
                    continue;
                }

                // Adjacent on the left side.
                if ink.x < r.x && ink.right() <= r.right() {
                    let gap = (r.x - ink.right()).max(0.0);
                    let reach = r.x - ink.x;
                    if gap <= max_gap_x && reach <= max_reach_x {
                        let cand_x = (ink.x - pad_x).max(0.0);
                        let slice = NormRect {
                            x: cand_x,
                            y: r.y,
                            w: r.x - cand_x,
                            h: r.h,
                        };
                        if slice.w > 0.0 && clear(slice) {
                            new_x = new_x.min(cand_x);
                        }
                    }
                }

                // Adjacent on the right side.
                if ink.right() > r.right() && ink.x >= r.x {
                    let gap = (ink.x - r.right()).max(0.0);
                    let reach = ink.right() - r.right();
                    if gap <= max_gap_x && reach <= max_reach_x {
                        let cand_right = (ink.right() + pad_x).min(1.0);
                        let slice = NormRect {
                            x: r.right(),
                            y: r.y,
                            w: cand_right - r.right(),
                            h: r.h,
                        };
                        if slice.w > 0.0 && clear(slice) {
                            new_right = new_right.max(cand_right);
                        }
                    }
                }
            }

            NormRect {
                x: new_x,
                y: r.y,
                w: (new_right - new_x).max(0.0),
                h: r.h,
            }
        })
        .collect()
}

/// One rounded corner of a closed silhouette contour in page-local pixel coordinates.
#[derive(Clone, Copy, Debug)]
pub struct RoundedCorner {
    pub vertex: (f32, f32),
    pub before: (f32, f32),
    pub after: (f32, f32),
}

/// A single closed contour of a highlight silhouette.
/// Outer contours wind clockwise in Y-down coordinates (`is_outer = true`);
/// inner holes wind counter-clockwise (`is_outer = false`).
#[derive(Clone, Debug)]
pub struct SilhouetteContour {
    pub corners: Vec<RoundedCorner>,
    #[allow(dead_code)]
    pub is_outer: bool,
}

#[derive(Clone, Copy)]
struct BoxPx {
    x: f32,
    y: f32,
    right: f32,
    bottom: f32,
}

#[derive(Clone, Copy)]
struct Pt {
    x: f32,
    y: f32,
}

#[derive(Clone, Copy)]
struct Edge {
    a: Pt,
    b: Pt,
}

#[inline]
fn round3(n: f32) -> f32 {
    (n * 1000.0).round() / 1000.0
}

#[inline]
fn pt_key(p: Pt) -> (i64, i64) {
    ((p.x * 1000.0).round() as i64, (p.y * 1000.0).round() as i64)
}

fn merge_intervals(mut intervals: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f32, f32)> = Vec::new();
    for (l, r) in intervals {
        if let Some(last) = merged.last_mut()
            && l <= last.1
        {
            last.1 = last.1.max(r);
        } else {
            merged.push((l, r));
        }
    }
    merged
}

fn subtract_intervals(a: &[(f32, f32)], b: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut result = Vec::new();
    for &(left, right) in a {
        let mut start = left;
        for &(cut_left, cut_right) in b {
            if cut_right <= start || cut_left >= right {
                continue;
            }
            if cut_left > start {
                result.push((start, cut_left));
            }
            start = start.max(cut_right);
            if start >= right {
                break;
            }
        }
        if start < right {
            result.push((start, right));
        }
    }
    result
}

fn simplify_contour(points: &[Pt]) -> Vec<Pt> {
    let mut deduped: Vec<Pt> = Vec::with_capacity(points.len());
    for &p in points {
        if deduped
            .last()
            .is_none_or(|prev| (p.x - prev.x).hypot(p.y - prev.y) > 1e-3)
        {
            deduped.push(p);
        }
    }
    while deduped.len() > 1 {
        let first = deduped[0];
        let last = *deduped.last().unwrap();
        if (first.x - last.x).hypot(first.y - last.y) <= 1e-3 {
            deduped.pop();
        } else {
            break;
        }
    }
    if deduped.len() < 3 {
        return Vec::new();
    }

    let n = deduped.len();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let a = deduped[(i + n - 1) % n];
        let p = deduped[i];
        let b = deduped[(i + 1) % n];
        if ((p.x - a.x) * (b.y - p.y) - (p.y - a.y) * (b.x - p.x)).abs() > 1e-4 {
            out.push(p);
        }
    }
    out
}

/// Outer corners take `radius`. Inner concave corners take half so they never flare into unselected words.
fn rounded_corners(raw_points: &[Pt], radius: f32) -> Vec<RoundedCorner> {
    let points = simplify_contour(raw_points);
    if points.len() < 3 {
        return Vec::new();
    }

    let n = points.len();
    let mut corners = Vec::with_capacity(n);
    for i in 0..n {
        let vertex = points[i];
        let prev = points[(i + n - 1) % n];
        let next = points[(i + 1) % n];
        let incoming = (vertex.x - prev.x).hypot(vertex.y - prev.y);
        let outgoing = (next.x - vertex.x).hypot(next.y - vertex.y);
        if incoming <= 1e-4 || outgoing <= 1e-4 {
            continue;
        }
        let convex =
            (vertex.x - prev.x) * (next.y - vertex.y) - (vertex.y - prev.y) * (next.x - vertex.x)
                > 0.0;
        let r = (if convex { radius } else { radius * 0.5 })
            .min(incoming * 0.5)
            .min(outgoing * 0.5);
        corners.push(RoundedCorner {
            vertex: (vertex.x, vertex.y),
            before: (
                vertex.x + ((prev.x - vertex.x) * r) / incoming,
                vertex.y + ((prev.y - vertex.y) * r) / incoming,
            ),
            after: (
                vertex.x + ((next.x - vertex.x) * r) / outgoing,
                vertex.y + ((next.y - vertex.y) * r) / outgoing,
            ),
        });
    }
    if corners.len() < 3 {
        Vec::new()
    } else {
        corners
    }
}

/// Edges closer than this (px) are meant to line up.
const SNAP_PX: f32 = 0.5;

fn snap_edges(boxes: &mut [BoxPx], horizontal_axis: bool, obstacles: &ObstacleGrid) {
    struct EdgeRef {
        box_idx: usize,
        is_low: bool,
        at: f32,
    }
    let mut edges: Vec<EdgeRef> = Vec::with_capacity(boxes.len() * 2);
    for (i, b) in boxes.iter().enumerate() {
        if horizontal_axis {
            edges.push(EdgeRef {
                box_idx: i,
                is_low: true,
                at: b.x,
            });
            edges.push(EdgeRef {
                box_idx: i,
                is_low: false,
                at: b.right,
            });
        } else {
            edges.push(EdgeRef {
                box_idx: i,
                is_low: true,
                at: b.y,
            });
            edges.push(EdgeRef {
                box_idx: i,
                is_low: false,
                at: b.bottom,
            });
        }
    }
    edges.sort_by(|a, b| a.at.total_cmp(&b.at));

    let mut start = 0;
    while start < edges.len() {
        let mut end = start + 1;
        while end < edges.len() && edges[end].at - edges[start].at <= SNAP_PX {
            end += 1;
        }
        let from = edges[start].at;
        let to = edges[end - 1].at;
        if from != to {
            let group = &edges[start..end];
            let is_safe = |target: f32| -> bool {
                group.iter().all(|er| {
                    let grown = if er.is_low {
                        er.at - target
                    } else {
                        target - er.at
                    };
                    if grown <= 0.0 {
                        return true;
                    }
                    let b = boxes[er.box_idx];
                    let near = er.at.min(target);
                    let probe = if horizontal_axis {
                        NormRect {
                            x: near,
                            y: b.y,
                            w: grown,
                            h: b.bottom - b.y,
                        }
                    } else {
                        NormRect {
                            x: b.x,
                            y: near,
                            w: b.right - b.x,
                            h: grown,
                        }
                    };
                    obstacles.is_clear(probe, 0.0)
                })
            };
            let target = if is_safe(from) {
                Some(from)
            } else if is_safe(to) {
                Some(to)
            } else {
                None
            };
            if let Some(target) = target {
                for er in group {
                    let b = &mut boxes[er.box_idx];
                    if horizontal_axis {
                        if er.is_low {
                            b.x = target;
                        } else {
                            b.right = target;
                        }
                    } else if er.is_low {
                        b.y = target;
                    } else {
                        b.bottom = target;
                    }
                }
            }
        }
        start = end;
    }
}

/// Build single-contour rounded union silhouettes from normalized highlight rects in
/// page-local pixel coordinates (`0..page_w`, `0..page_h`).
///
/// Key guarantees:
/// - Bridges only to the first overlapping row below (never skips past a short paragraph-ending line).
/// - Validates every padding expansion, edge snap, and vertical bridge against `obstacles`.
/// - Uses constant page-derived `line_em_px` so existing corners never shift as selection grows.
pub fn build_highlight_silhouette(
    rects: &[NormRect],
    page_w: f32,
    page_h: f32,
    line_em_px: Option<f32>,
    obstacles: &[NormRect],
) -> Vec<SilhouetteContour> {
    let grid = ObstacleGrid::pixels(obstacles, page_w, page_h, 28.);
    silhouette_with_grid(rects, page_w, page_h, line_em_px, &grid)
}

pub(crate) fn silhouette_with_grid(
    rects: &[NormRect],
    page_w: f32,
    page_h: f32,
    line_em_px: Option<f32>,
    obstacle_grid: &ObstacleGrid,
) -> Vec<SilhouetteContour> {
    if !(page_w > 0.0 && page_h > 0.0) {
        return Vec::new();
    }
    let valid_rects: Vec<NormRect> = rects.iter().copied().filter(|&r| is_valid_rect(r)).collect();
    if valid_rects.is_empty() {
        return Vec::new();
    }

    let estimated_em = if let Some(em) = line_em_px
        && em.is_finite()
        && em > 0.0
    {
        em
    } else {
        let mut raw_heights: Vec<f32> = valid_rects.iter().map(|r| r.h * page_h).collect();
        raw_heights.sort_by(|a, b| a.total_cmp(b));
        raw_heights[raw_heights.len() / 4]
    };
    let line_em = estimated_em.clamp(8.0, 32.0);
    let scale = (line_em / 14.0).max(0.5);

    let pad_x = (line_em * 0.14).max(2.0);
    let pad_x_steps = [pad_x, pad_x * 0.75, pad_x * 0.5, pad_x * 0.25];
    let pad_y = (line_em * 0.14).max(1.75);
    let tight_pad_y = (line_em * 0.06).max(0.75);

    let obstacle_tol = (line_em * 0.06).max(0.5);

    let mut boxes: Vec<BoxPx> = valid_rects
        .iter()
        .filter_map(|&r| {
            let base_x = r.x * page_w;
            let base_y = r.y * page_h;
            let base_r = r.right() * page_w;
            let base_b = r.bottom() * page_h;

            let side_pad = |edge: f32, left_side: bool| -> f32 {
                pad_x_steps
                    .iter()
                    .copied()
                    .find(|&p| {
                        let reach = 2.0 * p + obstacle_tol;
                        obstacle_grid.is_clear(
                            NormRect {
                                x: if left_side { edge - reach } else { edge },
                                y: base_y,
                                w: reach,
                                h: base_b - base_y,
                            },
                            obstacle_tol,
                        )
                    })
                    .unwrap_or(0.0)
            };

            let try_pad_top = |p: f32| -> Option<f32> {
                let cy = (base_y - p).max(0.0);
                obstacle_grid
                    .is_clear(
                        NormRect {
                            x: base_x,
                            y: cy,
                            w: base_r - base_x,
                            h: base_y - cy,
                        },
                        obstacle_tol,
                    )
                    .then_some(cy)
            };
            let try_pad_bottom = |p: f32| -> Option<f32> {
                let cb = (base_b + p).min(page_h);
                obstacle_grid
                    .is_clear(
                        NormRect {
                            x: base_x,
                            y: base_b,
                            w: base_r - base_x,
                            h: cb - base_b,
                        },
                        obstacle_tol,
                    )
                    .then_some(cb)
            };

            let x = round3((base_x - side_pad(base_x, true)).max(0.0));
            let right = round3((base_r + side_pad(base_r, false)).min(page_w));
            let y = round3(try_pad_top(pad_y).or_else(|| try_pad_top(tight_pad_y)).unwrap_or(base_y));
            let bottom = round3(
                try_pad_bottom(pad_y)
                    .or_else(|| try_pad_bottom(tight_pad_y))
                    .unwrap_or(base_b),
            );
            (right > x && bottom > y).then_some(BoxPx {
                x,
                y,
                right,
                bottom,
            })
        })
        .collect();

    if boxes.is_empty() {
        return Vec::new();
    }

    boxes.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
    snap_edges(&mut boxes, true, obstacle_grid);
    snap_edges(&mut boxes, false, obstacle_grid);
    boxes.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));

    // Bridge only to the first overlapping row below, validated against ObstacleGrid + anti-stilt ratio.
    let mut bridges: Vec<BoxPx> = Vec::new();
    let max_bridge_gap = (14.0 * scale).max(line_em * 1.65);
    let tight_leading_gap = line_em * 0.65;

    for i in 0..boxes.len() {
        let a = boxes[i];
        let limit_y = a.bottom + max_bridge_gap;
        let mut first_row_middle = f32::INFINITY;

        for b in &boxes[(i + 1)..] {
            if b.y > limit_y || b.y >= first_row_middle {
                break;
            }
            let x = a.x.max(b.x);
            let r = a.right.min(b.right);
            let bridge_w = r - x;
            if bridge_w <= 0.0 {
                continue;
            }
            let gap = b.y - a.bottom;
            if first_row_middle.is_infinite() && (gap > 0.0 || b.bottom > a.bottom + line_em * 0.5)
            {
                first_row_middle = (b.y + b.bottom) * 0.5;
            }
            if gap <= 0.0 {
                continue;
            }
            if gap > tight_leading_gap && bridge_w < (line_em * 3.0).max(gap * 2.2) {
                continue;
            }
            if !obstacle_grid.is_clear(
                NormRect {
                    x,
                    y: a.bottom,
                    w: bridge_w,
                    h: gap,
                },
                obstacle_tol,
            ) {
                continue;
            }
            bridges.push(BoxPx {
                x,
                right: r,
                y: a.bottom,
                bottom: b.y,
            });
        }
    }

    boxes.extend(bridges);
    boxes.sort_by(|a, b| a.y.total_cmp(&b.y));

    // Sweep-line union of axis-aligned boxes into directed boundary edges.
    let mut ys: Vec<f32> = Vec::with_capacity(boxes.len() * 2);
    for b in &boxes {
        ys.push(b.y);
        ys.push(b.bottom);
    }
    ys.sort_by(|a, b| a.total_cmp(b));
    ys.dedup();

    let mut edges: Vec<Edge> = Vec::new();
    let mut previous: Vec<(f32, f32)> = Vec::new();
    let mut box_cursor = 0usize;
    let mut active: Vec<BoxPx> = Vec::new();

    for i in 0..ys.len() {
        let y = ys[i];
        let next_y = ys.get(i + 1).copied();

        while box_cursor < boxes.len() && boxes[box_cursor].y <= y {
            active.push(boxes[box_cursor]);
            box_cursor += 1;
        }
        active.retain(|b| b.bottom > y);

        let current = if let Some(ny) = next_y {
            merge_intervals(
                active
                    .iter()
                    .filter(|b| b.bottom >= ny)
                    .map(|b| (b.x, b.right))
                    .collect(),
            )
        } else {
            Vec::new()
        };

        for (l, r) in subtract_intervals(&current, &previous) {
            edges.push(Edge {
                a: Pt { x: l, y },
                b: Pt { x: r, y },
            });
        }
        for (l, r) in subtract_intervals(&previous, &current) {
            edges.push(Edge {
                a: Pt { x: r, y },
                b: Pt { x: l, y },
            });
        }
        if let Some(ny) = next_y {
            for &(l, r) in &current {
                edges.push(Edge {
                    a: Pt { x: r, y },
                    b: Pt { x: r, y: ny },
                });
                edges.push(Edge {
                    a: Pt { x: l, y: ny },
                    b: Pt { x: l, y },
                });
            }
        }
        previous = current;
    }

    // Trace closed contours using sharpest right-hand turn at pinch vertices.
    let mut outgoing: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (ei, edge) in edges.iter().enumerate() {
        outgoing.entry(pt_key(edge.a)).or_default().push(ei);
    }

    let mut used = vec![false; edges.len()];
    let mut raw_contours: Vec<Vec<Pt>> = Vec::new();

    for first_idx in 0..edges.len() {
        if used[first_idx] {
            continue;
        }
        let first_start = pt_key(edges[first_idx].a);
        let mut pts: Vec<Pt> = Vec::new();
        let mut cur_idx = Some(first_idx);

        while let Some(ei) = cur_idx {
            if used[ei] {
                break;
            }
            used[ei] = true;
            let edge = edges[ei];
            pts.push(edge.a);
            let end_key = pt_key(edge.b);
            if end_key == first_start {
                break;
            }
            let dx = edge.b.x - edge.a.x;
            let dy = edge.b.y - edge.a.y;

            let next = outgoing.get(&end_key).and_then(|cands| {
                let mut best: Option<(usize, f32)> = None;
                for &ci in cands {
                    if used[ci] {
                        continue;
                    }
                    let ce = edges[ci];
                    let cdx = ce.b.x - ce.a.x;
                    let cdy = ce.b.y - ce.a.y;
                    let turn = (dx * cdy - dy * cdx).atan2(dx * cdx + dy * cdy);
                    if best.is_none_or(|(_, bt)| turn > bt) {
                        best = Some((ci, turn));
                    }
                }
                best.map(|(ci, _)| ci)
            });
            cur_idx = next;
        }

        let simplified = simplify_contour(&pts);
        if simplified.len() >= 4 {
            raw_contours.push(simplified);
        }
    }

    let corner_radius = (line_em * 0.28).clamp(3.0, 6.0);
    let mut contours = Vec::with_capacity(raw_contours.len());
    for pts in raw_contours {
        let mut area = 0.0_f32;
        for i in 0..pts.len() {
            let p = pts[i];
            let n = pts[(i + 1) % pts.len()];
            area += p.x * n.y - n.x * p.y;
        }
        let corners = rounded_corners(&pts, corner_radius);
        if !corners.is_empty() {
            contours.push(SilhouetteContour {
                corners,
                is_outer: area > 0.0,
            });
        }
    }
    contours
}
