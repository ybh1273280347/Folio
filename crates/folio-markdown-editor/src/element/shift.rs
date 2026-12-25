//! Custom GPUI elements for window-positioned overlays, ripple offsets, and drag-drop settle shifts.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, ContentMask, Element, ElementId, GlobalElementId, Hsla,
    InspectorElementId, LayoutId, Pixels, Style, Window, fill, point, px,
};

/// Positions a floating element at exact window coordinates and clips it only
/// against the window viewport rather than clamping it back inside screen edges.
pub(super) struct WindowPositioned {
    pub(super) origin: gpui::Point<Pixels>,
    pub(super) child: AnyElement,
}

impl Element for WindowPositioned {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            position: gpui::Position::Absolute,
            ..Style::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let window_bounds = Bounds {
            origin: gpui::Point::default(),
            size: window.viewport_size(),
        };
        window.with_content_mask(Some(ContentMask { bounds: window_bounds }), |window| {
            self.child.prepaint_as_root(
                self.origin,
                gpui::AvailableSpace::min_size(),
                window,
                cx,
            );
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let window_bounds = Bounds {
            origin: gpui::Point::default(),
            size: window.viewport_size(),
        };
        window.with_content_mask(Some(ContentMask { bounds: window_bounds }), |window| {
            self.child.paint(window, cx);
        });
    }
}
pub(super) const DRAG_SETTLE_GLOW_MS: f32 = 265.;

/// Draws a block offset from its laid-out bounds during post-drop spring-in,
/// with an optional soft landing glow, without re-running layout on the document.
pub(super) struct DragSettleShift {
    pub(super) child: AnyElement,
    pub(super) card_origin: gpui::Point<Pixels>,
    pub(super) group_origin: Rc<Cell<Option<gpui::Point<Pixels>>>>,
    pub(super) remaining: f32,
    pub(super) landing_glow: Option<Hsla>,
}

/// Zero-relayout vertical offset wrapper for staggered ripple avoidance around a drop gap.
pub(super) struct RippleOffsetShift {
    pub(super) child: AnyElement,
    pub(super) dy: Pixels,
}

impl Element for RippleOffsetShift {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_element_offset(point(px(0.), self.dy), |window| {
            self.child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

impl Element for DragSettleShift {
    type RequestLayoutState = ();
    type PrepaintState = gpui::Point<Pixels>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> gpui::Point<Pixels> {
        let origin = self.group_origin.get().unwrap_or_else(|| {
            self.group_origin.set(Some(bounds.origin));
            bounds.origin
        });
        let delta = (self.card_origin - origin) * self.remaining;
        window.with_element_offset(delta, |window| {
            self.child.prepaint(window, cx);
        });
        delta
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        delta: &mut gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(glow) = self.landing_glow {
            let glow_bounds = Bounds::from_corners(
                point(bounds.left() + delta.x - px(6.), bounds.top() + delta.y - px(4.)),
                point(bounds.right() + delta.x + px(6.), bounds.bottom() + delta.y + px(4.)),
            );
            window.paint_quad(fill(glow_bounds, glow).corner_radii(px(6.)));
        }
        self.child.paint(window, cx);
    }
}