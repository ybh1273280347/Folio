//! Folio-styled Excalidraw-aligned floating chrome overlays:
//! - Top-center floating tool capsule (`Lock | Hand Select Shapes ... Note Eraser | More` with hover-expand secondary menu)
//! - Left contextual style panel with i18n section headers, 3 fill styles, corner rounding, opacity slider, layers, and actions
//! - Bottom-right Folio standard viewport zoom capsule `[ - N% + | 100% ]`

use std::time::Duration;

use folio_canvas::render::rough::color_u32;
use folio_canvas::render::{HANDWRITTEN_FONT, SYSTEM_FONT};
use folio_canvas::style::{
    BG_COLORS, CORNER_STYLES, EXTENDED_BG_COLORS, EXTENDED_STROKE_COLORS, FILL_STYLES,
    ROUGHNESS_LEVELS, STROKE_COLORS, STROKE_COLORS_DARK, STROKE_STYLES, STROKE_WIDTHS, TEXT_SIZES,
};
use folio_canvas::{ActiveTool, Brush, CornerStyle, ElementKind, FillStyle, LineType, StrokeStyle, TextAlign};
use gpui::{Hsla, MouseButton, canvas, px};
use gpui_kit::{
    assets::IconName,
    component::tooltip::Tooltip,
    prelude::FluentBuilder,
    *,
};

use crate::i18n::canvas as i18n_canvas;
use crate::theme::palette as active_palette;
use crate::ui::{RADIUS, SPACING};

use super::icons;
use super::{CanvasEvent, CanvasPane};

impl CanvasPane {
    fn floating_shell(palette: crate::theme::Palette) -> Div {
        div()
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.modal_shadow())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
    }

    // --- Hover-to-open More(⋮) secondary menu state -----------------------

    pub(super) fn set_more_trigger_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.link_dialog.is_some() {
            return;
        }
        self.more_trigger_hovered = hovered;
        if hovered {
            self.more_menu_open = true;
            self.more_dismiss_task = None;
            cx.notify();
        } else if !self.more_popover_hovered {
            self.schedule_more_menu_dismiss(cx);
        }
    }

    pub(super) fn set_more_popover_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.more_popover_hovered = hovered;
        if hovered {
            self.more_menu_open = true;
            self.more_dismiss_task = None;
            cx.notify();
        } else if !self.more_trigger_hovered {
            self.schedule_more_menu_dismiss(cx);
        }
    }

    fn schedule_more_menu_dismiss(&mut self, cx: &mut Context<Self>) {
        self.more_dismiss_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(240))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if !pane.more_trigger_hovered && !pane.more_popover_hovered && pane.more_menu_open {
                    pane.more_menu_open = false;
                    pane.more_dismiss_task = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn close_more_menu(&mut self, cx: &mut Context<Self>) {
        if self.more_menu_open {
            self.more_menu_open = false;
            self.more_trigger_hovered = false;
            self.more_popover_hovered = false;
            self.more_dismiss_task = None;
            cx.notify();
        }
    }

    /// Top-center floating tool capsule aligned with Image 4.
    pub(super) fn render_top_tool_capsule(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = active_palette();
        let accent: Hsla = gpui_kit::rgb(palette.accent).into();
        let text_color: Hsla = gpui_kit::rgb(palette.text).into();
        let muted_color: Hsla = gpui_kit::rgb(palette.muted).into();
        let sel_bg: Hsla = gpui_kit::rgb(palette.selection).into();
        let hover_bg: Hsla = gpui_kit::rgb(palette.hover).into();

        let locked = self.tool_locked;
        let more_open = self.more_menu_open;

        let main_tools: [(ActiveTool, &str, Option<&str>); 9] = [
            (ActiveTool::Hand, i18n_canvas::TOOL_HAND.get(), None),
            (ActiveTool::Select, i18n_canvas::TOOL_SELECT.get(), Some("V")),
            (ActiveTool::Rectangle, i18n_canvas::TOOL_RECT.get(), Some("R")),
            (ActiveTool::Diamond, i18n_canvas::TOOL_DIAMOND.get(), Some("D")),
            (ActiveTool::Ellipse, i18n_canvas::TOOL_ELLIPSE.get(), Some("O")),
            (ActiveTool::Arrow, i18n_canvas::TOOL_ARROW.get(), Some("A")),
            (ActiveTool::Line, i18n_canvas::TOOL_LINE.get(), Some("L")),
            (ActiveTool::Pen, i18n_canvas::TOOL_PEN.get(), Some("P")),
            (ActiveTool::Text, i18n_canvas::TOOL_TEXT.get(), Some("T")),
        ];

        let mut bar = Self::floating_shell(palette)
            .px(px(6.))
            .py(px(4.))
            .rounded(RADIUS.card)
            .flex()
            .items_center()
            .gap(px(2.))
            // Left: Lock toggle
            .child(
                div()
                    .id("canvas-tool-lock")
                    .w(px(32.))
                    .h(px(32.))
                    .rounded(RADIUS.control)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(locked, |d| d.bg(sel_bg))
                    .when(!locked, |d| d.hover(move |s| s.bg(hover_bg)))
                    .tooltip(|window, cx| Tooltip::new(i18n_canvas::TOOL_LOCK.get()).build(window, cx))
                    .on_click(cx.listener(|pane, _, _, cx| {
                        pane.tool_locked = !pane.tool_locked;
                        cx.notify();
                    }))
                    .child(icons::lock_icon(
                        locked,
                        if locked { accent } else { text_color },
                    )),
            )
            .child(div().w(px(1.)).h(px(20.)).mx(px(3.)).bg(palette.divider()));

        for (tool, tip, badge) in main_tools {
            let active = self.tool == tool;
            let icon_color = if active { accent } else { text_color };
            let badge_color = if active {
                accent.alpha(0.85)
            } else {
                muted_color.alpha(0.75)
            };
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("canvas-tool-{tool:?}")))
                    .relative()
                    .w(px(34.))
                    .h(px(34.))
                    .rounded(RADIUS.control)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(active, |d| d.bg(sel_bg))
                    .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                    .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        pane.set_tool(tool, window, cx);
                    }))
                    .child(icons::tool_icon(tool, icon_color))
                    .when_some(badge, |btn, key_label| {
                        btn.child(
                            div()
                                .absolute()
                                .right(px(3.))
                                .bottom(px(1.))
                                .text_size(px(9.))
                                .line_height(px(10.))
                                .text_color(badge_color)
                                .child(key_label),
                        )
                    }),
            );
        }

        // Note reference button (N) matching Image 4
        bar = bar.child(
            div()
                .id("canvas-tool-note")
                .relative()
                .w(px(34.))
                .h(px(34.))
                .rounded(RADIUS.control)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .tooltip(|window, cx| Tooltip::new(i18n_canvas::TOOL_NOTE.get()).build(window, cx))
                .on_click(cx.listener(|pane, _, _, cx| {
                    let center = pane.viewport_center_world();
                    cx.emit(CanvasEvent::RequestNotePicker {
                        world_pos: (center.x as f32, center.y as f32),
                    });
                }))
                .child(icons::note_tool_icon(text_color))
                .child(
                    div()
                        .absolute()
                        .right(px(3.))
                        .bottom(px(1.))
                        .text_size(px(9.))
                        .line_height(px(10.))
                        .text_color(muted_color.alpha(0.75))
                        .child("N"),
                ),
        );

        // Eraser tool (E)
        let eraser_active = self.tool == ActiveTool::Eraser;
        bar = bar.child(
            div()
                .id("canvas-tool-Eraser")
                .relative()
                .w(px(34.))
                .h(px(34.))
                .rounded(RADIUS.control)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(eraser_active, |d| d.bg(sel_bg))
                .when(!eraser_active, |d| d.hover(move |s| s.bg(hover_bg)))
                .tooltip(|window, cx| {
                    Tooltip::new(i18n_canvas::TOOL_ERASER.get()).build(window, cx)
                })
                .on_click(cx.listener(|pane, _, window, cx| {
                    pane.set_tool(ActiveTool::Eraser, window, cx);
                }))
                .child(icons::tool_icon(
                    ActiveTool::Eraser,
                    if eraser_active { accent } else { text_color },
                ))
                .child(
                    div()
                        .absolute()
                        .right(px(3.))
                        .bottom(px(1.))
                        .text_size(px(9.))
                        .line_height(px(10.))
                        .text_color(if eraser_active {
                            accent.alpha(0.85)
                        } else {
                            muted_color.alpha(0.75)
                        })
                        .child("E"),
                ),
        );

        // Right divider + More (⋮) with hover-expand secondary floating popover
        let more_menu_item = |id: &'static str, icon_name: IconName, label: &'static str| {
            div()
                .id(id)
                .px(SPACING.inset_compact)
                .py(px(6.))
                .rounded(RADIUS.chip)
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(text_color)
                .hover(move |s| s.bg(hover_bg))
                .child(
                    crate::ui::icon(icon_name)
                        .size(px(13.5))
                        .text_color(accent),
                )
                .child(label)
        };

        let more_wrapper = div()
            .relative()
            .child(
                div()
                    .id("canvas-tool-more")
                    .w(px(32.))
                    .h(px(34.))
                    .rounded(RADIUS.control)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(more_open, |d| d.bg(sel_bg))
                    .when(!more_open, |d| d.hover(move |s| s.bg(hover_bg)))
                    .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                        pane.set_more_trigger_hovered(*hovered, cx);
                    }))
                    .on_click(cx.listener(|pane, _, _, cx| {
                        pane.more_menu_open = !pane.more_menu_open;
                        pane.more_dismiss_task = None;
                        cx.notify();
                    }))
                    .child(icons::more_dots_icon(if more_open {
                        accent
                    } else {
                        text_color
                    })),
            )
            .when(more_open, |wrap| {
                wrap.child(
                    // Opens to the right of the toolbar, top-aligned with the toolbar capsule,
                    // with a zero-gap hover corridor. Occlude ONLY at this outer bridge wrapper
                    // (never on the inner card), because GPUI hit-testing runs child-to-parent
                    // and a child `.occlude()` blocks its own parent's `on_hover`.
                    div()
                        .id("canvas-more-popover-bridge")
                        .absolute()
                        .left(px(32.))
                        .top(px(-5.))
                        .pl(px(12.))
                        .pb(px(8.))
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                            pane.set_more_popover_hovered(*hovered, cx);
                        }))
                        .child(
                            div()
                                .min_w(px(188.))
                                .p(px(5.))
                                .rounded(RADIUS.card)
                                .bg(palette.elevated_surface())
                                .border_1()
                                .border_color(palette.card_border())
                                .shadow(palette.modal_shadow())
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    more_menu_item(
                                        "canvas-more-image",
                                        IconName::Image,
                                        i18n_canvas::MORE_INSERT_IMAGE.get(),
                                    )
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        pane.close_more_menu(cx);
                                        pane.insert_image_dialog(window, cx);
                                    })),
                                )
                                .child(
                                    more_menu_item(
                                        "canvas-more-link-card",
                                        IconName::ExternalLink,
                                        i18n_canvas::MORE_INSERT_LINK_CARD.get(),
                                    )
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        let center = pane.viewport_center_world();
                                        pane.open_create_link_card_dialog(center, window, cx);
                                    })),
                                )
                                .child(
                                    more_menu_item(
                                        "canvas-more-note",
                                        IconName::FileText,
                                        i18n_canvas::MORE_INSERT_NOTE.get(),
                                    )
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.close_more_menu(cx);
                                        let center = pane.viewport_center_world();
                                        cx.emit(CanvasEvent::RequestNotePicker {
                                            world_pos: (center.x as f32, center.y as f32),
                                        });
                                    })),
                                ),
                        ),
                )
            });

        bar = bar
            .child(div().w(px(1.)).h(px(20.)).mx(px(3.)).bg(palette.divider()))
            .child(more_wrapper);

        div()
            .absolute()
            .top(SPACING.inset)
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(bar)
            .into_any_element()
    }

    /// Left contextual style panel aligned with Image 3, with i18n section headers.
    pub(super) fn render_style_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text_tool = self.tool == ActiveTool::Text;
        let show = self.tool.is_drawing() || text_tool || !self.selection.is_empty();
        if !show {
            return None;
        }

        let palette = active_palette();
        let is_dark = palette.is_dark();
        let accent: Hsla = gpui_kit::rgb(palette.accent).into();
        let text_color: Hsla = gpui_kit::rgb(palette.text).into();
        let muted_color: Hsla = gpui_kit::rgb(palette.muted).into();
        let sel_bg: Hsla = gpui_kit::rgb(palette.selection).into();
        let hover_bg: Hsla = gpui_kit::rgb(palette.hover).into();
        let border_col: Hsla = palette.card_border().into();
        let subtle_btn_bg: Hsla = if is_dark {
            gpui::rgba(0xffffff0c).into()
        } else {
            gpui::rgba(0x00000008).into()
        };

        let only_text = !self.selection.is_empty()
            && self
                .selection
                .iter()
                .all(|id| self.scene.get(*id).is_some_and(|e| e.is_text()));
        let only_cards = !self.selection.is_empty()
            && self
                .selection
                .iter()
                .all(|id| self.scene.get(*id).is_some_and(|e| e.is_card()));
        let container_tool = self.tool.is_shape();
        let single_container = self.selection.len() == 1
            && self
                .scene
                .get(self.selection[0])
                .is_some_and(|e| e.is_container());
        let show_text_options = text_tool || container_tool || only_text || single_container;

        let linear_tool = matches!(
            self.tool,
            ActiveTool::Arrow | ActiveTool::Line | ActiveTool::Pen
        );
        let has_line_or_arrow_sel = self.selection.iter().any(|id| {
            self.scene.get(*id).is_some_and(|e| {
                matches!(e.kind, ElementKind::Line { .. } | ElementKind::Arrow { .. })
            })
        });
        let has_pen_sel = self.selection.iter().any(|id| {
            self.scene
                .get(*id)
                .is_some_and(|e| matches!(e.kind, ElementKind::Freedraw { .. }))
        });
        let has_corner_target = matches!(
            self.tool,
            ActiveTool::Rectangle | ActiveTool::Diamond | ActiveTool::Line | ActiveTool::Arrow
        ) || self.selection.iter().any(|id| {
            self.scene.get(*id).is_some_and(|e| {
                matches!(
                    e.kind,
                    ElementKind::Rectangle
                        | ElementKind::Diamond
                        | ElementKind::Line { .. }
                        | ElementKind::Arrow { .. }
                )
            })
        });
        let linear_only_sel = !self.selection.is_empty()
            && self.selection.iter().all(|id| {
                self.scene.get(*id).is_some_and(|e| {
                    matches!(
                        e.kind,
                        ElementKind::Line { .. }
                            | ElementKind::Arrow { .. }
                            | ElementKind::Freedraw { .. }
                    )
                })
            });

        let show_stroke_row = !only_cards;
        let show_bg_row = !text_tool
            && !only_text
            && !(linear_tool && self.selection.is_empty())
            && !linear_only_sel;
        let show_fill_style_row = show_bg_row && !only_cards;
        let show_stroke_props = !text_tool && !only_text && !only_cards;
        let show_line_curve =
            matches!(self.tool, ActiveTool::Line | ActiveTool::Arrow) || has_line_or_arrow_sel;
        let show_brush_options = self.tool == ActiveTool::Pen || has_pen_sel;

        let section_title = |label: &'static str| {
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted_color)
                .child(label)
        };

        let icon_tile = |id: SharedString, active: bool| {
            div()
                .id(id)
                .w(px(30.))
                .h(px(28.))
                .rounded(RADIUS.control)
                .bg(if active { sel_bg } else { subtle_btn_bg })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
        };

        let mut panel = Self::floating_shell(palette)
            .w(px(208.))
            .p(px(12.))
            .rounded(RADIUS.card)
            .flex()
            .flex_col()
            .gap(px(10.));

        // 1. Stroke (5 presets + divider + active swatch toggle for extended colors & no-stroke)
        if show_stroke_row {
            let presets = if is_dark {
                &STROKE_COLORS_DARK
            } else {
                &STROKE_COLORS
            };
            let mut row = div().flex().items_center().gap(px(5.));
            for &color in presets {
                let active = !self.style.stroke_none && self.style.stroke == color;
                row = row.child(
                    div()
                        .id(SharedString::from(format!("style-stroke-{color:06x}")))
                        .w(px(22.))
                        .h(px(22.))
                        .rounded(RADIUS.chip)
                        .bg(color_u32(color, 1.0))
                        .border_1()
                        .border_color(if active { accent } else { border_col })
                        .when(active, |d| d.border_2())
                        .cursor_pointer()
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.apply_style_to_selection(
                                |s| {
                                    s.stroke_none = false;
                                    s.stroke = color;
                                },
                                cx,
                            );
                        })),
                );
            }

            let cur_stroke_btn = div()
                .id("style-stroke-current")
                .w(px(24.))
                .h(px(24.))
                .rounded(RADIUS.chip)
                .border_1()
                .border_color(if self.stroke_palette_open {
                    accent
                } else {
                    border_col
                })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .tooltip(|w, cx| Tooltip::new(i18n_canvas::MORE_COLORS.get()).build(w, cx))
                .on_click(cx.listener(|pane, _, _, cx| {
                    pane.stroke_palette_open = !pane.stroke_palette_open;
                    pane.bg_palette_open = false;
                    cx.notify();
                }));
            let cur_stroke_btn = if self.style.stroke_none {
                cur_stroke_btn
                    .bg(palette.elevated_surface())
                    .child(icons::no_fill_icon(muted_color))
            } else {
                cur_stroke_btn.bg(color_u32(self.style.stroke, 1.0))
            };

            row = row
                .child(div().w(px(1.)).h(px(18.)).mx(px(2.)).bg(palette.divider()))
                .child(cur_stroke_btn);

            let mut section = div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(section_title(i18n_canvas::SEC_STROKE.get()))
                .child(row);

            if self.stroke_palette_open {
                let mut ext = div().flex().flex_wrap().items_center().gap(px(4.)).pt(px(2.));
                if !only_text && !text_tool {
                    let none_active = self.style.stroke_none;
                    ext = ext.child(
                        div()
                            .id("style-stroke-none-ext")
                            .w(px(20.))
                            .h(px(20.))
                            .rounded(RADIUS.chip)
                            .bg(palette.elevated_surface())
                            .border_1()
                            .border_color(if none_active { accent } else { border_col })
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .tooltip(|w, cx| Tooltip::new(i18n_canvas::STROKE_NONE.get()).build(w, cx))
                            .on_click(cx.listener(|pane, _, _, cx| {
                                pane.apply_style_to_selection(|s| s.stroke_none = true, cx);
                            }))
                            .child(icons::no_fill_icon(muted_color)),
                    );
                }
                for &color in &EXTENDED_STROKE_COLORS {
                    let active = !self.style.stroke_none && self.style.stroke == color;
                    ext = ext.child(
                        div()
                            .id(SharedString::from(format!("style-stroke-ext-{color:06x}")))
                            .w(px(20.))
                            .h(px(20.))
                            .rounded(RADIUS.chip)
                            .bg(color_u32(color, 1.0))
                            .border_1()
                            .border_color(if active { accent } else { border_col })
                            .when(active, |d| d.border_2())
                            .cursor_pointer()
                            .on_click(cx.listener(move |pane, _, _, cx| {
                                pane.apply_style_to_selection(
                                    |s| {
                                        s.stroke_none = false;
                                        s.stroke = color;
                                    },
                                    cx,
                                );
                            })),
                    );
                }
                section = section.child(ext);
            }
            panel = panel.child(section);
        }

        // 2. Background (checkerboard transparent + 4 pastel presets + divider + active swatch)
        if show_bg_row {
            let mut row = div().flex().items_center().gap(px(5.));
            for (idx, &bg_opt) in BG_COLORS.iter().enumerate() {
                let active = self.style.background == bg_opt;
                let swatch = div()
                    .id(SharedString::from(format!("style-bg-{idx}")))
                    .w(px(22.))
                    .h(px(22.))
                    .rounded(RADIUS.chip)
                    .overflow_hidden()
                    .border_1()
                    .border_color(if active { accent } else { border_col })
                    .when(active, |d| d.border_2())
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(bg_opt.is_none(), |d| {
                        d.tooltip(|w, cx| {
                            Tooltip::new(i18n_canvas::BG_TRANSPARENT.get()).build(w, cx)
                        })
                    })
                    .on_click(cx.listener(move |pane, _, _, cx| {
                        pane.apply_style_to_selection(|s| s.background = bg_opt, cx);
                    }));
                let swatch = match bg_opt {
                    Some(c) => swatch.bg(color_u32(c, 1.0)),
                    None => swatch.child(icons::checkerboard_swatch(22.0, is_dark)),
                };
                row = row.child(swatch);
            }

            let cur_bg_btn = div()
                .id("style-bg-current")
                .w(px(24.))
                .h(px(24.))
                .rounded(RADIUS.chip)
                .overflow_hidden()
                .border_1()
                .border_color(if self.bg_palette_open {
                    accent
                } else {
                    border_col
                })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .tooltip(|w, cx| Tooltip::new(i18n_canvas::MORE_COLORS.get()).build(w, cx))
                .on_click(cx.listener(|pane, _, _, cx| {
                    pane.bg_palette_open = !pane.bg_palette_open;
                    pane.stroke_palette_open = false;
                    cx.notify();
                }));
            let cur_bg_btn = match self.style.background {
                Some(c) => cur_bg_btn.bg(color_u32(c, 1.0)),
                None => cur_bg_btn.child(icons::checkerboard_swatch(24.0, is_dark)),
            };

            row = row
                .child(div().w(px(1.)).h(px(18.)).mx(px(2.)).bg(palette.divider()))
                .child(cur_bg_btn);

            let mut section = div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(section_title(i18n_canvas::SEC_BACKGROUND.get()))
                .child(row);

            if self.bg_palette_open {
                let mut ext = div().flex().flex_wrap().items_center().gap(px(4.)).pt(px(2.));
                for (idx, &bg_opt) in EXTENDED_BG_COLORS.iter().enumerate() {
                    let active = self.style.background == bg_opt;
                    let sw = div()
                        .id(SharedString::from(format!("style-bg-ext-{idx}")))
                        .w(px(20.))
                        .h(px(20.))
                        .rounded(RADIUS.chip)
                        .overflow_hidden()
                        .border_1()
                        .border_color(if active { accent } else { border_col })
                        .when(active, |d| d.border_2())
                        .cursor_pointer()
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.background = bg_opt, cx);
                        }));
                    let sw = match bg_opt {
                        Some(c) => sw.bg(color_u32(c, 1.0)),
                        None => sw.child(icons::checkerboard_swatch(20.0, is_dark)),
                    };
                    ext = ext.child(sw);
                }
                section = section.child(ext);
            }
            panel = panel.child(section);
        }

        // 3. Fill (3 Excalidraw icons: Hachure 条纹 / CrossHatch 网格 / Solid 实心)
        if show_fill_style_row {
            let mut row = div().flex().items_center().gap(px(6.));
            for &fs in &FILL_STYLES {
                let active = self.style.fill_style == fs;
                let tip = match fs {
                    FillStyle::Hachure => i18n_canvas::FILL_HACHURE.get(),
                    FillStyle::CrossHatch => i18n_canvas::FILL_CROSSHATCH.get(),
                    FillStyle::Solid => i18n_canvas::FILL_SOLID.get(),
                };
                row = row.child(
                    icon_tile(SharedString::from(format!("style-fill-{fs:?}")), active)
                        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.fill_style = fs, cx);
                        }))
                        .child(icons::fill_style_icon(
                            fs,
                            if active { accent } else { text_color },
                        )),
                );
            }
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(section_title(i18n_canvas::SEC_FILL.get()))
                    .child(row),
            );
        }

        // 4. Stroke width + 5. Stroke style (Solid / Dashed / Dotted) + 6. Sloppiness
        if show_stroke_props {
            let mut w_row = div().flex().items_center().gap(px(6.));
            for (idx, &(sw, bar_px)) in STROKE_WIDTHS.iter().enumerate() {
                let active = (self.style.stroke_width - sw).abs() < 0.3;
                w_row = w_row.child(
                    icon_tile(SharedString::from(format!("style-width-{idx}")), active)
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.stroke_width = sw, cx);
                        }))
                        .child(icons::stroke_width_icon(
                            bar_px,
                            if active { accent } else { text_color },
                        )),
                );
            }
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(section_title(i18n_canvas::SEC_STROKE_WIDTH.get()))
                    .child(w_row),
            );

            let mut ss_row = div().flex().items_center().gap(px(6.));
            for &ss in &STROKE_STYLES {
                let active = self.style.stroke_style == ss;
                let tip = match ss {
                    StrokeStyle::Solid => i18n_canvas::STYLE_SOLID.get(),
                    StrokeStyle::Dashed => i18n_canvas::STYLE_DASHED.get(),
                    StrokeStyle::Dotted => i18n_canvas::STYLE_DOTTED.get(),
                };
                ss_row = ss_row.child(
                    icon_tile(SharedString::from(format!("style-stroke-s-{ss:?}")), active)
                        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.stroke_style = ss, cx);
                        }))
                        .child(icons::stroke_style_icon(
                            ss,
                            if active { accent } else { text_color },
                        )),
                );
            }
            if show_line_curve {
                let is_curved = self.style.line_type == LineType::Curved;
                ss_row = ss_row
                    .child(div().w(px(1.)).h(px(16.)).bg(palette.divider()))
                    .child(
                        icon_tile("style-line-straight".into(), !is_curved)
                            .tooltip(|w, cx| {
                                Tooltip::new(i18n_canvas::LINE_STRAIGHT.get()).build(w, cx)
                            })
                            .on_click(cx.listener(|pane, _, _, cx| {
                                pane.apply_style_to_selection(
                                    |s| s.line_type = LineType::Straight,
                                    cx,
                                );
                            }))
                            .child(icons::line_type_icon(
                                false,
                                if !is_curved { accent } else { text_color },
                            )),
                    )
                    .child(
                        icon_tile("style-line-curved".into(), is_curved)
                            .tooltip(|w, cx| {
                                Tooltip::new(i18n_canvas::LINE_CURVED.get()).build(w, cx)
                            })
                            .on_click(cx.listener(|pane, _, _, cx| {
                                pane.apply_style_to_selection(
                                    |s| s.line_type = LineType::Curved,
                                    cx,
                                );
                            }))
                            .child(icons::line_type_icon(
                                true,
                                if is_curved { accent } else { text_color },
                            )),
                    );
            }
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(section_title(i18n_canvas::SEC_STROKE_STYLE.get()))
                    .child(ss_row),
            );

            let mut r_row = div().flex().items_center().gap(px(6.));
            for (idx, &rough) in ROUGHNESS_LEVELS.iter().enumerate() {
                let active = (self.style.roughness - rough).abs() < 0.25;
                let tip = match idx {
                    0 => i18n_canvas::ROUGH_CLEAN.get(),
                    1 => i18n_canvas::ROUGH_ARTIST.get(),
                    _ => i18n_canvas::ROUGH_CARTOONIST.get(),
                };
                r_row = r_row.child(
                    icon_tile(SharedString::from(format!("style-rough-{idx}")), active)
                        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.roughness = rough, cx);
                        }))
                        .child(icons::roughness_icon(
                            idx,
                            if active { accent } else { text_color },
                        )),
                );
            }
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(section_title(i18n_canvas::SEC_SLOPPINESS.get()))
                    .child(r_row),
            );
        }

        // 7. Edges (Sharp / Rounded) matching Image 2 & Image 3
        if has_corner_target && !only_cards {
            let mut e_row = div().flex().items_center().gap(px(6.));
            for &cs in &CORNER_STYLES {
                let active = self.style.corner_style == cs;
                let tip = match cs {
                    CornerStyle::Sharp => i18n_canvas::EDGE_SHARP.get(),
                    CornerStyle::Rounded => i18n_canvas::EDGE_ROUNDED.get(),
                };
                e_row = e_row.child(
                    icon_tile(SharedString::from(format!("style-edge-{cs:?}")), active)
                        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.corner_style = cs, cx);
                        }))
                        .child(icons::corner_style_icon(
                            cs,
                            if active { accent } else { text_color },
                        )),
                );
            }
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(section_title(i18n_canvas::SEC_EDGES.get()))
                    .child(e_row),
            );
        }

        // 8. Text properties (Font size / Font family / Alignment) when relevant
        if show_text_options {
            let mut sz_row = div().flex().items_center().gap(px(5.));
            for (idx, &(world_sz, glyph_px)) in TEXT_SIZES.iter().enumerate() {
                let active = (self.font_size - world_sz).abs() < 2.0;
                sz_row = sz_row.child(
                    icon_tile(SharedString::from(format!("style-font-sz-{idx}")), active)
                        .text_size(px(glyph_px))
                        .text_color(if active { accent } else { text_color })
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            pane.set_font_size(world_sz, window, cx);
                        }))
                        .child("A"),
                );
            }
            let is_hand = self.font_family == HANDWRITTEN_FONT;
            let fam_row = div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(
                    icon_tile("style-font-hand".into(), is_hand)
                        .w(px(34.))
                        .font_family(HANDWRITTEN_FONT)
                        .text_size(px(13.5))
                        .text_color(if is_hand { accent } else { text_color })
                        .tooltip(|w, cx| Tooltip::new(i18n_canvas::FONT_HAND.get()).build(w, cx))
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.set_font_family(HANDWRITTEN_FONT, window, cx);
                        }))
                        .child("Aa"),
                )
                .child(
                    icon_tile("style-font-sys".into(), !is_hand)
                        .w(px(34.))
                        .text_size(px(13.5))
                        .text_color(if !is_hand { accent } else { text_color })
                        .tooltip(|w, cx| Tooltip::new(i18n_canvas::FONT_UI.get()).build(w, cx))
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.set_font_family(SYSTEM_FONT, window, cx);
                        }))
                        .child("Aa"),
                );
            let mut align_row = div().flex().items_center().gap(px(5.));
            for (idx, align) in [TextAlign::Left, TextAlign::Center, TextAlign::Right]
                .into_iter()
                .enumerate()
            {
                let active = self.text_align == align;
                align_row = align_row.child(
                    icon_tile(SharedString::from(format!("style-align-{idx}")), active)
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            pane.set_text_align(align, window, cx);
                        }))
                        .child(icons::align_icon(
                            idx,
                            if active { accent } else { text_color },
                        )),
                );
            }
            panel = panel
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(section_title(i18n_canvas::SEC_FONT_SIZE.get()))
                        .child(sz_row),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(section_title(i18n_canvas::SEC_FONT_FAMILY.get()))
                        .child(fam_row),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(section_title(i18n_canvas::SEC_TEXT_ALIGN.get()))
                        .child(align_row),
                );
        }

        // Pen brush variants
        if show_brush_options {
            let mut b_row = div().flex().items_center().gap(px(5.));
            for (label, brush_opt) in [
                (i18n_canvas::BRUSH_INK.get(), None),
                (i18n_canvas::BRUSH_PENCIL.get(), Some(Brush::Pencil)),
                (i18n_canvas::BRUSH_DRY.get(), Some(Brush::DryBrush)),
            ] {
                let active = self.style.brush == brush_opt;
                b_row = b_row.child(
                    div()
                        .id(SharedString::from(format!("style-brush-{brush_opt:?}")))
                        .px(px(8.))
                        .h(px(26.))
                        .rounded(RADIUS.control)
                        .bg(if active { sel_bg } else { subtle_btn_bg })
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .text_color(if active { accent } else { text_color })
                        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.brush = brush_opt, cx);
                        }))
                        .child(label),
                );
            }
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(section_title(i18n_canvas::SEC_BRUSH.get()))
                    .child(b_row),
            );
        }

        // 9. Opacity slider (0 - 100) matching Image 3
        {
            let pct = (self.style.opacity.clamp(0.0, 1.0) * 100.0).round() as u32;
            let frac = (pct as f32 / 100.0).clamp(0.0, 1.0);
            let track_cell = self.opacity_track_bounds.clone();
            let track_bg: Hsla = if is_dark {
                gpui::rgba(0xffffff22).into()
            } else {
                gpui::rgba(0x00000018).into()
            };
            let fill_col = accent.alpha(0.55);
            let thumb_col: Hsla = if is_dark {
                gpui::rgba(0xedededff).into()
            } else {
                gpui::rgba(0x2c2c2cff).into()
            };

            let slider = div()
                .id("style-opacity-slider")
                .relative()
                .w_full()
                .h(px(18.))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|pane, event: &gpui::MouseDownEvent, _, cx| {
                        pane.begin_opacity_drag(event.position, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(
                    canvas(
                        move |bounds, _, _| {
                            track_cell.set(bounds);
                        },
                        move |bounds, _, window, _| {
                            let h = px(4.0);
                            let cy = bounds.origin.y + bounds.size.height * 0.5;
                            let track_rect = Bounds {
                                origin: gpui::point(bounds.origin.x, cy - h * 0.5),
                                size: gpui::size(bounds.size.width, h),
                            };
                            window.paint_quad(gpui::quad(
                                track_rect,
                                px(2.0),
                                track_bg,
                                px(0.0),
                                track_bg,
                                gpui::BorderStyle::Solid,
                            ));
                            let fill_w = bounds.size.width * frac;
                            if fill_w > px(0.5) {
                                window.paint_quad(gpui::quad(
                                    Bounds {
                                        origin: track_rect.origin,
                                        size: gpui::size(fill_w, h),
                                    },
                                    px(2.0),
                                    fill_col,
                                    px(0.0),
                                    fill_col,
                                    gpui::BorderStyle::Solid,
                                ));
                            }
                            let r = px(6.5);
                            let tx = bounds.origin.x + fill_w;
                            window.paint_quad(gpui::quad(
                                Bounds {
                                    origin: gpui::point(tx - r, cy - r),
                                    size: gpui::size(r * 2.0, r * 2.0),
                                },
                                r,
                                thumb_col,
                                px(0.0),
                                thumb_col,
                                gpui::BorderStyle::Solid,
                            ));
                        },
                    )
                    .size_full(),
                );

            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(section_title(i18n_canvas::SEC_OPACITY.get()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(muted_color)
                                    .child(format!("{pct}")),
                            ),
                    )
                    .child(slider)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(10.5))
                            .text_color(muted_color)
                            .child("0")
                            .child("100"),
                    ),
            );
        }

        // 10. Layers + 11. Actions (when selection is non-empty, matching Image 3)
        if !self.selection.is_empty() {
            let can_up = self.scene.can_forward(&self.selection);
            let can_down = self.scene.can_backward(&self.selection);
            let layer_btn = |id: &'static str, kind: usize, tip: &'static str, enabled: bool| {
                let col = if enabled {
                    text_color
                } else {
                    muted_color.alpha(0.38)
                };
                div()
                    .id(id)
                    .w(px(30.))
                    .h(px(28.))
                    .rounded(RADIUS.control)
                    .bg(subtle_btn_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                    .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover_bg)))
                    .child(icons::layer_icon(kind, col))
            };

            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(section_title(i18n_canvas::SEC_LAYERS.get()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                layer_btn("layer-back", 0, i18n_canvas::LAYER_BACK.get(), can_down)
                                    .when(can_down, |d| {
                                        d.on_click(cx.listener(|pane, _, _, cx| {
                                            pane.send_selection_to_back(cx);
                                        }))
                                    }),
                            )
                            .child(
                                layer_btn(
                                    "layer-down",
                                    1,
                                    i18n_canvas::LAYER_BACKWARD.get(),
                                    can_down,
                                )
                                .when(can_down, |d| {
                                    d.on_click(cx.listener(|pane, _, _, cx| {
                                        pane.send_selection_backward(cx);
                                    }))
                                }),
                            )
                            .child(
                                layer_btn(
                                    "layer-up",
                                    2,
                                    i18n_canvas::LAYER_FORWARD.get(),
                                    can_up,
                                )
                                .when(can_up, |d| {
                                    d.on_click(cx.listener(|pane, _, _, cx| {
                                        pane.bring_selection_forward(cx);
                                    }))
                                }),
                            )
                            .child(
                                layer_btn("layer-front", 3, i18n_canvas::LAYER_FRONT.get(), can_up)
                                    .when(can_up, |d| {
                                        d.on_click(cx.listener(|pane, _, _, cx| {
                                            pane.move_selection_to_front(cx);
                                        }))
                                    }),
                            ),
                    ),
            );

            // Actions: Duplicate, Delete, Attach Link (matching Image 3)
            let single_id = (self.selection.len() == 1).then(|| self.selection[0]);
            let has_link = single_id
                .and_then(|id| self.scene.get(id))
                .is_some_and(|e| e.link.is_some());

            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(section_title(i18n_canvas::SEC_ACTIONS.get()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                icon_tile("action-duplicate".into(), false)
                                    .tooltip(|w, cx| {
                                        Tooltip::new(i18n_canvas::ACTION_DUPLICATE.get())
                                            .build(w, cx)
                                    })
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.duplicate_selection(cx);
                                    }))
                                    .child(icons::action_icon(0, text_color)),
                            )
                            .child(
                                icon_tile("action-delete".into(), false)
                                    .tooltip(|w, cx| {
                                        Tooltip::new(i18n_canvas::ACTION_DELETE.get()).build(w, cx)
                                    })
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.delete_selection(cx);
                                    }))
                                    .child(icons::action_icon(1, text_color)),
                            )
                            .when_some(single_id, |row, eid| {
                                row.child(
                                    icon_tile("action-link".into(), has_link)
                                        .tooltip(|w, cx| {
                                            Tooltip::new(i18n_canvas::ACTION_LINK.get())
                                                .build(w, cx)
                                        })
                                        .on_click(cx.listener(move |pane, _, window, cx| {
                                            pane.open_attach_link_dialog(eid, window, cx);
                                        }))
                                        .child(icons::action_icon(
                                            2,
                                            if has_link { accent } else { text_color },
                                        )),
                                )
                            }),
                    ),
            );
        }

        let max_h = (f32::from(self.viewport_bounds.get().size.height) - 84.0).max(220.0);

        Some(
            div()
                .absolute()
                .left(SPACING.inset)
                .top(px(62.))
                .child(
                    div()
                        .id("canvas-style-panel-scroll")
                        .max_h(px(max_h))
                        .overflow_y_scroll()
                        .child(panel),
                )
                .into_any_element(),
        )
    }

    /// Bottom-right Folio standard viewport zoom capsule: `[ −  N%  + | 100% ]`.
    pub(super) fn render_zoom_capsule(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = active_palette();
        let percent = (self.camera.zoom * 100.0).round() as u32;
        let at_100 = percent == 100;
        let text_color: Hsla = gpui_kit::rgb(palette.text).into();
        let muted_color: Hsla = gpui_kit::rgb(palette.muted).into();
        let hover_bg: Hsla = gpui_kit::rgb(palette.hover).into();

        let capsule = Self::floating_shell(palette)
            .h(px(30.))
            .px(px(4.))
            .rounded_full()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                div()
                    .id("canvas-zoom-out")
                    .w(px(24.))
                    .h(px(24.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(text_color)
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|w, cx| Tooltip::new(i18n_canvas::ZOOM_OUT.get()).build(w, cx))
                    .on_click(cx.listener(|pane, _, _, cx| pane.zoom_step(1.0 / 1.15, cx)))
                    .child(crate::ui::icon(IconName::Minus).size(px(12.5))),
            )
            .child(
                div()
                    .id("canvas-zoom-fit")
                    .min_w(px(44.))
                    .h(px(24.))
                    .px(px(6.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .text_color(text_color)
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|w, cx| Tooltip::new(i18n_canvas::ZOOM_FIT.get()).build(w, cx))
                    .on_click(cx.listener(|pane, _, _, cx| pane.fit_view(cx)))
                    .child(format!("{percent}%")),
            )
            .child(
                div()
                    .id("canvas-zoom-in")
                    .w(px(24.))
                    .h(px(24.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(text_color)
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|w, cx| Tooltip::new(i18n_canvas::ZOOM_IN.get()).build(w, cx))
                    .on_click(cx.listener(|pane, _, _, cx| pane.zoom_step(1.15, cx)))
                    .child(crate::ui::icon(IconName::Plus).size(px(12.5))),
            )
            .child(div().w(px(1.)).h(px(14.)).mx(px(2.)).bg(palette.divider()))
            .child(
                div()
                    .id("canvas-zoom-100")
                    .h(px(24.))
                    .px(px(7.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .text_color(if at_100 {
                        muted_color.alpha(0.5)
                    } else {
                        text_color
                    })
                    .when(!at_100, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|pane, _, _, cx| pane.reset_zoom_100(cx)))
                    })
                    .tooltip(|w, cx| Tooltip::new(i18n_canvas::ZOOM_100.get()).build(w, cx))
                    .child("100%"),
            );

        div()
            .absolute()
            .right(SPACING.inset)
            .bottom(SPACING.inset)
            .child(capsule)
            .into_any_element()
    }
}
