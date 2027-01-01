use super::*;

impl Drawer {
    pub(super) fn page(
        &self,
        settings: &AppSettings,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Div {
        let palette = crate::theme::palette();
        let is_dark = palette.is_dark();
        let text_color = rgb(palette.text);
        let muted = rgb(palette.muted);
        let divider = palette.subtle_divider();

        let page = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden();

        let Some(p) = &self.preview else {
            return page
                .items_center()
                .justify_center()
                .gap(SPACING.inset_compact)
                .text_color(muted)
                .child(ui::icon(IconName::Clock).size(px(28.)))
                .child(if self.versions.is_empty() {
                    "此文件还没有历史版本"
                } else {
                    "无法读取此版本"
                });
        };

        let v = &self.versions[p.selected];
        let copy_text = p.selected_text.clone();
        let dot_color = v.author.dot_color(is_dark);

        let compare_options: &[(CompareTarget, &'static str)] = if v.is_current {
            if v.prev_hash.is_some() {
                &[
                    (CompareTarget::Previous, "本次修改"),
                    (CompareTarget::Clean, "纯净正文"),
                ]
            } else {
                &[]
            }
        } else if v.prev_hash.is_some() {
            &[
                (CompareTarget::Previous, "本次修改"),
                (CompareTarget::Current, "对比当前"),
                (CompareTarget::Clean, "纯净正文"),
            ]
        } else {
            &[
                (CompareTarget::Current, "对比当前"),
                (CompareTarget::Clean, "纯净正文"),
            ]
        };

        // Explicit human-readable comparison basis so the user never has to guess
        // what green/red highlights are diffing against.
        let basis_info: Option<(String, &'static str)> = match p.compare {
            CompareTarget::Previous => v.prev_time_label.as_ref().map(|prev| {
                (
                    format!("较 {prev} 的改动"),
                    "绿底为该版本新增内容，红底删除线为该版本删除内容",
                )
            }),
            CompareTarget::Current => Some((
                "当前稿 → 此版本".to_owned(),
                "绿底为恢复后将还原的内容，红底删除线为恢复后将移除的内容",
            )),
            CompareTarget::Clean => (!compare_options.is_empty()).then(|| {
                (
                    "纯净正文".to_owned(),
                    "仅展示该版本的完整内容，不叠加差异高亮",
                )
            }),
        };

        let bar = div()
            .h(px(HEADER_HEIGHT))
            .flex_shrink_0()
            .px(SPACING.inset)
            .border_b_1()
            .border_color(divider)
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .min_w_0()
                    .when_some(v.checkpoint.as_ref(), |row, cp| {
                        row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .min_w_0()
                                .child(
                                    ui::icon(IconName::Tag)
                                        .size(px(13.))
                                        .flex_shrink_0()
                                        .text_color(rgb(palette.accent)),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(text_color)
                                        .truncate()
                                        .child(cp.name.clone()),
                                ),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(if v.checkpoint.is_some() {
                                FontWeight::NORMAL
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if v.checkpoint.is_some() {
                                muted
                            } else {
                                text_color
                            })
                            .whitespace_nowrap()
                            .child(v.time_label.clone()),
                    )
                    .when(v.is_current, |row| {
                        row.child(
                            div()
                                .px(px(6.))
                                .py(px(1.5))
                                .rounded(px(4.))
                                .bg(rgb(palette.hover))
                                .text_size(px(11.))
                                .text_color(muted)
                                .whitespace_nowrap()
                                .child("当前版本"),
                        )
                    })
                    .when(!v.is_current && v.checkpoint.is_none(), |row| {
                        row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .child(div().size(px(6.)).rounded_full().bg(dot_color))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(muted)
                                        .whitespace_nowrap()
                                        .child(v.author.label()),
                                ),
                        )
                    })
                    .when_some(basis_info, |row, (label, tip)| {
                        row.child(
                            div()
                                .id("history-diff-basis")
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .min_w_0()
                                .folio_tooltip("history-bar", tip)
                                .child(div().text_size(px(11.5)).text_color(muted).child("·"))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .text_color(muted)
                                        .child(label),
                                ),
                        )
                    }),
            )
            .when(!compare_options.is_empty(), |row| {
                let pill_bg = palette.elevated_surface();
                let track_bg = if is_dark {
                    rgb(palette.hover).opacity(0.6)
                } else {
                    rgb(palette.hover)
                };
                let selected_idx = p.selected;
                row.child(
                    div()
                        .ml(SPACING.inline_tight)
                        .relative()
                        .p(px(2.))
                        .rounded(RADIUS.chip)
                        .bg(track_bg)
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(
                            self.compare_indicator
                                .layer(p.compare, pill_bg)
                                .radius(px(5.))
                                .animated(!cx.reduce_motion()),
                        )
                        .children(compare_options.iter().copied().map(|(target, label)| {
                            let active = p.compare == target;
                            div()
                                .id(("history-compare", target as usize))
                                .relative()
                                .h(px(22.))
                                .px(px(8.))
                                .rounded(px(5.))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .whitespace_nowrap()
                                .when(active, |el| {
                                    el.font_weight(FontWeight::MEDIUM)
                                        .text_color(text_color)
                                        .child(self.compare_indicator.marker())
                                })
                                .when(!active, |el| el.text_color(muted))
                                .child(label)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    let cur = app
                                        .documents
                                        .history
                                        .as_ref()
                                        .and_then(|d| d.preview.as_ref())
                                        .map(|p| p.compare);
                                    if cur == Some(target) {
                                        return;
                                    }
                                    if let Err(error) =
                                        app.select_version(selected_idx, Some(target), cx)
                                    {
                                        app.report(error, cx);
                                    }
                                }))
                        })),
                )
            })
            .child(div().flex_1())
            .when(!v.is_current && files::is_tex(std::path::Path::new(&self.path)), |row| {
                let tip = crate::i18n::workspace::TEX_DIFF_HISTORY.get();
                let text = p.selected_text.clone();
                let file = self.path.clone();
                row.child(with_folio_tooltip(
                    "history-tex-diff-tip",
                    "history-bar",
                    tip,
                    Button::new("history-tex-diff")
                        .ghost()
                        .compact()
                        .w(px(26.))
                        .h(px(24.))
                        .rounded(RADIUS.chip)
                        .icon(ui::icon(IconName::FileDiff).size(px(14.)))
                        .accessibility_label(tip)
                        .on_click(cx.listener(move |app, _, window, cx| {
                            if app.build.is_busy() {
                                return;
                            }
                            let Some(target) = app.compile_target().filter(|t| files::is_tex(std::path::Path::new(t))) else {
                                app.report(crate::i18n::workspace::ERR_SELECT_MAIN_TEX.get(), cx);
                                return;
                            };
                            let path = if app.projects.directory().is_some() {
                                file.clone()
                            } else {
                                std::path::Path::new(&file).file_name().unwrap().to_string_lossy().into_owned()
                            };
                            let sources = app.tree.files().iter()
                                .filter(|f| files::is_tex(std::path::Path::new(&f.path)))
                                .map(|f| f.path.clone())
                                .collect();
                            let revision = crate::build::compiler::Revision::History {
                                path, text: text.to_string(), sources,
                            };
                            app.close_history(window, cx);
                            app.start_build(target, Some(revision), cx);
                        })),
                ))
            })
            .child(with_folio_tooltip(
                "history-copy-tip",
                "history-bar",
                "复制此版本原文",
                Button::new("history-copy")
                    .ghost()
                    .compact()
                    .w(px(26.))
                    .h(px(24.))
                    .rounded(RADIUS.chip)
                    .icon(ui::icon(IconName::Copy).size(px(14.)))
                    .accessibility_label("复制此版本原文")
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.to_string()))
                    }),
            ))
            .when(self.is_markdown, |row| {
                let source_active = p.show_source_diff;
                let tip = if source_active {
                    "返回所见即所得"
                } else if p.compare == CompareTarget::Clean {
                    "查看源码"
                } else {
                    "查看源码差异"
                };
                row.child(with_folio_tooltip(
                    "history-source-tip",
                    "history-bar",
                    tip,
                    Button::new("history-source-toggle")
                        .ghost()
                        .compact()
                        .w(px(26.))
                        .h(px(24.))
                        .rounded(RADIUS.chip)
                        .when(source_active, |b| b.bg(rgb(palette.selection)))
                        .icon(ui::icon(IconName::Code).size(px(14.)))
                        .accessibility_label(tip)
                        .on_click(cx.listener(|app, _, _, cx| {
                            let next = !app
                                .documents
                                .history
                                .as_ref()
                                .and_then(|d| d.preview.as_ref())
                                .is_some_and(|p| p.show_source_diff);
                            app.set_history_source_diff(next, cx);
                        })),
                ))
            })
            .child(if p.differs_from_draft {
                ui::button_primary("history-restore", "")
                    .min_h(px(26.))
                    .px(px(10.))
                    .py(px(3.))
                    .gap(px(5.))
                    .text_size(px(12.))
                    .child(ui::icon(IconName::RotateCcw).size(px(12.5)))
                    .child("开始恢复")
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.open_restore_modal(window, cx);
                    }))
                    .into_any_element()
            } else {
                div()
                    .id("history-restore-disabled")
                    .min_h(px(26.))
                    .px(px(10.))
                    .py(px(3.))
                    .rounded(RADIUS.control)
                    .bg(rgb(palette.accent).opacity(0.35))
                    .text_color(rgb(palette.on_accent).opacity(0.88))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(12.))
                    .folio_tooltip("history-bar", "当前已是此版本")
                    .child(ui::icon(IconName::RotateCcw).size(px(12.5)))
                    .child("开始恢复")
                    .into_any_element()
            });

        let change_count = p.change_count(self.is_markdown);
        let partial_action_label =
            (change_count > 0 && p.restore_modal.is_none()).then(|| p.partial_action_label()).flatten();
        let active = p.active_change.min(change_count.saturating_sub(1));

        let floating_pill: Option<AnyElement> = if change_count > 0 {
            Some(
                div()
                    .absolute()
                    .bottom(px(20.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("history-change-pill")
                            .occlude()
                            .h(px(34.))
                            .px(px(10.))
                            .rounded_full()
                            .bg(palette.elevated_surface())
                            .border_1()
                            .border_color(palette.card_border())
                            .shadow(palette.popover_shadow())
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .px(px(6.))
                                    .text_size(px(12.))
                                    .text_color(text_color)
                                    .whitespace_nowrap()
                                    .child(format!("{} / {} 项更改", active + 1, change_count)),
                            )
                            .child(
                                Button::new("history-change-prev")
                                    .ghost()
                                    .compact()
                                    .size(px(24.))
                                    .rounded_full()
                                    .icon(ui::icon(IconName::ChevronUp).size(px(13.)))
                                    .accessibility_label("上一处更改")
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.step_history_change(false, cx);
                                    })),
                            )
                            .child(
                                Button::new("history-change-next")
                                    .ghost()
                                    .compact()
                                    .size(px(24.))
                                    .rounded_full()
                                    .icon(ui::icon(IconName::ChevronDown).size(px(13.)))
                                    .accessibility_label("下一处更改")
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.step_history_change(true, cx);
                                    })),
                            )
                            .when_some(partial_action_label, |pill, action_label| {
                                pill.child(div().w(px(1.)).h(px(14.)).mx(px(4.)).bg(divider))
                                    .child(
                                        div()
                                            .id("history-apply-change")
                                            .h(px(24.))
                                            .px(px(8.))
                                            .rounded_full()
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(palette.accent))
                                            .hover(move |s| s.bg(rgb(palette.hover)))
                                            .child(action_label)
                                            .on_click(cx.listener(move |app, _, window, cx| {
                                                if let Err(error) =
                                                    app.restore_version(Some(active), window, cx)
                                                {
                                                    app.report(error, cx);
                                                }
                                            })),
                                    )
                            }),
                    )
                    .into_any_element(),
            )
        } else if self.is_markdown
            && !p.show_source_diff
            && p.compare != CompareTarget::Clean
            && p.has_raw_diff
        {
            Some(
                div()
                    .absolute()
                    .bottom(px(20.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("history-whitespace-pill")
                            .occlude()
                            .h(px(32.))
                            .px(px(12.))
                            .rounded_full()
                            .bg(palette.elevated_surface())
                            .border_1()
                            .border_color(palette.card_border())
                            .shadow(palette.popover_shadow())
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.))
                            .text_color(muted)
                            .child("仅空白或源码格式变化")
                            .child(
                                div()
                                    .id("history-open-source-diff")
                                    .cursor_pointer()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(palette.accent))
                                    .child("查看源码")
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.set_history_source_diff(true, cx);
                                    })),
                            ),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        let body: AnyElement = if !self.is_markdown || p.show_source_diff {
            if let Some(diff) = &p.source_diff {
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(Diff::new(diff).soft_wrap(true).header_visible(false))
                    .children(floating_pill)
                    .into_any_element()
            } else {
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("history-plain-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .px(px(24.))
                            .py(px(20.))
                            .text_size(px(settings.editor_font_size as f32))
                            .font_family(settings.editor_font.clone())
                            .child(p.selected_text.clone()),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(ui::scrollbar_vertical(&self.scroll)),
                    )
                    .into_any_element()
            }
        } else if let Some(editor) = &self.editor {
            render_wysiwyg_viewport(
                "history-wysiwyg-scroll",
                editor,
                &self.scroll,
                settings,
                px(88.),
                p.restore_modal.is_none() && self.checkpoint_modal.is_none(),
                floating_pill,
                window,
                cx,
            )
        } else {
            div().flex_1().into_any_element()
        };

        page.child(bar).child(body)
    }
}
