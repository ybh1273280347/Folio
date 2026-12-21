//! Animated pill toggle switch with macOS-style spring travel and capsule stretch.

use gpui::{
    AnyElement, App, BorderStyle, Bounds, BoxShadow, ClickEvent, Corners, ElementId,
    InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, Rgba,
    StatefulInteractiveElement, Styled, Window, canvas, div, point, px, quad, rgba, size,
};
use std::{
    cell::RefCell,
    rc::Rc,
    time::Instant,
};

const SPRING_STIFFNESS: f32 = 520.0;
const SPRING_DAMPING: f32 = 38.0;
const MAX_STEP_DT: f32 = 1.0 / 240.0;
const MAX_FRAME_DT: f32 = 0.05;
const SETTLE_POS_EPS: f32 = 0.002;
const SETTLE_VEL_EPS: f32 = 0.015;
const VELOCITY_STRETCH_GAIN: f32 = 0.045;
const MAX_STRETCH_RATIO: f32 = 0.24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToggleSwitchSize {
    /// Standard 38x22px switch for settings and forms.
    Regular,
    /// Compact 30x18px switch for popovers and dense toolbars.
    Compact,
}

impl ToggleSwitchSize {
    fn metrics(self) -> (f32, f32, f32) {
        match self {
            Self::Regular => (38.0, 22.0, 2.0),
            Self::Compact => (30.0, 18.0, 2.0),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ToggleSwitchColors {
    pub track_on: Rgba,
    pub track_off: Rgba,
    pub thumb_on: Rgba,
    pub thumb_off: Rgba,
}

#[derive(Clone, Debug)]
struct ToggleMotion {
    target: bool,
    position: f32,
    velocity: f32,
    last_frame: Instant,
}

impl ToggleMotion {
    fn new(checked: bool, now: Instant) -> Self {
        Self {
            target: checked,
            position: if checked { 1.0 } else { 0.0 },
            velocity: 0.0,
            last_frame: now,
        }
    }

    fn snap(&mut self, checked: bool, now: Instant) {
        self.target = checked;
        self.position = if checked { 1.0 } else { 0.0 };
        self.velocity = 0.0;
        self.last_frame = now;
    }

    fn advance(&mut self, checked: bool, now: Instant, reduce_motion: bool) -> bool {
        let elapsed = now.saturating_duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;

        if reduce_motion {
            self.snap(checked, now);
            return false;
        }

        let target_changed = self.target != checked;
        self.target = checked;
        let goal = if checked { 1.0 } else { 0.0 };

        if !target_changed
            && (goal - self.position).abs() <= SETTLE_POS_EPS
            && self.velocity.abs() <= SETTLE_VEL_EPS
        {
            self.position = goal;
            self.velocity = 0.0;
            return false;
        }

        // On the exact frame a click flips the target after sitting idle, seed with a tiny
        // sub-step instead of using the idle duration so motion always starts smoothly from
        // the current position.
        let dt_total = if target_changed && elapsed > MAX_FRAME_DT {
            MAX_STEP_DT
        } else {
            elapsed.min(MAX_FRAME_DT)
        };

        if dt_total > 0.0 {
            let steps = ((dt_total / MAX_STEP_DT).ceil() as usize).max(1);
            let sub_dt = dt_total / steps as f32;
            for _ in 0..steps {
                let accel = (goal - self.position) * SPRING_STIFFNESS
                    - self.velocity * SPRING_DAMPING;
                self.velocity += accel * sub_dt;
                self.position += self.velocity * sub_dt;
            }
        }

        let settled = (goal - self.position).abs() <= SETTLE_POS_EPS
            && self.velocity.abs() <= SETTLE_VEL_EPS;
        if settled {
            self.position = goal;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }

    fn stretch_ratio(&self) -> f32 {
        (self.velocity.abs() * VELOCITY_STRETCH_GAIN).min(MAX_STRETCH_RATIO)
    }
}

fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Shared pill toggle switch with macOS-inspired spring travel and capsule stretch.
#[derive(IntoElement)]
pub struct ToggleSwitch {
    id: ElementId,
    checked: bool,
    size: ToggleSwitchSize,
    colors: ToggleSwitchColors,
    on_click: Option<ClickHandler>,
}

impl ToggleSwitch {
    pub fn new(id: impl Into<ElementId>, checked: bool, colors: ToggleSwitchColors) -> Self {
        Self {
            id: id.into(),
            checked,
            size: ToggleSwitchSize::Regular,
            colors,
            on_click: None,
        }
    }

    pub fn compact(mut self) -> Self {
        self.size = ToggleSwitchSize::Compact;
        self
    }

    pub fn with_size(mut self, size: ToggleSwitchSize) -> Self {
        self.size = size;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for ToggleSwitch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ToggleSwitch {
            id,
            checked,
            size: switch_size,
            colors,
            on_click,
        } = self;

        let (width_px, height_px, pad_px) = switch_size.metrics();
        let motion_state = window
            .use_keyed_state(
                (id.clone(), "folio-toggle-switch-motion"),
                cx,
                |_, _| Rc::new(RefCell::new(ToggleMotion::new(checked, Instant::now()))),
            )
            .read(cx)
            .clone();

        let painter: AnyElement = canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window, cx| {
                let now = Instant::now();
                let (pos, stretch, animating) = {
                    let mut motion = motion_state.borrow_mut();
                    let animating = motion.advance(checked, now, cx.reduce_motion());
                    (motion.position, motion.stretch_ratio(), animating)
                };

                if animating {
                    window.request_animation_frame();
                }

                let t = pos.clamp(0.0, 1.0);
                let track_color = lerp_rgba(colors.track_off, colors.track_on, t);
                let thumb_color = lerp_rgba(colors.thumb_off, colors.thumb_on, t);

                let track_h = f32::from(bounds.size.height);
                let track_w = f32::from(bounds.size.width);
                let track_radius = px(track_h * 0.5);

                window.paint_quad(quad(
                    bounds,
                    Corners::all(track_radius),
                    track_color,
                    px(0.),
                    gpui::transparent_black(),
                    BorderStyle::Solid,
                ));

                let thumb_d = (track_h - pad_px * 2.0).max(2.0);
                let thumb_w = (thumb_d * (1.0 + stretch)).min(track_w - pad_px * 2.0);
                let travel = (track_w - pad_px * 2.0 - thumb_w).max(0.0);
                // Allow subtle physical travel while keeping the thumb strictly inside the track.
                let thumb_x = f32::from(bounds.origin.x) + pad_px + travel * t;
                let thumb_y = f32::from(bounds.origin.y) + (track_h - thumb_d) * 0.5;
                let thumb_bounds = Bounds::new(
                    point(px(thumb_x), px(thumb_y)),
                    size(px(thumb_w), px(thumb_d)),
                );
                let thumb_radii = Corners::all(px(thumb_d * 0.5));
                let thumb_shadow = BoxShadow {
                    color: rgba(0x0000002e).into(),
                    offset: point(px(0.), px(1.)),
                    blur_radius: px(2.5),
                    spread_radius: px(0.),
                    inset: false,
                };
                window.paint_drop_shadows(
                    thumb_bounds,
                    thumb_radii,
                    std::slice::from_ref(&thumb_shadow),
                );
                window.paint_quad(quad(
                    thumb_bounds,
                    thumb_radii,
                    thumb_color,
                    px(0.),
                    gpui::transparent_black(),
                    BorderStyle::Solid,
                ));
            },
        )
        .size_full()
        .into_any_element();

        let mut root = div()
            .id(id)
            .w(px(width_px))
            .h(px(height_px))
            .flex_shrink_0()
            .rounded_full()
            .child(painter);

        if let Some(handler) = on_click {
            root = root
                .cursor_pointer()
                .hover(move |s| s.opacity(if checked { 0.92 } else { 0.88 }))
                .on_click(handler);
        }

        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn spring_stretches_mid_flight_and_settles_cleanly() {
        let t0 = Instant::now();
        let mut m = ToggleMotion::new(false, t0);
        assert_eq!(m.position, 0.0);
        assert_eq!(m.stretch_ratio(), 0.0);

        // Toggle on and step through ~300ms at 60Hz.
        let mut now = t0;
        let mut max_stretch = 0.0_f32;
        let mut still_running = true;
        for _ in 0..30 {
            now += Duration::from_millis(16);
            still_running = m.advance(true, now, false);
            max_stretch = max_stretch.max(m.stretch_ratio());
            if !still_running {
                break;
            }
        }
        assert!(max_stretch > 0.08, "expected noticeable mid-flight stretch, got {max_stretch}");
        assert!(!still_running, "expected spring to settle within 480ms");
        assert_eq!(m.position, 1.0);
        assert_eq!(m.stretch_ratio(), 0.0);
    }

    #[test]
    fn reduce_motion_snaps_and_idle_click_animates() {
        let t0 = Instant::now();
        let mut m = ToggleMotion::new(false, t0);
        let running = m.advance(true, t0 + Duration::from_millis(16), true);
        assert!(!running);
        assert_eq!(m.position, 1.0);

        // Sitting idle for 5 seconds and then clicking must still start animating smoothly.
        let running = m.advance(false, t0 + Duration::from_secs(5), false);
        assert!(running);
        assert!(m.position > 0.95 && m.position < 1.0);
    }
}
