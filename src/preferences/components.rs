//! Reusable T3Code-inspired settings primitives with relative typography scaling and corner-safe cards.

use crate::i18n::preferences as p;
use crate::theme::{Palette, color as rgb};
use folio_ui::{DropdownSearch, SPACING};
use gpui_kit::{
    assets::IconName,
    base::{
        Slider as BaseSlider, SliderIndicator, SliderThumb, SliderTrack, StyledExt,
        slider::SliderState,
    },
    component::{
        Sizable, Size,
        select::{SelectDelegate, SelectItem, SelectState},
    },
    prelude::FluentBuilder,
    *,
};

/// Relative typography scale derived from the active `interface_font_size`.
/// Eliminates undersized hardcoded labels and keeps labels balanced with controls.
#[derive(Clone, Copy)]
pub(super) struct TypeScale {
    pub base: Pixels,
    pub section: Pixels,
    pub control: Pixels,
    pub sub: Pixels,
    pub group: Pixels,
}

impl TypeScale {
    pub(super) fn from_ui(interface_font_size: u8) -> Self {
        let ui = f32::from(interface_font_size).clamp(12., 20.);
        Self {
            base: px(ui),
            section: px(ui + 2.0),
            control: px((ui - 1.0).max(11.5)),
            sub: px((ui - 2.0).max(11.0)),
            group: px((ui - 2.5).max(10.5)),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum BadgeTone {
    Success,
    Warning,
    Accent,
}

/// Top-level section wrapper: header (title + optional action + optional description) over a grouped card.
pub(super) fn settings_section(
    title: impl Into<SharedString>,
    description: Option<&'static str>,
    header_action: Option<AnyElement>,
    card: AnyElement,
    palette: Palette,
    scale: TypeScale,
) -> Div {
    let title: SharedString = title.into();
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(SPACING.stack)
        .child(
            div()
                .px(SPACING.inline_tight)
                .flex()
                .flex_col()
                .gap(SPACING.inline_tight)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.stack)
                        .min_h(px(26.))
                        .child(
                            div()
                                .text_size(scale.section)
                                .font_semibold()
                                .text_color(rgb(palette.text))
                                .child(title),
                        )
                        .children(header_action),
                )
                .when_some(description, |header, desc| {
                    header.child(
                        div()
                            .text_size(scale.sub)
                            .line_height(px(f32::from(scale.sub) * 1.45))
                            .text_color(rgb(palette.muted))
                            .child(desc),
                    )
                }),
        )
        .child(card)
}

/// Rounded surface card containing stacked rows separated by subtle hairline dividers.
/// First and last rows receive matching inner radii so row highlights never bleed past the card border.
pub(super) fn settings_group(rows: Vec<AnyElement>, palette: Palette) -> AnyElement {
    let divider_color = palette.divider();
    let total = rows.len();
    let mut card = div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(12.))
        .border_1()
        .border_color(palette.card_border())
        .bg(palette.settings_card_bg());

    for (idx, row) in rows.into_iter().enumerate() {
        let is_first = idx == 0;
        let is_last = idx + 1 == total;
        card = card.child(
            div()
                .w_full()
                .when(!is_first, |el| el.border_t_1().border_color(divider_color))
                .when(is_first, |el| el.rounded_t(px(11.)))
                .when(is_last, |el| el.rounded_b(px(11.)))
                .child(row),
        );
    }

    card.into_any_element()
}

/// Standard settings row: left label + optional reset icon + optional description, right control,
/// and optional full-width nested body (previews, sliders, multiline inputs).
pub(super) struct RowSpec {
    pub title: SharedString,
    pub description: Option<SharedString>,
    pub reset: Option<AnyElement>,
    pub control: Option<AnyElement>,
    pub body: Option<AnyElement>,
    pub highlighted: bool,
}

impl RowSpec {
    pub(super) fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            description: None,
            reset: None,
            control: None,
            body: None,
            highlighted: false,
        }
    }

    pub(super) fn desc(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub(super) fn reset(mut self, reset: Option<AnyElement>) -> Self {
        self.reset = reset;
        self
    }

    pub(super) fn control(mut self, control: impl IntoElement) -> Self {
        self.control = Some(control.into_any_element());
        self
    }

    pub(super) fn body(mut self, body: impl IntoElement) -> Self {
        self.body = Some(body.into_any_element());
        self
    }

    pub(super) fn highlighted(mut self, highlighted: bool) -> Self {
        self.highlighted = highlighted;
        self
    }

    pub(super) fn render(self, palette: Palette, scale: TypeScale) -> AnyElement {
        let has_body = self.body.is_some();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .px(SPACING.inset_surface)
            .py(SPACING.inset_surface)
            .when(self.highlighted, |el| {
                el.rounded(px(10.))
                    .bg(palette.accent_alpha(if palette.is_dark() { 0.16 } else { 0.09 }))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.group)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .min_h(px(22.))
                                    .child(
                                        div()
                                            .text_size(scale.base)
                                            .font_medium()
                                            .text_color(rgb(palette.text))
                                            .child(self.title),
                                    )
                                    .children(self.reset),
                            )
                            .when_some(self.description, |col, desc| {
                                col.child(
                                    div()
                                        .text_size(scale.sub)
                                        .line_height(px(f32::from(scale.sub) * 1.45))
                                        .text_color(rgb(palette.muted))
                                        .child(desc),
                                )
                            }),
                    )
                    .when_some(self.control, |row, ctrl| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(ctrl),
                        )
                    }),
            )
            .when(has_body, |col| col.children(self.body))
            .into_any_element()
    }
}

/// Collapsible "Advanced" footer inside a SettingsGroup card, matching T3Code's `AdvancedSettings`.
pub(super) fn advanced_fold<V: 'static>(
    id: &'static str,
    expanded: bool,
    rows: Vec<AnyElement>,
    palette: Palette,
    scale: TypeScale,
    window: &mut Window,
    cx: &mut Context<V>,
    on_toggle: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> AnyElement {
    let divider_color = palette.divider();
    let chevron = crate::ui::fold_chevron(
        SharedString::from(format!("{id}-chevron")),
        expanded,
        px(13.),
        rgb(palette.muted),
        window,
        cx,
    );
    let progress = crate::ui::sample_disclosure(
        SharedString::from(format!("{id}-disclosure")),
        expanded,
        window,
        cx,
    );
    let body = (expanded || progress > 0.001).then(|| {
        let mut stack = div().flex().flex_col();
        for row in rows {
            stack = stack.child(
                div()
                    .border_t_1()
                    .border_color(divider_color)
                    .child(row),
            );
        }
        crate::ui::disclosure_body(
            SharedString::from(format!("{id}-body")),
            expanded,
            progress,
            stack,
            window,
            cx,
        )
    });

    div()
        .flex()
        .flex_col()
        .child(
            div()
                .id(id)
                .min_h(px(40.))
                .px(SPACING.inset_surface)
                .when(!expanded, |el| el.rounded_b(px(11.)))
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .cursor_pointer()
                .text_size(scale.base)
                .font_medium()
                .text_color(rgb(palette.muted))
                .hover(|s| s.text_color(rgb(palette.text)).bg(palette.paper_hover()))
                .child(chevron)
                .child(p::ADVANCED_SECTION.get())
                .on_click(cx.listener(move |view, _, _, cx| on_toggle(view, cx))),
        )
        .children(body)
        .into_any_element()
}

/// Compact pill switch replacing legacy text toggle buttons.
pub(super) fn toggle_switch(id: impl Into<ElementId>, checked: bool, palette: Palette) -> Stateful<Div> {
    let track_bg = if checked {
        rgb(palette.accent)
    } else if palette.is_dark() {
        rgb(palette.pressed)
    } else {
        rgb(palette.border)
    };
    let thumb_bg = if checked {
        rgb(palette.on_accent)
    } else {
        rgb(palette.surface)
    };
    div()
        .id(id)
        .w(px(38.))
        .h(px(22.))
        .p(px(2.))
        .rounded_full()
        .bg(track_bg)
        .flex()
        .items_center()
        .when(checked, |track| track.justify_end())
        .when(!checked, |track| track.justify_start())
        .cursor_pointer()
        .hover(|s| s.opacity(if checked { 0.92 } else { 0.88 }))
        .child(
            div()
                .w(px(18.))
                .h(px(18.))
                .rounded_full()
                .bg(thumb_bg)
                .shadow_xs(),
        )
}

/// Compact segmented control for 2-3 exclusive options (replaces RadioGroup).
pub(super) fn segmented_control<T: Copy + PartialEq + 'static, V: 'static>(
    id_prefix: &'static str,
    options: &[(T, &'static str)],
    selected: T,
    palette: Palette,
    scale: TypeScale,
    cx: &mut Context<V>,
    on_select: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + Copy + 'static,
) -> AnyElement {
    let track_bg = if palette.is_dark() {
        rgb(palette.background)
    } else {
        palette.paper_header()
    };
    div()
        .h(px(34.))
        .flex()
        .items_center()
        .gap(SPACING.inline_tight)
        .p(SPACING.inline_tight)
        .rounded(px(9.))
        .bg(track_bg)
        .border_1()
        .border_color(palette.subtle_border())
        .children(options.iter().enumerate().map(|(idx, &(value, label))| {
            let active = value == selected;
            div()
                .id(SharedString::from(format!("{id_prefix}-{idx}")))
                .h_full()
                .px(SPACING.inset)
                .rounded(px(6.))
                .border_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(scale.control)
                .cursor_pointer()
                .when(active, |btn| {
                    btn.bg(rgb(palette.selection))
                        .border_color(palette.card_border())
                        .text_color(rgb(palette.text))
                        .font_medium()
                })
                .when(!active, |btn| {
                    btn.border_color(transparent_black())
                        .text_color(rgb(palette.muted))
                        .hover(|s| s.text_color(rgb(palette.text)))
                })
                .child(label)
                .on_click(cx.listener(move |view, _, window, cx| {
                    if !active {
                        on_select(view, value, window, cx);
                    }
                }))
        }))
        .into_any_element()
}

/// Precision numeric stepper `[ − | 14 px | + ]` replacing cramped short sliders for discrete values.
pub(super) fn stepper<V: 'static>(
    id_prefix: &'static str,
    value_label: impl Into<SharedString>,
    can_dec: bool,
    can_inc: bool,
    palette: Palette,
    scale: TypeScale,
    cx: &mut Context<V>,
    on_dec: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_inc: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> AnyElement {
    let divider = palette.divider();
    let label: SharedString = value_label.into();
    div()
        .h(px(34.))
        .rounded(px(8.))
        .border_1()
        .border_color(palette.card_border())
        .bg(palette.settings_card_bg())
        .flex()
        .items_center()
        .child(
            div()
                .id(SharedString::from(format!("{id_prefix}-dec")))
                .w(px(28.))
                .h_full()
                .rounded_l(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .when(can_dec, |btn| {
                    btn.cursor_pointer()
                        .text_color(rgb(palette.text))
                        .hover(|s| s.bg(rgb(palette.hover)))
                        .active(|s| s.bg(rgb(palette.pressed)))
                        .on_click(cx.listener(move |view, _, window, cx| on_dec(view, window, cx)))
                })
                .when(!can_dec, |btn| {
                    btn.text_color(rgb(palette.muted)).opacity(0.38)
                })
                .child(crate::ui::icon(IconName::Minus).size(px(12.))),
        )
        .child(
            div()
                .min_w(px(58.))
                .h_full()
                .px(SPACING.inset_compact)
                .border_l_1()
                .border_r_1()
                .border_color(divider)
                .flex()
                .items_center()
                .justify_center()
                .text_size(scale.control)
                .font_medium()
                .text_color(rgb(palette.text))
                .child(label),
        )
        .child(
            div()
                .id(SharedString::from(format!("{id_prefix}-inc")))
                .w(px(28.))
                .h_full()
                .rounded_r(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .when(can_inc, |btn| {
                    btn.cursor_pointer()
                        .text_color(rgb(palette.text))
                        .hover(|s| s.bg(rgb(palette.hover)))
                        .active(|s| s.bg(rgb(palette.pressed)))
                        .on_click(cx.listener(move |view, _, window, cx| on_inc(view, window, cx)))
                })
                .when(!can_inc, |btn| {
                    btn.text_color(rgb(palette.muted)).opacity(0.38)
                })
                .child(crate::ui::icon(IconName::Plus).size(px(12.))),
        )
        .into_any_element()
}

/// Unified T3Code-style select dropdown: trigger and popup items both use `scale.base`.
pub(super) fn settings_select<D>(
    state: &Entity<SelectState<D>>,
    palette: Palette,
    scale: TypeScale,
) -> DropdownSearch<D>
where
    D: SelectDelegate + 'static,
    <D::Item as SelectItem>::Value: PartialEq + Clone,
{
    DropdownSearch::new(state)
        .with_size(Size::Large)
        .w_full()
        .h(px(34.))
        .px(SPACING.inset)
        .py(SPACING.none)
        .rounded(px(8.))
        .bg(palette.settings_card_bg())
        .border_color(palette.card_border())
        .text_size(scale.control)
}

/// Crisp T3Code-style continuous slider: 6px track, theme accent fill, 16px outlined thumb.
pub(super) fn settings_slider(
    state: &Entity<SliderState>,
    palette: Palette,
    cx: &App,
) -> AnyElement {
    let pct = state.read(cx).percentage().end.clamp(0., 1.);
    let track_bg = if palette.is_dark() {
        rgb(palette.pressed)
    } else {
        rgb(palette.border)
    };
    let fill_color = rgb(palette.accent);
    let thumb_bg = rgb(palette.surface);

    BaseSlider::new(state)
        .axis(Axis::Horizontal)
        .flex()
        .flex_1()
        .w_full()
        .items_center()
        .justify_center()
        .child(
            SliderTrack::new(state)
                .axis(Axis::Horizontal)
                .flex()
                .items_center()
                .h(px(24.))
                .w_full()
                .flex_shrink_0()
                .cursor_pointer()
                .child(
                    SliderIndicator::new(state)
                        .relative()
                        .w_full()
                        .h(px(6.))
                        .rounded_full()
                        .bg(track_bg)
                        .child(
                            div()
                                .absolute()
                                .h_full()
                                .left(relative(0.))
                                .right(relative(1. - pct))
                                .rounded_full()
                                .bg(fill_color),
                        )
                        .child(
                            SliderThumb::new(state)
                                .axis(Axis::Horizontal)
                                .start(false)
                                .absolute()
                                .top(px(-5.))
                                .left(relative(pct))
                                .ml(px(-8.))
                                .w(px(16.))
                                .h(px(16.))
                                .rounded_full()
                                .bg(thumb_bg)
                                .border_2()
                                .border_color(fill_color)
                                .shadow_xs()
                                .cursor_pointer(),
                        ),
                ),
        )
        .into_any_element()
}

/// Soft borderless tabular value badge paired with continuous sliders (T3Code style).
pub(super) fn value_pill(value: impl Into<SharedString>, palette: Palette, scale: TypeScale) -> Div {
    div()
        .min_w(px(62.))
        .h(px(30.))
        .px(SPACING.inset)
        .rounded(px(7.))
        .bg(rgb(palette.selection))
        .flex()
        .items_center()
        .justify_center()
        .text_size(scale.control)
        .font_medium()
        .text_color(rgb(palette.text))
        .child(value.into())
}

/// Semantic pill badge derived entirely from the active palette.
pub(super) fn status_badge(
    label: impl Into<SharedString>,
    tone: BadgeTone,
    palette: Palette,
    scale: TypeScale,
) -> Div {
    let (bg, border, fg) = match tone {
        BadgeTone::Success => palette.success_badge(),
        BadgeTone::Warning => palette.warning_badge(),
        BadgeTone::Accent => palette.accent_badge(),
    };
    div()
        .flex_shrink_0()
        .px(SPACING.inset_compact)
        .py(SPACING.inline_tight)
        .rounded_full()
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(scale.sub)
        .font_medium()
        .text_color(fg)
        .child(label.into())
}

/// Tiny inline reset-to-default icon button displayed beside modified setting titles.
pub(super) fn reset_icon_btn(id: impl Into<ElementId>, palette: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(22.))
        .h(px(22.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(rgb(palette.muted))
        .hover(|s| s.bg(rgb(palette.hover)).text_color(rgb(palette.text)))
        .active(|s| s.bg(rgb(palette.pressed)))
        .child(crate::ui::icon(IconName::RotateCcw).size(px(12.5)))
}

/// Modern keyboard keycap badge (e.g. `/` hint or shortcut keycap).
pub(super) fn kbd_cap(label: impl Into<SharedString>, palette: Palette, scale: TypeScale) -> Div {
    div()
        .px(SPACING.inset_compact)
        .py(SPACING.inline_tight)
        .min_w(px(24.))
        .rounded(px(5.))
        .border_1()
        .border_color(palette.card_border())
        .bg(palette.paper_header())
        .text_center()
        .text_size(scale.control)
        .font_medium()
        .text_color(rgb(palette.text))
        .child(label.into())
}

/// Secondary compact button for settings actions (Choose image, Edit colors, etc.).
pub(super) fn action_btn(id: impl Into<ElementId>, label: &'static str, scale: TypeScale) -> Stateful<Div> {
    crate::ui::button_secondary(id, label)
        .px(SPACING.inset)
        .h(px(34.))
        .text_size(scale.control)
}
