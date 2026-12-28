//! Shared floating document find/replace bar used across Markdown (WYSIWYG and source),
//! code editors, and the PDF viewer.

use std::{rc::Rc, time::Duration};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, BoxShadow, ClickEvent, ElementId, Focusable as _,
    FontWeight, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    ParentElement as _, Pixels, RenderOnce, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled, Window, div, hsla, px,
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        input::{Escape, IndentInline, Input, InputState, OutdentInline},
    },
    prelude::FluentBuilder as _,
};

use crate::{
    FolioTooltipExt as _, RADIUS, SPACING, disclosure_body, motion, sample_disclosure,
};

const INPUT_WIDTH: Pixels = px(230.);
const INPUT_HEIGHT: Pixels = px(26.);
const INNER_INPUT_HEIGHT: Pixels = px(22.);
const TOGGLE_SIZE: Pixels = px(20.);
const NAV_SIZE: Pixels = px(20.);
const REPLACE_ACTION_SIZE: Pixels = px(22.);
const ICON_SIZE: Pixels = px(14.);

#[derive(Clone, Copy, Debug)]
pub struct FindBarColors {
    pub surface: Hsla,
    pub card_border: Hsla,
    pub input_bg: Hsla,
    pub input_border: Hsla,
    pub divider: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub accent: Hsla,
    pub danger: Hsla,
    pub is_dark: bool,
}

impl FindBarColors {
    fn active_bg(self) -> Hsla {
        self.accent.opacity(if self.is_dark { 0.22 } else { 0.14 })
    }
}

pub struct FindBarToggle {
    id: ElementId,
    icon: IconName,
    active: bool,
    tooltip: SharedString,
    on_click: Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
}

impl FindBarToggle {
    pub fn new(
        id: impl Into<ElementId>,
        icon: IconName,
        active: bool,
        tooltip: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            active,
            tooltip: tooltip.into(),
            on_click: Box::new(on_click),
        }
    }
}

pub struct FindBarReplace {
    pub open: bool,
    pub disclosure_id: ElementId,
    pub toggle_id: ElementId,
    pub toggle_tooltip: SharedString,
    pub on_toggle: Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub input: gpui::Entity<InputState>,
    pub replace_one_id: ElementId,
    pub replace_one_tooltip: SharedString,
    pub on_replace_one: Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub replace_all_id: ElementId,
    pub replace_all_tooltip: SharedString,
    pub on_replace_all: Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
}

/// Floating find (and optional replace) bar styled after Folio's Markdown WYSIWYG find card.
#[derive(IntoElement)]
pub struct FindBar {
    id: ElementId,
    tooltip_group: &'static str,
    colors: FindBarColors,
    search_input: gpui::Entity<InputState>,
    toggles: Vec<FindBarToggle>,
    invalid: bool,
    has_matches: bool,
    status: Option<SharedString>,
    prev_id: ElementId,
    prev_tooltip: SharedString,
    on_prev: Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    next_id: ElementId,
    next_tooltip: SharedString,
    on_next: Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    close_id: ElementId,
    close_tooltip: SharedString,
    on_close: Rc<dyn Fn(&mut Window, &mut App)>,
    replace: Option<FindBarReplace>,
    enter_animation_id: Option<ElementId>,
}

impl FindBar {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: impl Into<ElementId>,
        tooltip_group: &'static str,
        colors: FindBarColors,
        search_input: gpui::Entity<InputState>,
        prev_id: impl Into<ElementId>,
        prev_tooltip: impl Into<SharedString>,
        on_prev: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        next_id: impl Into<ElementId>,
        next_tooltip: impl Into<SharedString>,
        on_next: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        close_id: impl Into<ElementId>,
        close_tooltip: impl Into<SharedString>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            tooltip_group,
            colors,
            search_input,
            toggles: Vec::new(),
            invalid: false,
            has_matches: true,
            status: None,
            prev_id: prev_id.into(),
            prev_tooltip: prev_tooltip.into(),
            on_prev: Box::new(on_prev),
            next_id: next_id.into(),
            next_tooltip: next_tooltip.into(),
            on_next: Box::new(on_next),
            close_id: close_id.into(),
            close_tooltip: close_tooltip.into(),
            on_close: Rc::new(on_close),
            replace: None,
            enter_animation_id: None,
        }
    }

    pub fn toggle(mut self, toggle: FindBarToggle) -> Self {
        self.toggles.push(toggle);
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub fn has_matches(mut self, has_matches: bool) -> Self {
        self.has_matches = has_matches;
        self
    }

    pub fn status(mut self, status: Option<impl Into<SharedString>>) -> Self {
        self.status = status.map(Into::into);
        self
    }

    pub fn replace(mut self, replace: Option<FindBarReplace>) -> Self {
        self.replace = replace;
        self
    }

    pub fn animate_enter(mut self, id: impl Into<ElementId>) -> Self {
        self.enter_animation_id = Some(id.into());
        self
    }
}

fn inset_press() -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(1.), hsla(0., 0., 0., 0.10))
            .blur_radius(px(2.))
            .inset(),
    ]
}

fn icon_button(
    id: ElementId,
    icon: IconName,
    box_size: Pixels,
    colors: FindBarColors,
    active: bool,
    disabled: bool,
    tooltip_group: &'static str,
    tooltip: SharedString,
    on_click: Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
) -> Stateful<gpui::Div> {
    let active_bg = colors.active_bg();
    let el = div()
        .id(id)
        .size(box_size)
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(RADIUS.chip)
        .text_color(if active { colors.accent } else { colors.muted })
        .when(active, |s| s.bg(active_bg))
        .child(Icon::new(icon).w(ICON_SIZE).h(ICON_SIZE));

    if disabled {
        el.opacity(0.38)
            .cursor_default()
            .folio_tooltip(tooltip_group, tooltip)
    } else {
        el.cursor_pointer()
            .hover(move |s| {
                s.bg(if active { active_bg } else { colors.hover })
                    .text_color(if active { colors.accent } else { colors.text })
            })
            .active(move |s| {
                s.bg(colors.pressed)
                    .text_color(if active { colors.accent } else { colors.text })
                    .shadow(inset_press())
            })
            .folio_tooltip(tooltip_group, tooltip)
            .on_click(move |ev, window, cx| on_click(ev, window, cx))
    }
}

fn cycle_input_focus(
    search_input: &gpui::Entity<InputState>,
    replace_input: &gpui::Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
) {
    let search_focus = search_input.read(cx).focus_handle(cx);
    let target = if search_focus.is_focused(window) {
        replace_input.read(cx).focus_handle(cx)
    } else {
        search_focus
    };
    target.focus(window, cx);
}

impl RenderOnce for FindBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = self.colors;
        let tooltip_group = self.tooltip_group;
        let has_matches = self.has_matches;
        let invalid = self.invalid;

        let search_input_for_tab = self.search_input.clone();
        let replace_input_for_tab = self
            .replace
            .as_ref()
            .filter(|r| r.open)
            .map(|r| r.input.clone());

        let close_for_action = self.on_close.clone();
        let close_for_key = self.on_close.clone();
        let close_for_btn = self.on_close.clone();

        let search_box = div()
            .w(INPUT_WIDTH)
            .h(INPUT_HEIGHT)
            .px(SPACING.inset_compact)
            .rounded(RADIUS.chip)
            .bg(colors.input_bg)
            .border_1()
            .border_color(if invalid {
                colors.danger
            } else {
                colors.input_border
            })
            .flex()
            .items_center()
            .gap(SPACING.inline_tight)
            .child(
                Input::new(&self.search_input)
                    .appearance(false)
                    .bordered(false)
                    .xsmall()
                    .h(INNER_INPUT_HEIGHT)
                    .text_size(px(12.))
                    .flex_1()
                    .min_w_0(),
            )
            .children(self.toggles.into_iter().map(|toggle| {
                icon_button(
                    toggle.id,
                    toggle.icon,
                    TOGGLE_SIZE,
                    colors,
                    toggle.active,
                    false,
                    tooltip_group,
                    toggle.tooltip,
                    toggle.on_click,
                )
            }));

        let mut replace_disclosure = None;
        let mut replace_toggle_btn = None;
        if let Some(replace) = self.replace {
            let sample = sample_disclosure(
                ElementId::NamedChild(replace.disclosure_id.clone().into(), "fold".into()),
                replace.open,
                window,
                cx,
            );
            let rendered = replace.open || sample.open > 0.001;
            replace_toggle_btn = Some(icon_button(
                replace.toggle_id,
                IconName::Replace,
                REPLACE_ACTION_SIZE,
                colors,
                replace.open,
                false,
                tooltip_group,
                replace.toggle_tooltip,
                replace.on_toggle,
            ));
            if rendered {
                let replace_row = div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .child(
                        div()
                            .w(INPUT_WIDTH)
                            .h(INPUT_HEIGHT)
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .bg(colors.input_bg)
                            .border_1()
                            .border_color(colors.input_border)
                            .flex()
                            .items_center()
                            .child(
                                Input::new(&replace.input)
                                    .appearance(false)
                                    .bordered(false)
                                    .xsmall()
                                    .h(INNER_INPUT_HEIGHT)
                                    .text_size(px(12.))
                                    .flex_1()
                                    .min_w_0(),
                            ),
                    )
                    .child(icon_button(
                        replace.replace_one_id,
                        IconName::Replace,
                        REPLACE_ACTION_SIZE,
                        colors,
                        false,
                        !has_matches,
                        tooltip_group,
                        replace.replace_one_tooltip,
                        replace.on_replace_one,
                    ))
                    .child(icon_button(
                        replace.replace_all_id,
                        IconName::ReplaceAll,
                        REPLACE_ACTION_SIZE,
                        colors,
                        false,
                        !has_matches,
                        tooltip_group,
                        replace.replace_all_tooltip,
                        replace.on_replace_all,
                    ));
                replace_disclosure = Some(disclosure_body(
                    ElementId::NamedChild(replace.disclosure_id.into(), "body".into()),
                    replace.open,
                    sample,
                    replace_row,
                    window,
                    cx,
                ));
            }
        }

        let card = div()
            .id(self.id)
            .occlude()
            .font_family(cx.theme().font_family.clone())
            .font_weight(FontWeight::NORMAL)
            .px(SPACING.inset_compact)
            .py(SPACING.stack_tight)
            .rounded(RADIUS.card)
            .bg(colors.surface)
            .border_1()
            .border_color(colors.card_border)
            .shadow_md()
            .flex()
            .flex_col()
            .gap(SPACING.inline)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_action(move |_: &Escape, window, cx| {
                close_for_action(window, cx);
                cx.stop_propagation();
            })
            .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    close_for_key(window, cx);
                    cx.stop_propagation();
                }
            })
            .when_some(replace_input_for_tab, move |card, replace_input| {
                let search_prev = search_input_for_tab.clone();
                let replace_prev = replace_input.clone();
                card.on_action(move |_: &IndentInline, window, cx| {
                    cycle_input_focus(&search_input_for_tab, &replace_input, window, cx);
                    cx.stop_propagation();
                })
                .on_action(move |_: &OutdentInline, window, cx| {
                    cycle_input_focus(&search_prev, &replace_prev, window, cx);
                    cx.stop_propagation();
                })
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .child(search_box)
                    .children(replace_toggle_btn)
                    .child(
                        div()
                            .w(px(1.))
                            .h(px(14.))
                            .mx(SPACING.inline_tight)
                            .bg(colors.divider),
                    )
                    .child(icon_button(
                        self.prev_id,
                        IconName::ChevronLeft,
                        NAV_SIZE,
                        colors,
                        false,
                        !has_matches,
                        tooltip_group,
                        self.prev_tooltip,
                        self.on_prev,
                    ))
                    .child(icon_button(
                        self.next_id,
                        IconName::ChevronRight,
                        NAV_SIZE,
                        colors,
                        false,
                        !has_matches,
                        tooltip_group,
                        self.next_tooltip,
                        self.on_next,
                    ))
                    .when_some(self.status, |row, label| {
                        row.child(
                            div()
                                .px(SPACING.inline_tight)
                                .text_size(px(11.))
                                .text_color(if invalid { colors.danger } else { colors.muted })
                                .flex_shrink_0()
                                .child(label),
                        )
                    })
                    .child(icon_button(
                        self.close_id,
                        IconName::Close,
                        NAV_SIZE,
                        colors,
                        false,
                        false,
                        tooltip_group,
                        self.close_tooltip,
                        Box::new(move |_, window, cx| close_for_btn(window, cx)),
                    )),
            )
            .children(replace_disclosure);

        if let Some(anim_id) = self.enter_animation_id {
            if cx.reduce_motion() {
                card.into_any_element()
            } else {
                let spec = motion::POPOVER;
                card.with_animation(
                    anim_id,
                    Animation::new(Duration::from_millis(spec.enter_ms as u64)),
                    move |el, t| {
                        let geometry = motion::standard_curve(t);
                        let opacity = motion::standard_curve(
                            (t * spec.enter_ms as f32 / spec.opacity_ms.max(1) as f32).min(1.0),
                        );
                        el.mt(px(-6.0 * (1.0 - geometry))).opacity(opacity)
                    },
                )
                .into_any_element()
            }
        } else {
            card.into_any_element()
        }
    }
}

/// Helper to build a floating overlay container pinned to the top-right corner of a document pane.
pub fn floating_find_bar(bar: FindBar) -> AnyElement {
    div()
        .absolute()
        .top_2p5()
        .right(px(16.))
        .child(bar)
        .into_any_element()
}
