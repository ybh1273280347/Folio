//! Shared hover-intent engine: pointer velocity sampling, safe triangles,
//! single-clock timer cancellation, and in-place crossfade swap helpers.

use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, DispatchPhase, IntoElement, Modifiers, ModifiersChangedEvent, Pixels, Point,
    Styled as _, Task, Window, canvas, point, px,
};

/// Returns `true` when the instant-hover modifier (`Ctrl` on Windows/Linux,
/// `Cmd`/`Ctrl` on macOS) is held without `Alt` (avoiding Windows `AltGr` = `Ctrl+Alt`).
pub fn is_instant_hover_modifier(modifiers: Modifiers) -> bool {
    (modifiers.control || modifiers.platform) && !modifiers.alt
}

/// Zero-layout window-level listener that invokes `on_press` whenever the
/// instant-hover modifier (`Ctrl`) is pressed, even if the hosting pane does
/// not currently hold keyboard focus.
pub fn on_instant_hover_press(
    on_press: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let on_press = std::rc::Rc::new(on_press);
    canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            let on_press = on_press.clone();
            window.on_key_event(
                move |event: &ModifiersChangedEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture
                        && is_instant_hover_modifier(event.modifiers)
                    {
                        on_press(window, cx);
                    }
                },
            );
        },
    )
    .absolute()
    .size_0()
}

/// Rolling time window used to compute pointer velocity.
pub const VELOCITY_WINDOW_MS: u64 = 90;
/// Pointer speed threshold in px/ms (10 px per 100 ms = 0.1 px/ms).
/// Above this speed the pointer is moving fast (passing through); at or below
/// it the pointer is decelerating or resting with intent to inspect.
pub const FAST_POINTER_SPEED_PX_PER_MS: f32 = 0.1;

/// Dwell required on another trigger to take over an already-open card/preview
/// once the pointer has slowed down.
pub const SWAP_SLOW_DWELL_MS: u64 = 45;
/// Dwell used when the pointer enters another trigger while still moving fast,
/// giving it time to settle after stopping.
pub const SWAP_FAST_DWELL_MS: u64 = 90;

/// Label (tooltip) timing defaults (Plan A: brisk & balanced).
pub const LABEL_OPEN_DELAY_MS: u64 = 320;
pub const LABEL_WARM_WINDOW_MS: u64 = 300;
pub const LABEL_ENTER_MS: u32 = 100;
pub const LABEL_EXIT_MS: u32 = 50;

/// Hover card timing defaults (contains clickable controls/links).
pub const CARD_OPEN_DELAY_MS: u64 = 420;
pub const CARD_LEAVE_GRACE_MS: u64 = 180;
pub const CARD_ENTER_MS: u32 = 140;
pub const CARD_EXIT_MS: u32 = 80;

/// Large hover preview panel timing defaults.
pub const PREVIEW_OPEN_DELAY_MS: u64 = 550;
pub const PREVIEW_LEAVE_GRACE_MS: u64 = 220;
pub const PREVIEW_ENTER_MS: u32 = 170;
pub const PREVIEW_EXIT_MS: u32 = 95;

/// Brisker timing for navigation rails and docked peeks.
pub const MINIMAP_OPEN_DELAY_MS: u64 = 200;
pub const MINIMAP_LEAVE_GRACE_MS: u64 = 200;
pub const MINIMAP_ENTER_MS: u32 = 150;
pub const MINIMAP_EXIT_MS: u32 = 85;
pub const PEEK_OPEN_DELAY_MS: u64 = 260;
pub const PEEK_LEAVE_GRACE_MS: u64 = 220;

/// Cascade submenu timing defaults (inside an already-opened menu).
pub const SUBMENU_OPEN_DELAY_MS: u64 = 120;
pub const SUBMENU_LEAVE_GRACE_MS: u64 = 180;
pub const SUBMENU_ENTER_MS: u32 = 130;
pub const SUBMENU_EXIT_MS: u32 = 75;

/// Duration of in-place swap crossfade / slide between triggers of the same type.
pub const SWAP_CROSSFADE_MS: u32 = 130;

/// Tracks recent pointer coordinates within a 90 ms rolling window to measure speed.
#[derive(Clone, Debug, Default)]
pub struct PointerVelocityTracker {
    samples: Vec<(Instant, Point<Pixels>)>,
}

impl PointerVelocityTracker {
    pub fn new() -> Self {
        Self {
            samples: Vec::with_capacity(16),
        }
    }

    /// Record a pointer sample and prune entries older than the 90 ms window
    /// (retaining at most one boundary anchor just prior to the window).
    pub fn record(&mut self, pos: Point<Pixels>, now: Instant) {
        let window = Duration::from_millis(VELOCITY_WINDOW_MS);
        let cutoff = now.checked_sub(window);
        if let Some(cutoff) = cutoff {
            // Keep the newest sample at or before `cutoff` as a velocity anchor,
            // plus all samples strictly after `cutoff`.
            let first_in_window = self.samples.partition_point(|(t, _)| *t < cutoff);
            let keep_from = first_in_window.saturating_sub(1);
            if keep_from > 0 {
                self.samples.drain(..keep_from);
            }
        }
        if self.samples.len() >= 32 {
            self.samples.remove(0);
        }
        self.samples.push((now, pos));
    }

    /// Current pointer speed over the last 90 ms in `px / ms`.
    /// Returns `0.0` when fewer than 2 samples exist or the pointer has been still
    /// for more than 90 ms.
    pub fn speed_px_per_ms(&self, now: Instant) -> f32 {
        let Some(&(last_t, last_pos)) = self.samples.last() else {
            return 0.0;
        };
        if now.saturating_duration_since(last_t) > Duration::from_millis(VELOCITY_WINDOW_MS) {
            return 0.0;
        }
        let cutoff = now
            .checked_sub(Duration::from_millis(VELOCITY_WINDOW_MS))
            .unwrap_or(last_t);
        let anchor = self
            .samples
            .iter()
            .find(|(t, _)| *t >= cutoff)
            .or_else(|| self.samples.first());
        let Some(&(first_t, first_pos)) = anchor else {
            return 0.0;
        };
        let dt_ms = last_t
            .saturating_duration_since(first_t)
            .as_secs_f32()
            * 1000.0;
        if dt_ms < 1.0 {
            return 0.0;
        }
        let dx = f32::from(last_pos.x) - f32::from(first_pos.x);
        let dy = f32::from(last_pos.y) - f32::from(first_pos.y);
        (dx * dx + dy * dy).sqrt() / dt_ms
    }

    /// Returns `true` when the pointer is moving faster than `0.1 px/ms`.
    pub fn is_fast(&self, now: Instant) -> bool {
        self.speed_px_per_ms(now) > FAST_POINTER_SPEED_PX_PER_MS
    }

    /// Recommended dwell time before another trigger may take over an open card/preview.
    pub fn swap_dwell_ms(&self, now: Instant) -> u64 {
        if self.is_fast(now) {
            SWAP_FAST_DWELL_MS
        } else {
            SWAP_SLOW_DWELL_MS
        }
    }

    pub fn last_position(&self) -> Option<Point<Pixels>> {
        self.samples.last().map(|(_, p)| *p)
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }
}

/// Safe triangle from a pointer origin to the near edge of a side/below panel
/// (classic cascading-menu / side-preview diagonal protection).
#[derive(Clone, Copy, Debug)]
pub struct SafeTriangle {
    pub apex: Point<Pixels>,
    pub edge_a: Point<Pixels>,
    pub edge_b: Point<Pixels>,
    pub panel: Bounds<Pixels>,
}

impl SafeTriangle {
    /// Construct a safe triangle from `pointer` to the nearest edge of `panel`,
    /// expanded slightly by `margin_px` along the near edge for diagonal tolerance.
    /// Returns `None` if `pointer` is already inside `panel`.
    pub fn from_panel(
        pointer: Point<Pixels>,
        panel: Bounds<Pixels>,
        margin_px: f32,
    ) -> Option<Self> {
        if panel.contains(&pointer) {
            return None;
        }
        let m = px(margin_px.max(0.0));
        let (edge_a, edge_b) = if pointer.x < panel.left() {
            // Panel is to the right of pointer.
            (
                point(panel.left(), panel.top() - m),
                point(panel.left(), panel.bottom() + m),
            )
        } else if pointer.x > panel.right() {
            // Panel is to the left of pointer.
            (
                point(panel.right(), panel.top() - m),
                point(panel.right(), panel.bottom() + m),
            )
        } else if pointer.y < panel.top() {
            // Panel is below pointer.
            (
                point(panel.left() - m, panel.top()),
                point(panel.right() + m, panel.top()),
            )
        } else {
            // Panel is above pointer.
            (
                point(panel.left() - m, panel.bottom()),
                point(panel.right() + m, panel.bottom()),
            )
        };
        Some(Self {
            apex: pointer,
            edge_a,
            edge_b,
            panel,
        })
    }

    /// Returns `true` if `p` lies inside (or on the boundary of) this triangle.
    pub fn contains(&self, p: Point<Pixels>) -> bool {
        point_in_triangle(p, self.apex, self.edge_a, self.edge_b)
    }

    /// Returns `true` when `p` is still inside the safe corridor toward the panel
    /// (either inside `panel`, or inside the triangle and not retreating from `panel`).
    pub fn protects(&self, p: Point<Pixels>, prev: Option<Point<Pixels>>) -> bool {
        if self.panel.contains(&p) {
            return true;
        }
        if !self.contains(p) {
            return false;
        }
        if let Some(prev) = prev {
            let d_prev = distance_to_bounds(prev, self.panel);
            let d_now = distance_to_bounds(p, self.panel);
            // Allow tiny sub-pixel jitter (2px) while moving diagonally.
            if d_now > d_prev + 2.0 {
                return false;
            }
        }
        true
    }
}

/// 2D point-in-triangle test using signed cross products (winding-independent).
pub fn point_in_triangle(
    p: Point<Pixels>,
    a: Point<Pixels>,
    b: Point<Pixels>,
    c: Point<Pixels>,
) -> bool {
    let cross = |o: Point<Pixels>, u: Point<Pixels>, v: Point<Pixels>| -> f32 {
        (f32::from(u.x) - f32::from(o.x)) * (f32::from(v.y) - f32::from(o.y))
            - (f32::from(u.y) - f32::from(o.y)) * (f32::from(v.x) - f32::from(o.x))
    };
    let d1 = cross(p, a, b);
    let d2 = cross(p, b, c);
    let d3 = cross(p, c, a);
    let has_neg = (d1 < -1e-4) || (d2 < -1e-4) || (d3 < -1e-4);
    let has_pos = (d1 > 1e-4) || (d2 > 1e-4) || (d3 > 1e-4);
    !(has_neg && has_pos)
}

fn distance_to_bounds(p: Point<Pixels>, b: Bounds<Pixels>) -> f32 {
    let px_f = f32::from(p.x);
    let py_f = f32::from(p.y);
    let dx = if px_f < f32::from(b.left()) {
        f32::from(b.left()) - px_f
    } else if px_f > f32::from(b.right()) {
        px_f - f32::from(b.right())
    } else {
        0.0
    };
    let dy = if py_f < f32::from(b.top()) {
        f32::from(b.top()) - py_f
    } else if py_f > f32::from(b.bottom()) {
        py_f - f32::from(b.bottom())
    } else {
        0.0
    };
    (dx * dx + dy * dy).sqrt()
}

/// Single-clock timer holder: starting a new timer or cancelling always invalidates
/// the previous generation and drops the prior `Task<()>`, guaranteeing cleanup on
/// pointer movement and component unmount.
#[derive(Debug)]
pub struct HoverIntentClock {
    generation: u64,
    task: Task<()>,
}

impl Default for HoverIntentClock {
    fn default() -> Self {
        Self {
            generation: 0,
            task: Task::ready(()),
        }
    }
}

impl HoverIntentClock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Advance generation and cancel any currently running timer.
    pub fn cancel(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.task = Task::ready(());
        self.generation
    }

    /// Replace the active timer task with a new one and return its generation token.
    pub fn arm(&mut self, build: impl FnOnce(u64) -> Task<()>) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        let token = self.generation;
        self.task = build(token);
        token
    }

    pub fn is_current(&self, token: u64) -> bool {
        self.generation == token
    }
}

/// Tracks an in-place swap (position slide + content crossfade) over `SWAP_CROSSFADE_MS`.
#[derive(Clone, Copy, Debug)]
pub struct InPlaceSwap {
    from_origin: Point<Pixels>,
    to_origin: Point<Pixels>,
    started: Instant,
    duration: Duration,
}

impl InPlaceSwap {
    pub fn start(from_origin: Point<Pixels>, to_origin: Point<Pixels>, now: Instant) -> Self {
        Self {
            from_origin,
            to_origin,
            started: now,
            duration: Duration::from_millis(SWAP_CROSSFADE_MS as u64),
        }
    }

    pub fn retarget(&mut self, to_origin: Point<Pixels>) {
        self.to_origin = to_origin;
    }

    /// Returns `(interpolated_origin, content_opacity, still_active)`.
    /// Under `reduce_motion`, skips sliding and performs a fade-only swap.
    pub fn sample(&self, now: Instant, reduce_motion: bool) -> (Point<Pixels>, f32, bool) {
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        let dur = self.duration.as_secs_f32().max(f32::EPSILON);
        let t = (elapsed / dur).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - t).powi(3);
        let origin = if reduce_motion {
            self.to_origin
        } else {
            point(
                px(f32::from(self.from_origin.x)
                    + (f32::from(self.to_origin.x) - f32::from(self.from_origin.x)) * ease),
                px(f32::from(self.from_origin.y)
                    + (f32::from(self.to_origin.y) - f32::from(self.from_origin.y)) * ease),
            )
        };
        // Content crossfade: dips quickly then fades in smoothly.
        let opacity = (0.35 + 0.65 * ease).clamp(0.0, 1.0);
        (origin, opacity, t < 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn velocity_tracker_distinguishes_fast_sweep_from_slow_dwell() {
        let start = Instant::now();
        let mut tracker = PointerVelocityTracker::new();
        tracker.record(point(px(0.), px(0.)), start);
        // 30 px in 50 ms => 0.6 px/ms (fast)
        let t1 = start + Duration::from_millis(50);
        tracker.record(point(px(30.), px(0.)), t1);
        assert!(tracker.is_fast(t1));
        assert_eq!(tracker.swap_dwell_ms(t1), SWAP_FAST_DWELL_MS);

        // Wait 120 ms with almost no movement (2 px) => slow
        let t2 = t1 + Duration::from_millis(100);
        tracker.record(point(px(32.), px(0.)), t2);
        assert!(!tracker.is_fast(t2));
        assert_eq!(tracker.swap_dwell_ms(t2), SWAP_SLOW_DWELL_MS);

        // Idle > 90 ms => speed drops to 0
        let t3 = t2 + Duration::from_millis(120);
        assert_eq!(tracker.speed_px_per_ms(t3), 0.0);
        assert!(!tracker.is_fast(t3));
    }

    #[test]
    fn safe_triangle_protects_diagonal_path_to_right_panel() {
        let panel = Bounds::new(point(px(200.), px(100.)), size(px(240.), px(300.)));
        let leave = point(px(160.), px(120.));
        let tri = SafeTriangle::from_panel(leave, panel, 8.0).expect("outside panel");

        // Moving diagonally down-right toward lower half of panel -> protected.
        let mid = point(px(180.), px(220.));
        assert!(tri.protects(mid, Some(leave)));

        // Moving straight down outside triangle -> not protected.
        let outside = point(px(155.), px(350.));
        assert!(!tri.protects(outside, Some(leave)));

        // Moving left (retreating away from panel) -> not protected.
        let retreat = point(px(150.), px(120.));
        assert!(!tri.protects(retreat, Some(leave)));
    }

    #[test]
    fn in_place_swap_honors_reduce_motion() {
        let start = Instant::now();
        let swap = InPlaceSwap::start(point(px(0.), px(0.)), point(px(100.), px(50.)), start);
        let mid = start + Duration::from_millis(100);
        let (pos_normal, op_normal, active_normal) = swap.sample(mid, false);
        assert!(active_normal);
        assert!(f32::from(pos_normal.x) > 10.0 && f32::from(pos_normal.x) < 100.0);
        assert!(op_normal > 0.35 && op_normal < 1.0);

        let (pos_reduced, op_reduced, active_reduced) = swap.sample(mid, true);
        assert!(active_reduced);
        assert_eq!(pos_reduced, point(px(100.), px(50.)));
        assert!(op_reduced < 1.0);
    }

    #[test]
    fn instant_hover_modifier_matches_ctrl_and_ignores_alt_gr() {
        let mut mods = Modifiers::default();
        assert!(!is_instant_hover_modifier(mods));
        mods.control = true;
        assert!(is_instant_hover_modifier(mods));
        mods.alt = true;
        assert!(!is_instant_hover_modifier(mods));
    }
}
