//! Popover entrance/origin-reveal motion, collapsible drawers & disclosures, and modal shells.

use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::Icon,
    prelude::FluentBuilder,
    *,
};

use super::{
    MotionPresence, MotionSample, MotionSpec, RADIUS, SPACING,
    controls::icon,
    motion,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopoverDirection {
    /// Opens downward from its anchor.
    Down,
    /// Opens upward from its anchor.
    Up,
    /// Opens toward the right from its anchor.
    Right,
    /// Opens toward the left from its anchor.
    Left,
}

/// Corner an origin-anchored reveal grows from and collapses back to.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevealAnchor {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl RevealAnchor {
    fn point(self, bounds: Bounds<Pixels>) -> Point<Pixels> {
        match self {
            Self::TopLeft => bounds.origin,
            Self::TopRight => point(bounds.right(), bounds.top()),
            Self::BottomLeft => point(bounds.left(), bounds.bottom()),
            Self::BottomRight => bounds.bottom_right(),
        }
    }
}

/// Origin for an anchored reveal: a fixed corner or a window-space point
/// (for example the pointer position of a context menu).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RevealOrigin {
    Anchor(RevealAnchor),
    Point(Point<Pixels>),
}

fn reveal_bounds(bounds: Bounds<Pixels>, origin: RevealOrigin, progress: f32) -> Bounds<Pixels> {
    let p = progress.clamp(0.0, 1.0);
    let anchor = match origin {
        RevealOrigin::Anchor(anchor) => anchor.point(bounds),
        RevealOrigin::Point(window_point) => point(
            window_point.x.max(bounds.left()).min(bounds.right()),
            window_point.y.max(bounds.top()).min(bounds.bottom()),
        ),
    };
    Bounds::new(
        point(
            anchor.x - (anchor.x - bounds.left()) * p,
            anchor.y - (anchor.y - bounds.top()) * p,
        ),
        size(bounds.size.width * p, bounds.size.height * p),
    )
}

/// Clips a child to a rectangle that expands from `origin` and reverses back
/// to it, keeping the child's layout and crisp text untouched.
pub struct OriginReveal {
    child: AnyElement,
    origin: RevealOrigin,
    progress: f32,
}

impl Element for OriginReveal {
    type RequestLayoutState = ();
    type PrepaintState = Option<Bounds<Pixels>>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        let p = self.progress.clamp(0.0, 1.0);
        let mask = (p < 0.999).then(|| reveal_bounds(bounds, self.origin, p));
        window.with_content_mask(mask.map(|bounds| ContentMask { bounds }), |window| {
            self.child.prepaint(window, cx);
        });
        mask
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        mask: &mut Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask((*mask).map(|bounds| ContentMask { bounds }), |window| {
            self.child.paint(window, cx);
        });
    }
}

/// Wrap a popup surface so it grows out of `origin` and shrinks back to it.
pub fn origin_reveal<E: IntoElement + 'static>(
    child: E,
    origin: RevealOrigin,
    progress: f32,
) -> OriginReveal {
    OriginReveal {
        child: child.into_any_element(),
        origin,
        progress,
    }
}

fn apply_popover_pose<E: Styled>(
    element: E,
    direction: PopoverDirection,
    distance: f32,
    geometry: f32,
    opacity: f32,
) -> E {
    let remaining = distance * (1.0 - geometry);
    let element = match direction {
        PopoverDirection::Down => element.relative().top(px(-remaining)),
        PopoverDirection::Up => element.relative().top(px(remaining)),
        PopoverDirection::Right => element.relative().left(px(-remaining)),
        PopoverDirection::Left => element.relative().left(px(remaining)),
    };
    element.opacity(opacity.clamp(0.0, 1.0))
}

/// Apply a sampled pose for an anchored overlay. Pair with [`sample_presence`]
/// so opening and closing both continue from the current position.
pub fn popover_pose<E: Styled>(
    element: E,
    direction: PopoverDirection,
    distance: f32,
    sample: MotionSample,
) -> E {
    apply_popover_pose(element, direction, distance, sample.geometry, sample.opacity)
}

fn popover_enter_with<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    direction: PopoverDirection,
    distance: f32,
    spec: MotionSpec,
) -> AnimationElement<E> {
    element.relative().with_animation(
        id,
        Animation::new(std::time::Duration::from_millis(spec.enter_ms as u64)),
        move |el, t| {
            let geometry = motion::standard_curve(t);
            let opacity = motion::standard_curve(
                (t * spec.enter_ms as f32 / spec.opacity_ms.max(1) as f32).min(1.0),
            );
            apply_popover_pose(el, direction, distance, geometry, opacity)
        },
    )
}

/// Anchored menu / card entrance: 6px directional travel, geometry 360ms and
/// opacity settling around 170ms. Callers that own presence state should prefer
/// [`popover_pose`] with [`sample_presence`] so exits can reverse in place.
pub fn popover_enter<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    direction: PopoverDirection,
) -> AnimationElement<E> {
    popover_enter_with(element, id, direction, 6.0, motion::POPOVER)
}

/// Hover-triggered preview cards: 4px travel over 140ms with opacity complete
/// by 100ms and no overshoot.
pub fn hover_popover_enter<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    direction: PopoverDirection,
) -> AnimationElement<E> {
    popover_enter_with(element, id, direction, 4.0, motion::HOVER_CARD)
}

/// Sideways flyout / submenu entrance with an 8px travel along the opening axis.
pub fn submenu_enter<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    direction: PopoverDirection,
) -> AnimationElement<E> {
    popover_enter_with(element, id, direction, 8.0, motion::SUBMENU)
}

/// Sample a presence and request the next frame only while it is moving.
pub fn sample_presence(
    presence: &mut MotionPresence,
    open: bool,
    spec: MotionSpec,
    window: &mut Window,
) -> MotionSample {
    let sample = presence.sample(open, std::time::Instant::now(), spec);
    if sample.active {
        window.request_animation_frame();
    }
    sample
}

pub fn popover_panel<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    open: bool,
    presence: &std::cell::RefCell<MotionPresence>,
    card: E,
    origin: RevealAnchor,
    dismiss_top: Pixels,
    on_close: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    reduce_motion: bool,
    window: &mut Window,
) -> Option<AnyElement> {
    let mut presence = presence.borrow_mut();
    if !presence.should_render(open) {
        return None;
    }
    if reduce_motion {
        presence.snap(open);
    }
    let sample = sample_presence(&mut presence, open, motion::POPOVER_MENU, window);
    if !open && !sample.active {
        return None;
    }
    let travel = 5.0 * (1.0 - sample.geometry);
    let offset_y = match origin {
        RevealAnchor::TopLeft | RevealAnchor::TopRight => -travel,
        RevealAnchor::BottomLeft | RevealAnchor::BottomRight => travel,
    };
    let card = div()
        .absolute()
        .inset_0()
        .top(px(offset_y))
        .bottom(px(-offset_y))
        .opacity(sample.opacity.clamp(0.0, 1.0))
        .child(card)
        .into_any_element();
    Some(
        deferred(
            div()
                .id(id)
                .absolute()
                .inset_0()
                .when(open, |panel| {
                    panel.child(div().absolute().inset_0().top(dismiss_top)
                        .on_mouse_down(MouseButton::Left, on_close))
                })
                .child(card),
        )
        .with_priority(10)
        .into_any_element(),
    )
}

/// Animated height-clip progress for collapsible tree/group sections.
#[derive(Clone, Copy, Debug)]
pub struct FoldClip {
    pub from: f32,
    pub opening: bool,
    pub started: std::time::Instant,
}

impl FoldClip {
    pub fn sample(&self, now: std::time::Instant) -> (f32, bool) {
        let target = if self.opening { 1.0 } else { 0.0 };
        let duration_ms = if self.opening {
            motion::DISCLOSURE.enter_ms as f32
        } else {
            motion::DISCLOSURE.exit_ms as f32
        };
        let t = (now.saturating_duration_since(self.started).as_secs_f32() * 1000.0
            / duration_ms)
            .clamp(0.0, 1.0);
        (
            self.from + (target - self.from) * motion::ease_out_cubic(t),
            t < 1.0,
        )
    }
}

/// `ChevronRight` rotated from 0° closed to 90° open by the height tween.
pub fn fold_chevron(progress: f32, size: Pixels, color: impl Into<Hsla>) -> Icon {
    icon(IconName::ChevronRight)
        .w(size)
        .h(size)
        .text_color(color.into())
        .rotate(gpui::radians(progress.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2))
}

/// Side from which a docked horizontal drawer slides in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawerSide {
    #[allow(dead_code)]
    Left,
    Right,
}

/// Sample normalized `[0.0, 1.0]` progress for a horizontal docked drawer.
pub fn sample_drawer(
    id: impl Into<ElementId>,
    open: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    gpui_kit::base::transition_with_status(
        id.into(),
        if open { 1.0_f32 } else { 0.0_f32 },
        gpui_kit::base::Transition::new(std::time::Duration::from_millis(
            if open {
                motion::DRAWER.enter_ms as u64
            } else {
                motion::DRAWER.exit_ms as u64
            },
        ))
        .ease(|t| t),
        window,
        cx,
    )
    .value
    .clamp(0.0, 1.0)
}

/// Render a docked horizontal drawer with width clipping, edge slide and subtle fade.
///
/// While closing (`!open`), pointer clicks are absorbed so exiting controls cannot
/// be triggered mid-transition. Callers can attach a `resize_handle` onto the
/// returned `Div` when `open && progress >= 0.999`.
pub fn horizontal_drawer(
    side: DrawerSide,
    open: bool,
    progress: f32,
    target_width: f32,
    panel: impl IntoElement,
) -> Div {
    let progress = progress.clamp(0.0, 1.0);
    let geometry = motion::resize_curve(progress);
    let opacity = motion::standard_curve(
        (progress * motion::DRAWER.enter_ms as f32 / motion::DRAWER.opacity_ms as f32).min(1.0),
    );
    let offset = match side {
        DrawerSide::Left => -target_width * (1.0 - geometry),
        DrawerSide::Right => target_width * (1.0 - geometry),
    };
    div()
        .relative()
        .w(px(target_width * geometry))
        .h_full()
        .flex_shrink_0()
        .when(geometry < 0.999, |d| d.overflow_hidden())
        .child(
            div()
                .relative()
                .w(px(target_width))
                .h_full()
                .left(px(offset))
                .opacity(opacity)
                .child(panel),
        )
        .when(!open, |d| {
            d.child(div().absolute().inset_0().block_mouse_except_scroll())
        })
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

/// Shared modal backdrop + rising card animation shell for custom dialogs.
///
/// Returns a `Stateful<Div>` backdrop with `.occlude()` so callers can attach
/// backdrop click/scroll handlers while sharing the 140ms scrim fade and 180ms
/// card rise motion.
pub fn modal_shell<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    card: E,
) -> Stateful<Div> {
    let base_id = id.into();
    let card_id = ElementId::NamedChild(base_id.clone().into(), "card".into());
    let animated_card = card.relative().with_animation(
        card_id,
        Animation::new(std::time::Duration::from_millis(motion::MODAL.enter_ms as u64)),
        |card, t| {
            let geometry = motion::standard_curve(t);
            let opacity = motion::standard_curve(
                (t * motion::MODAL.enter_ms as f32 / motion::MODAL.opacity_ms as f32).min(1.0),
            );
            card.top(px(8.0 * (1.0 - geometry))).opacity(opacity)
        },
    );
    modal_presence_shell(
        base_id,
        animated_card,
        true,
        MotionSample {
            raw: 1.0,
            geometry: 1.0,
            opacity: 1.0,
            active: false,
        },
    )
}

/// Presence-aware modal shell for callers that retain the dialog during exit.
/// The caller keeps the dialog mounted while `should_render(open)` is true and
/// samples its [`MotionPresence`] with [`sample_presence`].
pub fn modal_presence_shell<E: IntoElement + 'static>(
    id: impl Into<ElementId>,
    card: E,
    open: bool,
    sample: MotionSample,
) -> Stateful<Div> {
    let palette = crate::theme::palette();
    let base_id = id.into();
    let scrim = if palette.is_dark() {
        rgba(0x07090db8)
    } else {
        rgba(0x16161640)
    };
    let animated_scrim = div().absolute().inset_0().bg(scrim).opacity(sample.opacity);
    let animated_card = div()
        .relative()
        .w_full()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .top(px(8.0 * (1.0 - sample.geometry)))
        .opacity(sample.opacity)
        .child(card);
    div()
        .id(base_id)
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        // Keep hover / clicks from leaking to the UI behind the dialog.
        .occlude()
        .child(animated_scrim)
        .child(animated_card)
        .when(!open, |d| d.child(div().absolute().inset_0().block_mouse_except_scroll()))
}

fn modal_card(
    title: impl IntoElement,
    description: Option<String>,
    actions: impl IntoElement,
) -> Div {
    let palette = crate::theme::palette();
    // Dialog radius 20 with `SPACING.inset` (12) padding keeps the concentric
    // rule for inner controls: 20 - 12 = 8 (`RADIUS.control`).
    div()
        .w(px(420.))
        .p(SPACING.inset)
        .rounded(RADIUS.dialog)
        .border_1()
        .border_color(palette.card_border())
        .bg(palette.elevated_surface())
        .shadow(palette.modal_shadow())
        .flex()
        .flex_col()
        .gap(SPACING.group_tight)
        .child(div().font_semibold().text_color(gpui_kit::rgb(palette.text)).child(title))
        .when_some(description.filter(|d| !d.is_empty()), |card, desc| {
            card.child(div().text_color(gpui_kit::rgb(palette.muted)).child(desc))
        })
        .child(actions)
}

pub fn modal_overlay(
    title: impl IntoElement,
    description: Option<String>,
    actions: impl IntoElement,
) -> impl IntoElement {
    modal_shell("modal-backdrop", modal_card(title, description, actions))
}

pub fn modal_overlay_pose(
    title: impl IntoElement,
    description: Option<String>,
    actions: impl IntoElement,
    open: bool,
    sample: MotionSample,
) -> Stateful<Div> {
    modal_presence_shell(
        "modal-backdrop",
        modal_card(title, description, actions),
        open,
        sample,
    )
}

