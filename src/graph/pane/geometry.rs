//! Screen-space cubic Bezier curve layout, point-to-edge hit distance, and color helpers.

use gpui_kit::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Camera {
    pub(super) pan_x: f32,
    pub(super) pan_y: f32,
    pub(super) zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            pan_x: 0.0,
            pan_y: 0.0,
            zoom: 1.0,
        }
    }
}

impl Camera {
    pub(super) fn world_to_local(&self, wx: f32, wy: f32) -> Point<Pixels> {
        point(px(wx * self.zoom + self.pan_x), px(wy * self.zoom + self.pan_y))
    }

    pub(super) fn screen_to_world(&self, screen: Point<Pixels>, viewport: Bounds<Pixels>) -> (f32, f32) {
        let lx = f32::from(screen.x - viewport.origin.x);
        let ly = f32::from(screen.y - viewport.origin.y);
        ((lx - self.pan_x) / self.zoom, (ly - self.pan_y) / self.zoom)
    }
}

pub(super) struct EdgeScreenCurve {
    pub(super) p0: Point<Pixels>,
    pub(super) ctrl: Point<Pixels>,
    pub(super) c1: Point<Pixels>,
    pub(super) c2: Point<Pixels>,
    pub(super) p1: Point<Pixels>,
    pub(super) mid: Point<Pixels>,
}

/// Fast Liang-Barsky segment-vs-rect intersection test for culling diagonal edges whose
/// endpoint AABB overlaps the viewport even though the edge itself lies entirely outside.
#[inline]
pub(super) fn segment_intersects_rect(
    p0: (f32, f32),
    p1: (f32, f32),
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
) -> bool {
    let dx = p1.0 - p0.0;
    let dy = p1.1 - p0.1;
    let mut t0 = 0.0f32;
    let mut t1 = 1.0f32;
    for (p, q) in [
        (-dx, p0.0 - min_x),
        (dx, max_x - p0.0),
        (-dy, p0.1 - min_y),
        (dy, max_y - p0.1),
    ] {
        if p.abs() < 1e-6 {
            if q < 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return false;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return false;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    t0 <= t1
}

/// Fast coarse screen-space AABB reject for edge hit-testing.
/// Uses the maximum possible cubic curve bow (`32.0px`) so true hits are never rejected,
/// avoiding `directed_pairs` lookups, `sqrt`, and Bezier sampling for ~98%+ of edges.
#[inline]
pub(super) fn edge_coarse_hit_possible(
    screen: Point<Pixels>,
    p0_w: (f32, f32),
    p1_w: (f32, f32),
    camera: &Camera,
    viewport: Bounds<Pixels>,
    max_dist: f32,
) -> bool {
    let ox = f32::from(viewport.origin.x) + camera.pan_x;
    let oy = f32::from(viewport.origin.y) + camera.pan_y;
    let x0 = p0_w.0 * camera.zoom + ox;
    let y0 = p0_w.1 * camera.zoom + oy;
    let x1 = p1_w.0 * camera.zoom + ox;
    let y1 = p1_w.1 * camera.zoom + oy;
    let sx = f32::from(screen.x);
    let sy = f32::from(screen.y);
    let pad = 32.0 + max_dist;
    sx >= x0.min(x1) - pad
        && sx <= x0.max(x1) + pad
        && sy >= y0.min(y1) - pad
        && sy <= y0.max(y1) + pad
}

pub(super) fn compute_edge_screen_curve(
    p0_w: (f32, f32),
    p1_w: (f32, f32),
    bidirectional: bool,
    camera: &Camera,
    bounds: Bounds<Pixels>,
) -> Option<EdgeScreenCurve> {
    let p0 = bounds.origin + camera.world_to_local(p0_w.0, p0_w.1);
    let p1 = bounds.origin + camera.world_to_local(p1_w.0, p1_w.1);
    let dx = f32::from(p1.x - p0.x);
    let dy = f32::from(p1.y - p0.y);
    let dist = (dx * dx + dy * dy).sqrt();
    if dist < 2.0 {
        return None;
    }
    let nx = -dy / dist;
    let ny = dx / dist;
    let curve_mag = if bidirectional {
        (dist * 0.14).clamp(8.0, 32.0)
    } else {
        (dist * 0.06).clamp(3.0, 14.0)
    };
    let ctrl_x = (f32::from(p0.x) + f32::from(p1.x)) * 0.5 + nx * curve_mag;
    let ctrl_y = (f32::from(p0.y) + f32::from(p1.y)) * 0.5 + ny * curve_mag;
    let ctrl = point(px(ctrl_x), px(ctrl_y));
    let c1 = point(
        px(f32::from(p0.x) + (ctrl_x - f32::from(p0.x)) * 0.66),
        px(f32::from(p0.y) + (ctrl_y - f32::from(p0.y)) * 0.66),
    );
    let c2 = point(
        px(f32::from(p1.x) + (ctrl_x - f32::from(p1.x)) * 0.66),
        px(f32::from(p1.y) + (ctrl_y - f32::from(p1.y)) * 0.66),
    );
    let mid = point(
        px(0.25 * f32::from(p0.x) + 0.5 * ctrl_x + 0.25 * f32::from(p1.x)),
        px(0.25 * f32::from(p0.y) + 0.5 * ctrl_y + 0.25 * f32::from(p1.y)),
    );
    Some(EdgeScreenCurve { p0, ctrl, c1, c2, p1, mid })
}

#[inline]
pub(super) fn point_to_segment_dist_sq(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let vx = b.0 - a.0;
    let vy = b.1 - a.1;
    let len_sq = vx * vx + vy * vy;
    if len_sq < 1e-4 {
        let dx = p.0 - a.0;
        let dy = p.1 - a.1;
        return dx * dx + dy * dy;
    }
    let t = (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / len_sq).clamp(0.0, 1.0);
    let dx = p.0 - (a.0 + vx * t);
    let dy = p.1 - (a.1 + vy * t);
    dx * dx + dy * dy
}

pub(super) fn point_to_cubic_bezier_dist_sq(
    pt: Point<Pixels>,
    curve: &EdgeScreenCurve,
    max_dist: f32,
) -> Option<f32> {
    let tx = f32::from(pt.x);
    let ty = f32::from(pt.y);
    let x0 = f32::from(curve.p0.x);
    let y0 = f32::from(curve.p0.y);
    let x1 = f32::from(curve.c1.x);
    let y1 = f32::from(curve.c1.y);
    let x2 = f32::from(curve.c2.x);
    let y2 = f32::from(curve.c2.y);
    let x3 = f32::from(curve.p1.x);
    let y3 = f32::from(curve.p1.y);

    // Convex-hull AABB reject: every point on a cubic Bezier lies within its control polygon.
    let min_x = x0.min(x1).min(x2).min(x3) - max_dist;
    let max_x = x0.max(x1).max(x2).max(x3) + max_dist;
    if tx < min_x || tx > max_x {
        return None;
    }
    let min_y = y0.min(y1).min(y2).min(y3) - max_dist;
    let max_y = y0.max(y1).max(y2).max(y3) + max_dist;
    if ty < min_y || ty > max_y {
        return None;
    }

    let target = (tx, ty);
    let steps = 14usize;
    let mut prev = (x0, y0);
    let mut best_sq = f32::INFINITY;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        let u2 = u * u;
        let t2 = t * t;
        let w0 = u2 * u;
        let w1 = 3.0 * u2 * t;
        let w2 = 3.0 * u * t2;
        let w3 = t2 * t;
        let cur = (
            w0 * x0 + w1 * x1 + w2 * x2 + w3 * x3,
            w0 * y0 + w1 * y1 + w2 * y2 + w3 * y3,
        );
        best_sq = best_sq.min(point_to_segment_dist_sq(target, prev, cur));
        prev = cur;
    }
    (best_sq <= max_dist * max_dist).then_some(best_sq)
}

#[allow(dead_code)]
pub(super) fn point_to_cubic_bezier_dist(pt: Point<Pixels>, curve: EdgeScreenCurve) -> f32 {
    point_to_cubic_bezier_dist_sq(pt, &curve, f32::INFINITY)
        .map(f32::sqrt)
        .unwrap_or(f32::INFINITY)
}

/// Bounded per-pane cache of shaped graph node labels, valid across pan/hover/physics frames
/// while zoom bucket and snapshot remain unchanged.
#[derive(Default)]
pub(super) struct GraphLabelCache {
    snapshot_ptr: usize,
    font_size_key: u16,
    entries: std::collections::HashMap<(usize, u32, bool), ShapedLine>,
}

impl GraphLabelCache {
    pub(super) fn prepare(&mut self, snapshot_ptr: usize, font_size_f: f32) {
        let key = (font_size_f * 10.0).round() as u16;
        if self.snapshot_ptr != snapshot_ptr || self.font_size_key != key || self.entries.len() > 512 {
            self.entries.clear();
            self.snapshot_ptr = snapshot_ptr;
            self.font_size_key = key;
        }
    }

    pub(super) fn get_or_shape(
        &mut self,
        node_idx: usize,
        color: Rgba,
        full_text: bool,
        raw_label: &str,
        font: &Font,
        font_size: Pixels,
        window: &Window,
    ) -> ShapedLine {
        let color_key = ((color.r * 255.0) as u32)
            | (((color.g * 255.0) as u32) << 8)
            | (((color.b * 255.0) as u32) << 16)
            | (((color.a * 255.0) as u32) << 24);
        let key = (node_idx, color_key, full_text);
        if let Some(existing) = self.entries.get(&key) {
            return existing.clone();
        }
        let label_text: SharedString = if !full_text
            && raw_label.len() > 26
            && raw_label.chars().count() > 26
        {
            let truncated: String = raw_label.chars().take(25).collect();
            format!("{truncated}…").into()
        } else {
            raw_label.to_owned().into()
        };
        let run = TextRun {
            len: label_text.len(),
            font: font.clone(),
            color: color.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window
            .text_system()
            .shape_line(label_text, font_size, &[run], None);
        self.entries.insert(key, shaped.clone());
        shaped
    }
}

/// Row-batched dot-grid path cache for the graph canvas, rebuilt only when camera or viewport changes.
#[derive(Default)]
pub(super) struct GraphDotGridCache {
    key: Option<(Camera, Bounds<Pixels>)>,
    rows: Vec<gpui::Path>,
}

impl GraphDotGridCache {
    pub(super) fn paint(&mut self, camera: Camera, bounds: Bounds<Pixels>, color: Rgba, window: &mut Window) {
        if camera.zoom < 0.48 {
            return;
        }
        let step = 36.0 * camera.zoom;
        if step < 14.0 {
            return;
        }
        if self.key != Some((camera, bounds)) {
            let ox = camera.pan_x.rem_euclid(step);
            let oy = camera.pan_y.rem_euclid(step);
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let mut rows = Vec::with_capacity((h / step) as usize + 2);
            let mut y = oy;
            while y < h {
                let mut builder = PathBuilder::fill();
                let mut x = ox;
                let y0 = bounds.origin.y + px(y);
                let y1 = y0 + px(1.2);
                while x < w {
                    let x0 = bounds.origin.x + px(x);
                    let x1 = x0 + px(1.2);
                    builder.move_to(point(x0, y0));
                    builder.line_to(point(x1, y0));
                    builder.line_to(point(x1, y1));
                    builder.line_to(point(x0, y1));
                    builder.close();
                    x += step;
                }
                if let Ok(path) = builder.build() {
                    rows.push(path);
                }
                y += step;
            }
            self.key = Some((camera, bounds));
            self.rows = rows;
        }
        for path in &self.rows {
            window.paint_path(path.clone(), color);
        }
    }
}

pub(super) fn fnv_hash(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in text.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub(super) fn with_alpha(mut color: Rgba, alpha: f32) -> Rgba {
    color.a = alpha.clamp(0.0, 1.0);
    color
}

pub(super) fn mix_color(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn edge_aabb_and_segment_clip_preserve_hits_and_reject_far_segments() {
        let viewport = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let cam = Camera {
            pan_x: 0.0,
            pan_y: 0.0,
            zoom: 1.0,
        };
        let curve = compute_edge_screen_curve((100.0, 100.0), (300.0, 100.0), true, &cam, viewport)
            .expect("curve");
        // Midpoint on curve must pass both coarse AABB and exact squared distance check.
        assert!(edge_coarse_hit_possible(curve.mid, (100.0, 100.0), (300.0, 100.0), &cam, viewport, 7.5));
        assert!(point_to_cubic_bezier_dist_sq(curve.mid, &curve, 7.5).is_some_and(|d2| d2 < 2.0));
        // Far away cursor must be rejected by coarse AABB immediately.
        assert!(!edge_coarse_hit_possible(point(px(600.), px(500.)), (100.0, 100.0), (300.0, 100.0), &cam, viewport, 7.5));
        // Diagonal chord completely outside viewport (0..800, 0..600) must be rejected by Liang-Barsky.
        assert!(!segment_intersects_rect((-500.0, 100.0), (100.0, -500.0), 0.0, 800.0, 0.0, 600.0));
        // Diagonal chord passing through viewport must be accepted.
        assert!(segment_intersects_rect((-100.0, -100.0), (900.0, 700.0), 0.0, 800.0, 0.0, 600.0));
    }
}