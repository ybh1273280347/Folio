use gpui_kit::{Bounds, Pixels, Point, point, px};

const MIN_SCALE: f32 = 0.1;
const MAX_SCALE: f32 = 16.0;
pub(super) const WHEEL_ZOOM_STEP: f32 = 1.12;

#[derive(Clone, Copy)]
pub(super) enum ZoomMode {
    Fit,
    Custom(f32),
}

impl ZoomMode {
    pub(super) fn scale(self, fit: impl FnOnce() -> f32) -> f32 {
        match self {
            Self::Fit => fit(),
            Self::Custom(scale) => scale.clamp(MIN_SCALE, MAX_SCALE),
        }
    }

    /// Keeps the same image point under the cursor. A toolbar zoom uses the viewport center.
    pub(super) fn zoom_to(
        &mut self,
        old_scale: f32,
        new_scale: f32,
        pan: Point<Pixels>,
        anchor: Option<Point<Pixels>>,
        bounds: Bounds<Pixels>,
    ) -> Option<(f32, Point<Pixels>)> {
        let new_scale = new_scale.clamp(MIN_SCALE, MAX_SCALE);
        if (new_scale - old_scale).abs() < 0.0001 && matches!(self, Self::Custom(_)) {
            return None;
        }
        let ratio = new_scale / old_scale.max(0.001);
        let next = if let Some(pos) = anchor
            && f32::from(bounds.size.width) > 1.0
            && f32::from(bounds.size.height) > 1.0
        {
            let cursor = pos.relative_to(&bounds.center());
            point(cursor.x - (cursor.x - pan.x) * ratio, cursor.y - (cursor.y - pan.y) * ratio)
        } else {
            point(pan.x * ratio, pan.y * ratio)
        };
        *self = Self::Custom(new_scale);
        Some((new_scale, next))
    }
}

pub(super) fn fit_scale(bounds: Bounds<Pixels>, (width, height): (f32, f32), margin: f32, minimum: f32) -> f32 {
    let vw = f32::from(bounds.size.width);
    let vh = f32::from(bounds.size.height);
    if vw <= 1.0 || vh <= 1.0 {
        return 1.0;
    }
    let width_scale = (vw - margin).max(minimum) / width;
    let height_scale = (vh - margin).max(minimum) / height;
    width_scale.min(height_scale).clamp(MIN_SCALE, 4.0)
}

/// Keep at least 64 px, or half a smaller image, reachable from the viewport.
pub(super) fn clamp_pan(bounds: Bounds<Pixels>, pan: Point<Pixels>, width: f32, height: f32) -> Point<Pixels> {
    let vw = f32::from(bounds.size.width);
    let vh = f32::from(bounds.size.height);
    if vw <= 1.0 || vh <= 1.0 {
        return pan;
    }
    let limit = |viewport: f32, drawn: f32| ((viewport + drawn) * 0.5 - (drawn * 0.5).min(64.0)).max(0.0);
    let x = limit(vw, width);
    let y = limit(vh, height);
    point(px(f32::from(pan.x).clamp(-x, x)), px(f32::from(pan.y).clamp(-y, y)))
}
