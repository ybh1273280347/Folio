//! Pressure (stroke-width) models for the ink pipeline.

use crate::ink::smooth::exp_smooth;

pub const SPEED_MAX: f64 = 4.0;
pub const WIDTH_MIN_RATIO: f64 = 0.35;
pub const PRESSURE_GAMMA: f64 = 0.5;
pub const PRESSURE_EMA_ALPHA: f64 = 0.3;
pub const PRESSURE_START: f64 = 0.6;
pub const HARDWARE_MIN_RATIO: f64 = 0.25;

pub fn speed_to_pressure(speed_px_per_ms: f64) -> f64 {
    (1.0 - speed_px_per_ms / SPEED_MAX).clamp(0.0, 1.0)
}

pub fn smooth_pressure(prev: f64, next: f64) -> f64 {
    exp_smooth(prev, next, PRESSURE_EMA_ALPHA)
}

fn pressure_to_ratio(p: f64, gamma: f64, min_ratio: f64) -> f64 {
    let p = p.clamp(0.0, 1.0);
    min_ratio + (1.0 - min_ratio) * p.powf(gamma)
}

pub fn width_ratio_from_smooth_pressure(p: f64) -> f64 {
    pressure_to_ratio(p, PRESSURE_GAMMA, WIDTH_MIN_RATIO)
}

pub fn width_from_hardware_pressure(p: f64) -> f64 {
    pressure_to_ratio(p, PRESSURE_GAMMA, HARDWARE_MIN_RATIO)
}
