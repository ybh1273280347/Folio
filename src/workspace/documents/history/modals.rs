use super::*;

impl Drawer {
    pub(super) fn restore_modal(
        &self,
        settings: &AppSettings,
        blocked_reason: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Option<AnyElement> {
        let p = self.preview.as_ref()?;
        let modal = p.restore_modal.as_ref()?;
        let v = &self.versions[p.selected];
        let palette = crate::theme::palette();
        let is_dark = palette.is_dark();
        let text = rgb(palette.text);
        let muted = rgb(palette.muted);
        let divider = palette.subtle_divider();
        let backdrop = rgba(if is_dark { 0x00000094 } else { 0x0000005c });
        let filename = Path::new(&self.path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.clone());
        let doc_title = filename
            .strip_suffix(".md")
            .or_else(|| filename.strip_suffix(".markdown"))
            .unwrap_or(&filename)
            .to_owned();
        let stats_summary = if modal.stats.hunks == 0 {
            "与当前正文内容一致".to_owned()
        } else {
            format!(
                "涉及 {} 处变更（+{} / −{} 行）",
                modal.stats.hunks, modal.stats.added_lines, modal.stats.removed_lines
            )
        };
        let dot_color = v.author.dot_color(is_dark);
        let current_time = self
            .versions
            .iter()
            .find(|ver| ver.is_current)
            .map(|ver| ver.time_label.clone())
            .unwrap_or_else(|| "当前稿".to_owned());

        let checklist_item = |icon: IconName, title: &'static str, desc: String| {
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .child(
                    div()
                        .mt(px(2.))
                        .flex_shrink_0()
                        .text_color(muted)
                        .child(ui::icon(icon).size(px(15.))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(text)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .line_height(relative(1.45))
                                .text_color(muted)
                                .child(desc),
                        ),
                )
        };

        // Minimal dual-card visual echoing Notion's restore confirmation sidebar.
        let card_line = |w: f32| {
            div()
                .h(px(4.))
                .w(px(w))
                .rounded_full()
                .bg(rgb(palette.border).opacity(if is_dark { 0.65 } else { 0.85 }))
        };
        let version_cards = div()
            .relative()
            .h(px(88.))
            .w_full()
            .child(
                div()
                    .absolute()
                    .top(px(10.))
                    .left(px(0.))
                    .w(px(142.))
                    .p(px(10.))
                    .rounded(RADIUS.card)
                    .bg(palette.paper_stack())
                    .border_1()
                    .border_color(palette.paper_border())
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(muted)
                                    .truncate()
                                    .child(current_time),
                            )
                            .child(
                                div()
                                    .px(px(4.))
                                    .py(px(1.))
                                    .rounded(px(3.))
                                    .bg(rgb(palette.hover))
                                    .text_size(px(8.5))
                                    .text_color(muted)
                                    .child("当前"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .truncate()
                            .child(doc_title.clone()),
                    )
                    .child(div().mt(px(3.)).flex().flex_col().gap(px(4.)).child(card_line(92.)).child(card_line(68.))),
            )
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .right(px(0.))
                    .w(px(148.))
                    .p(px(10.))
                    .rounded(RADIUS.card)
                    .bg(palette.paper_surface())
                    .border_1()
                    .border_color(palette.accent_alpha(0.45))
                    .shadow(palette.card_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(div().size(px(5.)).rounded_full().bg(dot_color))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(muted)
                                    .truncate()
                                    .child(v.time_label.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text)
                            .truncate()
                            .child(doc_title.clone()),
                    )
                    .child(div().mt(px(3.)).flex().flex_col().gap(px(4.)).child(card_line(100.)).child(card_line(76.))),
            );

        let sidebar = div()
            .w(px(284.))
            .flex_shrink_0()
            .h_full()
            .rounded_l(px(11.))
            .bg(palette.settings_sidebar_bg())
            .border_r_1()
            .border_color(divider)
            .p(px(20.))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text)
                            .truncate()
                            .child(format!("恢复 {doc_title}")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.5))
                            .text_color(muted)
                            .child(format!("恢复至 {}", v.time_label))
                            .child(div().size(px(5.)).rounded_full().bg(dot_color))
                            .child(v.author.label()),
                    ),
            )
            .child(
                div()
                    .mt(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(muted)
                            .child("将恢复的内容"),
                    )
                    .child(checklist_item(
                        IconName::FileText,
                        "完整文档正文",
                        "按原始字节精确还原文本、公式、表格与 Frontmatter。".to_owned(),
                    ))
                    .child(checklist_item(
                        IconName::Clock,
                        "当前版本自动保留",
                        "恢复前的当前稿会自动写入历史记录，随时可再次回退。".to_owned(),
                    ))
                    .child(checklist_item(
                        IconName::Code,
                        "与当前稿的净变化",
                        stats_summary,
                    )),
            )
            .when_some(blocked_reason, |col, reason| {
                let (bg, border, fg) = palette.warning_badge();
                col.child(
                    div()
                        .mt(px(14.))
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(RADIUS.control)
                        .bg(bg)
                        .border_1()
                        .border_color(border)
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .text_size(px(11.5))
                        .text_color(fg)
                        .child(
                            div()
                                .mt(px(1.))
                                .flex_shrink_0()
                                .child(ui::icon(IconName::ShieldAlert).size(px(14.))),
                        )
                        .child(reason),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(version_cards)
                    .child(if blocked_reason.is_none() {
                        ui::button_primary("history-modal-confirm", "恢复此版本")
                            .w_full()
                            .min_h(px(34.))
                            .text_size(px(13.))
                            .on_click(cx.listener(|app, _, window, cx| {
                                if let Err(error) = app.restore_version(None, window, cx) {
                                    app.report(error, cx);
                                }
                            }))
                            .into_any_element()
                    } else {
                        div()
                            .w_full()
                            .h(px(34.))
                            .rounded(RADIUS.control)
                            .bg(rgb(palette.accent).opacity(0.35))
                            .text_color(rgb(palette.on_accent).opacity(0.85))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.))
                            .child("恢复此版本")
                            .into_any_element()
                    })
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(relative(1.45))
                            .text_color(muted)
                            .text_center()
                            .child("此操作不会删除任何其他版本，你可以随时再次恢复。"),
                    ),
            );

        let right_preview: AnyElement = if let Some(editor) = &modal.editor {
            render_wysiwyg_viewport(
                "history-confirm-wysiwyg-scroll",
                editor,
                &modal.scroll,
                settings,
                px(48.),
                true,
                None,
                window,
                cx,
            )
        } else {
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(
                    div()
                        .id("history-confirm-plain-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&modal.scroll)
                        .px(px(28.))
                        .py(px(20.))
                        .text_size(px(settings.editor_font_size as f32))
                        .font_family(settings.editor_font.clone())
                        .child(p.selected_text.clone()),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(ui::scrollbar_vertical(&modal.scroll)),
                )
                .into_any_element()
        };

        let right_pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded_r(px(11.))
            .bg(rgb(palette.surface))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(HEADER_HEIGHT))
                    .flex_shrink_0()
                    .px(SPACING.inset)
                    .border_b_1()
                    .border_color(divider)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(muted)
                            .child("恢复后完整预览（只读）"),
                    )
                    .child(
                        Button::new("history-modal-close")
                            .ghost()
                            .compact()
                            .size(px(26.))
                            .rounded(RADIUS.chip)
                            .icon(ui::icon(IconName::Close).size(px(14.)))
                            .accessibility_label("关闭恢复预览")
                            .on_click(cx.listener(|app, _, _, cx| app.close_restore_modal(cx))),
                    ),
            )
            .child(right_preview);

        Some(
            div()
                .id("history-restore-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .bg(backdrop)
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, _, _, cx| {
                        app.close_restore_modal(cx);
                        cx.stop_propagation();
                    }),
                )
                .child(
                    div()
                        .id("history-restore-dialog")
                        .occlude()
                        .w(relative(0.92))
                        .max_w(px(1060.))
                        .h(relative(0.90))
                        .max_h(px(740.))
                        .rounded(px(12.))
                        .bg(palette.elevated_surface())
                        .border_1()
                        .border_color(palette.card_border())
                        .shadow(palette.modal_shadow())
                        .overflow_hidden()
                        .flex()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(sidebar)
                        .child(right_pane),
                )
                .into_any_element(),
        )
    }

    pub(super) fn checkpoint_modal(
        &self,
        _window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Option<AnyElement> {
        let modal = self.checkpoint_modal.as_ref()?;
        let palette = crate::theme::palette();
        let is_dark = palette.is_dark();
        let text = rgb(palette.text);
        let muted = rgb(palette.muted);
        let accent = rgb(palette.accent);
        let divider = palette.subtle_divider();
        let backdrop = rgba(if is_dark { 0x00000094 } else { 0x0000005c });
        let pinned = modal.pinned;
        let is_edit = matches!(modal.mode, CheckpointModalMode::Edit { .. });
        let modal_title = if is_edit { "编辑标签" } else { "打标签" };
        let submit_label = if is_edit { "保存修改" } else { "保存标签" };

        Some(
            div()
                .id("history-checkpoint-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .bg(backdrop)
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, _, window, cx| {
                        app.close_checkpoint_modal(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(
                    div()
                        .id("history-checkpoint-dialog")
                        .occlude()
                        .w(px(400.))
                        .max_w(relative(0.92))
                        .rounded(px(12.))
                        .bg(palette.elevated_surface())
                        .border_1()
                        .border_color(palette.card_border())
                        .shadow(palette.modal_shadow())
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .px(px(20.))
                                .py(px(14.))
                                .border_b_1()
                                .border_color(divider)
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(text)
                                                .child(
                                                    ui::icon(IconName::Tag)
                                                        .size(px(14.))
                                                        .text_color(accent),
                                                )
                                                .child(modal_title),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(muted)
                                                .child(format!("目标版本：{}", modal.source_label)),
                                        ),
                                )
                                .child(
                                    Button::new("history-cp-close")
                                        .ghost()
                                        .compact()
                                        .size(px(26.))
                                        .rounded(RADIUS.chip)
                                        .icon(ui::icon(IconName::Close).size(px(14.)))
                                        .accessibility_label("关闭")
                                        .on_click(cx.listener(|app, _, window, cx| {
                                            app.close_checkpoint_modal(window, cx);
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .p(px(20.))
                                .flex()
                                .flex_col()
                                .gap(SPACING.inset)
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(SPACING.inline_tight)
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(text)
                                                .child("标签名称"),
                                        )
                                        .child(
                                            ui::TextField::new(&modal.name_input).surface_bg(),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(SPACING.inline_tight)
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(text)
                                                .child("备注（可选）"),
                                        )
                                        .child(
                                            ui::TextField::new(&modal.note_input).surface_bg(),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("history-cp-pin-toggle")
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline)
                                        .px(px(8.))
                                        .py(px(7.))
                                        .rounded(RADIUS.control)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(rgb(palette.hover)))
                                        .on_click(cx.listener(|app, _, _, cx| {
                                            if let Some(m) = app
                                                .documents
                                                .history
                                                .as_mut()
                                                .and_then(|d| d.checkpoint_modal.as_mut())
                                            {
                                                m.pinned = !m.pinned;
                                                cx.notify();
                                            }
                                        }))
                                        .child(
                                            div()
                                                .size(px(15.))
                                                .rounded(px(4.))
                                                .border_1()
                                                .border_color(if pinned {
                                                    accent
                                                } else {
                                                    palette.card_border()
                                                })
                                                .when(pinned, |b| b.bg(accent))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .when(pinned, |b| {
                                                    b.child(
                                                        ui::icon(IconName::Check)
                                                            .size(px(10.5))
                                                            .text_color(rgb(palette.on_accent)),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(1.))
                                                .child(
                                                    div()
                                                        .text_size(px(12.))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(text)
                                                        .child("永久固定"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.))
                                                        .text_color(muted)
                                                        .child("不受 30 天和容量上限自动清理影响"),
                                                ),
                                        ),
                                )
                                .when_some(modal.error.as_ref(), |col, error| {
                                    let (bg, border, fg) = palette.warning_badge();
                                    col.child(
                                        div()
                                            .px(px(10.))
                                            .py(px(7.))
                                            .rounded(RADIUS.control)
                                            .bg(bg)
                                            .border_1()
                                            .border_color(border)
                                            .text_size(px(11.5))
                                            .text_color(fg)
                                            .child(error.clone()),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .px(px(20.))
                                .py(px(12.))
                                .border_t_1()
                                .border_color(divider)
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(SPACING.inline)
                                .child(
                                    button("history-cp-cancel", "取消")
                                        .on_click(cx.listener(|app, _, window, cx| {
                                            app.close_checkpoint_modal(window, cx);
                                        })),
                                )
                                .child(
                                    ui::button_primary("history-cp-submit", submit_label)
                                        .min_h(px(30.))
                                        .px(px(14.))
                                        .text_size(px(12.5))
                                        .on_click(cx.listener(|app, _, window, cx| {
                                            app.submit_checkpoint_modal(window, cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}
