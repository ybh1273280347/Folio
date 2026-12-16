//! Custom GPUI waiting indicator: polar rose curve (`r = cos 3θ`) with a
//! tapered glowing trail and a softly sweeping `"Thinking"` label.

use super::stream::ease_out_cubic_bezier;
use crate::gpui::{LineCap, LineJoin, PathBuilder, PathStyle, Rgba, StrokeOptions};
use crate::ui::SPACING;
use gpui_kit::*;
use std::time::{Duration, Instant};

const WAIT_SKIP_THRESHOLD: Duration = Duration::from_millis(300);
const WAIT_FADE_IN: Duration = Duration::from_millis(280);
const WAIT_FADE_OUT: Duration = Duration::from_millis(200);

const ROSE_LOGICAL_SIZE: f32 = 64.0;
const ROSE_RADIUS: f32 = 26.0;
const ROSE_TRACK_ALPHA: f32 = 0.18;
const ROSE_TRACK_WIDTH: f32 = 2.4;
const ROSE_ANGULAR_SPEED: f32 = 2.0; // rad/s
const ROSE_TRAIL_LENGTH: f32 = 1.6; // rad
const ROSE_TRAIL_SEGMENTS: usize = 32;
const SHEEN_PERIOD_SECS: f32 = 1.6;

/// Tracks the waiting indicator's lifecycle for an active assistant turn.
#[derive(Clone, Debug, Default)]
pub(super) struct WaitingState {
    started_at: Option<Instant>,
    shown_at: Option<Instant>,
    dismissed_at: Option<Instant>,
    skipped: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct WaitingVisual {
    pub opacity: f32,
    pub scale: f32,
    pub elapsed_secs: f32,
}

impl WaitingState {
    pub(super) fn reset(&mut self) {
        self.started_at = None;
        self.shown_at = None;
        self.dismissed_at = None;
        self.skipped = false;
    }

    /// Synchronize with whether the turn is waiting for its first content chunk.
    /// Returns `Some(WaitingVisual)` while the indicator should be painted.
    pub(super) fn sample(
        &mut self,
        is_waiting: bool,
        now: Instant,
        reduced_motion: bool,
    ) -> Option<WaitingVisual> {
        if is_waiting {
            if self.started_at.is_none() {
                self.started_at = Some(now);
                self.shown_at = None;
                self.dismissed_at = None;
                self.skipped = false;
            }
            let started = self.started_at?;
            let since_start = now.saturating_duration_since(started);
            if since_start < WAIT_SKIP_THRESHOLD {
                return None;
            }
            let shown = *self.shown_at.get_or_insert(now);
            let elapsed_secs = now.saturating_duration_since(shown).as_secs_f32();
            if reduced_motion {
                return Some(WaitingVisual {
                    opacity: 1.0,
                    scale: 1.0,
                    elapsed_secs: 0.0,
                });
            }
            let t = (elapsed_secs / WAIT_FADE_IN.as_secs_f32()).clamp(0.0, 1.0);
            let eased = ease_out_cubic_bezier(t);
            return Some(WaitingVisual {
                opacity: eased,
                scale: 0.9 + 0.1 * eased,
                elapsed_secs,
            });
        }

        // First content arrived or turn ended.
        let started = self.started_at?;
        if self.shown_at.is_none() {
            // Arrived within 300ms: skip the waiting indicator completely.
            self.skipped = true;
            self.started_at = None;
            return None;
        }
        if reduced_motion {
            self.reset();
            return None;
        }
        let dismissed = *self.dismissed_at.get_or_insert(now);
        let fade_elapsed = now.saturating_duration_since(dismissed).as_secs_f32();
        let t = (fade_elapsed / WAIT_FADE_OUT.as_secs_f32()).clamp(0.0, 1.0);
        if t >= 1.0 {
            self.reset();
            return None;
        }
        let shown = self.shown_at.unwrap_or(started);
        Some(WaitingVisual {
            opacity: 1.0 - ease_out_cubic_bezier(t),
            scale: 1.0,
            elapsed_secs: now.saturating_duration_since(shown).as_secs_f32(),
        })
    }

    /// True if the waiting state still needs animation frames (either pending the 300ms threshold,
    /// animating while waiting, or fading out).
    pub(super) fn needs_animation_frame(&self, is_waiting: bool, reduced_motion: bool) -> bool {
        if is_waiting {
            if reduced_motion && self.shown_at.is_some() {
                return false;
            }
            return true;
        }
        self.dismissed_at.is_some() && !reduced_motion
    }
}

fn rose_point(theta: f32, center: Point<Pixels>, unit_scale: f32) -> Point<Pixels> {
    let r = ROSE_RADIUS * (3.0 * theta).cos() * unit_scale;
    point(
        center.x + px(r * theta.cos()),
        center.y + px(r * theta.sin()),
    )
}

pub(super) fn render_rose_canvas(
    box_size: Pixels,
    scale: f32,
    opacity: f32,
    elapsed_secs: f32,
    base_ink: Rgba,
    reduced_motion: bool,
) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let side = f32::from(bounds.size.width.min(bounds.size.height)) * scale;
            if side <= 1.0 {
                return;
            }
            let unit_scale = side / ROSE_LOGICAL_SIZE;
            let center = point(
                bounds.origin.x + bounds.size.width * 0.5,
                bounds.origin.y + bounds.size.height * 0.5,
            );

            // 1. Guide track: complete polar rose r = cos(3θ) for θ ∈ [0, π].
            let track_steps = 96usize;
            let mut track = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                line_width: (ROSE_TRACK_WIDTH * unit_scale).max(0.75),
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            }));
            for i in 0..=track_steps {
                let theta = std::f32::consts::PI * (i as f32 / track_steps as f32);
                let pt = rose_point(theta, center, unit_scale);
                if i == 0 {
                    track.move_to(pt);
                } else {
                    track.line_to(pt);
                }
            }
            track.close();
            if let Ok(path) = track.build() {
                let mut color = base_ink;
                color.a = (if reduced_motion { 0.45 } else { ROSE_TRACK_ALPHA }) * opacity;
                window.paint_path(path, color);
            }

            if reduced_motion {
                return;
            }

            // 2. Single continuous tapered glowing trail along the curve.
            let head_theta = elapsed_secs * ROSE_ANGULAR_SPEED;
            let tail_theta = head_theta - ROSE_TRAIL_LENGTH;
            for seg in 0..ROSE_TRAIL_SEGMENTS {
                let s0 = seg as f32 / ROSE_TRAIL_SEGMENTS as f32;
                let s1 = (seg + 1) as f32 / ROSE_TRAIL_SEGMENTS as f32;
                let s_mid = (s0 + s1) * 0.5;
                let t0 = tail_theta + ROSE_TRAIL_LENGTH * s0;
                let t1 = tail_theta + ROSE_TRAIL_LENGTH * s1;

                let width = (0.4 + 7.0 * s_mid.powf(0.9)) * unit_scale;
                let alpha = s_mid.powf(1.8) * opacity;
                if alpha <= 0.005 {
                    continue;
                }
                let mut builder =
                    PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                        line_width: width.max(0.5),
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Default::default()
                    }));
                builder.move_to(rose_point(t0, center, unit_scale));
                builder.line_to(rose_point(t1, center, unit_scale));
                if let Ok(path) = builder.build() {
                    let mut color = base_ink;
                    color.a = alpha;
                    window.paint_path(path, color);
                }
            }
        },
    )
    .size(box_size)
    .flex_shrink_0()
    .into_any_element()
}

pub(super) fn render_waiting_indicator(
    visual: WaitingVisual,
    label_font_size: Pixels,
    ui_font: SharedString,
    ink_hex: u32,
    reduced_motion: bool,
) -> AnyElement {
    let base_ink = gpui_kit::rgb(ink_hex);
    let box_size = px(f32::from(label_font_size) * 1.5);
    let label_text: SharedString = "Thinking".into();

    let rose = render_rose_canvas(
        box_size,
        visual.scale,
        visual.opacity,
        visual.elapsed_secs,
        base_ink,
        reduced_motion,
    );

    let label = if reduced_motion {
        let mut color = base_ink;
        color.a = 0.65 * visual.opacity;
        div()
            .font_family(ui_font)
            .text_size(label_font_size)
            .text_color(color)
            .child(label_text)
            .into_any_element()
    } else {
        // Soft sheen sweeping across "Thinking" every 1.6s.
        let phase = (visual.elapsed_secs % SHEEN_PERIOD_SECS) / SHEEN_PERIOD_SECS;
        // Sweep across [-0.35, 1.35] normalized label width.
        let sheen_center = -0.35 + phase * 1.7;
        let chars: Vec<char> = label_text.chars().collect();
        let total = chars.len().max(1) as f32;
        div()
            .flex()
            .items_center()
            .font_family(ui_font)
            .text_size(label_font_size)
            .children(chars.into_iter().enumerate().map(move |(ix, ch)| {
                let u = (ix as f32 + 0.5) / total;
                let dist = (u - sheen_center).abs();
                let glow = (1.0 - (dist / 0.34).min(1.0)).powf(2.0);
                let mut color = Rgba {
                    r: base_ink.r,
                    g: base_ink.g,
                    b: base_ink.b,
                    a: (0.48 + 0.48 * glow) * visual.opacity,
                };
                if glow > 0.01 {
                    color.a = color.a.min(visual.opacity);
                }
                div().text_color(color).child(ch.to_string())
            }))
            .into_any_element()
    };

    div()
        .flex()
        .items_center()
        .gap(SPACING.inline)
        .min_h(px(f32::from(box_size).max(24.0)))
        .child(rose)
        .child(label)
        .into_any_element()
}
