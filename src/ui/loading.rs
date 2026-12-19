use gpui_kit::{component::Icon, *};
use std::time::Duration;

pub fn pulse() -> Animation {
    Animation::new(Duration::from_millis(1200))
        .repeat()
        .with_max_fps(24.)
}

pub fn spinner(icon: Icon, id: impl Into<ElementId>, period: Duration) -> impl IntoElement {
    icon.with_animation(id, Animation::new(period).repeat(), |icon, t| {
        icon.rotate(radians(t * std::f32::consts::TAU))
    })
}
