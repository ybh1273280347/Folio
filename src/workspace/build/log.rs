//! Foreground build diagnostics & raw log panel in Folio's native visual style.

use crate::model::Engine;
use crate::ui::{RADIUS, SPACING, SharedSelectionIndicator, with_folio_tooltip};
use folio_latex_core::{Diagnostic, DiagnosticLevel, UiLang};
use gpui_kit::{
    assets::IconName,
    base::{StyledExt, text::{TextView, TextViewStyle}},
    prelude::FluentBuilder,
    *,
};
use std::rc::Rc;

pub(super) struct LogPanelCallbacks {
    pub on_close: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_select_raw: Rc<dyn Fn(bool, &mut Window, &mut App)>,
    pub on_copy: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub on_open_location: Rc<dyn Fn(String, u32, &mut Window, &mut App)>,
    pub on_switch_engine: Rc<dyn Fn(Engine, &mut Window, &mut App)>,
    pub on_enable_shell_escape: Rc<dyn Fn(&mut Window, &mut App)>,
}

pub(super) struct LogPanelData {
    pub logs: String,
    pub diagnostics: Vec<Diagnostic>,
    pub clipboard_context: String,
    pub show_raw_log: bool,
    pub copied_recently: bool,
    pub tab_selection: SharedSelectionIndicator<bool>,
    pub terminal_font: SharedString,
}

fn current_ui_lang() -> UiLang {
    match crate::i18n::locale() {
        crate::i18n::Locale::ZhCn => UiLang::Zh,
        crate::i18n::Locale::En => UiLang::En,
    }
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
    let lang = current_ui_lang();

    let diag_label = if diag_count > 0 {
        format!("{} ({diag_count})", crate::i18n::media::BUILD_DIAG_TAB.get())
    } else {
        crate::i18n::media::BUILD_DIAG_TAB.get().to_string()
    };

    let select_diag = cb.on_select_raw.clone();
    let select_raw = cb.on_select_raw.clone();
    let on_copy = cb.on_copy.clone();
    let on_close = cb.on_close.clone();

    let copy_payload = if show_raw {
        data.logs.clone()
    } else if !data.clipboard_context.is_empty() {
        data.clipboard_context.clone()
    } else {
        data.logs.clone()
    };
    let copy_tooltip = if data.copied_recently {
        crate::i18n::media::BUILD_DIAG_COPIED.get()
    } else if show_raw {
        crate::i18n::media::BUILD_LOG_COPY_ALL.get()
    } else {
        crate::i18n::media::BUILD_DIAG_COPY_CTX.get()
    };
    let copy_icon = if data.copied_recently {
        IconName::Check
    } else {
        IconName::Copy
    };

    let tab_selection = data.tab_selection.clone();
    let indicator_layer = tab_selection
        .layer(show_raw, gpui_kit::Hsla::from(gpui_kit::rgb(palette.accent)))
        .radius(px(1.5))
        .map_bounds(|raw, row| {
            let bar_w = (f32::from(raw.size.width) * 0.65).clamp(20.0, 56.0);
            let bar_h = 2.0_f32;
            let local_x =
                f32::from(raw.origin.x) + (f32::from(raw.size.width) - bar_w) * 0.5;
            let local_y = (f32::from(row.size.height) - bar_h).max(0.0);
            Bounds::new(point(px(local_x), px(local_y)), size(px(bar_w), px(bar_h)))
        });

    let terminal_font = data.terminal_font;
    let body: AnyElement = if show_raw {
        let log_style = TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx))
            .with_code_block(
                StyleRefinement::default()
                    .font_family(terminal_font.clone())
                    .rounded(crate::ui::MD_BLOCK_RADIUS)
                    .bg(gpui_kit::rgb(palette.code_background)),
            );
        TextView::markdown("build-log-text", format!("````text\n{}\n````", data.logs))
            .style(log_style)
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
            list = list.child(render_diagnostic_card(idx, diag, lang, &terminal_font, &cb));
        }
        list.into_any_element()
    };

    div()
        .id("build-log")
        .size_full()
        .min_w_0()
        .flex()
        .flex_col()
        .rounded_r(px(crate::ui::PANEL_RADIUS))
        .bg(gpui_kit::rgb(palette.background))
        .border_l_1()
        .border_color(gpui_kit::rgb(palette.divider))
        .overflow_hidden()
        .child(
            // Exact `PANE_HEADER_HEIGHT` (36px) + `rounded_tr(PANEL_RADIUS)` aligns
            // horizontally with editor/preview headers without rectangular corner bleed.
            div()
                .h(px(crate::ui::PANE_HEADER_HEIGHT))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .gap(SPACING.inline)
                .px(SPACING.inset_compact)
                .rounded_tr(px(crate::ui::PANEL_RADIUS))
                .bg(gpui_kit::rgb(palette.surface))
                .border_b_1()
                .border_color(gpui_kit::rgb(palette.divider))
                .child(
                    div()
                        .relative()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .child(
                            div()
                                .id("build-tab-diag")
                                .relative()
                                .h_full()
                                .px(px(6.))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_xs()
                                .when(!show_raw, |d| {
                                    d.font_medium().child(tab_selection.marker())
                                })
                                .text_color(if error_count > 0 && !show_raw {
                                    gpui_kit::rgb(if palette.is_dark() {
                                        0xf87171
                                    } else {
                                        0xc53030
                                    })
                                } else if !show_raw {
                                    gpui_kit::rgb(palette.text)
                                } else {
                                    gpui_kit::rgb(palette.muted)
                                })
                                .hover(move |s| s.text_color(gpui_kit::rgb(palette.text)))
                                .on_click(move |_, window, cx| select_diag(false, window, cx))
                                .child(diag_label),
                        )
                        .child(
                            div()
                                .id("build-tab-raw")
                                .relative()
                                .h_full()
                                .px(px(6.))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_xs()
                                .when(show_raw, |d| {
                                    d.font_medium().child(tab_selection.marker())
                                })
                                .text_color(gpui_kit::rgb(if show_raw {
                                    palette.text
                                } else {
                                    palette.muted
                                }))
                                .hover(move |s| s.text_color(gpui_kit::rgb(palette.text)))
                                .on_click(move |_, window, cx| select_raw(true, window, cx))
                                .child(crate::i18n::media::BUILD_RAW_TAB.get()),
                        )
                        .child(indicator_layer),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .child(with_folio_tooltip(
                            "copy-build-panel-tip",
                            "build-log-header",
                            copy_tooltip,
                            crate::ui::control("copy-build-panel", copy_icon)
                                .when(data.copied_recently, |c| {
                                    c.text_color(gpui_kit::rgb(palette.accent))
                                })
                                .on_click(move |_, window, cx| {
                                    on_copy(copy_payload.clone(), window, cx);
                                }),
                        ))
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
                .rounded_br(px(crate::ui::PANEL_RADIUS))
                .overflow_hidden()
                .child(
                    div()
                        .id("build-log-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .p(SPACING.inset)
                        .pr(px(16.))
                        .when(show_raw, |d| d.font_family(terminal_font.clone()).text_xs())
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
    lang: UiLang,
    terminal_font: &SharedString,
    cb: &LogPanelCallbacks,
) -> AnyElement {
    let palette = crate::theme::palette();
    let (badge_label, badge_color) = match diag.level {
        DiagnosticLevel::Error => (
            crate::i18n::media::BUILD_DIAG_BADGE_ERR.get(),
            if palette.is_dark() { 0xf87171 } else { 0xc53030 },
        ),
        DiagnosticLevel::Warning => (
            crate::i18n::media::BUILD_DIAG_BADGE_WARN.get(),
            if palette.is_dark() { 0xfbbf24 } else { 0xb7791f },
        ),
        DiagnosticLevel::Info => (
            crate::i18n::media::BUILD_DIAG_BADGE_INFO.get(),
            palette.accent,
        ),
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
                    .font_family(terminal_font.clone())
                    .text_size(px(11.5))
                    .text_color(gpui_kit::rgb(palette.muted))
                    .truncate()
                    .child(loc),
            )
        });

    let localized_msg = folio_latex_core::diagnostics::localize_diagnostic_message(diag, lang);
    let message = div()
        .text_size(px(12.))
        .text_color(gpui_kit::rgb(palette.text))
        .child(localized_msg);

    let mut actions = div().flex().flex_wrap().gap(SPACING.inline_tight);
    let mut has_actions = false;
    if let Some(engine) = suggested {
        has_actions = true;
        let label = crate::i18n::media::build_diag_switch_engine(engine.display_name());
        actions = actions.child(
            div()
                .id(("diag-switch-engine", idx))
                .px(SPACING.inset_compact)
                .py(px(3.))
                .rounded(RADIUS.chip)
                .bg(palette.accent_alpha(0.12))
                .text_xs()
                .font_medium()
                .text_color(gpui_kit::rgb(palette.accent))
                .cursor_pointer()
                .hover(move |s| s.bg(palette.accent_alpha(0.20)))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_switch(engine, window, cx);
                })
                .child(label),
        );
    }
    if needs_escape {
        has_actions = true;
        actions = actions.child(
            div()
                .id(("diag-enable-escape", idx))
                .px(SPACING.inset_compact)
                .py(px(3.))
                .rounded(RADIUS.chip)
                .bg(palette.accent_alpha(0.12))
                .text_xs()
                .font_medium()
                .text_color(gpui_kit::rgb(palette.accent))
                .cursor_pointer()
                .hover(move |s| s.bg(palette.accent_alpha(0.20)))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_escape(window, cx);
                })
                .child(crate::i18n::media::BUILD_DIAG_ENABLE_SHELL_ESCAPE.get()),
        );
    }

    card.child(header)
        .child(message)
        .when(has_actions, |c| c.child(actions))
        .into_any_element()
}
