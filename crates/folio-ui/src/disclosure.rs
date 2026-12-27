//! Shared disclosure motion for nested headings and collapsible groups.

use crate::motion;
use gpui_kit::{assets::IconName, component::Icon, prelude::FluentBuilder, *};

/// `ChevronRight` rotated from 0° closed to 90° open by the height tween.
pub fn fold_chevron(progress: f32, size: Pixels, color: impl Into<Hsla>) -> Icon {
    Icon::new(IconName::ChevronRight)
        .w(size)
        .h(size)
        .text_color(color.into())
        .rotate(gpui::radians(progress.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2))
}

/// Sample interrupted height and opacity tweens for a vertical disclosure.
pub fn sample_disclosure(
    id: impl Into<ElementId>,
    open: bool,
    window: &mut Window,
    cx: &mut App,
) -> motion::DisclosureSample {
    let state = window
        .use_keyed_state(id.into(), cx, |_, _| {
            std::rc::Rc::new(std::cell::Cell::new(
                None::<motion::DisclosureTween>,
            ))
        })
        .read(cx)
        .clone();
    let now = std::time::Instant::now();
    if cx.reduce_motion() {
        let tween = motion::DisclosureTween::settled(open, now);
        let sample = tween.sample(now);
        state.set(Some(tween));
        return motion::DisclosureSample {
            open: sample.open,
            opacity: sample.opacity,
            active: false,
        };
    }
    let tween = match state.get() {
        Some(tween) if tween.opening == open => tween,
        Some(tween) => {
            let next = tween.retarget(open, now);
            state.set(Some(next));
            next
        }
        None => {
            let tween = motion::DisclosureTween::settled(open, now);
            state.set(Some(tween));
            tween
        }
    };
    let sample = tween.sample(now);
    if sample.active {
        window.request_animation_frame();
    }
    sample
}

/// Render a vertical collapsible body with height clipping and fade.
///
/// At rest (`open && sample.open >= 0.999`), the child renders directly at natural
/// height while a passive `canvas` caches its measured height. Subsequent collapse
/// and re-open transitions clip against the cached height in O(1), avoiding nested
/// `layout_as_root` work; first-time expansion from a collapsed initial state falls
/// back to `MotionReveal`.
pub fn disclosure_body(
    id: impl Into<ElementId>,
    open: bool,
    sample: motion::DisclosureSample,
    child: impl IntoElement,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let base_id = id.into();
    let height_id = ElementId::NamedChild(base_id.clone().into(), "disclosure-h".into());
    let reveal_id = ElementId::NamedChild(base_id.into(), "disclosure-reveal".into());
    let height_cell = window
        .use_keyed_state(height_id, cx, |_, _| {
            std::rc::Rc::new(std::cell::Cell::new(None::<Pixels>))
        })
        .read(cx)
        .clone();

    if open && sample.open >= 0.999 {
        return div()
            .relative()
            .w_full()
            .child(child)
            .child(
                canvas(
                    move |bounds, _, _| {
                        if bounds.size.height > px(0.) {
                            height_cell.set(Some(bounds.size.height));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element();
    }

    let geometry = sample.open.clamp(0.0, 1.0);
    let opacity = sample.opacity.clamp(0.0, 1.0);
    let inner = div()
        .relative()
        .w_full()
        .top(px(4.0 * (1.0 - opacity)))
        .opacity(opacity)
        .child(child)
        .when(!open, |d| {
            d.child(div().absolute().inset_0().block_mouse_except_scroll())
        });

    if let Some(measured_h) = height_cell.get() {
        div()
            .w_full()
            .h(measured_h * geometry)
            .overflow_hidden()
            .child(inner)
            .into_any_element()
    } else {
        div()
            .w_full()
            .overflow_hidden()
            .child(gpui_kit::base::MotionReveal::new(
                reveal_id,
                geometry,
                inner.into_any_element(),
            ))
            .into_any_element()
    }
}
