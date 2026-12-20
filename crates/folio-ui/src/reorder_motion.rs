//! Shared tactile drag-to-reorder motion primitives.
//!
//! Provides differentiated curves and physics shared across draggable lists,
//! rows, headers, and document blocks:
//! - Cursor constants (`PointingHand` hover, `ClosedHand` dragging)
//! - Human-hand pointer smoothing (`PointerFollower`)
//! - Light snappy lift curve (`lift_pop_curve`)
//! - Fast, micro-overshoot ~0.25s spring (`Spring1D`, `spring_settle_progress`)
//! - Staggered ripple avoidance (`RippleField`, `A * 0.7^n` with `24ms * n` delay)
//! - Center-expanding, smoothly gliding subtle drop indicator (`DropIndicatorMotion`)

use std::{
    collections::{HashMap, HashSet},
    hash::Hash,
    time::{Duration, Instant},
};

use gpui::{Bounds, CursorStyle, Hsla, Pixels, Point, Window, fill, point, px, size};

/// Cursor shown when hovering a draggable reorder handle or item.
pub const REORDER_HOVER_CURSOR: CursorStyle = CursorStyle::PointingHand;
/// Cursor shown while actively dragging to reorder.
pub const REORDER_DRAG_CURSOR: CursorStyle = CursorStyle::ClosedHand;

/// Vertical lift scale for floating previews so they clear the drop gap.
pub const VERTICAL_LIFT_SCALE: f32 = 0.90;
/// Sideways offset applied when lifting an item out of a vertical list.
pub const VERTICAL_LIFT_SIDE_OFFSET_PX: f32 = 14.0;
/// Upward float offset applied when lifting an item above a horizontal row.
pub const HORIZONTAL_LIFT_TOP_OFFSET_PX: f32 = 10.0;

/// Drop-indicator opacity relative to the theme accent color.
pub const DROP_INDICATOR_ALPHA: f32 = 0.85;
/// Drop-indicator stroke thickness in logical pixels.
pub const DROP_INDICATOR_THICKNESS_PX: f32 = 2.0;

/// Default pointer distance outside a container before release cancels the drag.
pub const CANCEL_OUTSIDE_MARGIN_PX: f32 = 48.0;

/// Ripple decay factor per step away from the insertion gap (`A * 0.7^n`).
pub const RIPPLE_DECAY: f32 = 0.7;
/// Ripple stagger delay per step away from the insertion gap (`24ms * n`).
pub const RIPPLE_STAGGER_MS: f32 = 24.0;
/// Maximum ripple wave depth (beyond n = 6, `10 * 0.7^7 < 0.85px`).
const MAX_RIPPLE_DEPTH: usize = 6;

/// Fast spring with slight overshoot (~3%) that settles within ~0.25s.
const SPRING_OMEGA: f32 = 26.0;
const SPRING_ZETA: f32 = 0.74;

/// Lift-in duration in seconds for the light snappy pop curve.
pub const LIFT_POP_DURATION_SECS: f32 = 0.155;
/// Total settle cutoff in seconds for the spring settle curve (~0.26s).
pub const SPRING_SETTLE_DURATION_SECS: f32 = 0.265;

/// Exponential follow rate (1/s) giving responsive human-hand pointer tracking.
const POINTER_FOLLOW_RATE: f32 = 42.0;

/// Maximum dt clamped per step so frame hitches never explode physics.
const MAX_STEP_DT_SECS: f32 = 0.05;

/// Preset ripple amplitudes matching item visual weight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RipplePreset {
    /// Compact icons or dock items (`A = 10px`).
    Icon,
    /// Cards, headers, or content blocks (`A = 8px`).
    Card,
    /// Custom amplitude in logical pixels.
    Custom(f32),
}

impl RipplePreset {
    pub const fn amplitude(self) -> f32 {
        match self {
            Self::Icon => 10.0,
            Self::Card => 8.0,
            Self::Custom(a) => a,
        }
    }
}

/// Evaluates the light snappy lift curve (0 -> ~1.045 -> 1.0 over 155ms).
///
/// Distinct from the drop spring and plain ease-out: gives lifted items a crisp,
/// weightless pop off the surface. Callers should clamp `.clamp(0.0, 1.0)` when
/// mapping to opacity, and use the raw value for lift offset / scale pop.
pub fn lift_pop_curve(elapsed_secs: f32) -> (f32, bool) {
    if elapsed_secs <= 0.0 {
        return (0.0, true);
    }
    if elapsed_secs >= LIFT_POP_DURATION_SECS {
        return (1.0, false);
    }
    let t = (elapsed_secs / LIFT_POP_DURATION_SECS).clamp(0.0, 1.0);
    // Analytical fast pop: cubic-bezier(0.22, 1.28, 0.36, 1.0) evaluated via
    // exact De Casteljau / Newton solve for smooth monotonic x(u) = t.
    let val = eval_cubic_bezier(0.22, 1.28, 0.36, 1.0, t);
    (val, true)
}

/// Evaluates the fast micro-overshoot settle spring step response (0 -> 1) at `elapsed_secs`.
///
/// Returns `(progress, active)` where `progress` starts at `0.0`, peaks subtly
/// around `1.03`, and settles cleanly to `1.0` within ~0.25s.
pub fn spring_settle_progress(elapsed_secs: f32) -> (f32, bool) {
    if elapsed_secs <= 0.0 {
        return (0.0, true);
    }
    if elapsed_secs >= SPRING_SETTLE_DURATION_SECS {
        return (1.0, false);
    }
    let sigma = SPRING_ZETA * SPRING_OMEGA;
    let omega_d = SPRING_OMEGA * (1.0 - SPRING_ZETA * SPRING_ZETA).sqrt();
    let decay = (-sigma * elapsed_secs).exp();
    // Step response from x(0)=0, v(0)=0 toward target=1: e(0) = -1.
    let c1 = -1.0_f32;
    let c2 = -sigma / omega_d;
    let e = decay * (c1 * (omega_d * elapsed_secs).cos() + c2 * (omega_d * elapsed_secs).sin());
    let progress = 1.0 + e;
    let settled = e.abs() < 0.002 && elapsed_secs > 0.18;
    if settled {
        (1.0, false)
    } else {
        (progress, true)
    }
}

/// Evaluates a 1D cubic-bezier curve `y(t)` for `x(u) = t` (supports overshoot `y1 > 1`).
fn eval_cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let mut u = x;
    for _ in 0..6 {
        let inv = 1.0 - u;
        let bx = 3.0 * inv * inv * u * x1 + 3.0 * inv * u * u * x2 + u * u * u;
        let dx = 3.0 * inv * inv * x1 + 6.0 * inv * u * (x2 - x1) + 3.0 * u * u * (1.0 - x2);
        if dx.abs() < 1e-6 {
            break;
        }
        u = (u - (bx - x) / dx).clamp(0.0, 1.0);
    }
    let inv = 1.0 - u;
    3.0 * inv * inv * u * y1 + 3.0 * inv * u * u * y2 + u * u * u
}

/// Analytical 1D underdamped spring with continuous velocity preservation.
///
/// Configured to settle within ~0.25s with ~3% micro-overshoot (almost no bounce).
#[derive(Clone, Copy, Debug)]
pub struct Spring1D {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    omega: f32,
    zeta: f32,
}

impl Spring1D {
    pub fn settled(value: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            omega: SPRING_OMEGA,
            zeta: SPRING_ZETA,
        }
    }

    pub fn with_params(value: f32, omega: f32, zeta: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            omega,
            zeta: zeta.clamp(0.1, 0.99),
        }
    }

    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn is_settled(&self, value_eps: f32, vel_eps: f32) -> bool {
        (self.value - self.target).abs() <= value_eps && self.velocity.abs() <= vel_eps
    }

    /// Advances the spring analytically by `dt_secs`. Returns `true` if still moving.
    pub fn step(&mut self, dt_secs: f32, value_eps: f32, vel_eps: f32) -> bool {
        if self.is_settled(value_eps, vel_eps) {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        let dt = dt_secs.clamp(0.0, MAX_STEP_DT_SECS);
        if dt <= 0.0 {
            return true;
        }
        let sigma = self.zeta * self.omega;
        let omega_d = self.omega * (1.0 - self.zeta * self.zeta).sqrt();
        let e0 = self.value - self.target;
        let c1 = e0;
        let c2 = (self.velocity + sigma * e0) / omega_d;
        let decay = (-sigma * dt).exp();
        let cos = (omega_d * dt).cos();
        let sin = (omega_d * dt).sin();

        let e = decay * (c1 * cos + c2 * sin);
        let v = decay
            * ((-sigma * c1 + omega_d * c2) * cos + (-sigma * c2 - omega_d * c1) * sin);
        self.value = self.target + e;
        self.velocity = v;

        if self.is_settled(value_eps, vel_eps) {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }
}

/// Smooth human-hand pointer follower for floating dragged previews.
///
/// Tracks the raw pointer with responsive exponential smoothing so the preview
/// feels organic and hand-guided rather than mechanically locked to raw pixels.
#[derive(Clone, Copy, Debug)]
pub struct PointerFollower {
    current: Point<Pixels>,
    target: Point<Pixels>,
    last_step: Instant,
}

impl PointerFollower {
    pub fn new(initial: Point<Pixels>, now: Instant) -> Self {
        Self {
            current: initial,
            target: initial,
            last_step: now,
        }
    }

    pub fn set_target(&mut self, target: Point<Pixels>) {
        self.target = target;
    }

    pub fn current(&self) -> Point<Pixels> {
        self.current
    }

    pub fn target(&self) -> Point<Pixels> {
        self.target
    }

    /// Steps the follower toward `target`. Returns `(current, still_moving)`.
    pub fn step(&mut self, now: Instant, reduce_motion: bool) -> (Point<Pixels>, bool) {
        if reduce_motion {
            self.current = self.target;
            self.last_step = now;
            return (self.current, false);
        }
        let dt = now
            .saturating_duration_since(self.last_step)
            .as_secs_f32()
            .clamp(0.0, MAX_STEP_DT_SECS);
        self.last_step = now;

        let dx = f32::from(self.target.x - self.current.x);
        let dy = f32::from(self.target.y - self.current.y);
        if dx * dx + dy * dy <= 0.09 {
            self.current = self.target;
            return (self.current, false);
        }
        if dt > 0.0 {
            let alpha = 1.0 - (-dt * POINTER_FOLLOW_RATE).exp();
            self.current = point(
                px(f32::from(self.current.x) + dx * alpha),
                px(f32::from(self.current.y) + dy * alpha),
            );
        }
        let rem_x = f32::from(self.target.x - self.current.x);
        let rem_y = f32::from(self.target.y - self.current.y);
        if rem_x * rem_x + rem_y * rem_y <= 0.09 {
            self.current = self.target;
            (self.current, false)
        } else {
            (self.current, true)
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct RippleEntry {
    spring: Spring1D,
    scheduled_target: f32,
    activate_at: Instant,
}

/// Manages staggered ripple-avoidance displacements for sibling items around a drop gap.
///
/// For distance `n` (`n = 0` for the immediate neighbors of the insertion line),
/// items shift by `sign * A * 0.7^n` with a start delay of `24ms * n` using a
/// fast micro-overshoot spring (~0.25s settle).
#[derive(Clone, Debug)]
pub struct RippleField<K> {
    preset: RipplePreset,
    entries: HashMap<K, RippleEntry>,
    active_gap: Option<u64>,
    last_step: Option<Instant>,
}

impl<K: Eq + Hash + Clone> RippleField<K> {
    pub fn new(preset: RipplePreset) -> Self {
        Self {
            preset,
            entries: HashMap::new(),
            active_gap: None,
            last_step: None,
        }
    }

    pub fn amplitude(&self) -> f32 {
        self.preset.amplitude()
    }

    /// Computes the target displacement for distance `n` (`n = 0` closest to gap).
    pub fn displacement_for(preset: RipplePreset, sign: f32, n: usize) -> f32 {
        if n > MAX_RIPPLE_DEPTH {
            return 0.0;
        }
        sign * preset.amplitude() * RIPPLE_DECAY.powi(n as i32)
    }

    /// Computes the stagger start delay for distance `n`.
    pub fn stagger_delay(n: usize) -> Duration {
        Duration::from_secs_f32((RIPPLE_STAGGER_MS * n as f32) / 1000.0)
    }

    /// Updates ripple targets for a new gap identifier.
    ///
    /// `neighbors` yields `(key, sign, distance_n)` where `sign` is `-1.0` before
    /// the insertion line and `+1.0` after it, and `distance_n = 0` is adjacent.
    /// Repeated calls with the same `gap_id` are ignored so in-flight stagger
    /// timers and springs are not reset every frame.
    pub fn set_gap<I>(&mut self, gap_id: u64, neighbors: I, now: Instant)
    where
        I: IntoIterator<Item = (K, f32, usize)>,
    {
        if self.active_gap == Some(gap_id) {
            return;
        }
        self.active_gap = Some(gap_id);
        self.last_step.get_or_insert(now);
        let mut seen = HashSet::new();

        for (key, sign, n) in neighbors {
            if n > MAX_RIPPLE_DEPTH {
                continue;
            }
            let target = Self::displacement_for(self.preset, sign, n);
            let activate_at = now + Self::stagger_delay(n);
            seen.insert(key.clone());
            self.entries
                .entry(key)
                .and_modify(|entry| {
                    entry.scheduled_target = target;
                    entry.activate_at = activate_at;
                })
                .or_insert_with(|| RippleEntry {
                    spring: Spring1D::settled(0.0),
                    scheduled_target: target,
                    activate_at,
                });
        }

        // Any item no longer affected by the new gap relaxes back to 0 immediately.
        for (key, entry) in self.entries.iter_mut() {
            if !seen.contains(key) {
                entry.scheduled_target = 0.0;
                entry.activate_at = now;
            }
        }
    }

    /// Relaxes all displaced items smoothly back to `0.0` (used on drop, cancel, or original slot).
    pub fn clear_gap(&mut self, now: Instant) {
        if self.active_gap.is_none() && self.entries.is_empty() {
            return;
        }
        self.active_gap = None;
        for entry in self.entries.values_mut() {
            entry.scheduled_target = 0.0;
            entry.activate_at = now;
        }
    }

    /// Immediately resets all displacements without animation.
    pub fn reset(&mut self) {
        self.active_gap = None;
        self.entries.clear();
        self.last_step = None;
    }

    /// Advances all ripple springs to `now`. Returns `true` if more frames are needed.
    pub fn advance(&mut self, now: Instant, reduce_motion: bool) -> bool {
        if self.entries.is_empty() {
            self.last_step = None;
            return false;
        }
        if reduce_motion {
            for entry in self.entries.values_mut() {
                entry.spring.snap(entry.scheduled_target);
            }
            self.entries.retain(|_, e| e.spring.value.abs() > 0.01);
            self.last_step = Some(now);
            return false;
        }
        let prev = self.last_step.unwrap_or(now);
        self.last_step = Some(now);

        let mut any_active = false;
        for entry in self.entries.values_mut() {
            if now >= entry.activate_at {
                entry.spring.set_target(entry.scheduled_target);
                let step_from = if prev < entry.activate_at {
                    entry.activate_at
                } else {
                    prev
                };
                let entry_dt = now.saturating_duration_since(step_from).as_secs_f32();
                if entry.spring.step(entry_dt, 0.05, 0.5) {
                    any_active = true;
                }
            } else {
                // Waiting for stagger delay to elapse; keep stepping any in-flight motion.
                let entry_dt = now.saturating_duration_since(prev).as_secs_f32();
                entry.spring.step(entry_dt, 0.05, 0.5);
                any_active = true;
            }
        }

        self.entries.retain(|_, entry| {
            now < entry.activate_at
                || entry.scheduled_target.abs() > 0.01
                || !entry.spring.is_settled(0.05, 0.5)
                || entry.spring.value.abs() > 0.01
        });
        if self.entries.is_empty() {
            self.last_step = None;
            return false;
        }
        any_active
    }

    /// Current ripple offset in pixels for `key` (`0.0` if unaffected).
    pub fn offset(&self, key: &K) -> f32 {
        self.entries.get(key).map_or(0.0, |e| e.spring.value)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Geometry returned by `DropIndicatorMotion::sample` for painting the insertion line.
#[derive(Clone, Copy, Debug)]
pub struct SampledDropIndicator {
    pub bounds: Bounds<Pixels>,
    /// 0..=1 opacity multiplier tied to center-expansion progress.
    pub alpha_scale: f32,
}

/// Center-expanding, smoothly gliding insertion line controller.
///
/// - On first appearance (`None -> Some`), snaps position to the gap and expands
///   gently outward from the center.
/// - While moving between gaps (`Some -> Some`), smoothly glides position & span
///   with the shared fast spring.
/// - On disappearance (`Some -> None`), collapses gently back to center.
#[derive(Clone, Copy, Debug)]
pub struct DropIndicatorMotion {
    center_x: Spring1D,
    center_y: Spring1D,
    span: Spring1D,
    expand: Spring1D,
    thickness: f32,
    horizontal: bool,
    initialized: bool,
    last_step: Option<Instant>,
}

impl Default for DropIndicatorMotion {
    fn default() -> Self {
        Self::new()
    }
}

impl DropIndicatorMotion {
    pub fn new() -> Self {
        Self {
            center_x: Spring1D::settled(0.0),
            center_y: Spring1D::settled(0.0),
            span: Spring1D::settled(0.0),
            expand: Spring1D::with_params(0.0, 30.0, 0.82),
            thickness: DROP_INDICATOR_THICKNESS_PX,
            horizontal: true,
            initialized: false,
            last_step: None,
        }
    }

    pub fn reset(&mut self) {
        self.initialized = false;
        self.expand.snap(0.0);
        self.last_step = None;
    }

    /// Samples the indicator for the current target gap `bounds` (or `None` when hidden).
    ///
    /// Returns `(Some(sampled), needs_next_frame)` when visible or still collapsing.
    pub fn sample(
        &mut self,
        target: Option<Bounds<Pixels>>,
        now: Instant,
        reduce_motion: bool,
    ) -> (Option<SampledDropIndicator>, bool) {
        let dt = self
            .last_step
            .map(|prev| now.saturating_duration_since(prev).as_secs_f32())
            .unwrap_or(0.0);
        self.last_step = Some(now);

        match target {
            Some(b) => {
                let horizontal = b.size.width >= b.size.height;
                let cx = f32::from(b.center().x);
                let cy = f32::from(b.center().y);
                let span = f32::from(if horizontal { b.size.width } else { b.size.height });
                let thickness =
                    f32::from(if horizontal { b.size.height } else { b.size.width })
                        .clamp(1.5, 3.0);

                let orientation_changed = self.initialized && self.horizontal != horizontal;
                self.horizontal = horizontal;
                self.thickness = thickness;

                if reduce_motion {
                    self.center_x.snap(cx);
                    self.center_y.snap(cy);
                    self.span.snap(span);
                    self.expand.snap(1.0);
                    self.initialized = true;
                    return (
                        Some(SampledDropIndicator {
                            bounds: b,
                            alpha_scale: 1.0,
                        }),
                        false,
                    );
                }

                if !self.initialized || orientation_changed {
                    // Fresh appearance: anchor directly on the target gap and expand from center.
                    self.center_x.snap(cx);
                    self.center_y.snap(cy);
                    self.span.snap(span);
                    self.expand.snap(0.0);
                    self.expand.set_target(1.0);
                    self.initialized = true;
                } else {
                    self.center_x.set_target(cx);
                    self.center_y.set_target(cy);
                    self.span.set_target(span);
                    self.expand.set_target(1.0);
                }

                let mut active = false;
                active |= self.center_x.step(dt, 0.1, 1.0);
                active |= self.center_y.step(dt, 0.1, 1.0);
                active |= self.span.step(dt, 0.1, 1.0);
                active |= self.expand.step(dt, 0.005, 0.04);

                let sampled = self.current_sampled();
                (sampled, active)
            }
            None => {
                if !self.initialized || reduce_motion {
                    self.reset();
                    return (None, false);
                }
                self.expand.set_target(0.0);
                let active = self.expand.step(dt, 0.01, 0.05);
                if self.expand.value <= 0.02 {
                    self.reset();
                    return (None, false);
                }
                (self.current_sampled(), active)
            }
        }
    }

    fn current_sampled(&self) -> Option<SampledDropIndicator> {
        let expand = self.expand.value.clamp(0.0, 1.04);
        if expand <= 0.01 || self.span.value <= 1.0 {
            return None;
        }
        let visible_span = (self.span.value * expand).max(2.0);
        let bounds = if self.horizontal {
            Bounds::new(
                point(
                    px(self.center_x.value - visible_span * 0.5),
                    px(self.center_y.value - self.thickness * 0.5),
                ),
                size(px(visible_span), px(self.thickness)),
            )
        } else {
            Bounds::new(
                point(
                    px(self.center_x.value - self.thickness * 0.5),
                    px(self.center_y.value - visible_span * 0.5),
                ),
                size(px(self.thickness), px(visible_span)),
            )
        };
        Some(SampledDropIndicator {
            bounds,
            alpha_scale: expand.clamp(0.0, 1.0),
        })
    }
}

/// Paints the theme-accent insertion line using `SampledDropIndicator`.
pub fn paint_drop_indicator(
    sampled: SampledDropIndicator,
    accent_color: Hsla,
    window: &mut Window,
) {
    let alpha = DROP_INDICATOR_ALPHA * sampled.alpha_scale;
    if alpha <= 0.002 {
        return;
    }
    let radius = (sampled.bounds.size.width.min(sampled.bounds.size.height) * 0.5).max(px(1.0));
    window.paint_quad(fill(sampled.bounds, accent_color.opacity(alpha)).corner_radii(radius));
}

/// Returns `true` when `pointer` has moved beyond `margin` outside `container`.
pub fn is_outside_cancel_bounds(
    pointer: Point<Pixels>,
    container: Bounds<Pixels>,
    margin: Pixels,
) -> bool {
    if container.is_empty() {
        return false;
    }
    pointer.x < container.left() - margin
        || pointer.x > container.right() + margin
        || pointer.y < container.top() - margin
        || pointer.y > container.bottom() + margin
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_settle_has_micro_overshoot_and_settles_around_250ms() {
        let mut peak = 0.0_f32;
        for ms in 0..=270 {
            let (p, _) = spring_settle_progress(ms as f32 / 1000.0);
            if p > peak {
                peak = p;
            }
        }
        // Subtle micro-overshoot (> 1.0, < 1.05).
        assert!(peak > 1.005 && peak < 1.05, "unexpected peak: {peak}");

        let (near_end, _) = spring_settle_progress(0.25);
        assert!((near_end - 1.0).abs() < 0.015, "not settled at 250ms: {near_end}");

        let (done, active) = spring_settle_progress(SPRING_SETTLE_DURATION_SECS);
        assert_eq!(done, 1.0);
        assert!(!active);
    }

    #[test]
    fn lift_pop_curve_is_crisp_and_distinct_from_settle_spring() {
        let (early_lift, _) = lift_pop_curve(0.05);
        let (early_spring, _) = spring_settle_progress(0.05);
        assert!(early_lift > early_spring + 0.15);

        let mut peak = 0.0_f32;
        for ms in 0..=160 {
            let (v, _) = lift_pop_curve(ms as f32 / 1000.0);
            peak = peak.max(v);
        }
        assert!(peak > 1.01 && peak < 1.12, "unexpected lift peak: {peak}");
        let (end, active) = lift_pop_curve(LIFT_POP_DURATION_SECS);
        assert_eq!(end, 1.0);
        assert!(!active);
    }

    #[test]
    fn ripple_field_matches_decay_and_stagger_schedule() {
        let t0 = Instant::now();
        let mut ripple = RippleField::new(RipplePreset::Card);
        ripple.set_gap(1, [(10u32, -1.0, 0), (11u32, 1.0, 0), (12u32, 1.0, 1), (13u32, 1.0, 2)], t0);

        // At 12ms: n=0 has started smoothly from rest, while n=1 (24ms) and n=2 (48ms) wait.
        assert!(ripple.advance(t0 + Duration::from_millis(12), false));
        assert!(ripple.offset(&10) < -0.2);
        assert!(ripple.offset(&11) > 0.2);
        assert_eq!(ripple.offset(&12), 0.0);
        assert_eq!(ripple.offset(&13), 0.0);

        // Advance in 16ms frames to 400ms so all staggered waves settle.
        for step in 1..=25 {
            ripple.advance(t0 + Duration::from_millis(12 + step * 16), false);
        }
        assert!((ripple.offset(&10) - (-8.0)).abs() < 0.15);
        assert!((ripple.offset(&11) - 8.0).abs() < 0.15);
        assert!((ripple.offset(&12) - 5.6).abs() < 0.15);
        assert!((ripple.offset(&13) - 3.92).abs() < 0.15);

        // Clearing gap springs everything back to 0.
        let t_clear = t0 + Duration::from_millis(500);
        ripple.clear_gap(t_clear);
        for step in 1..=25 {
            ripple.advance(t_clear + Duration::from_millis(step * 16), false);
        }
        assert!(ripple.is_empty());
        assert_eq!(ripple.offset(&11), 0.0);
    }

    #[test]
    fn drop_indicator_expands_from_center_and_glides_between_gaps() {
        let t0 = Instant::now();
        let mut indicator = DropIndicatorMotion::new();
        let gap_a = Bounds::new(point(px(100.), px(50.)), size(px(200.), px(2.)));
        let gap_b = Bounds::new(point(px(100.), px(120.)), size(px(200.), px(2.)));

        let (first, active) = indicator.sample(Some(gap_a), t0, false);
        assert!(active);
        // Starts collapsed at center on t=0.
        assert!(first.is_none());

        let (mid, _) = indicator.sample(Some(gap_a), t0 + Duration::from_millis(32), false);
        let mid = mid.expect("expanded indicator");
        assert!(f32::from(mid.bounds.size.width) < 190.0);
        assert!((f32::from(mid.bounds.center().x) - 200.0).abs() < 0.5);

        // Settle on gap_a.
        for step in 2..=18 {
            indicator.sample(Some(gap_a), t0 + Duration::from_millis(step * 16), false);
        }
        // Switch to gap_b: indicator should glide vertically instead of snapping immediately.
        let t_switch = t0 + Duration::from_millis(320);
        let (gliding, active) =
            indicator.sample(Some(gap_b), t_switch + Duration::from_millis(16), false);
        assert!(active);
        let y = f32::from(gliding.unwrap().bounds.center().y);
        assert!(y > 51.0 && y < 119.0, "expected smooth vertical glide, got y={y}");
    }

    #[test]
    fn drop_indicator_expands_at_high_refresh_and_short_redraw_intervals() {
        for frame_ms in [4u64, 8u64] {
            let t0 = Instant::now();
            let mut indicator = DropIndicatorMotion::new();
            let gap = Bounds::new(point(px(100.), px(50.)), size(px(200.), px(2.)));

            let (first, active) = indicator.sample(Some(gap), t0, false);
            assert!(active);
            assert!(first.is_none());

            let mut last_alpha = 0.0_f32;
            let mut saw_visible = false;
            for step in 1..=60 {
                let (sampled, _) =
                    indicator.sample(Some(gap), t0 + Duration::from_millis(step * frame_ms), false);
                if let Some(s) = sampled {
                    saw_visible = true;
                    assert!(
                        s.alpha_scale >= last_alpha - 0.001,
                        "alpha regressed at frame_ms={frame_ms}, step={step}: {last_alpha} -> {}",
                        s.alpha_scale
                    );
                    last_alpha = s.alpha_scale;
                }
            }
            assert!(saw_visible, "indicator stayed hidden at frame_ms={frame_ms}");
            assert!(
                last_alpha > 0.95,
                "indicator did not finish expanding at frame_ms={frame_ms}: {last_alpha}"
            );
        }
    }

    #[test]
    fn pointer_follower_smooths_motion_and_snaps_on_reduce_motion() {
        let t0 = Instant::now();
        let mut follower = PointerFollower::new(point(px(0.), px(0.)), t0);
        follower.set_target(point(px(100.), px(0.)));

        let (p1, moving) = follower.step(t0 + Duration::from_millis(16), false);
        assert!(moving);
        assert!(f32::from(p1.x) > 35.0 && f32::from(p1.x) < 75.0);

        let (p_snap, moving_snap) = follower.step(t0 + Duration::from_millis(32), true);
        assert!(!moving_snap);
        assert_eq!(f32::from(p_snap.x), 100.0);
    }
}
