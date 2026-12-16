//! Small helpers the editor keeps its own copy of (word boundaries for
//! double-click, the caret blink timer, caret width and pixel snapping), so
//! gpui-kit does not have to expose its input internals.

use std::{ops::Range, time::Duration};

use gpui::{Bounds, Context, Modifiers, Pixels, Task, point, px, size};

/// The native secondary modifier: Command on macOS, Control elsewhere.
pub(crate) fn secondary_modifier() -> Modifiers {
    Modifiers {
        platform: cfg!(target_os = "macos"),
        control: cfg!(not(target_os = "macos")),
        ..Modifiers::none()
    }
}

// ---- Word ranges (same rules as the kit's text selection) ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CharType {
    /// a-z, A-Z, 0-9, _
    Word,
    /// '\t', ' ', '\u{00A0}' etc.
    Whitespace,
    /// \n, \r
    Newline,
    /// . , ; : ( ) [ ] { } ... or CJK characters: `汉`, `🎉` etc.
    Other,
}

/// Implementation based on <https://github.com/zed-industries/zed/blob/main/crates/gpui/src/text_system/line_wrapper.rs>
fn is_word_char(c: char) -> bool {
    matches!(c, '_')
        // ASCII alphanumeric characters, for English, numbers: `Hello123`, etc.
        || c.is_ascii_alphanumeric()
        // Latin script in Unicode for French, German, Spanish, etc.
        || matches!(c, '\u{00C0}'..='\u{00FF}')
        || matches!(c, '\u{0100}'..='\u{017F}')
        || matches!(c, '\u{0180}'..='\u{024F}')
        // Cyrillic for Russian, Ukrainian, etc.
        || matches!(c, '\u{0400}'..='\u{04FF}')
        // Vietnamese
        || matches!(c, '\u{1E00}'..='\u{1EFF}')
        || matches!(c, '\u{0300}'..='\u{036F}')
}

impl From<char> for CharType {
    fn from(c: char) -> Self {
        match c {
            c if is_word_char(c) => CharType::Word,
            c if c == '\n' || c == '\r' => CharType::Newline,
            c if c.is_whitespace() => CharType::Whitespace,
            _ => CharType::Other,
        }
    }
}

impl CharType {
    fn is_connectable(self, c: char) -> bool {
        matches!(
            (self, CharType::from(c)),
            (CharType::Word, CharType::Word) | (CharType::Whitespace, CharType::Whitespace)
        )
    }
}

pub(crate) fn word_range_from_chars(
    offset: usize,
    c: char,
    prev_chars: impl Iterator<Item = char>,
    next_chars: impl Iterator<Item = char>,
) -> Range<usize> {
    let char_type = CharType::from(c);
    let mut start = offset;
    let mut end = offset + c.len_utf8();

    for prev in prev_chars.take(128) {
        if char_type.is_connectable(prev) {
            start -= prev.len_utf8();
        } else {
            break;
        }
    }

    for next in next_chars.take(128) {
        if char_type.is_connectable(next) {
            end += next.len_utf8();
        } else {
            break;
        }
    }

    start..end
}

pub(crate) fn word_range_at(text: &str, offset: usize) -> Option<Range<usize>> {
    if text.is_empty() {
        return None;
    }

    let offset = clip_offset(text, offset);
    let c = text[offset..].chars().next()?;
    Some(word_range_from_chars(
        offset,
        c,
        text[..offset].chars().rev(),
        text[offset + c.len_utf8()..].chars(),
    ))
}

fn clip_offset(text: &str, offset: usize) -> usize {
    let offset = offset.min(text.len());
    if offset == text.len() {
        return text.char_indices().next_back().map_or(0, |(ix, _)| ix);
    }

    if text.is_char_boundary(offset) {
        offset
    } else {
        text.char_indices()
            .map(|(ix, _)| ix)
            .take_while(|ix| *ix < offset)
            .last()
            .unwrap_or_default()
    }
}

// ---- Physics primitives (critically damped spring & lens-focus glide) ----

const SPRING_POS_EPS: f32 = 0.25;
const SPRING_VEL_EPS: f32 = 8.0;
const SPRING_MAX_DT: f32 = 0.05;

/// Critically damped exponential spring that preserves velocity across retargeting.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spring {
    value: f32,
    velocity: f32,
    target: f32,
    updated: std::time::Instant,
}

impl Spring {
    pub(crate) fn new(value: f32, now: std::time::Instant) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            updated: now,
        }
    }

    pub(crate) fn with_velocity(
        value: f32,
        target: f32,
        velocity: f32,
        updated: std::time::Instant,
    ) -> Self {
        Self {
            value,
            velocity,
            target,
            updated,
        }
    }

    pub(crate) fn shift(&mut self, delta: f32) {
        self.value += delta;
        self.target += delta;
    }

    pub(crate) fn velocity(&self) -> f32 {
        self.velocity
    }

    pub(crate) fn set_velocity(&mut self, velocity: f32) {
        self.velocity = velocity;
    }

    pub(crate) fn target(&self) -> f32 {
        self.target
    }

    pub(crate) fn step(&mut self, target: f32, now: std::time::Instant, frequency: f32) -> f32 {
        let dt = now
            .saturating_duration_since(self.updated)
            .as_secs_f32()
            .clamp(0.0, SPRING_MAX_DT);
        if dt > 0.0 {
            let displacement = self.value - self.target;
            let travel = (frequency * displacement + self.velocity) * dt;
            let decay = (-frequency * dt).exp();
            self.value = (displacement + travel) * decay + self.target;
            self.velocity = (-frequency * travel + self.velocity) * decay;
            self.updated = now;
            if !self.is_moving() {
                self.value = self.target;
                self.velocity = 0.0;
            }
        }
        self.target = target;
        self.value
    }

    #[allow(dead_code)]
    pub(crate) fn is_moving(&self) -> bool {
        (self.value - self.target).abs() > SPRING_POS_EPS || self.velocity.abs() > SPRING_VEL_EPS
    }
}

/// Viewport motion for critically-damped spring wheel scrolling and navigation jumps.
#[derive(Clone, Debug, Default)]
pub(crate) struct ViewportGlide {
    moving: bool,
    wheel_motion: bool,
    wheel_spring: Option<Spring>,
    to: f32,
    lead: f32,
    wheel_velocity: f32,
    deadline: Duration,
    started: Option<std::time::Instant>,
    last_applied: Option<f32>,
}

impl ViewportGlide {
    const SETTLE_EPS: f32 = 0.5;
    /// Critically damped wheel spring angular frequency (rad/s): Chrome-like
    /// snappy ease-out (~81% at 50ms, ~96.5% at 100ms, ~155ms settle, zero overshoot).
    const WHEEL_SPRING_FREQ: f32 = 38.0;
    /// Initial monotonic velocity kick fraction (`0 < alpha <= 1`) from rest so
    /// Frame 1 responds crisply while guaranteeing zero overshoot.
    const WHEEL_INITIAL_KICK: f32 = 0.85;
    /// Small initial time lead when starting a fresh wheel glide from rest so
    /// Frame 1 moves visibly instead of waiting an extra frame at elapsed=0.
    const WHEEL_INITIAL_LEAD: Duration = Duration::from_millis(10);
    /// Snappy follow for caret reveal while typing or arrowing.
    pub(crate) const FOLLOW_DURATION: Duration = Duration::from_millis(210);
    /// Smooth cubic ease-in-out pull for explicit jumps (outline, search, annotations).
    pub(crate) const JUMP_DURATION: Duration = Duration::from_millis(480);

    #[allow(dead_code)]
    pub(crate) fn is_moving(&self) -> bool {
        self.moving
    }

    pub(crate) fn target(&self) -> f32 {
        self.to
    }

    pub(crate) fn retarget_target_only(&mut self, new_target: f32) {
        let start = self.to + self.lead;
        self.to = new_target;
        self.lead = start - new_target;
    }

    /// Translate the in-flight glide by `delta` when scroll anchoring shifts
    /// the scroll offset to absorb a height change above the viewport.
    pub(crate) fn shift(&mut self, delta: f32) {
        if delta.abs() <= 0.01 {
            return;
        }
        if self.moving {
            self.to += delta;
        }
        if let Some(spring) = &mut self.wheel_spring {
            spring.shift(delta);
        }
        if let Some(last) = &mut self.last_applied {
            *last += delta;
        }
    }

    pub(crate) fn cancel(&mut self) {
        self.moving = false;
        self.wheel_motion = false;
        self.wheel_spring = None;
        self.last_applied = None;
    }

    /// Detects an external scroll change (touchpad pixel scroll or scrollbar drag)
    /// and yields control immediately instead of fighting the user.
    pub(crate) fn sync_external(&mut self, actual_y: f32) -> bool {
        if let Some(last) = self.last_applied
            && (actual_y - last).abs() > 1.5
        {
            self.cancel();
            return true;
        }
        false
    }

    /// Starts or retargets a glide toward `target` over `duration`, carrying over
    /// current position and velocity if already in flight.
    pub(crate) fn to(&mut self, current: f32, target: f32, now: std::time::Instant, duration: Duration) {
        if self.moving && !self.wheel_motion && (self.to - target).abs() <= 0.25 {
            return;
        }
        let deadline = duration.max(Duration::from_millis(50));
        let mut lead = current - target;
        let mut vel = 0.0_f32;
        if self.moving {
            let (pos, cur_vel, moving) = if self.wheel_motion
                && let Some(mut spring) = self.wheel_spring
            {
                let p = spring.step(self.to, now, Self::WHEEL_SPRING_FREQ);
                (p, spring.velocity(), spring.is_moving())
            } else {
                self.sample(now)
            };
            lead = pos - target;
            if moving {
                // Clamp inherited velocity to the monotonic Hermite bound so
                // retargeting during layout re-measurement never overshoots.
                let delta = target - pos;
                let max_vel = 3.0 * delta.abs() / deadline.as_secs_f32();
                vel = if delta.abs() > 0.25 && cur_vel * delta > 0.0 {
                    cur_vel.abs().min(max_vel) * delta.signum()
                } else {
                    0.0
                };
            }
        }
        self.moving = true;
        self.wheel_motion = false;
        self.wheel_spring = None;
        self.to = target;
        self.lead = lead;
        self.wheel_velocity = vel;
        self.deadline = deadline;
        self.started = Some(now);
        self.last_applied = Some(current);
    }

    /// Smooths discrete wheel input within `[min_y, max_y]` using an analytical
    /// critically-damped spring (zero overshoot, frame-rate independent,
    /// seamless velocity continuity across consecutive notches).
    pub(crate) fn wheel(
        &mut self,
        current: f32,
        delta: f32,
        min_y: f32,
        max_y: f32,
        now: std::time::Instant,
    ) {
        self.sync_external(current);
        // Keep pending distance and velocity only for same-direction wheel input.
        // A reversal resets immediately so old momentum never delays the new direction.
        let continuing = self.moving
            && self.wheel_motion
            && self.wheel_spring.is_some()
            && (self.to - current) * delta > 0.0;
        if continuing && let Some(mut spring) = self.wheel_spring {
            let pos = spring
                .step(self.to, now, Self::WHEEL_SPRING_FREQ)
                .clamp(min_y, max_y);
            let target = (self.to + delta).clamp(min_y, max_y);
            if (target - self.to).abs() <= 0.25 {
                return;
            }
            let remaining = target - pos;
            if remaining.abs() <= 0.25 {
                self.cancel();
                return;
            }
            // Bound velocity to `<= omega * |remaining|` toward target so the
            // critically-damped spring remains strictly monotonic (zero overshoot).
            let max_monotonic_vel = Self::WHEEL_SPRING_FREQ * remaining.abs();
            let dir = remaining.signum();
            let min_kick = (Self::WHEEL_INITIAL_KICK * 0.5) * Self::WHEEL_SPRING_FREQ * delta.abs();
            let vel = (spring.velocity() * dir)
                .max(min_kick)
                .min(max_monotonic_vel)
                * dir;
            spring.set_velocity(vel);
            spring.target = target;
            self.to = target;
            self.wheel_spring = Some(spring);
            self.last_applied = Some(current);
            return;
        }

        let target = (current + delta).clamp(min_y, max_y);
        let remaining = target - current;
        if remaining.abs() <= 0.25 {
            self.cancel();
            return;
        }
        let initial_vel = Self::WHEEL_INITIAL_KICK * Self::WHEEL_SPRING_FREQ * remaining;
        let started = now.checked_sub(Self::WHEEL_INITIAL_LEAD).unwrap_or(now);
        self.moving = true;
        self.wheel_motion = true;
        self.to = target;
        self.wheel_spring = Some(Spring::with_velocity(current, target, initial_vel, started));
        self.last_applied = Some(current);
    }

    /// Advances the glide to `now`, clamping to `[min_y, max_y]`.
    pub(crate) fn step(
        &mut self,
        current: f32,
        min_y: f32,
        max_y: f32,
        now: std::time::Instant,
        animate: bool,
    ) -> (f32, bool) {
        if !self.moving {
            return (current, false);
        }
        if self.sync_external(current) {
            return (current, false);
        }
        let clamped_to = self.to.clamp(min_y, max_y);
        if (clamped_to - self.to).abs() > 0.25 {
            self.to = clamped_to;
        }
        if self.wheel_motion {
            if !animate {
                let target = self.to;
                self.cancel();
                return (target, false);
            }
            let Some(spring) = self.wheel_spring.as_mut() else {
                let target = self.to;
                self.cancel();
                return (target, false);
            };
            spring.target = self.to;
            let raw_pos = spring.step(self.to, now, Self::WHEEL_SPRING_FREQ);
            let pos = raw_pos.clamp(min_y, max_y);
            let at_boundary = (pos - raw_pos).abs() > 0.01;
            let settled = (pos - self.to).abs() <= Self::SETTLE_EPS
                && (at_boundary || spring.velocity().abs() <= SPRING_VEL_EPS);
            if settled {
                let target = self.to;
                self.cancel();
                return (target, false);
            }
            self.last_applied = Some(pos);
            return (pos, true);
        }
        let (pos, _, moving) = if animate {
            self.sample(now)
        } else {
            (self.to, 0.0, false)
        };
        let pos = pos.clamp(min_y, max_y);
        self.moving = moving && (pos - self.to).abs() > Self::SETTLE_EPS;
        if !self.moving {
            self.last_applied = None;
            return (self.to, false);
        }
        self.last_applied = Some(pos);
        (pos, true)
    }

    fn sample(&self, now: std::time::Instant) -> (f32, f32, bool) {
        let elapsed = self
            .started
            .map(|s| now.saturating_duration_since(s))
            .unwrap_or_default();
        if elapsed >= self.deadline {
            return (self.to, 0.0, false);
        }
        let duration = self.deadline.as_secs_f32();
        let progress = (elapsed.as_secs_f32() / duration).clamp(0.0, 1.0);
        let progress2 = progress * progress;
        let progress3 = progress2 * progress;
        let start = self.to + self.lead;
        let offset = start * (2.0 * progress3 - 3.0 * progress2 + 1.0)
            + self.wheel_velocity * duration * (progress3 - 2.0 * progress2 + progress)
            + self.to * (-2.0 * progress3 + 3.0 * progress2);
        let velocity = start * (6.0 * progress2 - 6.0 * progress) / duration
            + self.wheel_velocity * (3.0 * progress2 - 4.0 * progress + 1.0)
            + self.to * (-6.0 * progress2 + 6.0 * progress) / duration;
        (offset, velocity, true)
    }
}

// ---- Caret ----

/// Solid hold after keyboard/pointer activity so the caret never flickers while typing.
const CARET_SOLID: Duration = Duration::from_millis(450);
/// Full cosine breathing period (opaque -> transparent -> opaque).
const CARET_BREATH: Duration = Duration::from_millis(1200);
/// Breathing repaint cadence (~20 fps, only during the short post-activity window).
const CARET_BREATH_INTERVAL: Duration = Duration::from_millis(50);
/// Stop breathing and rest at solid opacity after idle timeout so stationary editors use 0% CPU.
const CARET_IDLE_TIMEOUT: Duration = Duration::from_secs(6);

pub(crate) const CURSOR_WIDTH: Pixels = px(1.);

/// Manages caret breathing opacity: solid for `CARET_SOLID` after any activity,
/// then smoothly breathing via a cosine wave over `CARET_BREATH`.
pub(crate) struct BlinkCursor {
    active: bool,
    last_activity: std::time::Instant,
    epoch: usize,
    _task: Task<()>,
}

impl BlinkCursor {
    pub(crate) fn new() -> Self {
        Self {
            active: false,
            last_activity: std::time::Instant::now(),
            epoch: 0,
            _task: Task::ready(()),
        }
    }

    /// Start breathing from a solid caret.
    pub(crate) fn start(&mut self, cx: &mut Context<Self>) {
        self.active = true;
        self.last_activity = std::time::Instant::now();
        let epoch = self.next_epoch();
        cx.notify();
        self.schedule_after(epoch, CARET_SOLID, cx);
    }

    /// Stop breathing when blurred so unfocused editors consume zero idle frames.
    pub(crate) fn stop(&mut self, cx: &mut Context<Self>) {
        self.epoch = 0;
        self.active = false;
        self._task = Task::ready(());
        cx.notify();
    }

    fn next_epoch(&mut self) -> usize {
        self.epoch = self.epoch.wrapping_add(1).max(1);
        self.epoch
    }

    fn schedule_after(&mut self, epoch: usize, delay: Duration, cx: &mut Context<Self>) {
        self._task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            if let Some(this) = this.upgrade() {
                this.update(cx, |this, cx| this.tick(epoch, cx));
            }
        });
    }

    fn tick(&mut self, epoch: usize, cx: &mut Context<Self>) {
        if !self.active || epoch != self.epoch {
            return;
        }
        cx.notify();
        if self.last_activity.elapsed() >= CARET_IDLE_TIMEOUT {
            self._task = Task::ready(());
            return;
        }
        self.schedule_after(epoch, CARET_BREATH_INTERVAL, cx);
    }

    pub(crate) fn visible(&self) -> bool {
        self.active
    }

    /// Current caret opacity in `[0.0, 1.0]`. Solid during `CARET_SOLID` after
    /// activity (or when `reduce_motion` is on / after `CARET_IDLE_TIMEOUT`),
    /// then smooth cosine breathing in between.
    pub(crate) fn opacity(&self, animate: bool) -> f32 {
        if !self.active {
            return 0.0;
        }
        let elapsed = self.last_activity.elapsed();
        if !animate || elapsed < CARET_SOLID || elapsed >= CARET_IDLE_TIMEOUT {
            return 1.0;
        }
        let phase =
            (elapsed - CARET_SOLID).as_secs_f32() / CARET_BREATH.as_secs_f32() * std::f32::consts::TAU;
        (0.5 + 0.5 * phase.cos()).clamp(0.0, 1.0)
    }

    /// Keep the caret solid immediately and restart the idle hold before breathing resumes.
    pub(crate) fn pause(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        self.last_activity = std::time::Instant::now();
        let epoch = self.next_epoch();
        cx.notify();
        self.schedule_after(epoch, CARET_SOLID, cx);
    }
}

/// Snap the caret to whole device pixels, at least one pixel wide.
pub(crate) fn snap_caret_to_device_pixels(
    bounds: Bounds<Pixels>,
    scale_factor: f32,
) -> Bounds<Pixels> {
    let x = (bounds.origin.x * scale_factor).round() / scale_factor;
    let width = (bounds.size.width * scale_factor).round().max(px(1.)) / scale_factor;
    Bounds::new(point(x, bounds.origin.y), size(width, bounds.size.height))
}

/// Velocity-preserving critically damped spring state for smooth caret gliding.
#[derive(Clone, Debug)]
pub(crate) struct SmoothCaretMotion {
    active: bool,
    axes: [Spring; 4],
    last_anchor: gpui::Point<Pixels>,
}

impl Default for SmoothCaretMotion {
    fn default() -> Self {
        let now = std::time::Instant::now();
        Self {
            active: false,
            axes: [
                Spring::new(0.0, now),
                Spring::new(0.0, now),
                Spring::new(0.0, now),
                Spring::new(0.0, now),
            ],
            last_anchor: gpui::Point::default(),
        }
    }
}

impl SmoothCaretMotion {
    /// Undamped period of the critically damped caret spring (~105 ms).
    const PERIOD_SECS: f32 = 0.105;

    fn frequency() -> f32 {
        std::f32::consts::TAU / Self::PERIOD_SECS
    }

    pub(crate) fn reset(&mut self) {
        self.active = false;
    }

    fn snap(&mut self, target: Bounds<Pixels>, anchor: gpui::Point<Pixels>, now: std::time::Instant) {
        self.active = true;
        self.axes = [
            Spring::new(f32::from(target.origin.x), now),
            Spring::new(f32::from(target.origin.y), now),
            Spring::new(f32::from(target.size.width), now),
            Spring::new(f32::from(target.size.height), now),
        ];
        self.last_anchor = anchor;
    }

    pub(crate) fn step(
        &mut self,
        target: Bounds<Pixels>,
        anchor: gpui::Point<Pixels>,
        animate: bool,
    ) -> (Bounds<Pixels>, bool) {
        let now = std::time::Instant::now();
        if !animate {
            self.active = false;
            return (target, false);
        }
        if !self.active {
            self.snap(target, anchor, now);
            return (target, false);
        }

        let shift = anchor - self.last_anchor;
        self.axes[0].shift(f32::from(shift.x));
        self.axes[1].shift(f32::from(shift.y));
        self.last_anchor = anchor;

        let line_jump = (f32::from(target.origin.y) - self.axes[1].target()).abs()
            > f32::from(target.size.height).max(16.0) * 8.0;
        if line_jump {
            self.snap(target, anchor, now);
            return (target, false);
        }

        let freq = Self::frequency();
        let vals = [
            f32::from(target.origin.x),
            f32::from(target.origin.y),
            f32::from(target.size.width),
            f32::from(target.size.height),
        ];
        let mut out = [0.0_f32; 4];
        let mut moving = false;
        for i in 0..4 {
            out[i] = self.axes[i].step(vals[i], now, freq);
            moving |= self.axes[i].is_moving();
        }
        (
            Bounds::new(
                point(px(out[0]), px(out[1])),
                size(px(out[2].max(0.0)), px(out[3].max(0.0))),
            ),
            moving,
        )
    }
}

/// Paints a rounded caret with a subtle theme-accent glow and breathing opacity.
pub(crate) fn paint_smooth_caret(
    window: &mut gpui::Window,
    bounds: Bounds<Pixels>,
    caret_color: gpui::Hsla,
    accent: Option<gpui::Hsla>,
    alpha: f32,
) {
    if alpha <= 0.004 {
        return;
    }
    let scale = window.scale_factor();
    let x = (bounds.origin.x * scale).round() / scale;
    let width = (bounds.size.width.max(px(2.)) * scale).round().max(px(1.)) / scale;
    let pill = Bounds::new(point(x, bounds.origin.y), size(width, bounds.size.height));
    let body = accent.unwrap_or(caret_color);

    window.paint_quad(
        gpui::fill(pill.dilate(px(2.)), body.alpha(0.14 * alpha)).corner_radii(px(3.)),
    );
    window.paint_quad(
        gpui::fill(pill.dilate(px(0.8)), body.alpha(0.28 * alpha)).corner_radii(px(1.8)),
    );
    window.paint_quad(gpui::fill(pill, body.alpha(alpha)).corner_radii(px(1.)));
}

// ---- Directional Edit Pulse (Undo / Redo / Paste / Jump feedback) ----

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PulseDirection {
    Forward,
    Backward,
}

#[derive(Clone, Debug)]
pub(crate) struct EditPulse {
    pub(crate) spans: Vec<(super::id::BlockId, Range<usize>)>,
    pub(crate) direction: PulseDirection,
    pub(crate) started_at: std::time::Instant,
}

impl EditPulse {
    pub(crate) const DURATION: Duration = Duration::from_millis(620);
    pub(crate) const SWEEP: Duration = Duration::from_millis(95);

    pub(crate) fn new(spans: Vec<(super::id::BlockId, Range<usize>)>, direction: PulseDirection) -> Option<Self> {
        (!spans.is_empty()).then(|| Self {
            spans,
            direction,
            started_at: std::time::Instant::now(),
        })
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.started_at.elapsed() >= Self::DURATION
    }

    /// Fast cubic ease-out entrance (90ms), brief hold, and smooth cosine decay (280ms).
    pub(crate) fn alpha(&self) -> f32 {
        let age = self.started_at.elapsed();
        if age >= Self::DURATION {
            return 0.0;
        }
        let fade_in = Duration::from_millis(90);
        let fade_out = Duration::from_millis(280);
        let hold = Self::DURATION - fade_in - fade_out;
        if age < fade_in {
            let t = age.as_secs_f32() / fade_in.as_secs_f32();
            let rest = 1.0 - t;
            1.0 - rest * rest * rest
        } else if age < fade_in + hold {
            1.0
        } else {
            let t = ((age - fade_in - hold).as_secs_f32() / fade_out.as_secs_f32()).clamp(0.0, 1.0);
            0.5 + 0.5 * (std::f32::consts::PI * t).cos()
        }
    }

    /// Cubic ease-out directional sweep fraction in `[0.0, 1.0]`.
    pub(crate) fn sweep(&self) -> f32 {
        let t = (self.started_at.elapsed().as_secs_f32() / Self::SWEEP.as_secs_f32()).clamp(0.0, 1.0);
        let rest = 1.0 - t;
        1.0 - rest * rest * rest
    }
}

// ---- Two-Step Armed Deletion (formulas, links, images, empty pairs) ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ArmedTarget {
    /// Inline atom (inline formula / image) or link/citation span.
    InlineSpan {
        block: super::id::BlockId,
        range: Range<usize>,
    },
    /// Empty balanced delimiter pair around the caret (`(|)`).
    EmptyPair {
        block: super::id::BlockId,
        range: Range<usize>,
    },
    /// Adjacent block-level formula / image / custom object.
    AdjacentBlock {
        block: super::id::BlockId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ArmedDelete {
    pub(crate) caret: super::position::BlockPosition,
    pub(crate) forward: bool,
    pub(crate) target: ArmedTarget,
}
