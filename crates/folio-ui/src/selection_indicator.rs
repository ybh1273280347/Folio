use gpui::{
    canvas, px, quad, transparent_black, AnyElement, App, BorderStyle, Bounds, BoxShadow, Corners,
    IntoElement, Pixels, RenderOnce, Rgba, Styled, Window,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

pub const SELECTION_ANIMATION_DURATION: Duration = Duration::from_millis(150);

fn smooth_selection_progress(progress: f32) -> f32 {
    let inv = 1.0 - progress.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

fn selection_bounds_at(
    target: Bounds<Pixels>,
    motion: Option<(Instant, Bounds<Pixels>)>,
    now: Instant,
) -> Bounds<Pixels> {
    let Some((started, from)) = motion else {
        return target;
    };
    let progress = (now.duration_since(started).as_secs_f32()
        / SELECTION_ANIMATION_DURATION.as_secs_f32())
    .min(1.0);
    let eased = smooth_selection_progress(progress);
    Bounds::new(
        from.origin + (target.origin - from.origin) * eased,
        gpui::size(
            from.size.width + (target.size.width - from.size.width) * eased,
            target.size.height,
        ),
    )
}

struct SelectionState<K> {
    selected: K,
    scope: Vec<String>,
    target: Bounds<Pixels>,
    motion: Option<(Instant, Bounds<Pixels>)>,
}

pub struct SharedSelectionIndicator<K> {
    target: Rc<Cell<Option<Bounds<Pixels>>>>,
    state: Rc<RefCell<Option<SelectionState<K>>>>,
}

impl<K> Clone for SharedSelectionIndicator<K> {
    fn clone(&self) -> Self {
        Self {
            target: self.target.clone(),
            state: self.state.clone(),
        }
    }
}

impl<K> Default for SharedSelectionIndicator<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> SharedSelectionIndicator<K> {
    pub fn new() -> Self {
        Self {
            target: Rc::new(Cell::new(None)),
            state: Rc::new(RefCell::new(None)),
        }
    }

    pub fn reset(&self) {
        self.state.borrow_mut().take();
        self.target.set(None);
    }

    pub fn marker(&self) -> AnyElement {
        let target = self.target.clone();
        canvas(
            move |bounds, _, _| target.set(Some(bounds)),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }
}

impl<K> SharedSelectionIndicator<K>
where
    K: Clone + PartialEq + 'static,
{
    pub fn layer(&self, selected: K, color: impl Into<Rgba>) -> SharedSelectionIndicatorLayer<K> {
        self.target.set(None);
        SharedSelectionIndicatorLayer {
            target: self.target.clone(),
            state: self.state.clone(),
            selected,
            color: color.into(),
            radius: crate::RADIUS.control,
            border: px(0.),
            border_color: transparent_black().into(),
            shadow: None,
            enabled: true,
            animated: true,
            scope: Vec::new(),
            map_bounds: None,
        }
    }
}

type BoundsMapper = dyn Fn(Bounds<Pixels>, Bounds<Pixels>) -> Bounds<Pixels>;

#[derive(IntoElement)]
pub struct SharedSelectionIndicatorLayer<K: Clone + PartialEq + 'static> {
    target: Rc<Cell<Option<Bounds<Pixels>>>>,
    state: Rc<RefCell<Option<SelectionState<K>>>>,
    selected: K,
    color: Rgba,
    radius: Pixels,
    border: Pixels,
    border_color: Rgba,
    shadow: Option<BoxShadow>,
    enabled: bool,
    animated: bool,
    scope: Vec<String>,
    map_bounds: Option<Rc<BoundsMapper>>,
}

impl<K: Clone + PartialEq + 'static> SharedSelectionIndicatorLayer<K> {
    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = radius;
        self
    }

    pub fn border(mut self, width: Pixels, color: Rgba) -> Self {
        self.border = width;
        self.border_color = color;
        self
    }

    pub fn shadow(mut self, shadow: BoxShadow) -> Self {
        self.shadow = Some(shadow);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn animated(mut self, animated: bool) -> Self {
        self.animated = animated;
        self
    }

    pub fn scope(mut self, scope: Vec<String>) -> Self {
        self.scope = scope;
        self
    }

    /// Maps `(target relative to row, row bounds)` to the painted indicator bounds.
    pub fn map_bounds(
        mut self,
        mapper: impl Fn(Bounds<Pixels>, Bounds<Pixels>) -> Bounds<Pixels> + 'static,
    ) -> Self {
        self.map_bounds = Some(Rc::new(mapper));
        self
    }
}

impl<K> RenderOnce for SharedSelectionIndicatorLayer<K>
where
    K: Clone + PartialEq + 'static,
{
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let SharedSelectionIndicatorLayer {
            target,
            state,
            selected,
            color,
            radius,
            border,
            border_color,
            shadow,
            enabled,
            animated,
            scope,
            map_bounds,
        } = self;
        canvas(
            |_, _, _| (),
            move |row, _, window, cx| {
                let Some(mut target) = target.get().filter(|_| enabled) else {
                    state.borrow_mut().take();
                    return;
                };
                target.origin -= row.origin;
                if target.size.width <= px(0.) || target.size.height <= px(0.) {
                    state.borrow_mut().take();
                    return;
                }
                let target = map_bounds
                    .as_ref()
                    .map_or(target, |mapper| mapper(target, row));
                let now = Instant::now();
                let mut slot = state.borrow_mut();
                let motion = slot.as_ref().and_then(|previous| {
                    if !animated || cx.reduce_motion() || previous.scope != scope {
                        None
                    } else if previous.selected != selected {
                        Some((
                            now,
                            selection_bounds_at(previous.target, previous.motion, now),
                        ))
                    } else if previous.target == target {
                        previous.motion.filter(|(started, _)| {
                            now.duration_since(*started) < SELECTION_ANIMATION_DURATION
                        })
                    } else {
                        None
                    }
                });
                let next = SelectionState {
                    selected: selected.clone(),
                    scope: scope.clone(),
                    target,
                    motion,
                };
                let mut bounds = selection_bounds_at(next.target, next.motion, now);
                bounds.origin += row.origin;
                if next.motion.is_some() {
                    window.request_animation_frame();
                }
                *slot = Some(next);
                let radii = Corners::all(radius);
                if let Some(shadow) = shadow.as_ref() {
                    window.paint_drop_shadows(bounds, radii, std::slice::from_ref(shadow));
                }
                window.paint_quad(quad(
                    bounds,
                    radii,
                    color,
                    border,
                    border_color,
                    BorderStyle::Solid,
                ));
            },
        )
        .absolute()
        .inset_0()
    }
}

#[cfg(test)]
mod tests {
    use super::smooth_selection_progress;

    #[test]
    fn ease_out_curve_starts_crisp_and_clamps() {
        assert_eq!(smooth_selection_progress(-0.5), 0.0);
        assert_eq!(smooth_selection_progress(0.0), 0.0);
        assert_eq!(smooth_selection_progress(1.0), 1.0);
        assert_eq!(smooth_selection_progress(1.5), 1.0);

        // First 60Hz frame (~16.7ms / 150ms) should already cover ~30% of travel.
        let first_frame = smooth_selection_progress(1.0 / 9.0);
        assert!(first_frame > 0.25 && first_frame < 0.35, "got {first_frame}");
    }
}
