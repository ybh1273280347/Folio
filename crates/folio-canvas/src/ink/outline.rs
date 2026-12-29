//! Variable-width stroke geometry: closed ribbon and dot outlines.

use crate::scene::WPoint;

pub const CAP_SEGMENTS: usize = 8;
pub const DOT_SEGMENTS: usize = 24;

fn normalize(v: WPoint) -> Option<WPoint> {
    let len = (v.x * v.x + v.y * v.y).sqrt();
    if len < 1e-12 {
        None
    } else {
        Some(WPoint::new(v.x / len, v.y / len))
    }
}

fn perp(v: WPoint) -> WPoint {
    WPoint::new(-v.y, v.x)
}

fn width_at(widths: &[f64], i: usize) -> f64 {
    if widths.is_empty() {
        1.0
    } else {
        widths[i.min(widths.len() - 1)]
    }
}

/// A new sample only changes the previous end normal and the end cap.
/// Keep a single contour so self-intersections and opacity match the final fill.
#[derive(Debug, Default)]
pub struct LiveRibbon {
    left: Vec<WPoint>,
    right: Vec<WPoint>,
    cap: Vec<WPoint>,
    width: f64,
}

impl LiveRibbon {
    pub fn update(&mut self, points: &[WPoint], ratios: &[f64], width: f64) {
        if self.width != width {
            self.left.clear();
            self.right.clear();
            self.width = width;
        }
        if points.len() == 1 {
            self.cap = dot_outline(points[0], (width * ratios[0]).max(0.5));
            return;
        }
        let next = if self.left.is_empty() {
            2
        } else {
            self.right.len() + 3
        };
        for end in next..=points.len() {
            let start = end.saturating_sub(3);
            let mut widths = [0.; 3];
            for (w, ratio) in widths.iter_mut().zip(&ratios[start..end]) {
                *w = width * ratio;
            }
            let tail = ribbon_outline(&points[start..end], &widths);
            let cap = CAP_SEGMENTS + 1;
            if end == 2 {
                self.left.extend_from_slice(&tail[..cap]);
            } else {
                self.left.push(tail[cap]);
                self.right.push(*tail.last().unwrap());
            }
            let offset = cap + usize::from(end > 2);
            self.cap.clear();
            self.cap.extend_from_slice(&tail[offset..offset + cap]);
        }
    }

    pub fn contour(&self) -> impl Iterator<Item = WPoint> + '_ {
        self.left
            .iter()
            .chain(&self.cap)
            .chain(self.right.iter().rev())
            .copied()
    }
}

#[cfg(test)]
#[test]
fn live_ribbon_preserves_pressure_caps_and_reversals() {
    let p = [
        WPoint::new(0., 2.),
        WPoint::new(1., 3.),
        WPoint::new(0., 2.),
        WPoint::new(6., 3.),
    ];
    let widths = [0.2, 1., 0.5, 1.5];
    let mut ribbon = LiveRibbon::default();
    ribbon.update(&p[..2], &widths[..2], 1.);
    ribbon.update(&p[..3], &widths[..3], 1.);
    ribbon.update(&p, &widths, 1.);
    assert_eq!(
        ribbon.contour().collect::<Vec<_>>(),
        ribbon_outline(&p, &widths)
    );
}

pub fn ribbon_outline(points: &[WPoint], widths: &[f64]) -> Vec<WPoint> {
    let n = points.len();
    if n < 2 {
        return Vec::new();
    }

    let dirs: Vec<WPoint> = (0..n - 1)
        .map(|i| normalize(points[i + 1] - points[i]).unwrap_or_else(|| WPoint::new(1.0, 0.0)))
        .collect();

    let mut normals: Vec<WPoint> = Vec::with_capacity(n);
    for i in 0..n {
        let nrm = match (
            i.checked_sub(1).map(|j| perp(dirs[j])),
            perp(dirs[i.min(n - 2)]),
        ) {
            (Some(a), b) => normalize(a + b).unwrap_or_else(|| {
                if i < n - 1 {
                    perp(dirs[i])
                } else {
                    perp(dirs[n - 2])
                }
            }),
            (None, b) => b,
        };
        normals.push(nrm);
    }

    let left = |i: usize| points[i] + normals[i] * (width_at(widths, i) / 2.0);
    let right = |i: usize| points[i] - normals[i] * (width_at(widths, i) / 2.0);

    let mut out: Vec<WPoint> = Vec::with_capacity(2 * n + 2 * CAP_SEGMENTS - 2);

    let w0 = width_at(widths, 0) / 2.0;
    let r0 = normals[0] * (-w0);
    let back = dirs[0] * (-w0);
    for t in 0..=CAP_SEGMENTS {
        let theta = std::f64::consts::PI * t as f64 / CAP_SEGMENTS as f64;
        out.push(points[0] + r0 * theta.cos() + back * theta.sin());
    }

    for i in 1..n - 1 {
        out.push(left(i));
    }

    let last = n - 1;
    let wl = width_at(widths, last) / 2.0;
    let l_end = normals[last] * wl;
    let fwd = dirs[n - 2] * wl;
    for t in 0..=CAP_SEGMENTS {
        let theta = std::f64::consts::PI * t as f64 / CAP_SEGMENTS as f64;
        out.push(points[last] + l_end * theta.cos() + fwd * theta.sin());
    }

    for i in (1..n - 1).rev() {
        out.push(right(i));
    }

    out
}

pub fn dot_outline(center: WPoint, diameter: f64) -> Vec<WPoint> {
    let r = (diameter / 2.0).max(0.25);
    (0..DOT_SEGMENTS)
        .map(|i| {
            let theta = std::f64::consts::TAU * i as f64 / DOT_SEGMENTS as f64;
            WPoint::new(center.x + r * theta.cos(), center.y + r * theta.sin())
        })
        .collect()
}
