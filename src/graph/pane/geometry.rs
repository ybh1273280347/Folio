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
    pub(super) c1: Point<Pixels>,
    pub(super) c2: Point<Pixels>,
    pub(super) p1: Point<Pixels>,
    pub(super) mid: Point<Pixels>,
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
    let c1 = point(
        px(f32::from(p0.x) + (ctrl_x - f32::from(p0.x)) * 0.66),
        px(f32::from(p0.y) + (ctrl_y - f32::from(p0.y)) * 0.66),
    );
    let c2 = point(
        px(f32::from(p1.x) + (ctrl_x - f32::from(p1.x)) * 0.66),
        px(f32::from(p1.y) + (ctrl_y - f32::from(p1.y)) * 0.66),
    );
    let mid = eval_cubic(p0, c1, c2, p1, 0.5);
    Some(EdgeScreenCurve { p0, c1, c2, p1, mid })
}

pub(super) fn eval_cubic(
    p0: Point<Pixels>,
    c1: Point<Pixels>,
    c2: Point<Pixels>,
    p1: Point<Pixels>,
    t: f32,
) -> Point<Pixels> {
    let u = 1.0 - t;
    let u2 = u * u;
    let t2 = t * t;
    let w0 = u2 * u;
    let w1 = 3.0 * u2 * t;
    let w2 = 3.0 * u * t2;
    let w3 = t2 * t;
    point(
        px(w0 * f32::from(p0.x) + w1 * f32::from(c1.x) + w2 * f32::from(c2.x) + w3 * f32::from(p1.x)),
        px(w0 * f32::from(p0.y) + w1 * f32::from(c1.y) + w2 * f32::from(c2.y) + w3 * f32::from(p1.y)),
    )
}

pub(super) fn point_to_segment_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let vx = b.0 - a.0;
    let vy = b.1 - a.1;
    let len_sq = vx * vx + vy * vy;
    if len_sq < 1e-4 {
        return (p.0 - a.0).hypot(p.1 - a.1);
    }
    let t = (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / len_sq).clamp(0.0, 1.0);
    (p.0 - (a.0 + vx * t)).hypot(p.1 - (a.1 + vy * t))
}

pub(super) fn point_to_cubic_bezier_dist(pt: Point<Pixels>, curve: EdgeScreenCurve) -> f32 {
    let target = (f32::from(pt.x), f32::from(pt.y));
    let steps = 14usize;
    let mut prev = (f32::from(curve.p0.x), f32::from(curve.p0.y));
    let mut best = f32::INFINITY;
    for i in 1..=steps {
        let cur_pt = eval_cubic(curve.p0, curve.c1, curve.c2, curve.p1, i as f32 / steps as f32);
        let cur = (f32::from(cur_pt.x), f32::from(cur_pt.y));
        best = best.min(point_to_segment_dist(target, prev, cur));
        prev = cur;
    }
    best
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