//! Folio-styled floating chrome overlays:
//! - Top-center floating tool capsule
//! - Left contextual style panel (no texture settings)
//! - Bottom-right Folio standard viewport zoom capsule `[ - N% + | 100% ]`

use folio_canvas::render::rough::color_u32;
use folio_canvas::render::{HANDWRITTEN_FONT, SYSTEM_FONT};
use folio_canvas::style::{
    BG_COLORS, FILL_STYLES, ROUGHNESS_LEVELS, STROKE_COLORS, STROKE_WIDTHS, TEXT_SIZES,
    apply_fill_style,
};
use folio_canvas::{ActiveTool, Brush, ElementKind, LineType, StrokeStyle, TextAlign};
use gpui::{Hsla, MouseButton};
use gpui_kit::{
    assets::IconName,
    component::tooltip::Tooltip,
    prelude::FluentBuilder,
    *,
};

use crate::theme::palette as active_palette;
use crate::ui::{RADIUS, SPACING};

use super::icons;
use super::{CanvasEvent, CanvasPane};

const TOOLS_ORDERED: [(ActiveTool, &str); 9] = [
    (ActiveTool::Select, "选择 (V)"),
    (ActiveTool::Rectangle, "矩形 (R)"),
    (ActiveTool::Diamond, "菱形 (D)"),
    (ActiveTool::Ellipse, "椭圆 (O)"),
    (ActiveTool::Arrow, "箭头 (A)"),
    (ActiveTool::Line, "直线 (L)"),
    (ActiveTool::Pen, "画笔 (P)"),
    (ActiveTool::Text, "文本 (T)"),
    (ActiveTool::Eraser, "橡皮 (E)"),
];

impl CanvasPane {
    fn floating_shell(palette: crate::theme::Palette) -> Div {
        div()
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.modal_shadow())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
    }

    /// Top-center floating tool capsule (悬浮顶部居中).
    pub(super) fn render_top_tool_capsule(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = active_palette();
        let accent: Hsla = gpui_kit::rgb(palette.accent).into();
        let text_color: Hsla = gpui_kit::rgb(palette.text).into();
        let muted_color: Hsla = gpui_kit::rgb(palette.muted).into();
        let sel_bg: Hsla = gpui_kit::rgb(palette.selection).into();
        let hover_bg: Hsla = gpui_kit::rgb(palette.hover).into();

        let mut bar = Self::floating_shell(palette)
            .px(SPACING.stack_tight)
            .py(SPACING.inline_tight)
            .rounded(RADIUS.card)
            .flex()
            .items_center()
            .gap(px(2.));

        for (tool, tip) in TOOLS_ORDERED {
            let active = self.tool == tool;
            let icon_color = if active { accent } else { text_color };
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("canvas-tool-{tool:?}")))
                    .w(px(28.))
                    .h(px(28.))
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
                    .child(icons::tool_icon(tool, icon_color)),
            );
        }

        // Divider + lock tool toggle
        let locked = self.tool_locked;
        bar = bar
            .child(
                div()
                    .w(px(1.))
                    .h(px(16.))
                    .mx(px(3.))
                    .bg(palette.divider()),
            )
            .child(
                div()
                    .id("canvas-tool-lock")
                    .w(px(26.))
                    .h(px(28.))
                    .rounded(RADIUS.control)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(locked, |d| d.bg(sel_bg))
                    .when(!locked, |d| d.hover(move |s| s.bg(hover_bg)))
                    .tooltip(|window, cx| {
                        Tooltip::new("锁定当前工具（绘制后不自动回退选择）").build(window, cx)
                    })
                    .on_click(cx.listener(|pane, _, _, cx| {
                        pane.tool_locked = !pane.tool_locked;
                        cx.notify();
                    }))
                    .child(icons::lock_icon(locked, if locked { accent } else { muted_color })),
            )
            .child(
                div()
                    .w(px(1.))
                    .h(px(16.))
                    .mx(px(3.))
                    .bg(palette.divider()),
            )
            // Insert note reference button
            .child(
                div()
                    .id("canvas-insert-note")
                    .h(px(28.))
                    .px(SPACING.inline)
                    .rounded(RADIUS.control)
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(text_color)
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|window, cx| {
                        Tooltip::new("引用项目中的笔记或 PDF 到画布").build(window, cx)
                    })
                    .on_click(cx.listener(|pane, _, _, cx| {
                        let center = pane.viewport_center_world();
                        cx.emit(CanvasEvent::RequestNotePicker {
                            world_pos: (center.x as f32, center.y as f32),
                        });
                    }))
                    .child(
                        crate::ui::icon(IconName::FileText)
                            .size(px(13.5))
                            .text_color(accent),
                    )
                    .child("引用笔记"),
            )
            // Insert image button
            .child(
                div()
                    .id("canvas-insert-image")
                    .w(px(28.))
                    .h(px(28.))
                    .rounded(RADIUS.control)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(text_color)
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|window, cx| Tooltip::new("插入本地图片").build(window, cx))
                    .on_click(cx.listener(|pane, _, window, cx| {
                        pane.insert_image_dialog(window, cx);
                    }))
                    .child(crate::ui::icon(IconName::Image).size(px(14.))),
            );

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

    /// Left contextual style panel (no texture setting), matching the confirmed style layout.
    pub(super) fn render_style_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text_tool = self.tool == ActiveTool::Text;
        let show = self.tool.is_drawing() || text_tool || !self.selection.is_empty();
        if !show {
            return None;
        }

        let palette = active_palette();
        let accent: Hsla = gpui_kit::rgb(palette.accent).into();
        let text_color: Hsla = gpui_kit::rgb(palette.text).into();
        let muted_color: Hsla = gpui_kit::rgb(palette.muted).into();
        let sel_bg: Hsla = gpui_kit::rgb(palette.selection).into();
        let hover_bg: Hsla = gpui_kit::rgb(palette.hover).into();
        let border_col: Hsla = palette.card_border().into();
        let surface_bg: Hsla = palette.elevated_surface().into();

        let only_text = !self.selection.is_empty()
            && self
                .selection
                .iter()
                .all(|id| self.scene.get(*id).is_some_and(|e| e.is_text()));
        let only_note_cards = !self.selection.is_empty()
            && self
                .selection
                .iter()
                .all(|id| self.scene.get(*id).is_some_and(|e| e.is_note_card()));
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

        let show_stroke_row = !only_note_cards;
        let show_bg_row = !text_tool
            && !only_text
            && !(linear_tool && self.selection.is_empty())
            && !linear_only_sel;
        let show_fill_style_row = show_bg_row && !only_note_cards;
        let show_stroke_width_and_rough = !text_tool && !only_text && !only_note_cards;
        let show_line_options =
            matches!(self.tool, ActiveTool::Line | ActiveTool::Arrow) || has_line_or_arrow_sel;
        let show_brush_options = self.tool == ActiveTool::Pen || has_pen_sel;

        let mut panel = Self::floating_shell(palette)
            .p(SPACING.inset_compact)
            .rounded(RADIUS.card)
            .flex()
            .flex_col()
            .gap(SPACING.stack_tight);

        // Row 1: Stroke colors (no-stroke + 6 colors)
        if show_stroke_row {
            let mut row = div().flex().items_center().gap(px(4.));
            if !only_text && !text_tool {
                let active = self.style.stroke_none;
                row = row.child(
                    div()
                        .id("style-stroke-none")
                        .w(px(22.))
                        .h(px(22.))
                        .rounded(RADIUS.chip)
                        .bg(palette.elevated_surface())
                        .border_1()
                        .border_color(if active { accent } else { border_col })
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .tooltip(|w, cx| Tooltip::new("无描边").build(w, cx))
                        .on_click(cx.listener(|pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.stroke_none = true, cx);
                        }))
                        .child(icons::no_fill_icon(muted_color)),
                );
            }
            for &color in &STROKE_COLORS {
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
            panel = panel.child(row);
        }

        // Row 2: Fill colors (none + 4 pastel swatches)
        if show_bg_row {
            let mut row = div().flex().items_center().gap(px(4.));
            for (idx, &bg_opt) in BG_COLORS.iter().enumerate() {
                let active = self.style.background == bg_opt;
                let swatch = div()
                    .id(SharedString::from(format!("style-bg-{idx}")))
                    .w(px(22.))
                    .h(px(22.))
                    .rounded(RADIUS.chip)
                    .border_1()
                    .border_color(if active { accent } else { border_col })
                    .when(active, |d| d.border_2())
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |pane, _, _, cx| {
                        pane.apply_style_to_selection(|s| s.background = bg_opt, cx);
                    }));
                let swatch = match bg_opt {
                    Some(c) => swatch.bg(color_u32(c, 1.0)),
                    None => swatch
                        .bg(palette.elevated_surface())
                        .child(icons::no_fill_icon(muted_color)),
                };
                row = row.child(swatch);
            }
            panel = panel.child(row);
        }

        // Row 3: Fill styles (纹 / 密 / 实 / 彩 / 渐)
        if show_fill_style_row {
            let mut row = div().flex().items_center().gap(px(4.));
            for &(fs, label) in &FILL_STYLES {
                let active = self.style.fill_style == fs;
                row = row.child(
                    div()
                        .id(SharedString::from(format!("style-fill-{fs:?}")))
                        .w(px(28.))
                        .h(px(26.))
                        .rounded(RADIUS.control)
                        .border_1()
                        .border_color(if active { accent.alpha(0.35) } else { border_col })
                        .bg(if active { sel_bg } else { surface_bg })
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(if active { accent } else { text_color })
                        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| apply_fill_style(s, fs), cx);
                        }))
                        .child(label),
                );
            }
            panel = panel.child(row);
        }

        // Row 4: Font size (4 levels: S / M / L / XL)
        if show_text_options {
            let mut row = div().flex().items_center().gap(px(4.));
            for (idx, &(world_sz, glyph_px)) in TEXT_SIZES.iter().enumerate() {
                let active = (self.font_size - world_sz).abs() < 2.0;
                row = row.child(
                    div()
                        .id(SharedString::from(format!("style-font-sz-{idx}")))
                        .w(px(28.))
                        .h(px(28.))
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(active, |d| d.bg(sel_bg))
                        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                        .text_size(px(glyph_px))
                        .text_color(if active { accent } else { text_color })
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            pane.set_font_size(world_sz, window, cx);
                        }))
                        .child("A"),
                );
            }
            panel = panel.child(row);

            // Row 5: Font family (Handwritten Excalifont+Xiaolai vs Regular System)
            let is_hand = self.font_family == HANDWRITTEN_FONT;
            let row = div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .id("style-font-hand")
                        .w(px(32.))
                        .h(px(28.))
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(is_hand, |d| d.bg(sel_bg))
                        .when(!is_hand, |d| d.hover(move |s| s.bg(hover_bg)))
                        .font_family(HANDWRITTEN_FONT)
                        .text_size(px(14.))
                        .text_color(if is_hand { accent } else { text_color })
                        .tooltip(|w, cx| Tooltip::new("手写体 (Excalifont / 小赖)").build(w, cx))
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.set_font_family(HANDWRITTEN_FONT, window, cx);
                        }))
                        .child("Aa"),
                )
                .child(
                    div()
                        .id("style-font-sys")
                        .w(px(32.))
                        .h(px(28.))
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(!is_hand, |d| d.bg(sel_bg))
                        .when(is_hand, |d| d.hover(move |s| s.bg(hover_bg)))
                        .text_size(px(14.))
                        .text_color(if !is_hand { accent } else { text_color })
                        .tooltip(|w, cx| Tooltip::new("常规无衬线体").build(w, cx))
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.set_font_family(SYSTEM_FONT, window, cx);
                        }))
                        .child("Aa"),
                );
            panel = panel.child(row);

            // Row 6: Text alignment (Left / Center / Right)
            let mut align_row = div().flex().items_center().gap(px(4.));
            for (idx, align) in [TextAlign::Left, TextAlign::Center, TextAlign::Right]
                .into_iter()
                .enumerate()
            {
                let active = self.text_align == align;
                align_row = align_row.child(
                    div()
                        .id(SharedString::from(format!("style-align-{idx}")))
                        .w(px(28.))
                        .h(px(28.))
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(active, |d| d.bg(sel_bg))
                        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            pane.set_text_align(align, window, cx);
                        }))
                        .child(icons::align_icon(idx, if active { accent } else { text_color })),
                );
            }
            panel = panel.child(align_row);
        }

        // Row 7: Stroke width (3 levels) + Row 8: Roughness (3 levels)
        if show_stroke_width_and_rough {
            let mut w_row = div().flex().items_center().gap(px(4.));
            for (idx, &(sw, bar_px)) in STROKE_WIDTHS.iter().enumerate() {
                let active = (self.style.stroke_width - sw).abs() < 0.3;
                w_row = w_row.child(
                    div()
                        .id(SharedString::from(format!("style-width-{idx}")))
                        .w(px(28.))
                        .h(px(28.))
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(active, |d| d.bg(sel_bg))
                        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.stroke_width = sw, cx);
                        }))
                        .child(icons::stroke_width_icon(
                            bar_px,
                            if active { accent } else { text_color },
                        )),
                );
            }
            panel = panel.child(w_row);

            let mut r_row = div().flex().items_center().gap(px(4.));
            for (idx, &rough) in ROUGHNESS_LEVELS.iter().enumerate() {
                let active = (self.style.roughness - rough).abs() < 0.25;
                let tip = match idx {
                    0 => "干净直线",
                    1 => "轻度手绘",
                    _ => "重度手绘",
                };
                r_row = r_row.child(
                    div()
                        .id(SharedString::from(format!("style-rough-{idx}")))
                        .w(px(28.))
                        .h(px(28.))
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(active, |d| d.bg(sel_bg))
                        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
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
            panel = panel.child(r_row);
        }

        // Contextual row: Line / Arrow stroke style (solid/dashed) & line type (straight/curved)
        if show_line_options {
            let is_dashed = self.style.stroke_style == StrokeStyle::Dashed;
            let is_curved = self.style.line_type == LineType::Curved;
            let row = div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .id("style-line-solid")
                        .w(px(28.))
                        .h(px(26.))
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(!is_dashed, |d| d.bg(sel_bg))
                        .when(is_dashed, |d| d.hover(move |s| s.bg(hover_bg)))
                        .tooltip(|w, cx| Tooltip::new("实线").build(w, cx))
                        .on_click(cx.listener(|pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.stroke_style = StrokeStyle::Solid, cx);
                        }))
                        .child(icons::stroke_style_icon(
                            false,
                            if !is_dashed { accent } else { text_color },
                        )),
                )
                .child(
                    div()
                        .id("style-line-dashed")
                        .w(px(28.))
                        .h(px(26.))
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(is_dashed, |d| d.bg(sel_bg))
                        .when(!is_dashed, |d| d.hover(move |s| s.bg(hover_bg)))
                        .tooltip(|w, cx| Tooltip::new("虚线").build(w, cx))
                        .on_click(cx.listener(|pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.stroke_style = StrokeStyle::Dashed, cx);
                        }))
                        .child(icons::stroke_style_icon(
                            true,
                            if is_dashed { accent } else { text_color },
                        )),
                )
                .child(div().w(px(1.)).h(px(14.)).mx(px(1.)).bg(palette.divider()))
                .child(
                    div()
                        .id("style-line-straight")
                        .w(px(28.))
                        .h(px(26.))
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(!is_curved, |d| d.bg(sel_bg))
                        .when(is_curved, |d| d.hover(move |s| s.bg(hover_bg)))
                        .tooltip(|w, cx| Tooltip::new("折线").build(w, cx))
                        .on_click(cx.listener(|pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.line_type = LineType::Straight, cx);
                        }))
                        .child(icons::line_type_icon(
                            false,
                            if !is_curved { accent } else { text_color },
                        )),
                )
                .child(
                    div()
                        .id("style-line-curved")
                        .w(px(28.))
                        .h(px(26.))
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(is_curved, |d| d.bg(sel_bg))
                        .when(!is_curved, |d| d.hover(move |s| s.bg(hover_bg)))
                        .tooltip(|w, cx| Tooltip::new("平滑曲线").build(w, cx))
                        .on_click(cx.listener(|pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.line_type = LineType::Curved, cx);
                        }))
                        .child(icons::line_type_icon(
                            true,
                            if is_curved { accent } else { text_color },
                        )),
                );
            panel = panel.child(row);
        }

        // Contextual row: Pen brush variants (钢笔 / 铅笔 / 飞白)
        if show_brush_options {
            let mut row = div().flex().items_center().gap(px(4.));
            for (label, brush_opt) in [
                ("钢笔", None),
                ("铅笔", Some(Brush::Pencil)),
                ("飞白", Some(Brush::DryBrush)),
            ] {
                let active = self.style.brush == brush_opt;
                row = row.child(
                    div()
                        .id(SharedString::from(format!("style-brush-{label}")))
                        .px(SPACING.inset_compact)
                        .h(px(24.))
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .text_color(if active { accent } else { text_color })
                        .when(active, |d| d.bg(sel_bg))
                        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.apply_style_to_selection(|s| s.brush = brush_opt, cx);
                        }))
                        .child(label),
                );
            }
            panel = panel.child(row);
        }

        // Contextual row: Z-order layer controls when elements are selected
        if !self.selection.is_empty() {
            let can_up = self.scene.can_forward(&self.selection);
            let can_down = self.scene.can_backward(&self.selection);
            let layer_btn = |id: &'static str, label: &'static str, enabled: bool| {
                div()
                    .id(id)
                    .px(px(6.))
                    .h(px(24.))
                    .rounded(RADIUS.chip)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.))
                    .text_color(if enabled { text_color } else { muted_color.alpha(0.45) })
                    .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover_bg)))
                    .child(label)
            };
            panel = panel
                .child(div().w_full().h(px(1.)).bg(palette.divider()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(layer_btn("layer-front", "置顶", can_up).when(can_up, |d| {
                            d.on_click(cx.listener(|pane, _, _, cx| pane.move_selection_to_front(cx)))
                        }))
                        .child(layer_btn("layer-up", "上移", can_up).when(can_up, |d| {
                            d.on_click(cx.listener(|pane, _, _, cx| pane.bring_selection_forward(cx)))
                        }))
                        .child(layer_btn("layer-down", "下移", can_down).when(can_down, |d| {
                            d.on_click(cx.listener(|pane, _, _, cx| pane.send_selection_backward(cx)))
                        }))
                        .child(layer_btn("layer-back", "置底", can_down).when(can_down, |d| {
                            d.on_click(cx.listener(|pane, _, _, cx| pane.send_selection_to_back(cx)))
                        })),
                );
        }

        Some(
            div()
                .absolute()
                .left(SPACING.inset)
                .top(px(60.))
                .child(panel)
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
                    .tooltip(|w, cx| Tooltip::new("缩小 (Ctrl+-)").build(w, cx))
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
                    .tooltip(|w, cx| Tooltip::new("适应全部内容 (Ctrl+0)").build(w, cx))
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
                    .tooltip(|w, cx| Tooltip::new("放大 (Ctrl+=)").build(w, cx))
                    .on_click(cx.listener(|pane, _, _, cx| pane.zoom_step(1.15, cx)))
                    .child(crate::ui::icon(IconName::Plus).size(px(12.5))),
            )
            .child(
                div()
                    .w(px(1.))
                    .h(px(14.))
                    .mx(px(2.))
                    .bg(palette.divider()),
            )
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
                    .tooltip(|w, cx| Tooltip::new("复位 100%").build(w, cx))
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
