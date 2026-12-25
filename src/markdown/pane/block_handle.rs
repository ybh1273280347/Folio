//! Left block gutter drag handle, block action menu, turn-into submenu, and Notion-style color submenu.

use std::time::{Duration, Instant};

use super::*;
use crate::ui::{FolioTooltipExt as _, SafeTriangle};

fn text_color_label(hex: &str) -> SharedString {
    match hex {
        "#dc2626" => crate::i18n::markdown::BLOCK_COLOR_TEXT_RED.get().into(),
        "#ea580c" => crate::i18n::markdown::BLOCK_COLOR_TEXT_ORANGE.get().into(),
        "#16a34a" => crate::i18n::markdown::BLOCK_COLOR_TEXT_GREEN.get().into(),
        "#0d9488" => crate::i18n::markdown::BLOCK_COLOR_TEXT_TEAL.get().into(),
        "#2563eb" => crate::i18n::markdown::BLOCK_COLOR_TEXT_BLUE.get().into(),
        "#7c3aed" => crate::i18n::markdown::BLOCK_COLOR_TEXT_PURPLE.get().into(),
        other => other.to_ascii_uppercase().into(),
    }
}

fn bg_color_label(name: &str) -> &'static str {
    match name {
        "yellow" => crate::i18n::markdown::BLOCK_COLOR_BG_YELLOW.get(),
        "green" => crate::i18n::markdown::BLOCK_COLOR_BG_GREEN.get(),
        "blue" => crate::i18n::markdown::BLOCK_COLOR_BG_BLUE.get(),
        "pink" => crate::i18n::markdown::BLOCK_COLOR_BG_PINK.get(),
        "orange" => crate::i18n::markdown::BLOCK_COLOR_BG_ORANGE.get(),
        _ => crate::i18n::markdown::BLOCK_COLOR_DEFAULT_BG.get(),
    }
}

impl MarkdownPane {
    pub(super) fn dismiss_block_menu_submenu(&mut self, cx: &mut Context<Self>) {
        self.block_menu_submenu_clock.cancel();
        self.block_menu_hovered_trigger = BlockMenuSubmenu::None;
        self.block_menu_submenu_hovered = false;
        self.block_menu_safe_triangle = None;
        self.color_preset_editing = false;
        self.color_hex_editing = None;
        self.color_hex_error = None;
        if self.block_menu_submenu != BlockMenuSubmenu::None {
            self.block_menu_submenu = BlockMenuSubmenu::None;
            cx.notify();
        }
    }

    pub(super) fn apply_block_text_color(
        &mut self,
        block: BlockId,
        hex: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let mut style = self.visual_editor.read(cx).block_style(block);
        style.text_color = hex.as_deref().map(SharedString::from);
        self.visual_editor.update(cx, |editor, cx| {
            editor.set_block_style(block, style, cx);
        });
        self.recent_block_color = Some(RecentBlockColor::Text(hex));
        self.block_menu_for = None;
        self.dismiss_block_menu_submenu(cx);
        cx.notify();
    }

    pub(super) fn apply_block_bg_color(
        &mut self,
        block: BlockId,
        bg: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let mut style = self.visual_editor.read(cx).block_style(block);
        style.bg_color = bg.as_deref().map(SharedString::from);
        self.visual_editor.update(cx, |editor, cx| {
            editor.set_block_style(block, style, cx);
        });
        self.recent_block_color = Some(RecentBlockColor::Background(bg));
        self.block_menu_for = None;
        self.dismiss_block_menu_submenu(cx);
        cx.notify();
    }

    pub(super) fn apply_recent_block_color(
        &mut self,
        block: BlockId,
        recent: RecentBlockColor,
        cx: &mut Context<Self>,
    ) {
        match recent {
            RecentBlockColor::Text(hex) => self.apply_block_text_color(block, hex, cx),
            RecentBlockColor::Background(bg) => self.apply_block_bg_color(block, bg, cx),
        }
    }

    pub(super) fn open_block_menu_submenu(
        &mut self,
        kind: BlockMenuSubmenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.block_menu_submenu_clock.cancel();
        self.block_menu_safe_triangle = None;
        if self.block_menu_submenu != kind {
            if kind != BlockMenuSubmenu::Color {
                self.color_preset_editing = false;
                self.color_hex_editing = None;
                self.color_hex_error = None;
            }
            self.block_menu_submenu = kind;
            if kind != BlockMenuSubmenu::None {
                self.block_menu_last_submenu = kind;
                crate::ui::hide_window_tooltip(window, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn on_block_menu_submenu_trigger_hover(
        &mut self,
        kind: BlockMenuSubmenu,
        hovered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if hovered {
            self.block_menu_hovered_trigger = kind;
            if self.block_menu_submenu == kind {
                self.block_menu_safe_triangle = None;
                self.block_menu_submenu_clock.cancel();
                crate::ui::hide_window_tooltip(window, cx);
                return;
            }
            let protected = self.block_menu_submenu != BlockMenuSubmenu::None
                && !self.block_menu_submenu_hovered
                && self.block_menu_safe_triangle.is_some_and(|tri| {
                    self.mouse_pos.is_some_and(|pos| {
                        tri.protects(pos, self.pointer_velocity.last_position())
                    })
                });
            if !protected && crate::ui::is_instant_hover_modifier(window.modifiers()) {
                self.open_block_menu_submenu(kind, window, cx);
                return;
            }
            let delay = if protected {
                self.pointer_velocity
                    .swap_dwell_ms(Instant::now())
                    .max(folio_ui::SUBMENU_OPEN_DELAY_MS)
            } else if self.block_menu_submenu != BlockMenuSubmenu::None {
                self.pointer_velocity.swap_dwell_ms(Instant::now())
            } else {
                folio_ui::SUBMENU_OPEN_DELAY_MS
            };
            self.block_menu_submenu_clock.arm(|token| {
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(delay))
                        .await;
                    let _ = this.update_in(cx, |pane, window, cx| {
                        if !pane.block_menu_submenu_clock.is_current(token)
                            || pane.block_menu_hovered_trigger != kind
                            || pane.block_menu_submenu_hovered
                            || pane.block_menu_for.is_none()
                        {
                            return;
                        }
                        pane.open_block_menu_submenu(kind, window, cx);
                    });
                })
            });
        } else {
            if self.block_menu_hovered_trigger == kind {
                self.block_menu_hovered_trigger = BlockMenuSubmenu::None;
            }
            if self.block_menu_submenu == kind {
                // If GPUI already dispatched hover-enter on another submenu trigger
                // in the same frame, keep that trigger's pending switch timer intact.
                if self.block_menu_hovered_trigger != BlockMenuSubmenu::None {
                    return;
                }
                if !self.block_menu_submenu_hovered && self.color_hex_editing.is_none() {
                    if let (Some(pos), Some(bounds)) = (
                        self.mouse_pos,
                        self.block_menu_submenu_bounds.get(),
                    ) {
                        self.block_menu_safe_triangle =
                            SafeTriangle::from_panel(pos, bounds, 12.0);
                    }
                    self.schedule_block_menu_submenu_close(window, cx);
                }
            } else if self.block_menu_hovered_trigger == BlockMenuSubmenu::None {
                self.block_menu_submenu_clock.cancel();
            }
        }
    }

    pub(super) fn on_block_menu_submenu_hover(
        &mut self,
        hovered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.block_menu_submenu_hovered = hovered;
        if hovered {
            self.block_menu_safe_triangle = None;
            self.block_menu_submenu_clock.cancel();
        } else if self.block_menu_submenu != BlockMenuSubmenu::None
            && self.block_menu_hovered_trigger != self.block_menu_submenu
            && self.color_hex_editing.is_none()
        {
            self.schedule_block_menu_submenu_close(window, cx);
        }
    }

    pub(super) fn on_block_menu_sibling_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if !hovered
            || self.block_menu_submenu == BlockMenuSubmenu::None
            || self.block_menu_submenu_hovered
            || self.color_hex_editing.is_some()
        {
            return;
        }
        if let (Some(tri), Some(pos)) = (self.block_menu_safe_triangle, self.mouse_pos)
            && tri.protects(pos, self.pointer_velocity.last_position())
        {
            return;
        }
        let dwell = self.pointer_velocity.swap_dwell_ms(Instant::now());
        self.block_menu_submenu_clock.arm(|token| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(dwell))
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    if !pane.block_menu_submenu_clock.is_current(token) {
                        return;
                    }
                    if pane.block_menu_hovered_trigger == pane.block_menu_submenu
                        || pane.block_menu_submenu_hovered
                        || pane.color_hex_editing.is_some()
                    {
                        return;
                    }
                    if pane.block_menu_safe_triangle.is_some_and(|tri| {
                        pane.mouse_pos.is_some_and(|pos| {
                            tri.protects(pos, pane.pointer_velocity.last_position())
                        })
                    }) {
                        return;
                    }
                    pane.dismiss_block_menu_submenu(cx);
                });
            })
        });
    }

    fn schedule_block_menu_submenu_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.block_menu_submenu_clock.arm(|token| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(folio_ui::SUBMENU_LEAVE_GRACE_MS))
                    .await;
                let _ = this.update_in(cx, |pane, window, cx| {
                    if !pane.block_menu_submenu_clock.is_current(token) {
                        return;
                    }
                    if pane.block_menu_hovered_trigger == pane.block_menu_submenu
                        || pane.block_menu_submenu_hovered
                        || pane.color_hex_editing.is_some()
                    {
                        return;
                    }
                    let next_trigger = pane.block_menu_hovered_trigger;
                    if next_trigger != BlockMenuSubmenu::None && pane.block_menu_for.is_some() {
                        pane.open_block_menu_submenu(next_trigger, window, cx);
                        return;
                    }
                    let still_protected = pane.block_menu_safe_triangle.is_some_and(|tri| {
                        pane.mouse_pos.is_some_and(|pos| {
                            tri.protects(pos, pane.pointer_velocity.last_position())
                        })
                    });
                    if still_protected {
                        pane.block_menu_safe_triangle = None;
                        pane.schedule_block_menu_submenu_close(window, cx);
                        return;
                    }
                    pane.dismiss_block_menu_submenu(cx);
                });
            })
        });
    }

    pub(super) fn render_left_block_handle(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let submenu_scroll = window
            .use_keyed_state(("md-block-turn-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let color_scroll = window
            .use_keyed_state(("md-block-color-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let editor = self.visual_editor.read(cx);
        if self.source || editor.is_block_dragging() || editor.is_column_resizing() {
            return Vec::new();
        }
        let locked_block = self.block_menu_for.map(|menu| menu.block);
        let Some(target) = editor.block_handle_at_or_active(self.mouse_pos, locked_block) else {
            return Vec::new();
        };
        let Some(content) = editor.content_window_bounds() else {
            return Vec::new();
        };
        let target_id = target.block;
        let current_turn = target.turn_kind;
        let is_footnote = target.is_footnote;

        let badge_el: AnyElement = match current_turn {
            Some(BlockTurnTarget::TaskList) => crate::ui::icon(IconName::ListTodo)
                .w(px(12.))
                .h(px(12.))
                .into_any_element(),
            Some(BlockTurnTarget::OrderedList) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("1.")
                .into_any_element(),
            Some(BlockTurnTarget::BulletList) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("•")
                .into_any_element(),
            Some(BlockTurnTarget::Heading { level: 1 }) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("H1")
                .into_any_element(),
            Some(BlockTurnTarget::Heading { level: 2 }) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("H2")
                .into_any_element(),
            Some(BlockTurnTarget::Heading { level: 3 }) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("H3")
                .into_any_element(),
            Some(BlockTurnTarget::Heading { level: 4 }) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("H4")
                .into_any_element(),
            Some(BlockTurnTarget::Heading { .. }) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("H")
                .into_any_element(),
            Some(BlockTurnTarget::Blockquote) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("❝")
                .into_any_element(),
            Some(BlockTurnTarget::CodeBlock) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("<>")
                .into_any_element(),
            _ => {
                let text = match target.kind {
                    BlockKind::Table => "▦",
                    BlockKind::Custom => "∑",
                    _ => "T",
                };
                div()
                    .font_family("Georgia")
                    .font_semibold()
                    .text_xs()
                    .child(text)
                    .into_any_element()
            }
        };

        // Column 0 / top-level blocks anchor in the left page gutter; inner columns (col > 0)
        // place a compact six-dot handle directly inside the inter-column gutter.
        let inner_col_handle = target
            .column_bounds
            .filter(|col_b| target.in_column && (col_b.left() - content.left()).abs() >= px(8.));
        let anchor_left = match inner_col_handle {
            Some(col_b) => col_b.left() - pane_origin.x,
            None => content.left() - pane_origin.x,
        };
        let block_top = target.first_line_bounds.top() - pane_origin.y;
        let (rel_x, rel_y, show_badge) = left_block_handle_layout(
            anchor_left,
            block_top,
            target.kind == BlockKind::Table,
            inner_col_handle.is_some(),
        );
        if rel_y < px(-12.) || rel_y > pane_size.height - px(12.) {
            return Vec::new();
        }

        let open_menu = self.block_menu_for.filter(|menu| menu.block == target_id);
        let palette = crate::theme::palette();
        let text_fg = gpui_kit::rgb(palette.text);
        let muted_fg = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let pressed_bg = gpui_kit::rgb(palette.pressed);
        let selection_bg = gpui_kit::rgb(palette.selection);
        let accent_fg = gpui_kit::rgb(palette.accent);
        let handle_hover_bg = palette.accent_alpha(0.12);
        let handle_active_bg = palette.accent_alpha(0.20);
        let danger_fg = gpui_kit::rgb(palette.danger);
        let danger_hover_bg = palette.danger_surface();

        let handle = div()
            .id("md-block-gutter-handle")
            .absolute()
            .left(rel_x)
            .top(rel_y)
            .h(px(24.))
            .px(SPACING.inline_tight)
            .rounded(RADIUS.chip)
            .flex()
            .items_center()
            .gap(SPACING.inline_tight)
            .cursor(if is_footnote {
                CursorStyle::PointingHand
            } else {
                folio_ui::REORDER_HOVER_CURSOR
            })
            .text_color(accent_fg)
            .when(open_menu.is_some(), move |s| s.bg(handle_hover_bg))
            .hover(move |s| s.bg(handle_hover_bg))
            .active(move |s| s.bg(handle_active_bg))
            .when(show_badge, |handle| {
                handle.child(div().w(px(16.)).flex().justify_center().child(badge_el))
            })
            .when(!is_footnote, |handle| {
                handle.child(crate::ui::icon(IconName::GripVertical))
            })
            .on_mouse_down(MouseButton::Left, cx.listener(move |pane, event: &MouseDownEvent, _, cx| {
                // Only arm the drag here. A press below the drag threshold is still a menu click.
                if !is_footnote {
                    pane.visual_editor.update(cx, |editor, _| {
                        editor.arm_block_target_drag(target_id, event.position);
                    });
                }
                cx.stop_propagation();
            }))
            .on_click(cx.listener(move |pane, _, _, cx| {
                if pane.visual_editor.read(cx).is_block_dragging() {
                    return;
                }
                if pane.block_menu_for.is_some_and(|menu| menu.block == target_id) {
                    pane.block_menu_for = None;
                    pane.dismiss_block_menu_submenu(cx);
                } else {
                    pane.block_menu_for = Some(BlockMenuAnchor { block: target_id, indent_y: None });
                    pane.dismiss_block_menu_submenu(cx);
                }
                cx.notify();
            }));

        if let Some(menu) = open_menu {
            let can_turn = current_turn.is_some();
            let can_color = !is_footnote && !matches!(target.kind, BlockKind::FrontMatter);
            let current_style = editor.block_style(target_id);
            let is_list_item = matches!(target.kind, BlockKind::ListItem { .. });
            let can_indent = is_list_item && editor.can_indent_list_item(target_id);
            let owning_columns = editor.columns_of_block(target_id).map(|(cols, _)| cols);
            let turn_open = can_turn && self.block_menu_submenu == BlockMenuSubmenu::Turn;
            let color_open = can_color && self.block_menu_submenu == BlockMenuSubmenu::Color;
            let any_submenu_open = turn_open || color_open;
            let active_submenu = if turn_open {
                BlockMenuSubmenu::Turn
            } else if color_open {
                BlockMenuSubmenu::Color
            } else {
                self.block_menu_last_submenu
            };
            let button_size = px(30.);
            let card_padding = SPACING.inline_tight;
            let row_gap = SPACING.inline_tight;
            let primary_w = button_size + card_padding * 2. + px(2.);
            let submenu_w = match active_submenu {
                BlockMenuSubmenu::Turn => px(164.),
                BlockMenuSubmenu::Color => px(196.),
                BlockMenuSubmenu::None => px(180.),
            };
            let gap_w = SPACING.inline;
            let extra_buttons = u8::from(can_turn)
                + u8::from(can_color)
                + 2 * u8::from(is_list_item)
                + 2 * u8::from(owning_columns.is_some());
            let primary_h = primary_w + (button_size + row_gap) * f32::from(extra_buttons);
            let below_y = rel_y + px(26.);
            let primary_y = menu.indent_y.map_or_else(
                || {
                    if below_y + primary_h <= pane_size.height - SPACING.inline {
                        below_y
                    } else {
                        (rel_y - primary_h - SPACING.inline_tight).max(SPACING.inline)
                    }
                },
                |y| {
                    y.min(
                        (pane_size.height - primary_h - SPACING.inline)
                            .max(SPACING.inline),
                    )
                },
            );
            let menu_x = rel_x.min(
                (pane_size.width - primary_w - SPACING.inset).max(SPACING.inline),
            );

            let mut primary_card = crate::ui::popover_card("md-block-action-menu")
                .w(primary_w)
                .p(card_padding)
                .flex()
                .flex_col()
                .gap(row_gap);

            if can_turn {
                primary_card = primary_card
                    .child(
                        div()
                            .id("block-menu-turn-into")
                            .aria_label(crate::i18n::markdown::BLOCK_ACTION_TURN_INTO.get())
                            .when(!turn_open, |el| {
                                el.folio_tooltip(
                                    "md-block-menu",
                                    crate::i18n::markdown::BLOCK_ACTION_TURN_INTO.get(),
                                )
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(button_size)
                            .rounded(RADIUS.control)
                            .cursor_pointer()
                            .when(turn_open, move |s| s.bg(selection_bg))
                            .hover(move |s| s.bg(hover_bg))
                            .active(move |s| s.bg(pressed_bg))
                            .child(
                                crate::ui::icon(IconName::RefreshCw)
                                    .w(px(15.))
                                    .h(px(15.))
                                    .text_color(if turn_open { text_fg } else { muted_fg }),
                            )
                            .on_hover(cx.listener(|pane, hovered: &bool, window, cx| {
                                pane.on_block_menu_submenu_trigger_hover(
                                    BlockMenuSubmenu::Turn,
                                    *hovered,
                                    window,
                                    cx,
                                );
                            }))
                            .on_click(cx.listener(|pane, _, window, cx| {
                                pane.open_block_menu_submenu(BlockMenuSubmenu::Turn, window, cx);
                            })),
                    );
            }

            if can_color {
                let has_color = !current_style.is_empty();
                primary_card = primary_card.child(
                    div()
                        .id("block-menu-color")
                        .aria_label(crate::i18n::markdown::BLOCK_ACTION_COLOR.get())
                        .when(!color_open, |el| {
                            el.folio_tooltip(
                                "md-block-menu",
                                crate::i18n::markdown::BLOCK_ACTION_COLOR.get(),
                            )
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(button_size)
                        .rounded(RADIUS.control)
                        .cursor_pointer()
                        .when(color_open, move |s| s.bg(selection_bg))
                        .hover(move |s| s.bg(hover_bg))
                        .active(move |s| s.bg(pressed_bg))
                        .child(
                            crate::ui::icon(IconName::Palette)
                                .w(px(15.))
                                .h(px(15.))
                                .text_color(if color_open || has_color {
                                    accent_fg
                                } else {
                                    muted_fg
                                }),
                        )
                        .on_hover(cx.listener(|pane, hovered: &bool, window, cx| {
                            pane.on_block_menu_submenu_trigger_hover(
                                BlockMenuSubmenu::Color,
                                *hovered,
                                window,
                                cx,
                            );
                        }))
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.open_block_menu_submenu(BlockMenuSubmenu::Color, window, cx);
                        })),
                );
            }

            if is_list_item {
                primary_card = primary_card.children(
                    [
                        (
                            "block-menu-indent",
                            crate::i18n::markdown::BLOCK_ACTION_INDENT.get(),
                            IconName::ListIndentIncrease,
                            false,
                            can_indent,
                        ),
                        (
                            "block-menu-outdent",
                            crate::i18n::markdown::BLOCK_ACTION_OUTDENT.get(),
                            IconName::ListIndentDecrease,
                            true,
                            true,
                        ),
                    ]
                    .into_iter()
                    .map(|(id, label, icon, outdent, enabled)| {
                        div()
                            .id(id)
                            .aria_label(label)
                            .folio_tooltip("md-block-menu", label)
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(button_size)
                            .rounded(RADIUS.control)
                            .child(
                                crate::ui::icon(icon)
                                    .w(px(15.))
                                    .h(px(15.))
                                    .text_color(muted_fg),
                            )
                            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                                pane.on_block_menu_sibling_hover(*hovered, cx);
                            }))
                            .when(!enabled, |row| row.opacity(0.4))
                            .when(enabled, |row| {
                                row.cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .active(move |s| s.bg(pressed_bg))
                                    .on_click(cx.listener(move |pane, _, window, cx| {
                                        pane.block_menu_for = Some(BlockMenuAnchor {
                                            block: target_id,
                                            indent_y: Some(primary_y),
                                        });
                                        pane.dismiss_block_menu_submenu(cx);
                                        pane.visual_editor.update(cx, |editor, cx| {
                                            editor.change_list_item_indent(target_id, outdent, cx);
                                        });
                                        pane.defer_focus_visual(window, cx);
                                        cx.notify();
                                    }))
                            })
                    }),
                );
            }

            if editor.is_standalone_image_block(target_id) {
                primary_card = primary_card.child(
                    div()
                        .id("block-menu-image-caption")
                        .aria_label(crate::i18n::markdown::BLOCK_ACTION_IMAGE_CAPTION.get())
                        .folio_tooltip(
                            "md-block-menu",
                            crate::i18n::markdown::BLOCK_ACTION_IMAGE_CAPTION.get(),
                        )
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(button_size)
                        .rounded(RADIUS.control)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .active(move |s| s.bg(pressed_bg))
                        .child(
                            crate::ui::icon(IconName::TextQuote)
                                .w(px(15.))
                                .h(px(15.))
                                .text_color(muted_fg),
                        )
                        .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                            pane.on_block_menu_sibling_hover(*hovered, cx);
                        }))
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            pane.block_menu_for = None;
                            pane.dismiss_block_menu_submenu(cx);
                            pane.visual_editor.update(cx, |editor, cx| {
                                editor.edit_image_caption_for_block(target_id, window, cx);
                            });
                            cx.notify();
                        })),
                );
            }

            if let Some(cols_id) = owning_columns {
                primary_card = primary_card
                    .child(
                        div()
                            .id("block-menu-move-out-column")
                            .aria_label(crate::i18n::markdown::BLOCK_ACTION_MOVE_OUT_OF_COLUMN.get())
                            .folio_tooltip(
                                "md-block-menu",
                                crate::i18n::markdown::BLOCK_ACTION_MOVE_OUT_OF_COLUMN.get(),
                            )
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(button_size)
                            .rounded(RADIUS.control)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .active(move |s| s.bg(pressed_bg))
                            .child(
                                crate::ui::icon(IconName::ListIndentDecrease)
                                    .w(px(15.))
                                    .h(px(15.))
                                    .text_color(muted_fg),
                            )
                            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                                pane.on_block_menu_sibling_hover(*hovered, cx);
                            }))
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.block_menu_for = None;
                                pane.dismiss_block_menu_submenu(cx);
                                pane.visual_editor.update(cx, |editor, cx| {
                                    editor.move_block_out_of_column(target_id, cx);
                                });
                                pane.defer_focus_visual(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("block-menu-unwrap-columns")
                            .aria_label(crate::i18n::markdown::BLOCK_ACTION_UNWRAP_COLUMNS.get())
                            .folio_tooltip(
                                "md-block-menu",
                                crate::i18n::markdown::BLOCK_ACTION_UNWRAP_COLUMNS.get(),
                            )
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(button_size)
                            .rounded(RADIUS.control)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .active(move |s| s.bg(pressed_bg))
                            .child(
                                crate::ui::icon(IconName::Columns2)
                                    .w(px(15.))
                                    .h(px(15.))
                                    .text_color(muted_fg),
                            )
                            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                                pane.on_block_menu_sibling_hover(*hovered, cx);
                            }))
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.block_menu_for = None;
                                pane.dismiss_block_menu_submenu(cx);
                                pane.visual_editor.update(cx, |editor, cx| {
                                    editor.unwrap_columns(cols_id, cx);
                                });
                                pane.defer_focus_visual(window, cx);
                                cx.notify();
                            })),
                    );
            }

            primary_card = primary_card.child(
                div()
                    .id("block-menu-delete")
                    .aria_label(crate::i18n::markdown::BLOCK_ACTION_DELETE.get())
                    .folio_tooltip("md-block-menu", crate::i18n::markdown::BLOCK_ACTION_DELETE.get())
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(button_size)
                    .rounded(RADIUS.control)
                    .cursor_pointer()
                    .hover(move |s| s.bg(danger_hover_bg))
                    .active(move |s| s.bg(danger_hover_bg))
                    .child(
                        crate::ui::icon(IconName::Trash)
                            .w(px(15.))
                            .h(px(15.))
                            .text_color(danger_fg),
                    )
                    .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                        pane.on_block_menu_sibling_hover(*hovered, cx);
                    }))
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        pane.block_menu_for = None;
                        pane.dismiss_block_menu_submenu(cx);
                        pane.visual_editor.update(cx, |editor, cx| {
                            editor.delete_block_target(target_id, cx);
                        });
                        pane.defer_focus_visual(window, cx);
                        cx.notify();
                    })),
            );

            let submenu_sample = {
                let mut presence = self.block_menu_submenu_presence.borrow_mut();
                if presence.should_render(any_submenu_open) {
                    let s = crate::ui::sample_presence(
                        &mut presence,
                        any_submenu_open,
                        crate::ui::motion::SUBMENU,
                        window,
                    );
                    if any_submenu_open || s.active || s.raw > 0.0 {
                        Some(s)
                    } else {
                        None
                    }
                } else {
                    None
                }
            };

            let sub_max_h = (pane_size.height - px(24.)).clamp(px(180.), px(520.));
            let active_submenu_card = submenu_sample.and_then(|sample| {
                match active_submenu {
                    BlockMenuSubmenu::Turn if can_turn => {
                        let turn_items: &[(&str, BlockTurnTarget, IconName)] = &[
                            (crate::i18n::markdown::BLOCK_TEXT.get(), BlockTurnTarget::Paragraph, IconName::Type),
                            (crate::i18n::markdown::BLOCK_H1.get(), BlockTurnTarget::Heading { level: 1 }, IconName::Heading1),
                            (crate::i18n::markdown::BLOCK_H2.get(), BlockTurnTarget::Heading { level: 2 }, IconName::Heading2),
                            (crate::i18n::markdown::BLOCK_H3.get(), BlockTurnTarget::Heading { level: 3 }, IconName::Heading3),
                            (crate::i18n::markdown::BLOCK_H4.get(), BlockTurnTarget::Heading { level: 4 }, IconName::Heading4),
                            (crate::i18n::markdown::BLOCK_BULLET.get(), BlockTurnTarget::BulletList, IconName::List),
                            (crate::i18n::markdown::BLOCK_ORDERED.get(), BlockTurnTarget::OrderedList, IconName::ListOrdered),
                            (crate::i18n::markdown::BLOCK_TODO.get(), BlockTurnTarget::TaskList, IconName::ListTodo),
                            (crate::i18n::markdown::BLOCK_QUOTE.get(), BlockTurnTarget::Blockquote, IconName::TextQuote),
                            (crate::i18n::markdown::BLOCK_CODE.get(), BlockTurnTarget::CodeBlock, IconName::CodeXml),
                        ];
                        let rows = turn_items.iter().enumerate().map(|(ix, (label, to, ic))| {
                            let is_current = current_turn == Some(*to);
                            let target_kind = *to;
                            div()
                                .id(("block-turn-item", ix))
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(SPACING.inline)
                                .h(px(30.))
                                .rounded(RADIUS.control)
                                .cursor_pointer()
                                .when(is_current, move |s| {
                                    s.bg(selection_bg).active(move |a| a.bg(pressed_bg))
                                })
                                .when(!is_current, move |s| {
                                    s.hover(move |h| h.bg(hover_bg))
                                        .active(move |a| a.bg(pressed_bg))
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline)
                                        .child(
                                            div()
                                                .w(px(18.))
                                                .h(px(18.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_color(if is_current { text_fg } else { muted_fg })
                                                .child(crate::ui::icon(*ic).w(px(14.)).h(px(14.))),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .text_color(text_fg)
                                                .child(*label),
                                        ),
                                )
                                .when(is_current, |el| {
                                    el.child(
                                        crate::ui::icon(IconName::Check)
                                            .w(px(14.))
                                            .h(px(14.))
                                            .text_color(accent_fg),
                                    )
                                })
                                .on_click(cx.listener(move |pane, _, window, cx| {
                                    pane.block_menu_for = None;
                                    pane.dismiss_block_menu_submenu(cx);
                                    pane.visual_editor.update(cx, |editor, cx| {
                                        editor.turn_block_into(target_id, target_kind, cx);
                                    });
                                    pane.defer_focus_visual(window, cx);
                                    cx.notify();
                                }))
                        });
                        let card = div()
                            .id("md-block-turn-submenu")
                            .w(submenu_w)
                            .p(SPACING.inline_tight)
                            .rounded(RADIUS.card)
                            .bg(palette.elevated_surface())
                            .border_1()
                            .border_color(palette.card_border())
                            .shadow(palette.popover_shadow())
                            .text_color(text_fg)
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .relative()
                                    .child(
                                        div()
                                            .id("md-block-turn-submenu-items")
                                            .max_h(sub_max_h)
                                            .overflow_y_scroll()
                                            .track_scroll(&submenu_scroll)
                                            .on_scroll(|_, _, cx| cx.stop_propagation())
                                            .pr(px(8.))
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .children(rows),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .child(crate::ui::scrollbar_vertical_popover(&submenu_scroll)),
                                    ),
                            );
                        let est_h = (px(turn_items.len() as f32 * 32. + 10.)).min(sub_max_h + px(10.));
                        Some((card, sample, est_h))
                    }
                    BlockMenuSubmenu::Color if can_color => {
                        let card = self.render_block_color_submenu(
                            target_id,
                            &current_style,
                            submenu_w,
                            sub_max_h,
                            &color_scroll,
                            cx,
                        );
                        let mut est = 10.0
                            + 24.0
                            + (1 + self.settings.text_color_presets.len()) as f32 * 30.0
                            + 10.0
                            + 22.0
                            + (1 + HIGHLIGHT_COLORS.len()) as f32 * 30.0;
                        if self.recent_block_color.is_some() {
                            est += 62.0;
                        }
                        if self.color_preset_editing {
                            est += 30.0;
                        }
                        if self.color_hex_editing.is_some() {
                            est += 36.0;
                        }
                        let est_h = px(est).min(sub_max_h + px(10.));
                        Some((card, sample, est_h))
                    }
                    _ => None,
                }
            });

            let mut out = vec![
                handle.into_any_element(),
                deferred(
                    div()
                        .absolute()
                        .left(menu_x)
                        .top(primary_y)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .child(crate::ui::popover_enter(
                            primary_card,
                            ("md-block-menu-pop", target_id.as_u64() as usize),
                            crate::ui::PopoverDirection::Down,
                        )),
                )
                .into_any_element(),
            ];

            if let Some((sub, sample, sub_h)) = active_submenu_card {
                let trigger_index = match active_submenu {
                    BlockMenuSubmenu::Color if can_turn => 1.0,
                    _ => 0.0,
                };
                let trigger_center_y = primary_y
                    + card_padding
                    + button_size * 0.5
                    + (button_size + row_gap) * trigger_index;
                let max_sub_y = (pane_size.height - sub_h - SPACING.inline).max(SPACING.inline);
                let sub_y = (trigger_center_y - sub_h * 0.5).clamp(SPACING.inline, max_sub_y);
                let fits_right =
                    menu_x + primary_w + gap_w + submenu_w
                        <= pane_size.width - SPACING.inline;
                let direction = if fits_right {
                    crate::ui::PopoverDirection::Right
                } else {
                    crate::ui::PopoverDirection::Left
                };
                let sub_left = if fits_right {
                    menu_x + primary_w
                } else {
                    (menu_x - gap_w - submenu_w).max(SPACING.inline)
                };
                let bounds_cell = self.block_menu_submenu_bounds.clone();
                let reduce_motion = cx.reduce_motion();
                let posed = crate::ui::popover_pose_motion(
                    div()
                        .relative()
                        .child(sub)
                        .child(
                            canvas(
                                move |bounds, _, _| {
                                    bounds_cell.set(Some(bounds));
                                },
                                |_, (), _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        ),
                    direction,
                    4.0,
                    sample,
                    reduce_motion,
                );
                out.push(
                    deferred(
                        div()
                            .id("md-block-submenu-bridge")
                            .absolute()
                            .left(sub_left)
                            .top(sub_y)
                            .when(fits_right, |el| el.pl(gap_w))
                            .when(!fits_right, |el| el.pr(gap_w))
                            .occlude()
                            .on_hover(cx.listener(|pane, hovered: &bool, window, cx| {
                                pane.on_block_menu_submenu_hover(*hovered, window, cx);
                            }))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_scroll(|_, _, cx| cx.stop_propagation())
                            .child(posed),
                    )
                    .into_any_element(),
                );
            }

            return out;
        }

        vec![handle.into_any_element()]
    }

    fn render_block_color_submenu(
        &self,
        target_id: BlockId,
        current_style: &markdown_editor::BlockStyle,
        submenu_w: Pixels,
        sub_max_h: Pixels,
        scroll_handle: &ScrollHandle,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = crate::theme::palette();
        let is_dark = gpui_kit::base::Theme::global(cx).tokens.colors.background.l < 0.5;
        let text_fg: Hsla = gpui_kit::rgb(palette.text).into();
        let muted_fg: Hsla = gpui_kit::rgb(palette.muted).into();
        let hover_bg = gpui_kit::rgb(palette.hover);
        let pressed_bg = gpui_kit::rgb(palette.pressed);
        let accent_fg: Hsla = gpui_kit::rgb(palette.accent).into();
        let border_col: Hsla = palette.card_border().into();
        let surface_bg: Hsla = gpui_kit::rgb(palette.surface).into();
        let divider_col = gpui_kit::rgb(palette.divider);

        let a_badge = |fg: Hsla, active: bool| {
            let tint_border = if active { fg.opacity(0.45) } else { border_col };
            let badge_bg = if active { fg.opacity(0.10) } else { surface_bg };
            div()
                .w(px(20.))
                .h(px(20.))
                .rounded(px(5.))
                .border_1()
                .border_color(tint_border)
                .bg(badge_bg)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .child("A")
        };

        let bg_badge = |fill: Hsla, ring: Hsla| {
            div()
                .w(px(20.))
                .h(px(20.))
                .rounded(px(5.))
                .border_1()
                .border_color(ring)
                .bg(fill)
        };

        let mut list = div()
            .id("md-block-color-submenu-items")
            .max_h(sub_max_h)
            .overflow_y_scroll()
            .track_scroll(scroll_handle)
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .pr(px(8.))
            .flex()
            .flex_col()
            .gap(px(2.));

        // Section 0: Recently used (Notion-style, with Ctrl+Shift+H hint)
        if let Some(recent) = &self.recent_block_color {
            let recent_action = recent.clone();
            let (badge, label): (AnyElement, SharedString) = match recent {
                RecentBlockColor::Text(None) => (
                    a_badge(text_fg, false).into_any_element(),
                    crate::i18n::markdown::BLOCK_COLOR_DEFAULT_TEXT.get().into(),
                ),
                RecentBlockColor::Text(Some(hex)) => {
                    let style = markdown_editor::BlockStyle {
                        text_color: Some(hex.clone().into()),
                        bg_color: None,
                    };
                    let fg = style.resolve_text_color(is_dark).unwrap_or(text_fg);
                    (a_badge(fg, true).into_any_element(), text_color_label(hex))
                }
                RecentBlockColor::Background(None) => (
                    bg_badge(surface_bg, border_col).into_any_element(),
                    crate::i18n::markdown::BLOCK_COLOR_DEFAULT_BG.get().into(),
                ),
                RecentBlockColor::Background(Some(name)) => {
                    let fill: Hsla = markdown_editor::block_bg_rgb(name, is_dark)
                        .map(|r| gpui_kit::rgb(r).into())
                        .unwrap_or(surface_bg);
                    let ring: Hsla = HIGHLIGHT_COLORS
                        .iter()
                        .find(|(n, _, _)| *n == name.as_str())
                        .map(|(_, _, ui_rgb)| Hsla::from(gpui_kit::rgb(*ui_rgb)).opacity(0.45))
                        .unwrap_or(border_col);
                    (bg_badge(fill, ring).into_any_element(), bg_color_label(name).into())
                }
            };
            list = list
                .child(
                    div()
                        .px(SPACING.inline)
                        .pt(px(4.))
                        .pb(px(2.))
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(muted_fg)
                        .child(crate::i18n::markdown::BLOCK_COLOR_RECENT.get()),
                )
                .child(
                    div()
                        .id("block-color-recent")
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(SPACING.inline)
                        .h(px(28.))
                        .rounded(RADIUS.control)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .active(move |s| s.bg(pressed_bg))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(badge)
                                .child(div().text_size(px(12.5)).text_color(text_fg).child(label)),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(muted_fg)
                                .child("Ctrl+⇧+H"),
                        )
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            pane.apply_recent_block_color(target_id, recent_action.clone(), cx);
                            pane.defer_focus_visual(window, cx);
                        })),
                )
                .child(div().my(px(4.)).mx(SPACING.inline).h(px(1.)).bg(divider_col));
        }

        // Section 1: Text color (existing presets + custom color management)
        let presets = &self.settings.text_color_presets;
        let at_limit = presets.len() >= crate::model::MAX_TEXT_COLOR_PRESETS;
        let editing_presets = self.color_preset_editing;

        list = list.child(
            div()
                .px(SPACING.inline)
                .pt(px(4.))
                .pb(px(2.))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(muted_fg)
                        .child(crate::i18n::markdown::BLOCK_COLOR_TEXT_SECTION.get()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .when(editing_presets, |el| {
                            el.child(
                                div()
                                    .id("block-color-preset-reset")
                                    .px(px(5.))
                                    .py(px(1.))
                                    .rounded(RADIUS.chip)
                                    .text_size(px(11.))
                                    .text_color(muted_fg)
                                    .hover(move |s| s.bg(hover_bg))
                                    .cursor_pointer()
                                    .child(crate::i18n::markdown::COLOR_PRESET_RESET.get())
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.reset_color_presets(cx);
                                    })),
                            )
                        })
                        .child(
                            div()
                                .id("block-color-preset-edit")
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(RADIUS.chip)
                                .text_size(px(11.))
                                .text_color(if editing_presets { accent_fg } else { muted_fg })
                                .hover(move |s| s.bg(hover_bg))
                                .cursor_pointer()
                                .child(if editing_presets {
                                    crate::i18n::markdown::COLOR_PRESETS_DONE.get()
                                } else {
                                    crate::i18n::markdown::COLOR_PRESETS_EDIT.get()
                                })
                                .on_click(cx.listener(|pane, _, _, cx| {
                                    pane.color_preset_editing = !pane.color_preset_editing;
                                    if !pane.color_preset_editing {
                                        pane.color_hex_editing = None;
                                        pane.color_hex_error = None;
                                    }
                                    cx.notify();
                                })),
                        ),
                ),
        );

        let is_default_text = current_style.text_color.is_none();
        list = list.child(
            div()
                .id("block-color-text-default")
                .flex()
                .items_center()
                .justify_between()
                .px(SPACING.inline)
                .h(px(28.))
                .rounded(RADIUS.control)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .active(move |s| s.bg(pressed_bg))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .child(a_badge(text_fg, false))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(text_fg)
                                .child(crate::i18n::markdown::BLOCK_COLOR_DEFAULT_TEXT.get()),
                        ),
                )
                .when(is_default_text, |el| {
                    el.child(
                        crate::ui::icon(IconName::Check)
                            .w(px(14.))
                            .h(px(14.))
                            .text_color(accent_fg),
                    )
                })
                .on_click(cx.listener(move |pane, _, window, cx| {
                    pane.apply_block_text_color(target_id, None, cx);
                    pane.defer_focus_visual(window, cx);
                })),
        );

        for (ix, hex) in presets.iter().enumerate() {
            let hex_owned = hex.clone();
            let is_selected = current_style.text_color.as_deref() == Some(hex.as_str());
            let resolved_fg = markdown_editor::BlockStyle {
                text_color: Some(hex.clone().into()),
                bg_color: None,
            }
            .resolve_text_color(is_dark)
            .unwrap_or(text_fg);
            let label = text_color_label(hex);
            let mut row = div()
                .id(("block-color-text", ix))
                .flex()
                .items_center()
                .justify_between()
                .px(SPACING.inline)
                .h(px(28.))
                .rounded(RADIUS.control)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .active(move |s| s.bg(pressed_bg))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .child(a_badge(resolved_fg, is_selected))
                        .child(div().text_size(px(12.5)).text_color(text_fg).child(label)),
                );
            if editing_presets {
                row = row.child(
                    div()
                        .id(("block-color-text-del", ix))
                        .w(px(20.))
                        .h(px(20.))
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(move |s| s.bg(pressed_bg))
                        .cursor_pointer()
                        .child(
                            crate::ui::icon(IconName::Close)
                                .w(px(11.))
                                .h(px(11.))
                                .text_color(muted_fg),
                        )
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            cx.stop_propagation();
                            pane.delete_color_preset(ix, cx);
                        })),
                );
            } else if is_selected {
                row = row.child(
                    crate::ui::icon(IconName::Check)
                        .w(px(14.))
                        .h(px(14.))
                        .text_color(accent_fg),
                );
            }
            list = list.child(row.on_click(cx.listener(move |pane, _, window, cx| {
                if pane.color_preset_editing {
                    pane.open_color_hex_editor(Some(ix), hex_owned.clone(), window, cx);
                } else {
                    pane.apply_block_text_color(target_id, Some(hex_owned.clone()), cx);
                    pane.defer_focus_visual(window, cx);
                }
            })));
        }

        if editing_presets && !at_limit {
            list = list.child(
                div()
                    .id("block-color-preset-add")
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .px(SPACING.inline)
                    .h(px(30.))
                    .rounded(RADIUS.control)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .child(
                        div()
                            .w(px(22.))
                            .h(px(22.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(border_col)
                            .bg(surface_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                crate::ui::icon(IconName::Plus)
                                    .w(px(12.))
                                    .h(px(12.))
                                    .text_color(muted_fg),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(muted_fg)
                            .child(crate::i18n::markdown::COLOR_PRESET_ADD.get()),
                    )
                    .on_click(cx.listener(|pane, _, window, cx| {
                        pane.open_color_hex_editor(None, "#".to_owned(), window, cx);
                    })),
            );
        }

        if self.color_hex_editing.is_some() {
            let preview_rgb =
                crate::model::parse_rgb_hex(self.color_hex_input.read(cx).value().as_ref());
            list = list.child(
                div()
                    .px(SPACING.inline)
                    .py(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .w(px(16.))
                                    .h(px(16.))
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .bg(gpui_kit::rgb(preview_rgb.unwrap_or(palette.surface)))
                                    .border_1()
                                    .border_color(if preview_rgb.is_some() {
                                        border_col
                                    } else {
                                        gpui_kit::rgb(palette.danger).into()
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(crate::ui::TextField::new(&self.color_hex_input).compact()),
                            )
                            .child(
                                div()
                                    .id("block-color-hex-save")
                                    .w(px(22.))
                                    .h(px(22.))
                                    .rounded(RADIUS.chip)
                                    .bg(accent_fg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .child(
                                        crate::ui::icon(IconName::Check)
                                            .w(px(12.))
                                            .h(px(12.))
                                            .text_color(gpui_kit::rgb(0xffffff)),
                                    )
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.commit_color_preset_input(cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id("block-color-hex-cancel")
                                    .w(px(22.))
                                    .h(px(22.))
                                    .rounded(RADIUS.chip)
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .child(
                                        crate::ui::icon(IconName::Close)
                                            .w(px(12.))
                                            .h(px(12.))
                                            .text_color(muted_fg),
                                    )
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.color_hex_editing = None;
                                        pane.color_hex_error = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when_some(self.color_hex_error.clone(), |col, err| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(gpui_kit::rgb(palette.danger))
                                .child(err),
                        )
                    }),
            );
        }

        // Divider + Section 2: Background color (existing 5 HIGHLIGHT_COLORS)
        let is_default_bg = current_style.bg_color.is_none();
        list = list
            .child(div().my(px(4.)).mx(SPACING.inline).h(px(1.)).bg(divider_col))
            .child(
                div()
                    .px(SPACING.inline)
                    .pt(px(2.))
                    .pb(px(2.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted_fg)
                    .child(crate::i18n::markdown::BLOCK_COLOR_BG_SECTION.get()),
            )
            .child(
                div()
                    .id("block-color-bg-default")
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(SPACING.inline)
                    .h(px(28.))
                    .rounded(RADIUS.control)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(pressed_bg))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(bg_badge(surface_bg, border_col))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(text_fg)
                                    .child(crate::i18n::markdown::BLOCK_COLOR_DEFAULT_BG.get()),
                            ),
                    )
                    .when(is_default_bg, |el| {
                        el.child(
                            crate::ui::icon(IconName::Check)
                                .w(px(14.))
                                .h(px(14.))
                                .text_color(accent_fg),
                        )
                    })
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        pane.apply_block_bg_color(target_id, None, cx);
                        pane.defer_focus_visual(window, cx);
                    })),
            );

        for (ix, (name, _, ui_rgb)) in HIGHLIGHT_COLORS.iter().enumerate() {
            let cname = (*name).to_owned();
            let is_selected = current_style.bg_color.as_deref() == Some(*name);
            let fill: Hsla = markdown_editor::block_bg_rgb(name, is_dark)
                .map(|r| gpui_kit::rgb(r).into())
                .unwrap_or(surface_bg);
            let ring: Hsla =
                Hsla::from(gpui_kit::rgb(*ui_rgb)).opacity(if is_selected { 0.65 } else { 0.35 });
            list = list.child(
                div()
                    .id(("block-color-bg", ix))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(SPACING.inline)
                    .h(px(28.))
                    .rounded(RADIUS.control)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(pressed_bg))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(bg_badge(fill, ring))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(text_fg)
                                    .child(bg_color_label(name)),
                            ),
                    )
                    .when(is_selected, |el| {
                        el.child(
                            crate::ui::icon(IconName::Check)
                                .w(px(14.))
                                .h(px(14.))
                                .text_color(accent_fg),
                        )
                    })
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        pane.apply_block_bg_color(target_id, Some(cname.clone()), cx);
                        pane.defer_focus_visual(window, cx);
                    })),
            );
        }

        div()
            .id("md-block-color-submenu")
            .w(submenu_w)
            .p(SPACING.inline_tight)
            .rounded(RADIUS.card)
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(border_col)
            .shadow(palette.popover_shadow())
            .text_color(text_fg)
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .child(list)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(crate::ui::scrollbar_vertical_popover(scroll_handle)),
                    ),
            )
    }
}

pub(super) fn left_block_handle_layout(
    anchor_left: Pixels,
    block_top: Pixels,
    is_table: bool,
    is_inner_col: bool,
) -> (Pixels, Pixels, bool) {
    let right_clearance = if is_table { px(14.) } else { px(4.) };
    let safe_right = anchor_left - right_clearance;
    let inline_top = block_top + px(1.);
    if !is_inner_col && safe_right >= px(46.) {
        (safe_right - px(42.), inline_top, true)
    } else if safe_right >= px(28.) {
        (safe_right - px(24.), inline_top, false)
    } else if is_table {
        (
            (anchor_left - px(2.)).max(px(4.)),
            (block_top - px(24.)).max(px(2.)),
            !is_inner_col,
        )
    } else {
        (px(4.), inline_top, false)
    }
}