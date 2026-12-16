//! Terminal preferences page: font stepper, live terminal preview, width slider, and collapsible shell options.

use super::{
    Preferences,
    components::{
        RowSpec, TypeScale, advanced_fold, reset_icon_btn, settings_group, settings_section,
        settings_select, settings_slider, stepper, value_pill,
    },
};
use crate::i18n::preferences as p;
use crate::model::{AppSettings, TERMINAL_FONT_SIZE, monospace_family};
use crate::ui::SPACING;
use gpui_kit::*;

impl Preferences {
    pub(super) fn render_terminal(
        &self,
        scale: TypeScale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.settings.theme.palette;
        let defaults = AppSettings::default().terminal;
        let term = &self.settings.terminal;

        let font_modified =
            term.font_family != defaults.font_family || term.font_size != defaults.font_size;
        let font_row = RowSpec::new(p::FONT_TERMINAL.get())
            .desc(p::FONT_TERMINAL_DESC.get())
            .highlighted(self.is_highlighted("font-terminal"))
            .reset(font_modified.then(|| {
                reset_icon_btn("reset-term-font", palette)
                    .on_click(cx.listener(|panel, _, window, cx| {
                        let def = AppSettings::default().terminal;
                        panel.settings.terminal.font_family = def.font_family.clone();
                        panel.settings.terminal.font_size = def.font_size;
                        panel.terminal_font_family.update(cx, |s, cx| {
                            s.set_selected_value(
                                &monospace_family(&def.font_family).to_owned(),
                                window,
                                cx,
                            );
                        });
                        panel.changed(cx);
                    }))
                    .into_any_element()
            }))
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(div().w(px(196.)).child(settings_select(
                        &self.terminal_font_family,
                        palette,
                        scale,
                    )))
                    .child(stepper(
                        "step-term-font-size",
                        format!("{} px", term.font_size),
                        term.font_size > *TERMINAL_FONT_SIZE.start(),
                        term.font_size < *TERMINAL_FONT_SIZE.end(),
                        palette,
                        scale,
                        cx,
                        |panel, _, cx| {
                            panel.settings.terminal.font_size = panel
                                .settings
                                .terminal
                                .font_size
                                .saturating_sub(1)
                                .max(*TERMINAL_FONT_SIZE.start());
                            panel.changed(cx);
                        },
                        |panel, _, cx| {
                            panel.settings.terminal.font_size = panel
                                .settings
                                .terminal
                                .font_size
                                .saturating_add(1)
                                .min(*TERMINAL_FONT_SIZE.end());
                            panel.changed(cx);
                        },
                    )),
            )
            .body({
                let term_palette = crate::terminal::theme::terminal_palette(palette);
                div()
                    .px(SPACING.inset_surface)
                    .py(SPACING.stack)
                    .rounded(px(8.))
                    .bg(gpui_kit::rgb(term_palette.surface))
                    .border_1()
                    .border_color(gpui_kit::rgb(term_palette.border))
                    .font_family(monospace_family(&term.font_family).to_owned())
                    .text_size(px(term.font_size as f32))
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(div().text_color(gpui_kit::rgb(term_palette.accent)).child("PS"))
                    .child(div().text_color(gpui_kit::rgb(term_palette.muted)).child("D:\\workspace>"))
                    .child(div().text_color(gpui_kit::rgb(term_palette.text)).child("folio --version"))
            })
            .render(palette, scale);

        let width_row = RowSpec::new(p::TERMINAL_PANEL_WIDTH.get())
            .desc(p::TERMINAL_PANEL_WIDTH_DESC.get())
            .highlighted(self.is_highlighted("terminal-panel-width"))
            .reset(
                ((term.panel_width - defaults.panel_width).abs() > 0.5).then(|| {
                    reset_icon_btn("reset-term-width", palette)
                        .on_click(cx.listener(|panel, _, window, cx| {
                            let def = AppSettings::default().terminal.panel_width;
                            panel.settings.terminal.panel_width = def;
                            panel.terminal_panel_width.update(cx, |s, cx| {
                                s.set_value(def, window, cx);
                            });
                            panel.changed(cx);
                        }))
                        .into_any_element()
                }),
            )
            .control(
                div()
                    .w(px(236.))
                    .flex()
                    .items_center()
                    .gap(SPACING.stack)
                    .child(value_pill(format!("{:.0} px", term.panel_width), palette, scale))
                    .child(div().flex_1().min_w_0().child(settings_slider(
                        &self.terminal_panel_width,
                        palette,
                        cx,
                    ))),
            )
            .render(palette, scale);

        let shell_row = RowSpec::new(p::TERMINAL_SHELL.get())
            .desc(p::TERMINAL_SHELL_DESC.get())
            .highlighted(self.is_highlighted("terminal-shell"))
            .reset((term.shell != defaults.shell).then(|| {
                reset_icon_btn("reset-term-shell", palette)
                    .on_click(cx.listener(|panel, _, window, cx| {
                        let def = AppSettings::default().terminal.shell;
                        panel.settings.terminal.shell = def.clone();
                        panel.terminal_shell.update(cx, |i, cx| i.set_value(def, window, cx));
                        panel.changed(cx);
                    }))
                    .into_any_element()
            }))
            .body(
                crate::ui::TextField::new(&self.terminal_shell)
                    .surface_bg()
                    .text_size(scale.base),
            )
            .render(palette, scale);

        let args_row = RowSpec::new(p::TERMINAL_ARGS.get())
            .desc(p::TERMINAL_ARGS_DESC.get())
            .highlighted(self.is_highlighted("terminal-args"))
            .reset((term.args != defaults.args).then(|| {
                reset_icon_btn("reset-term-args", palette)
                    .on_click(cx.listener(|panel, _, window, cx| {
                        let def = AppSettings::default().terminal.args;
                        let joined = def.join("\n");
                        panel.settings.terminal.args = def;
                        panel.terminal_args.update(cx, |i, cx| i.set_value(joined, window, cx));
                        panel.changed(cx);
                    }))
                    .into_any_element()
            }))
            .body(crate::ui::TextAreaField::new(&self.terminal_args).h(px(108.)))
            .render(palette, scale);

        let advanced_shell = advanced_fold(
            "terminal-advanced-fold",
            self.terminal_advanced_open,
            vec![shell_row, args_row],
            palette,
            scale,
            window,
            cx,
            |panel, cx| {
                panel.terminal_advanced_open = !panel.terminal_advanced_open;
                cx.notify();
            },
        );

        div()
            .flex()
            .flex_col()
            .gap(SPACING.section)
            .child(settings_section(
                p::SECTION_TERMINAL_DISPLAY.get(),
                None,
                None,
                settings_group(vec![font_row, width_row, advanced_shell], palette),
                palette,
                scale,
            ))
            .into_any_element()
    }
}
