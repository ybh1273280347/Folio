//! Smooth viewport glide state machine for AI transcript jumps.

use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ScrollGlideTarget {
    Item(usize),
    Bottom,
}

/// Smooth viewport glide for AI transcript jumps.
#[derive(Clone, Debug, Default)]
pub(super) struct ScrollGlide {
    moving: bool,
    to: f32,
    lead: f32,
    start_vel: f32,
    deadline: Duration,
    started: Option<std::time::Instant>,
    last_applied: Option<f32>,
}

impl ScrollGlide {
    const SETTLE_EPS: f32 = 0.35;
    pub(super) const JUMP_DURATION: Duration = Duration::from_millis(480);

    pub(super) fn is_moving(&self) -> bool {
        self.moving
    }

    pub(super) fn cancel(&mut self) {
        self.moving = false;
        self.last_applied = None;
    }

    pub(super) fn sync_external(&mut self, actual_y: f32) -> bool {
        if let Some(last) = self.last_applied
            && (actual_y - last).abs() > 1.5
        {
            self.cancel();
            return true;
        }
        false
    }

    pub(super) fn to(&mut self, current: f32, target: f32, now: std::time::Instant, duration: Duration) {
        if self.moving && (self.to - target).abs() <= 0.25 {
            return;
        }
        let deadline = duration.max(Duration::from_millis(50));
        let mut lead = current - target;
        let mut start_vel = 0.0_f32;
        if self.moving {
            let (pos, cur_vel, moving) = self.sample(now);
            lead = pos - target;
            if moving {
                // Clamp inherited velocity to the monotonic Hermite bound so
                // retargeting never overshoots or bounces like a spring.
                let delta = target - pos;
                let max_vel = 3.0 * delta.abs() / deadline.as_secs_f32();
                start_vel = if delta.abs() > 0.25 && cur_vel * delta > 0.0 {
                    cur_vel.abs().min(max_vel) * delta.signum()
                } else {
                    0.0
                };
            }
        }
        self.moving = true;
        self.to = target;
        self.lead = lead;
        self.start_vel = start_vel;
        self.deadline = deadline;
        self.started = Some(now);
        self.last_applied = Some(current);
    }

    pub(super) fn step(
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

    pub(super) fn sample(&self, now: std::time::Instant) -> (f32, f32, bool) {
        let elapsed = self
            .started
            .map(|s| now.saturating_duration_since(s))
            .unwrap_or_default();
        if elapsed >= self.deadline {
            return (self.to, 0.0, false);
        }
        let duration = self.deadline.as_secs_f32();
        let u = (elapsed.as_secs_f32() / duration).clamp(0.0, 1.0);
        let u2 = u * u;
        let u3 = u2 * u;
        let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
        let h10 = u3 - 2.0 * u2 + u;
        let dh00 = (6.0 * u2 - 6.0 * u) / duration;
        let dh10 = 3.0 * u2 - 4.0 * u + 1.0;
        let offset = self.lead * h00 + self.start_vel * duration * h10;
        let velocity = self.lead * dh00 + self.start_vel * dh10;
        (self.to + offset, velocity, true)
    }
}

#[cfg(test)]
mod scroll_glide_tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn glide_approaches_target_monotonically_without_overshoot() {
        let mut glide = ScrollGlide::default();
        let t0 = std::time::Instant::now();
        glide.to(0.0, -1000.0, t0, ScrollGlide::JUMP_DURATION);
        let mut prev = 0.0_f32;
        for step_ms in (16..=640).step_by(16) {
            let (pos, moving) = glide.step(
                prev,
                -1000.0,
                0.0,
                t0 + Duration::from_millis(step_ms),
                true,
            );
            assert!(pos <= prev + 0.01, "expected monotonic decrease, got {pos} after {prev}");
            assert!(pos >= -1000.0, "expected no overshoot past target, got {pos}");
            prev = pos;
            if !moving {
                break;
            }
        }
        assert!((prev - (-1000.0)).abs() <= ScrollGlide::SETTLE_EPS);
        assert!(!glide.is_moving());
    }

    #[::core::prelude::v1::test]
    fn external_scroll_cancels_active_glide() {
        let mut glide = ScrollGlide::default();
        let t0 = std::time::Instant::now();
        glide.to(0.0, -800.0, t0, ScrollGlide::JUMP_DURATION);
        let (pos, moving) = glide.step(0.0, -800.0, 0.0, t0 + Duration::from_millis(32), true);
        assert!(moving);
        let user_pos = pos + 40.0;
        let (after, still_moving) =
            glide.step(user_pos, -800.0, 0.0, t0 + Duration::from_millis(48), true);
        assert!(!still_moving);
        assert_eq!(after, user_pos);
        assert!(!glide.is_moving());
    }

    #[::core::prelude::v1::test]
    fn scroll_glide_jump_starts_smoothly_and_settles() {
        let t0 = std::time::Instant::now();
        let mut glide = ScrollGlide::default();
        glide.to(0.0, -2000.0, t0, ScrollGlide::JUMP_DURATION);
        let (y1, moving1) = glide.step(0.0, -3000.0, 0.0, t0 + Duration::from_millis(16), true);
        assert!(moving1);
        assert!(y1 < -1.0 && y1 > -50.0, "expected gentle start, got {y1}");
        let (y_end, moving_end) = glide.step(
            y1,
            -3000.0,
            0.0,
            t0 + ScrollGlide::JUMP_DURATION,
            true,
        );
        assert!(!moving_end);
        assert_eq!(y_end, -2000.0);
    }
}