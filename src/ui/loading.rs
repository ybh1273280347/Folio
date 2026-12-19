use gpui_kit::{Animation, TimedTransformation, Transformation};
use std::time::Duration;

pub fn pulse() -> Animation {
    Animation::new(Duration::from_millis(1200))
        .repeat()
        .with_max_fps(24.)
}

pub fn spinner(period_ms: u64) -> TimedTransformation {
    TimedTransformation::rotation(Duration::from_millis(period_ms), Transformation::default())
        .with_max_fps(30.)
}
