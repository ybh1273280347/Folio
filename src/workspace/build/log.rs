//! Foreground build diagnostics & raw log panel in Folio's native visual style.

use crate::model::Engine;
use crate::ui::{RADIUS, SPACING};
use folio_latex_core::{Diagnostic, DiagnosticLevel};
use gpui_kit::{assets::IconName, base::StyledExt, component::text::TextView, prelude::FluentBuilder, *};
use std::rc::Rc;

pub(super) struct LogPanelCallbacks {
    pub on_close: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_select_raw: Rc<dyn Fn(bool, &mut Window, &mut App)>,
    pub on_open_location: Rc<dyn Fn(String, u32, &mut Window, &mut App)>,
    pub on_switch_engine: Rc<dyn Fn(Engine, &mut Window, &mut App)>,
    pub on_enable_shell_escape: Rc<dyn Fn(&mut Window, &mut App)>,
}

pub(super) struct LogPanelData {
    pub logs: String,
    pub diagnostics: Vec<Diagnostic>,
    pub clipboard_context: String,
    pub show_raw_log: bool,
}

pub(super) fn panel(
    data: LogPanelData,
    cb: LogPanelCallbacks,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let palette = crate::theme::palette();
    let scroll = window
        .use_keyed_state("build-log-scroll", cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone();

    let diag_count = data.diagnostics.len();
    let error_count = data
        .diagnostics
        .iter()
        .filter(|d| d.level == DiagnosticLevel::Error)
        .count();
    let show_raw = data.show_raw_log;
    let active_tab_bg = if palette.is_dark() {
        gpui_kit::rgb(palette.selection)
    } else {
        gpui_kit::rgb(palette.hover)
    };

    let diag_label = if diag_count > 0 {
        format!("{} ({diag_count})", crate::i18n::media::BUILD_DIAG_TAB.get())
    } else {
        crate::i18n::media::BUILD_DIAG_TAB.get().to_string()
    };

    let select_diag = cb.on_select_raw.clone();
    let select_raw = cb.on_select_raw.clone();
    let copied_ctx = data.clipboard_context.clone();
    let copied_log = data.logs.clone();
    let on_close = cb.on_close.clone();

    let body: AnyElement = if show_raw {
        TextView::markdown("build-log-text", format!("````text\n{}\n````", data.logs))
            .selectable(true)
            .into_any_element()
    } else if data.diagnostics.is_empty() {
        div()
            .py(SPACING.section)
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(gpui_kit::rgb(palette.muted))
            .child(crate::i18n::media::BUILD_DIAG_EMPTY.get())
            .into_any_element()
    } else {
        let mut list = div().flex().flex_col().gap(SPACING.stack_tight);
        for (idx, diag) in data.diagnostics.iter().enumerate() {
            list = list.child(render_diagnostic_card(idx, diag, &cb));
        }
        list.into_any_element()
    };

    div()
        .id("build-log")
        .size_full()
        .min_w_0()
        .flex()
        .flex_col()
        .bg(gpui_kit::rgb(palette.background))
        .border_l_1()
        .border_color(gpui_kit::rgb(palette.divider))
        .overflow_hidden()
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .gap(SPACING.inline)
                .px(SPACING.inset)
                .py(SPACING.stack_tight)
                .border_b_1()
                .border_color(gpui_kit::rgb(palette.divider))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .child(
                            div()
                                .id("build-tab-diag")
                                .px(SPACING.inset_compact)
                                .py(px(3.))
                                .rounded(RADIUS.chip)
                                .cursor_pointer()
                                .text_xs()
                                .when(!show_raw, |d| d.bg(active_tab_bg).font_medium())
                                .text_color(if error_count > 0 && !show_raw {
                                    gpui_kit::rgb(if palette.is_dark() { 0xf87171 } else { 0xc53030 })
                                } else {
                                    gpui_kit::rgb(palette.text)
                                })
                                .on_click(move |_, window, cx| select_diag(false, window, cx))
                                .child(diag_label),
                        )
                        .child(
                            div()
                                .id("build-tab-raw")
                                .px(SPACING.inset_compact)
                                .py(px(3.))
                                .rounded(RADIUS.chip)
                                .cursor_pointer()
                                .text_xs()
                                .when(show_raw, |d| d.bg(active_tab_bg).font_medium())
                                .text_color(gpui_kit::rgb(if show_raw {
                                    palette.text
                                } else {
                                    palette.muted
                                }))
                                .on_click(move |_, window, cx| select_raw(true, window, cx))
                                .child(crate::i18n::media::BUILD_RAW_TAB.get()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .when(!copied_ctx.is_empty(), |row| {
                            row.child(
                                crate::ui::button_secondary(
                                    "copy-build-diag",
                                    crate::i18n::media::BUILD_DIAG_COPY_CTX.get(),
                                )
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copied_ctx.clone(),
                                    ));
                                }),
                            )
                        })
                        .child(
                            crate::ui::button_secondary(
                                "copy-build-log",
                                crate::i18n::media::BUILD_LOG_COPY_ALL.get(),
                            )
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copied_log.clone(),
                                ));
                            }),
                        )
                        .child(
                            crate::ui::control("close-logs", IconName::Close)
                                .on_click(move |e, window, cx| on_close(e, window, cx)),
                        ),
                ),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(
                    div()
                        .id("build-log-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .p(SPACING.inset)
                        .pr(px(16.))
                        .when(show_raw, |d| d.font_family("Consolas").text_xs())
                        .child(body),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(crate::ui::scrollbar_vertical(&scroll)),
                ),
        )
        .into_any_element()
}

fn render_diagnostic_card(
    idx: usize,
    diag: &Diagnostic,
    cb: &LogPanelCallbacks,
) -> AnyElement {
    let palette = crate::theme::palette();
    let (badge_label, badge_color) = match diag.level {
        DiagnosticLevel::Error => (
            "ERR",
            if palette.is_dark() { 0xf87171 } else { 0xc53030 },
        ),
        DiagnosticLevel::Warning => (
            "WARN",
            if palette.is_dark() { 0xfbbf24 } else { 0xb7791f },
        ),
        DiagnosticLevel::Info => ("INFO", palette.accent),
    };

    let loc_label = match (&diag.file, diag.line) {
        (Some(file), Some(line)) => Some(format!("{file}:{line}")),
        (Some(file), None) => Some(file.clone()),
        _ => None,
    };

    let jump_target = diag.file.clone().map(|f| (f, diag.line.unwrap_or(1)));
    let on_open = cb.on_open_location.clone();
    let suggested = diag.suggested_engine.map(Engine::from_latex_core);
    let on_switch = cb.on_switch_engine.clone();
    let needs_escape = diag.needs_shell_escape;
    let on_escape = cb.on_enable_shell_escape.clone();

    let mut card = div()
        .id(("build-diag-card", idx))
        .p(SPACING.inset_compact)
        .rounded(RADIUS.control)
        .bg(gpui_kit::rgb(palette.surface))
        .border_1()
        .border_color(palette.subtle_border())
        .flex()
        .flex_col()
        .gap(SPACING.inline_tight);

    if let Some((file, line)) = jump_target {
        card = card
            .cursor_pointer()
            .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
            .on_click(move |_, window, cx| on_open(file.clone(), line, window, cx));
    }

    let header = div()
        .flex()
        .items_center()
        .gap(SPACING.inline)
        .child(
            div()
                .px(px(5.))
                .py(px(1.))
                .rounded(RADIUS.chip)
                .text_size(px(10.5))
                .font_semibold()
                .text_color(gpui_kit::rgb(badge_color))
                .bg(gpui_kit::rgba((badge_color << 8) | 0x20))
                .child(badge_label),
        )
        .when_some(loc_label, |row, loc| {
            row.child(
                div()
                    .font_family("Consolas")
                    .text_size(px(11.5))
                    .text_color(gpui_kit::rgb(palette.muted))
                    .truncate()
                    .child(loc),
            )
        });

    let message = div()
        .text_size(px(12.))
        .text_color(gpui_kit::rgb(palette.text))
        .child(diag.message.clone());

    let mut actions = div().flex().flex_wrap().gap(SPACING.inline_tight);
    let mut has_actions = false;
    if let Some(engine) = suggested {
        has_actions = true;
        let label = crate::i18n::media::build_diag_switch_engine(engine.display_name());
        actions = actions.child(
            crate::ui::button_secondary(("diag-switch-engine", idx), label).on_click(
                move |_, window, cx| {
                    cx.stop_propagation();
                    on_switch(engine, window, cx);
                },
            ),
        );
    }
    if needs_escape {
        has_actions = true;
        actions = actions.child(
            crate::ui::button_secondary(
                ("diag-enable-escape", idx),
                crate::i18n::media::BUILD_DIAG_ENABLE_SHELL_ESCAPE.get(),
            )
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                on_escape(window, cx);
            }),
        );
    }

    card.child(header)
        .child(message)
        .when(has_actions, |c| c.child(actions))
        .into_any_element()
}
