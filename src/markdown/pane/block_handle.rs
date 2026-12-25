//! Left block gutter drag handle, block action menu, and turn-into submenu.

use super::*;

impl MarkdownPane {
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
                    pane.block_menu_turn_open = false;
                } else {
                    pane.block_menu_for = Some(BlockMenuAnchor { block: target_id, indent_y: None });
                    pane.block_menu_turn_open = false;
                }
                cx.notify();
            }));

        if let Some(menu) = open_menu {
            let can_turn = current_turn.is_some();
            let is_list_item = matches!(target.kind, BlockKind::ListItem { .. });
            let can_indent = is_list_item && editor.can_indent_list_item(target_id);
            let owning_columns = editor.columns_of_block(target_id).map(|(cols, _)| cols);
            let turn_open = can_turn && self.block_menu_turn_open;
            let button_size = px(30.);
            let card_padding = SPACING.inline_tight;
            let row_gap = SPACING.inline_tight;
            let primary_w = button_size + card_padding * 2. + px(2.);
            let submenu_w = px(228.);
            let gap_w = SPACING.inline;
            let extra_buttons = u8::from(can_turn)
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
                            .tooltip(|window, cx| {
                                crate::ui::tooltip(crate::i18n::markdown::BLOCK_ACTION_TURN_INTO.get(), window, cx)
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
                            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                                if *hovered && !pane.block_menu_turn_open {
                                    pane.block_menu_turn_open = true;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(|pane, _, _, cx| {
                                pane.block_menu_turn_open = !pane.block_menu_turn_open;
                                cx.notify();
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
                            .tooltip(move |window, cx| crate::ui::tooltip(label, window, cx))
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
                                if *hovered && pane.block_menu_turn_open {
                                    pane.block_menu_turn_open = false;
                                    cx.notify();
                                }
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
                                        pane.block_menu_turn_open = false;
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
                        .tooltip(|window, cx| {
                            crate::ui::tooltip(
                                crate::i18n::markdown::BLOCK_ACTION_IMAGE_CAPTION.get(),
                                window,
                                cx,
                            )
                        })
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
                            if *hovered && pane.block_menu_turn_open {
                                pane.block_menu_turn_open = false;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            pane.block_menu_for = None;
                            pane.block_menu_turn_open = false;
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
                            .tooltip(|window, cx| {
                                crate::ui::tooltip(
                                    crate::i18n::markdown::BLOCK_ACTION_MOVE_OUT_OF_COLUMN.get(),
                                    window,
                                    cx,
                                )
                            })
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
                                if *hovered && pane.block_menu_turn_open {
                                    pane.block_menu_turn_open = false;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.block_menu_for = None;
                                pane.block_menu_turn_open = false;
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
                            .tooltip(|window, cx| {
                                crate::ui::tooltip(
                                    crate::i18n::markdown::BLOCK_ACTION_UNWRAP_COLUMNS.get(),
                                    window,
                                    cx,
                                )
                            })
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
                                if *hovered && pane.block_menu_turn_open {
                                    pane.block_menu_turn_open = false;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.block_menu_for = None;
                                pane.block_menu_turn_open = false;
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
                    .tooltip(|window, cx| {
                        crate::ui::tooltip(crate::i18n::markdown::BLOCK_ACTION_DELETE.get(), window, cx)
                    })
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
                        if *hovered && pane.block_menu_turn_open {
                            pane.block_menu_turn_open = false;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        pane.block_menu_for = None;
                        pane.block_menu_turn_open = false;
                        pane.visual_editor.update(cx, |editor, cx| {
                            editor.delete_block_target(target_id, cx);
                        });
                        pane.defer_focus_visual(window, cx);
                        cx.notify();
                    })),
            );

            let turn_submenu = turn_open.then(|| {
                let turn_items: &[(&str, BlockTurnTarget, IconName, &str)] = &[
                    (
                        crate::i18n::markdown::BLOCK_TEXT.get(),
                        BlockTurnTarget::Paragraph,
                        IconName::Type,
                        "T",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_H1.get(),
                        BlockTurnTarget::Heading { level: 1 },
                        IconName::Heading1,
                        "#",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_H2.get(),
                        BlockTurnTarget::Heading { level: 2 },
                        IconName::Heading2,
                        "##",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_H3.get(),
                        BlockTurnTarget::Heading { level: 3 },
                        IconName::Heading3,
                        "###",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_H4.get(),
                        BlockTurnTarget::Heading { level: 4 },
                        IconName::Heading4,
                        "####",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_BULLET.get(),
                        BlockTurnTarget::BulletList,
                        IconName::List,
                        "-",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_ORDERED.get(),
                        BlockTurnTarget::OrderedList,
                        IconName::ListOrdered,
                        "1.",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_TODO.get(),
                        BlockTurnTarget::TaskList,
                        IconName::ListTodo,
                        "[]",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_QUOTE.get(),
                        BlockTurnTarget::Blockquote,
                        IconName::TextQuote,
                        ">",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_CODE.get(),
                        BlockTurnTarget::CodeBlock,
                        IconName::CodeXml,
                        "```",
                    ),
                ];

                let rows = turn_items.iter().enumerate().map(|(ix, (label, to, ic, hint))| {
                    let is_current = current_turn == Some(*to);
                    let target_kind = *to;
                    div()
                        .id(("block-turn-item", ix))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(SPACING.inset)
                        .h(px(34.))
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
                                        .w(px(20.))
                                        .h(px(20.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(if is_current { text_fg } else { muted_fg })
                                        .child(crate::ui::icon(*ic).w(px(15.)).h(px(15.))),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(text_fg)
                                        .child(*label),
                                ),
                        )
                        .child(if is_current {
                            crate::ui::icon(IconName::Check)
                                .w(px(14.))
                                .h(px(14.))
                                .text_color(accent_fg)
                                .into_any_element()
                        } else {
                            div()
                                .text_size(px(11.))
                                .font_family("Consolas")
                                .min_w(px(24.))
                                    .px(SPACING.inset_compact)
                                    .py(SPACING.inline_tight)
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(hover_bg)
                                .text_color(muted_fg)
                                .child(*hint)
                                .into_any_element()
                        })
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            pane.block_menu_for = None;
                            pane.block_menu_turn_open = false;
                            pane.visual_editor.update(cx, |editor, cx| {
                                editor.turn_block_into(target_id, target_kind, cx);
                            });
                            pane.defer_focus_visual(window, cx);
                            cx.notify();
                        }))
                });

                let sub_max_h = (pane_size.height - px(48.)).clamp(px(160.), px(384.));
                crate::ui::popover_card("md-block-turn-submenu")
                    .w(submenu_w)
                    // 4px popover padding keeps inner menu rows concentric: 12 - 4 = 8.
                    .p(SPACING.inline_tight)
                    .rounded(RADIUS.card)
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
                                    .pr(px(10.))
                                    .flex()
                                    .flex_col()
                                    .gap(SPACING.inline_tight)
                                    .children(rows),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .child(crate::ui::scrollbar_vertical_popover(&submenu_scroll)),
                            ),
                    )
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

            if let Some(sub) = turn_submenu {
                let sub_h = (pane_size.height - px(32.)).clamp(px(176.), px(398.));
                let sub_y = primary_y.min(
                    (pane_size.height - sub_h - SPACING.inline).max(SPACING.inline),
                );
                let fits_right =
                    menu_x + primary_w + gap_w + submenu_w
                        <= pane_size.width - SPACING.inline;
                let (sub_left, sub_el) = if fits_right {
                    (
                        menu_x + primary_w,
                        div().pl(gap_w).child(crate::ui::submenu_enter(
                            sub,
                            ("md-block-turn-pop", target_id.as_u64() as usize),
                            crate::ui::PopoverDirection::Right,
                        )),
                    )
                } else {
                    (
                        (menu_x - gap_w - submenu_w).max(SPACING.inline),
                        div().pr(gap_w).child(crate::ui::submenu_enter(
                            sub,
                            ("md-block-turn-pop", target_id.as_u64() as usize),
                            crate::ui::PopoverDirection::Left,
                        )),
                    )
                };
                out.push(
                    deferred(
                        div()
                            .absolute()
                            .left(sub_left)
                            .top(sub_y)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_scroll(|_, _, cx| cx.stop_propagation())
                            .child(sub_el),
                    )
                    .into_any_element(),
                );
            }

            return out;
        }

        vec![handle.into_any_element()]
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