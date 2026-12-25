//! Pure exponential smoothing helpers for the ink pipeline.

use crate::scene::WPoint;

pub fn exp_smooth(prev: f64, next: f64, alpha: f64) -> f64 {
    debug_assert!((0.0..=1.0).contains(&alpha), "alpha must be in 0..=1");
    prev + alpha * (next - prev)
}

pub fn smooth_point(prev: WPoint, next: WPoint, alpha: f64) -> WPoint {
    WPoint::new(
        exp_smooth(prev.x, next.x, alpha),
        exp_smooth(prev.y, next.y, alpha),
    )
}
