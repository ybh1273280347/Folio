//! Horizontal scrolling shared by database views.
use crate::gpui::{self, Pixels, px};
use gpui_kit::base::ScrollbarHandle;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Default)]
struct TableHScrollState {
    hx: f32,
    max_hx: f32,
    track_viewport_w: f32,
}

/// Shared horizontal scroll state bridged directly into `folio_ui::Scrollbar`.
#[derive(Clone, Default)]
pub(crate) struct TableHScrollHandle {
    state: Rc<Cell<TableHScrollState>>,
}

impl TableHScrollHandle {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn hx(&self) -> f32 {
        self.state.get().hx
    }

    pub(crate) fn set_hx_clamped(&self, hx: f32, max_hx: f32) {
        let mut s = self.state.get();
        let max_hx = max_hx.max(0.0);
        s.max_hx = max_hx;
        s.hx = hx.clamp(0.0, max_hx);
        self.state.set(s);
    }

    pub(crate) fn sync_layout(&self, max_hx: f32, track_viewport_w: f32) -> f32 {
        let mut s = self.state.get();
        let max_hx = max_hx.max(0.0);
        s.max_hx = max_hx;
        s.track_viewport_w = track_viewport_w.max(0.0);
        s.hx = s.hx.clamp(0.0, max_hx);
        self.state.set(s);
        s.hx
    }

    pub(crate) fn scroll_by(&self, delta_x: f32, max_hx: f32) -> bool {
        let mut s = self.state.get();
        let max_hx = max_hx.max(0.0);
        let next = (s.hx + delta_x).clamp(0.0, max_hx);
        let changed = (next - s.hx).abs() > 0.01;
        s.max_hx = max_hx;
        s.hx = next;
        self.state.set(s);
        changed
    }
}

impl ScrollbarHandle for TableHScrollHandle {
    fn viewport_bounds(&self) -> gpui::Bounds<Pixels> {
        gpui::Bounds::default()
    }

    fn offset(&self) -> gpui::Point<Pixels> {
        gpui::point(px(-self.state.get().hx), px(0.))
    }

    fn set_offset(&self, offset: gpui::Point<Pixels>) {
        let mut s = self.state.get();
        s.hx = (-f32::from(offset.x)).clamp(0.0, s.max_hx.max(0.0));
        self.state.set(s);
    }

    fn content_size(&self) -> gpui::Size<Pixels> {
        let s = self.state.get();
        gpui::size(px(s.track_viewport_w + s.max_hx), px(0.))
    }
}

/// Extract horizontal scroll delta and whether vertical scrolling must be suppressed.
/// Holding Shift always suppresses vertical scrolling even at horizontal scroll limits.
pub(crate) fn resolve_horizontal_wheel(delta: gpui::ScrollDelta, shift: bool) -> (f32, bool) {
    let (dx, dy) = match delta {
        gpui::ScrollDelta::Pixels(d) => (f32::from(d.x), f32::from(d.y)),
        gpui::ScrollDelta::Lines(l) => (l.x * 36.0, l.y * 36.0),
    };
    if shift {
        let horiz = if dx.abs() > 0.01 { dx } else { dy };
        (horiz, true)
    } else if dx.abs() > 0.01 {
        (dx, dy.abs() <= 0.01)
    } else {
        (0.0, false)
    }
}
