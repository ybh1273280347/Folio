//! Reusable T3Code-inspired settings primitives (sections, grouped cards, rows, switches, segmented controls).

use crate::i18n::preferences as p;
use crate::theme::{Palette, color as rgb};
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    prelude::FluentBuilder,
    *,
};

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
) -> Div {
    let title: SharedString = title.into();
    div()
        .flex()
        .flex_col()
        .gap_2p5()
        .child(
            div()
                .px_1()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .min_h(px(26.))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_semibold()
                                .text_color(rgb(palette.text))
                                .child(title),
                        )
                        .children(header_action),
                )
                .when_some(description, |header, desc| {
                    header.child(
                        div()
                            .text_xs()
                            .line_height(px(17.))
                            .text_color(rgb(palette.muted))
                            .child(desc),
                    )
                }),
        )
        .child(card)
}

/// Rounded surface card containing stacked rows separated by subtle hairline dividers.
pub(super) fn settings_group(rows: Vec<AnyElement>, palette: Palette) -> AnyElement {
    let divider_color = palette.divider();
    let mut card = div()
        .flex()
        .flex_col()
        .rounded(px(12.))
        .border_1()
        .border_color(palette.card_border())
        .bg(palette.settings_card_bg())
        .overflow_hidden();

    for (idx, row) in rows.into_iter().enumerate() {
        card = card.child(
            div()
                .when(idx > 0, |el| el.border_t_1().border_color(divider_color))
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

    pub(super) fn render(self, palette: Palette) -> AnyElement {
        let has_body = self.body.is_some();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .px_4()
            .py_3p5()
            .when(self.highlighted, |el| {
                el.bg(palette.accent_alpha(if palette.is_dark() { 0.14 } else { 0.08 }))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_6()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .min_h(px(20.))
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_medium()
                                            .text_color(rgb(palette.text))
                                            .child(self.title),
                                    )
                                    .children(self.reset),
                            )
                            .when_some(self.description, |col, desc| {
                                col.child(
                                    div()
                                        .text_xs()
                                        .line_height(px(17.))
                                        .text_color(rgb(palette.muted))
                                        .child(desc),
                                )
                            }),
                    )
                    .when_some(self.control, |row, ctrl| {
                        row.child(div().flex_shrink_0().flex().items_center().gap_2().child(ctrl))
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
                .px_4()
                .flex()
                .items_center()
                .gap_1p5()
                .cursor_pointer()
                .text_xs()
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
        .w(px(36.))
        .h(px(20.))
        .p(px(2.))
        .rounded_full()
        .bg(track_bg)
        .flex()
        .items_center()
        .when(checked, |track| track.justify_end())
        .when(!checked, |track| track.justify_start())
        .cursor_pointer()
        .hover(|s| {
            s.opacity(if checked { 0.92 } else { 0.88 })
        })
        .child(
            div()
                .w(px(16.))
                .h(px(16.))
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
    cx: &mut Context<V>,
    on_select: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + Copy + 'static,
) -> AnyElement {
    let track_bg = if palette.is_dark() {
        rgb(palette.background)
    } else {
        palette.paper_header()
    };
    div()
        .flex()
        .items_center()
        .gap_0p5()
        .p(px(3.))
        .rounded(px(8.))
        .bg(track_bg)
        .border_1()
        .border_color(palette.subtle_border())
        .children(options.iter().enumerate().map(|(idx, &(value, label))| {
            let active = value == selected;
            div()
                .id(SharedString::from(format!("{id_prefix}-{idx}")))
                .px_2p5()
                .py(px(4.))
                .rounded(px(6.))
                .text_xs()
                .cursor_pointer()
                .when(active, |btn| {
                    btn.bg(palette.settings_card_bg())
                        .text_color(rgb(palette.text))
                        .font_medium()
                        .shadow_xs()
                })
                .when(!active, |btn| {
                    btn.text_color(rgb(palette.muted))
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

/// Monospace tabular value badge paired with sliders.
pub(super) fn value_pill(value: impl Into<SharedString>, palette: Palette) -> Div {
    let pill_bg = if palette.is_dark() {
        rgb(palette.background)
    } else {
        palette.paper_header()
    };
    div()
        .min_w(px(52.))
        .px_2()
        .py(px(3.))
        .rounded(px(6.))
        .bg(pill_bg)
        .border_1()
        .border_color(palette.subtle_border())
        .text_center()
        .font_family("Consolas")
        .text_xs()
        .font_medium()
        .text_color(rgb(palette.text))
        .child(value.into())
}

/// Semantic pill badge derived entirely from the active palette.
pub(super) fn status_badge(label: impl Into<SharedString>, tone: BadgeTone, palette: Palette) -> Div {
    let (bg, border, fg) = match tone {
        BadgeTone::Success => palette.success_badge(),
        BadgeTone::Warning => palette.warning_badge(),
        BadgeTone::Accent => palette.accent_badge(),
    };
    div()
        .flex_shrink_0()
        .px_2()
        .py(px(2.))
        .rounded_full()
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_xs()
        .font_medium()
        .text_color(fg)
        .child(label.into())
}

/// Tiny inline reset-to-default icon button displayed beside modified setting titles.
pub(super) fn reset_icon_btn(id: impl Into<ElementId>, palette: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(20.))
        .h(px(20.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(rgb(palette.muted))
        .hover(|s| s.bg(rgb(palette.hover)).text_color(rgb(palette.text)))
        .active(|s| s.bg(rgb(palette.pressed)))
        .child(crate::ui::icon(IconName::RotateCcw).size(px(12.)))
}

/// Modern keyboard keycap badge (e.g. `/` hint or shortcut keycap).
pub(super) fn kbd_cap(label: impl Into<SharedString>, palette: Palette) -> Div {
    div()
        .px_1p5()
        .py(px(2.))
        .min_w(px(22.))
        .rounded(px(5.))
        .border_1()
        .border_color(palette.card_border())
        .bg(palette.paper_header())
        .text_center()
        .font_family("Consolas")
        .text_size(px(11.))
        .font_medium()
        .text_color(rgb(palette.text))
        .child(label.into())
}

/// Secondary compact button for settings actions (Choose image, Reset, etc.).
pub(super) fn action_btn(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    crate::ui::button_secondary(id, label)
        .px_3()
        .min_h(px(28.))
        .text_xs()
}
