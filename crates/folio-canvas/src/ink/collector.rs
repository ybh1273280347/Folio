//! Incremental ink capture: decimation, EMA position smoothing, and pressure width ratios.

use std::time::Instant;

use crate::ink::pressure::{self, PRESSURE_START};
use crate::ink::smooth::smooth_point;
use crate::scene::WPoint;

pub const MIN_SAMPLE_DIST_SCREEN: f64 = 2.0;
pub const SMOOTH_ALPHA: f64 = 0.5;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InkStroke {
    pub points: Vec<WPoint>,
    pub widths: Vec<f64>,
}

#[derive(Debug)]
pub struct InkCollector {
    zoom: f64,
    taper: bool,
    start: Instant,
    min_dist: f64,
    smooth_pt: WPoint,
    last_raw: Option<(WPoint, f64)>,
    p_ema: f64,
    stroke: InkStroke,
}

impl InkCollector {
    pub fn new(zoom: f64, taper: bool) -> Self {
        let min_dist = if zoom > 0.0 {
            MIN_SAMPLE_DIST_SCREEN / zoom
        } else {
            MIN_SAMPLE_DIST_SCREEN
        };
        Self {
            zoom,
            taper,
            start: Instant::now(),
            min_dist,
            smooth_pt: WPoint::default(),
            last_raw: None,
            p_ema: PRESSURE_START,
            stroke: InkStroke::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.stroke.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.stroke.points.is_empty()
    }

    pub fn points(&self) -> &[WPoint] {
        &self.stroke.points
    }

    pub fn widths(&self) -> &[f64] {
        &self.stroke.widths
    }

    pub fn finish(mut self) -> InkStroke {
        crate::scene::taper_widths_tail(&mut self.stroke.widths);
        self.stroke
    }

    pub fn push_with_pressure(&mut self, raw: WPoint, hw_pressure: Option<f64>) -> bool {
        let t_ms = self.start.elapsed().as_secs_f64() * 1000.0;
        self.push_at(raw, t_ms, hw_pressure)
    }

    pub fn push_at(&mut self, raw: WPoint, t_ms: f64, hw_pressure: Option<f64>) -> bool {
        if self.stroke.points.is_empty() {
            self.smooth_pt = raw;
            self.stroke.points.push(raw);
            if let Some(p) = hw_pressure {
                self.p_ema = pressure::smooth_pressure(self.p_ema, p);
            }
            if self.taper {
                self.stroke
                    .widths
                    .push(width_ratio(self.p_ema, hw_pressure.is_some()));
            }
            self.last_raw = Some((raw, t_ms));
            return true;
        }

        if self.smooth_pt.distance(raw) < self.min_dist {
            return false;
        }

        match hw_pressure {
            Some(p) => self.p_ema = pressure::smooth_pressure(self.p_ema, p),
            None => {
                if let Some((last_pt, last_t)) = self.last_raw {
                    let dt = t_ms - last_t;
                    if dt > 0.0 {
                        let speed = (last_pt.distance(raw) / dt) * self.zoom;
                        let p = pressure::speed_to_pressure(speed);
                        self.p_ema = pressure::smooth_pressure(self.p_ema, p);
                    }
                }
            }
        }
        self.last_raw = Some((raw, t_ms));

        self.smooth_pt = smooth_point(self.smooth_pt, raw, SMOOTH_ALPHA);
        self.stroke.points.push(self.smooth_pt);
        if self.taper {
            self.stroke
                .widths
                .push(width_ratio(self.p_ema, hw_pressure.is_some()));
        }
        true
    }
}

fn width_ratio(p_ema: f64, hardware: bool) -> f64 {
    if hardware {
        pressure::width_from_hardware_pressure(p_ema)
    } else {
        pressure::width_ratio_from_smooth_pressure(p_ema)
    }
}
