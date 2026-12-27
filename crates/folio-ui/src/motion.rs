//! Shared motion primitives for overlay, disclosure and list transitions.
//!
//! Geometry defaults to the fast-out `cubic-bezier(0.22, 1, 0.36, 1)` curve while
//! opacity completes at roughly half the geometry duration, so content is fully
//! opaque before it settles. Exits start from the current pose and drop
//! linearly to zero so closing responds immediately instead of holding opacity
//! at full and easing in reverse. Disclosures ease out from the first frame,
//! while wider layout drawers use a gentler start and end. Presence is
//! caller-owned so an exiting element can stay mounted until its reverse/exit
//! animation finishes.

use std::time::{Duration, Instant};

/// Fast-out, slow-settle enter curve for movable overlays.
pub fn standard_curve(t: f32) -> f32 {
    gpui_kit::base::animation::cubic_bezier(0.22, 1.0, 0.36, 1.0)(t.clamp(0.0, 1.0))
}

/// Gentle start/end curve for docked drawer layout motion.
pub fn resize_curve(t: f32) -> f32 {
    gpui_kit::base::animation::cubic_bezier(0.4, 0.0, 0.2, 1.0)(t.clamp(0.0, 1.0))
}

pub fn ease_out_cubic(t: f32) -> f32 {
    let remaining = 1.0 - t.clamp(0.0, 1.0);
    1.0 - remaining.powi(3)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EnterCurve {
    Standard,
    Reveal,
    EaseOutCubic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MotionSpec {
    pub enter_ms: u32,
    pub exit_ms: u32,
    pub opacity_ms: u32,
    enter_curve: EnterCurve,
}

impl MotionSpec {
    pub const fn new(enter_ms: u32, exit_ms: u32, opacity_ms: u32) -> Self {
        Self {
            enter_ms,
            exit_ms,
            opacity_ms,
            enter_curve: EnterCurve::Standard,
        }
    }
}

pub const POPOVER: MotionSpec = MotionSpec::new(360, 150, 170);
/// Origin-revealed popups: crisper entrance to establish placement, faster exit to get out of the way.
pub const POPOVER_REVEAL: MotionSpec = MotionSpec {
    enter_ms: 140,
    exit_ms: 80,
    opacity_ms: 70,
    enter_curve: EnterCurve::Reveal,
};
/// Dropdown menu popovers (Winc-aligned): 150ms cubic ease-out float-in with instant 0ms dismiss.
pub const POPOVER_MENU: MotionSpec = MotionSpec {
    enter_ms: 150,
    exit_ms: 0,
    opacity_ms: 150,
    enter_curve: EnterCurve::EaseOutCubic,
};
/// Tooltip label: crisp 100ms fade-in and fast 50ms fade-out (no travel).
pub const TOOLTIP_LABEL: MotionSpec = MotionSpec {
    enter_ms: crate::LABEL_ENTER_MS,
    exit_ms: crate::LABEL_EXIT_MS,
    opacity_ms: crate::LABEL_ENTER_MS,
    enter_curve: EnterCurve::EaseOutCubic,
};
/// Cascading submenus: 130ms enter with 75ms exit (always faster closing than opening).
pub const SUBMENU: MotionSpec = MotionSpec::new(
    crate::SUBMENU_ENTER_MS,
    crate::SUBMENU_EXIT_MS,
    85,
);
/// Hover cards with interactive actions: 140ms enter (+4px drop) and 80ms exit.
pub const HOVER_CARD: MotionSpec = MotionSpec::new(
    crate::CARD_ENTER_MS,
    crate::CARD_EXIT_MS,
    90,
);
/// AI minimap preview panel: 150ms enter (+8px slide) and 85ms exit.
pub const HOVER_MINIMAP: MotionSpec = MotionSpec::new(
    crate::MINIMAP_ENTER_MS,
    crate::MINIMAP_EXIT_MS,
    95,
);
/// Large hover preview panels: 170ms enter (+8px slide) and 95ms exit.
pub const HOVER_PREVIEW: MotionSpec = MotionSpec::new(
    crate::PREVIEW_ENTER_MS,
    crate::PREVIEW_EXIT_MS,
    110,
);
pub const MODAL: MotionSpec = MotionSpec::new(180, 150, 80);
pub const LARGE_MODAL: MotionSpec = MotionSpec::new(360, 150, 170);
pub const DRAWER: MotionSpec = MotionSpec::new(280, 160, 140);
pub const DISCLOSURE: MotionSpec = MotionSpec::new(220, 160, 132);
pub const TOAST: MotionSpec = MotionSpec::new(260, 150, 130);
pub const FADE: MotionSpec = MotionSpec::new(170, 150, 170);

#[derive(Clone, Copy, Debug)]
pub struct DisclosureSample {
    pub open: f32,
    pub opacity: f32,
    pub active: bool,
}

/// Height-only disclosure for caller-managed file trees and grouped lists.
#[derive(Clone, Copy, Debug)]
pub struct FoldClip {
    pub from: f32,
    pub opening: bool,
    pub started: Instant,
}

impl FoldClip {
    pub fn sample(&self, now: Instant) -> (f32, bool) {
        let sample = DisclosureTween {
            opening: self.opening,
            from_open: self.from,
            from_opacity: self.from,
            started: self.started,
        }
        .sample(now);
        (sample.open, sample.active)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct DisclosureTween {
    pub(super) opening: bool,
    from_open: f32,
    from_opacity: f32,
    started: Instant,
}

impl DisclosureTween {
    pub(super) fn settled(open: bool, now: Instant) -> Self {
        let value = if open { 1.0 } else { 0.0 };
        Self {
            opening: open,
            from_open: value,
            from_opacity: value,
            started: now,
        }
    }

    pub(super) fn retarget(self, open: bool, now: Instant) -> Self {
        let current = self.sample(now);
        Self {
            opening: open,
            from_open: current.open,
            from_opacity: current.opacity,
            started: now,
        }
    }

    pub(super) fn sample(&self, now: Instant) -> DisclosureSample {
        let duration_ms = if self.opening {
            DISCLOSURE.enter_ms as f32
        } else {
            DISCLOSURE.exit_ms as f32
        };
        let elapsed_ms = now.saturating_duration_since(self.started).as_secs_f32() * 1000.0;
        let target = if self.opening { 1.0 } else { 0.0 };
        let height_t = (elapsed_ms / duration_ms).clamp(0.0, 1.0);
        let opacity_ms = duration_ms * DISCLOSURE.opacity_ms as f32 / DISCLOSURE.enter_ms as f32;
        let opacity_t = (elapsed_ms / opacity_ms).clamp(0.0, 1.0);
        let open = self.from_open + (target - self.from_open) * ease_out_cubic(height_t);
        let opacity = self.from_opacity + (target - self.from_opacity) * ease_out_cubic(opacity_t);
        DisclosureSample {
            open: open.clamp(0.0, 1.0),
            opacity: opacity.clamp(0.0, 1.0),
            active: height_t < 1.0 && (target - self.from_open).abs() > f32::EPSILON,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Segment {
    from: f32,
    to: f32,
    from_geometry: f32,
    from_opacity: f32,
    opening: bool,
    started: Instant,
    duration: Duration,
}

#[derive(Clone, Copy, Debug)]
pub struct MotionSample {
    /// Linear progress 0..1. Use for callers that need their own curve.
    pub raw: f32,
    /// Curved geometry progress 0..1.
    pub geometry: f32,
    /// Curved opacity progress 0..1; reaches 1 around half the enter duration.
    pub opacity: f32,
    /// More frames are needed for this presence.
    pub active: bool,
}

/// Caller-owned interruptible 0..1 presence.
///
/// Keep this beside the data that must remain mounted during exit. In render:
///
/// ```ignore
/// if !self.presence.should_render(open) { return None; }
/// let sample = self.presence.sample(open, Instant::now(), motion::POPOVER);
/// if sample.active { window.request_animation_frame(); }
/// ```
///
/// The state is time-based, so reversing midway continues from the sampled
/// position without jumping, and no frames are requested after it settles.
#[derive(Clone, Debug, Default)]
pub struct MotionPresence {
    raw: f32,
    target: f32,
    geometry: f32,
    opacity: f32,
    segment: Option<Segment>,
}

impl MotionPresence {
    pub fn should_render(&self, open: bool) -> bool {
        open || self.raw > 0.0 || self.segment.is_some()
    }

    pub fn resting_closed(&self) -> bool {
        self.raw <= 0.0 && self.segment.is_none()
    }

    /// Jump to the target without animating, used when reduced motion is active.
    pub fn snap(&mut self, open: bool) {
        let value = if open { 1.0 } else { 0.0 };
        self.raw = value;
        self.target = value;
        self.geometry = value;
        self.opacity = value;
        self.segment = None;
    }

    pub fn sample(&mut self, open: bool, now: Instant, spec: MotionSpec) -> MotionSample {
        self.advance(now, spec);
        let desired = if open { 1.0 } else { 0.0 };
        if (desired - self.target).abs() > f32::EPSILON {
            let from = self.raw;
            let distance = (desired - from).abs();
            if distance <= f32::EPSILON {
                self.raw = desired;
                self.geometry = desired;
                self.opacity = desired;
                self.segment = None;
            } else {
                let opening = desired > from;
                let base = if opening {
                    spec.enter_ms as f32
                } else {
                    spec.exit_ms as f32
                };
                if base <= 0.0 {
                    self.raw = desired;
                    self.geometry = desired;
                    self.opacity = desired;
                    self.segment = None;
                } else {
                    let duration_ms = (base * distance).round().max(50.0) as u64;
                    self.segment = Some(Segment {
                        from,
                        to: desired,
                        from_geometry: self.geometry,
                        from_opacity: self.opacity,
                        opening,
                        started: now,
                        duration: Duration::from_millis(duration_ms),
                    });
                }
            }
            self.target = desired;
        }

        MotionSample {
            raw: self.raw.clamp(0.0, 1.0),
            geometry: self.geometry.clamp(0.0, 1.0),
            opacity: self.opacity.clamp(0.0, 1.0),
            active: self.segment.is_some(),
        }
    }

    fn advance(&mut self, now: Instant, spec: MotionSpec) {
        let Some(segment) = self.segment else {
            return;
        };
        if now < segment.started {
            return;
        }
        let elapsed = now.saturating_duration_since(segment.started).as_secs_f32();
        let duration = segment.duration.as_secs_f32().max(f32::EPSILON);
        let t = (elapsed / duration).clamp(0.0, 1.0);
        self.raw = segment.from + (segment.to - segment.from) * t;
        if segment.opening {
            let curve = |t| match spec.enter_curve {
                EnterCurve::Standard => standard_curve(t),
                EnterCurve::Reveal => gpui_kit::base::animation::cubic_bezier(0.18, 0.85, 0.3, 1.0)(t),
                EnterCurve::EaseOutCubic => ease_out_cubic(t),
            };
            let geometry = curve(t);
            let opacity_t = if spec.enter_ms == 0 {
                t
            } else {
                (t * spec.enter_ms as f32 / spec.opacity_ms.max(1) as f32).min(1.0)
            };
            self.geometry =
                segment.from_geometry + (1.0 - segment.from_geometry) * geometry;
            self.opacity = segment.from_opacity
                + (1.0 - segment.from_opacity) * curve(opacity_t);
        } else {
            // Exit from the current pose with no slow start or held opacity.
            self.geometry = segment.from_geometry * (1.0 - t);
            self.opacity = segment.from_opacity * (1.0 - t);
        }
        if t >= 1.0 {
            self.raw = segment.to;
            self.geometry = segment.to;
            self.opacity = segment.to;
            self.segment = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn enters_and_settles_without_trailing_frames() {
        let start = Instant::now();
        let mut presence = MotionPresence::default();
        assert!(!presence.should_render(false));
        assert!(presence.should_render(true));
        let first = presence.sample(true, start, POPOVER);
        assert!(first.active);
        assert_eq!(first.raw, 0.0);
        let middle = presence.sample(true, at(start, 180), POPOVER);
        assert!(middle.active);
        assert!(middle.geometry > 0.5);
        let end = presence.sample(true, at(start, POPOVER.enter_ms as u64), POPOVER);
        assert!(!end.active);
        assert_eq!(end.raw, 1.0);
        assert_eq!(end.geometry, 1.0);
    }

    #[test]
    fn opacity_completes_around_half_of_enter_duration() {
        let start = Instant::now();
        let mut presence = MotionPresence::default();
        presence.sample(true, start, POPOVER);
        let mid = presence.sample(true, at(start, POPOVER.opacity_ms as u64), POPOVER);
        assert!(mid.opacity >= 0.999);
        assert!(mid.geometry < 0.999);
    }

    #[test]
    fn reversal_starts_at_current_pose_not_zero() {
        let start = Instant::now();
        let mut presence = MotionPresence::default();
        presence.sample(true, start, POPOVER);
        let before = presence.sample(true, at(start, 120), POPOVER);
        assert!(before.raw > 0.0 && before.raw < 1.0);
        let reversed = presence.sample(false, at(start, 120), POPOVER);
        assert!(reversed.active);
        assert!((reversed.raw - before.raw).abs() < 1e-6);
        assert!((reversed.geometry - before.geometry).abs() < 1e-6);
        assert!((reversed.opacity - before.opacity).abs() < 1e-6);
        let closing = presence.sample(false, at(start, 135), POPOVER);
        assert!(closing.raw < reversed.raw);
        let reopened = presence.sample(true, at(start, 135), POPOVER);
        assert!(reopened.active);
        assert!((reopened.raw - closing.raw).abs() < 1e-6);
        assert!((reopened.geometry - closing.geometry).abs() < 1e-6);
        assert!((reopened.opacity - closing.opacity).abs() < 1e-6);
        let opened = presence.sample(true, at(start, 1000), POPOVER);
        assert!(!opened.active);
        assert_eq!(opened.raw, 1.0);
        let closing = presence.sample(false, at(start, 1000), POPOVER);
        assert!(closing.active);
        let settled = presence.sample(false, at(start, 1200), POPOVER);
        assert!(!settled.active);
        assert_eq!(settled.raw, 0.0);
        assert!(!presence.should_render(false));
    }

    #[test]
    fn exit_starts_immediately_without_holding_opacity() {
        let start = Instant::now();
        let mut presence = MotionPresence::default();
        presence.sample(true, start, POPOVER_REVEAL);
        let opened = presence.sample(
            true,
            at(start, POPOVER_REVEAL.enter_ms as u64),
            POPOVER_REVEAL,
        );
        assert_eq!(opened.raw, 1.0);
        assert_eq!(opened.opacity, 1.0);

        let close_at = at(start, POPOVER_REVEAL.enter_ms as u64 + 100);
        let closing = presence.sample(false, close_at, POPOVER_REVEAL);
        assert!(closing.active);
        assert_eq!(closing.raw, 1.0);

        let early = presence.sample(false, close_at + Duration::from_millis(16), POPOVER_REVEAL);
        assert!(early.geometry < closing.geometry);
        assert!(early.opacity < closing.opacity);

        let settled = presence.sample(
            false,
            close_at + Duration::from_millis(POPOVER_REVEAL.exit_ms as u64),
            POPOVER_REVEAL,
        );
        assert!(!settled.active);
        assert_eq!(settled.raw, 0.0);
        assert_eq!(settled.geometry, 0.0);
        assert_eq!(settled.opacity, 0.0);
    }

    #[test]
    fn resize_curve_starts_gently() {
        assert!(resize_curve(0.07) < standard_curve(0.07));
        assert_eq!(resize_curve(0.0), 0.0);
        assert_eq!(resize_curve(1.0), 1.0);
    }

    #[test]
    fn hover_overlays_always_close_faster_than_they_open() {
        for spec in [TOOLTIP_LABEL, HOVER_CARD, HOVER_MINIMAP, HOVER_PREVIEW, SUBMENU] {
            assert!(
                spec.exit_ms < spec.enter_ms,
                "expected exit_ms ({}) < enter_ms ({})",
                spec.exit_ms,
                spec.enter_ms
            );
        }
        assert_eq!((TOOLTIP_LABEL.enter_ms, TOOLTIP_LABEL.exit_ms), (100, 50));
        assert_eq!((HOVER_CARD.enter_ms, HOVER_CARD.exit_ms), (140, 80));
        assert_eq!((HOVER_MINIMAP.enter_ms, HOVER_MINIMAP.exit_ms), (150, 85));
        assert_eq!((HOVER_PREVIEW.enter_ms, HOVER_PREVIEW.exit_ms), (170, 95));
        assert_eq!((SUBMENU.enter_ms, SUBMENU.exit_ms), (130, 75));
    }

    #[test]
    fn disclosure_eases_out_immediately_in_both_directions() {
        let start = Instant::now();
        let opening = DisclosureTween::settled(false, start).retarget(true, start);
        let early = opening.sample(at(start, 34));
        assert!((early.open - 0.4).abs() < 0.02);
        assert!(early.opacity > early.open);
        assert!(early.active);

        let closing = DisclosureTween::settled(true, start).retarget(false, start);
        let early_close = closing.sample(at(start, 34));
        assert!((early_close.open - 0.488).abs() < 0.02);
        assert!(((1.0 - early_close.open) - 0.512).abs() < 0.02);
        assert!(early_close.opacity < early_close.open);
        assert!(early_close.active);
    }

    #[test]
    fn disclosure_reversal_continues_from_current_values() {
        let start = Instant::now();
        let opening = DisclosureTween::settled(false, start).retarget(true, start);
        let reversed_at = at(start, 70);
        let before = opening.sample(reversed_at);
        let closing = opening.retarget(false, reversed_at);
        let resumed = closing.sample(reversed_at);
        assert!((resumed.open - before.open).abs() < 1e-6);
        assert!((resumed.opacity - before.opacity).abs() < 1e-6);

        let later = closing.sample(at(start, 104));
        assert!(later.open < resumed.open);
        assert!(later.opacity < resumed.opacity);
    }

    #[test]
    fn popover_menu_enters_with_cubic_ease_out_and_exits_immediately() {
        let start = Instant::now();
        let mut presence = MotionPresence::default();
        presence.sample(true, start, POPOVER_MENU);
        let mid = presence.sample(true, at(start, 75), POPOVER_MENU);
        assert!(mid.active);
        assert!((mid.geometry - ease_out_cubic(0.5)).abs() < 1e-4);
        assert!((mid.opacity - ease_out_cubic(0.5)).abs() < 1e-4);

        let done = presence.sample(true, at(start, POPOVER_MENU.enter_ms as u64), POPOVER_MENU);
        assert!(!done.active);
        assert_eq!(done.geometry, 1.0);
        assert_eq!(done.opacity, 1.0);

        let closed = presence.sample(false, at(start, 200), POPOVER_MENU);
        assert!(!closed.active);
        assert_eq!(closed.raw, 0.0);
        assert_eq!(closed.geometry, 0.0);
        assert_eq!(closed.opacity, 0.0);
        assert!(!presence.should_render(false));
    }
}
