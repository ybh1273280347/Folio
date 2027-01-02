//! Sidebar tag toggle, tag filter bar, file tag pills, inline tag editor, and browse/edit panel views.

use super::*;
use super::super::file_tree::PROJECT_ROW_HEIGHT;

impl Workspace {
    pub(in crate::workspace) fn render_tag_toggle(&self, cx: &Context<Self>) -> Stateful<Div> {
        let palette = crate::theme::palette();
        tag_control("tags-toggle", IconName::Tag, crate::i18n::tags::TAGS_TITLE.get())
            .when(self.tags.sidebar_open(), |control| {
                control
                    .bg(gpui_kit::rgb(palette.selection))
                    .text_color(gpui_kit::rgb(palette.text))
            })
            .on_click(cx.listener(|app, _, window, cx| {
                if app.tags.sidebar_open() {
                    app.close_tag_panel(window, cx);
                } else {
                    app.show_tag_panel(Mode::Browse, "", window, cx);
                }
            }))
    }

    pub(in crate::workspace) fn render_tag_filter(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.tags.filter.is_empty() {
            return None;
        }
        let selected_tags: Vec<_> = self
            .tags
            .filter
            .iter()
            .filter_map(|id| self.tags.snapshot.tag_by_id(id))
            .collect();
        if selected_tags.is_empty() {
            return None;
        }
        let palette = crate::theme::palette();
        Some(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(SPACING.inline)
                .mx(SPACING.inline)
                .mb(SPACING.inline_tight)
                .px(SPACING.inset_compact)
                .py(SPACING.inline_tight)
                .text_xs()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(gpui_kit::rgb(palette.muted))
                                .child(crate::i18n::tags::TAGS_TITLE.get()),
                         )
                        .children(selected_tags.into_iter().map(|tag| {
                            let id = tag.id.clone();
                            let (_, bg, fg) =
                                COLORS.get(tag.color as usize).copied().unwrap_or(COLORS[0]);
                            div()
                                .id(SharedString::from(format!("active-tag-filter-{}", tag.id)))
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .max_w(px(140.))
                                .px(SPACING.inset_compact)
                                .py(SPACING.inline_tight)
                                .rounded_full()
                                .bg(rgb(bg))
                                .text_color(rgb(fg))
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.85))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.toggle_tag_filter(id.clone(), cx);
                                }))
                                .child(div().min_w_0().text_ellipsis().child(tag.name.clone()))
                                .child(
                                    crate::ui::icon(IconName::Close)
                                        .size(px(10.))
                                        .flex_shrink_0(),
                                )
                        })),
                )
                .child(
                    tag_control(
                        "clear-tag-filter",
                        IconName::Close,
                        crate::i18n::tags::CLEAR_TAG_FILTER.get(),
                    )
                    .flex_shrink_0()
                    .on_click(cx.listener(|app, _, _, cx| app.clear_tag_filter(cx))),
                )
                .into_any_element(),
        )
    }

    pub(in crate::workspace) fn render_file_tags(
        &self,
        path: &str,
        name: &str,
        depth: usize,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let ids = self.tags.snapshot.assigned.get(path)?;
        let tags: Vec<_> = ids
            .iter()
            .filter_map(|id| self.tags.snapshot.tag_by_id(id))
            .collect();
        if tags.is_empty() {
            return None;
        }
        let tag_names: Vec<&str> = tags.iter().map(|tag| tag.name.as_str()).collect();
        let layout = file_tag_layout(
            self.settings.sidebar_width,
            depth,
            name,
            self.settings.interface_font_size as f32,
            &tag_names,
        );
        if layout == FileTagLayout::Hidden {
            return None;
        }
        let full = SharedString::from(tag_names.join("、"));
        let file = path.to_owned();
        match layout {
            FileTagLayout::Hidden => return None,
            FileTagLayout::Dot => {
                let (_, _, dot_color) = COLORS
                    .get(tags[0].color as usize)
                    .copied()
                    .unwrap_or(COLORS[0]);
                return Some(
                    div()
                        .id(SharedString::from(format!("file-tags-{path}")))
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(8.))
                        .h(px(18.))
                        .flex_shrink_0()
                        .cursor_pointer()
                        .folio_tooltip("tags-bar", full)
                        .child(div().size(px(6.)).rounded_full().bg(rgb(dot_color)))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            cx.stop_propagation();
                            app.edit_file_tags(vec![file.clone()], window, cx);
                        }))
                        .into_any_element(),
                );
            }
            FileTagLayout::Icon => {
                return Some(
                    crate::ui::control(
                        SharedString::from(format!("file-tags-{path}")),
                        IconName::Tag,
                    )
                    .size(px(20.))
                    .flex_shrink_0()
                    .folio_tooltip("tags-bar", full)
                    .on_click(cx.listener(move |app, _, window, cx| {
                        cx.stop_propagation();
                        app.edit_file_tags(vec![file.clone()], window, cx);
                    }))
                    .into_any_element(),
                );
            }
            FileTagLayout::Chips {
                limit,
                max_chip_width,
            } => {
                let overflow = tags.len().saturating_sub(limit);
                let mut chips = div()
                    .id(SharedString::from(format!("file-tags-{path}")))
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .flex_shrink_0()
                    .text_xs();
                for tag in tags.iter().take(limit) {
                    let id = tag.id.clone();
                    let (_, bg, fg) = COLORS.get(tag.color as usize).copied().unwrap_or(COLORS[0]);
                    let title = SharedString::from(tag.name.clone());
                    chips = chips.child(
                        div()
                            .id(SharedString::from(id.clone()))
                            .cursor_pointer()
                            .max_w(px(max_chip_width as f32))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .bg(rgb(bg))
                            .text_color(rgb(fg))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .hover(|style| style.opacity(0.8))
                            .folio_tooltip("tags-bar", title.clone())
                            .child(tag.name.clone())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                cx.stop_propagation();
                                app.toggle_tag_filter(id.clone(), cx);
                            })),
                    );
                }
                if overflow > 0 {
                    let palette = crate::theme::palette();
                    chips = chips.child(
                        div()
                            .id("more-tags")
                            .px(SPACING.inset_compact)
                            .cursor_pointer()
                            .rounded(RADIUS.chip)
                            .bg(gpui_kit::rgb(palette.hover))
                            .text_color(gpui_kit::rgb(palette.muted))
                            .whitespace_nowrap()
                            .child(format!("+{overflow}"))
                            .folio_tooltip("tags-bar", full)
                            .on_click(cx.listener(move |app, _, window, cx| {
                                cx.stop_propagation();
                                app.edit_file_tags(vec![file.clone()], window, cx);
                            })),
                    );
                }
                Some(chips.into_any_element())
            }
        }
    }

    pub(in crate::workspace) fn render_tag_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = window;
        if !matches!(self.tags.mode, Mode::Edit { .. }) {
            return Empty.into_any_element();
        }
        let open = self.tags.editor_open;
        if !self.tags.editor_presence.should_render(open) {
            if !open {
                self.tags.open = false;
            }
            return Empty.into_any_element();
        }
        if cx.reduce_motion() {
            self.tags.editor_presence.snap(open);
        }
        let sample = crate::ui::sample_presence(
            &mut self.tags.editor_presence,
            open,
            crate::ui::motion::MODAL,
            window,
        );
        if !open && !sample.active && sample.raw <= 0.0 {
            self.tags.open = false;
            return Empty.into_any_element();
        }
        let card = div()
            .id("tag-editor-card")
            .w(px(440.))
            .max_w_full()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .children(self.render_tag_panel(window, cx));
        crate::ui::modal_presence_shell("tag-editor-backdrop", card, open, sample)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(open, |shell| {
                shell.on_click(cx.listener(|app, _, window, cx| app.close_tag_panel(window, cx)))
            })
            .into_any_element()
    }

    pub(in crate::workspace) fn render_tag_panel(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let recovery_scroll = window
            .use_keyed_state(("tag-recovery-targets", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        if !self.tags.open {
            return None;
        }
        let input = self.tags.input.read(cx).value().trim().to_owned();
        let query = tags::name_key(&input);
        let editing = matches!(self.tags.mode, Mode::Edit { .. });
        let header = match &self.tags.mode {
            Mode::Browse => crate::i18n::tags::TAGS_TITLE.get().to_owned(),
            Mode::Edit {
                paths,
                origin,
            } if paths.len() == 1 && !matches!(origin, EditOrigin::Folder(_)) => Path::new(&paths[0])
                .file_name()
                .expect("file has name")
                .to_string_lossy()
                .into_owned(),
            Mode::Edit { paths, .. } => crate::i18n::tags::mode_edit_files_tags(paths.len()),
            Mode::Recover(_) => crate::i18n::tags::MODE_RECOVER_FILE.get().into(),
        };
        let in_detail = matches!(self.tags.mode, Mode::Recover(_));
        let folder = match &self.tags.mode {
            Mode::Edit { origin: EditOrigin::Folder(folder), .. } => Some(folder.as_str()),
            _ => None,
        };
        let palette = crate::theme::palette();
        let mut panel = div()
            .flex()
            .flex_col()
            .min_w_0()
            .when(!editing, |panel| {
                panel
                    .flex_shrink_0()
                    .mx(SPACING.inline)
                    .mb(SPACING.inline)
                    .pb(SPACING.inline)
                    .gap(SPACING.inline_tight)
                    .border_b_1()
                    .border_color(palette.divider())
            })
            .when(editing, |panel| {
                panel
                    .p(SPACING.group)
                    .gap(SPACING.stack)
                    .border_1()
                    .border_color(palette.card_border())
                    .bg(palette.elevated_surface())
                    .rounded(RADIUS.card)
                    .shadow(palette.modal_shadow())
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .text_xs()
                    .when(!editing, |row| row.px(SPACING.inline))
                    .when(in_detail, |row| {
                        row.child(
                            tag_control("tag-back", IconName::ChevronLeft, crate::i18n::tags::BACK_TO_TAG_LIST.get())
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.show_tag_panel(Mode::Browse, "", window, cx)
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_ellipsis()
                                    .text_color(gpui_kit::rgb(if editing { palette.text } else { palette.muted }))
                                    .font_medium()
                                    .when(editing, |title| title.text_sm().font_semibold())
                                    .child(header),
                            )
                            .when(matches!(self.tags.mode, Mode::Browse) && !self.tags.snapshot.tags.is_empty(), |title| {
                                title.child(
                                    div()
                                        .text_xs()
                                        .text_color(gpui_kit::rgb(palette.muted))
                                        .child(format!("{}", self.tags.snapshot.tags.len())),
                                )
                            }),
                    )
                    .when(matches!(self.tags.mode, Mode::Browse), |row| {
                        row.child(
                            tag_control("tag-create-toggle", IconName::Plus, crate::i18n::tags::NEW_TAG_BTN.get())
                                .when(self.tags.creating, |btn| {
                                    btn.bg(gpui_kit::rgb(palette.selection))
                                        .text_color(gpui_kit::rgb(palette.text))
                                })
                                .on_click(cx.listener(|app, _, window, cx| {
                                    if app.tags.creating {
                                        app.cancel_tag_create(window, cx);
                                    } else {
                                        app.start_tag_create(window, cx);
                                    }
                                })),
                        )
                    })
                    .child(
                        tag_control(
                            "tags-close",
                            IconName::Close,
                            if editing {
                                crate::i18n::tags::CLOSE_TAG_EDIT.get()
                            } else {
                                crate::i18n::tags::COLLAPSE_TAG_PANEL.get()
                            },
                        )
                        .on_click(
                            cx.listener(|app, _, window, cx| app.close_tag_panel(window, cx)),
                        ),
                    ),
            )
            .when_some(folder, |panel, folder| {
                let scope = SharedString::from(crate::i18n::tags::folder_with_subfolders(folder));
                panel.child(
                    div()
                        .id("tag-folder-scope")
                        .text_xs()
                        .text_ellipsis()
                        .text_color(gpui_kit::rgb(palette.muted))
                        .child(scope.clone())
                        .folio_tooltip("tags-bar", scope.clone()),
                )
            });

        match &self.tags.mode {
            Mode::Recover(id) => {
                let id = id.clone();
                let mut paths: Vec<_> = self.tree.files().iter().map(|file| &file.path).collect();
                if self.projects.directory().is_none() {
                    paths.extend(self.documents.tabs().iter().chain(self.tags.snapshot.assigned.keys()));
                    paths.sort_unstable();
                    paths.dedup();
                }
                panel = panel
                    .child(
                        crate::ui::SearchField::new("tag-recover-search", &self.tags.input)
                            .surface_bg(),
                    )
                    .when(self.projects.directory().is_none(), |panel| {
                        panel.child(button("tag-open-target", crate::i18n::tags::OPEN_TARGET_FILE.get()).on_click(
                            cx.listener(|app, _, window, cx| app.open_file_dialog(window, cx)),
                        ))
                    })
                    .child(
                        div()
                            .relative()
                            .child(
                                div()
                                    .id("tag-recovery-targets")
                                    .max_h(px(185.))
                                    .overflow_y_scroll()
                                    .track_scroll(&recovery_scroll)
                                    .pr(px(10.))
                                    .children(
                                        paths
                                            .into_iter()
                                            .filter(|path| path.to_lowercase().contains(&query))
                                            .map(|path| {
                                        let id = id.clone();
                                        let target = path.clone();
                                        button(
                                            SharedString::from(format!("tag-rebind-{path}")),
                                            path.clone(),
                                        )
                                        .w_full()
                                        .justify_start()
                                        .text_ellipsis()
                                        .on_click(
                                            cx.listener(move |app, _, window, cx| {
                                                if app.change_tags(
                                                    Change::Rebind {
                                                        missing: &id,
                                                        target: &target,
                                                    },
                                                    cx,
                                                ) {
                                                    app.show_tag_panel(
                                                        Mode::Browse,
                                                        "",
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            }),
                                        )
                                    }),
                                    ),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .child(crate::ui::scrollbar_vertical_popover(&recovery_scroll)),
                            ),
                    );
            }
            Mode::Edit { paths, .. } => {
                panel = self.render_edit_body(panel, paths, &input, palette, window, cx);
            }
            Mode::Browse => {
                panel = self.render_browse_body(panel, palette, window, cx);
            }
        }
        Some(panel.into_any_element())
    }

    fn render_edit_body(
        &self,
        panel: Div,
        paths: &[String],
        input: &str,
        palette: crate::theme::Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let candidates_scroll = window
            .use_keyed_state(("tags-edit-candidates", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let total = paths.len();
        let counts = self.tag_edit_counts(paths);
        let assigned_tags: Vec<_> = self
            .tags
            .snapshot
            .tags
            .iter()
            .filter_map(|tag| {
                let count = counts.get(tag.id.as_str()).copied().unwrap_or(0);
                (count > 0).then_some((tag, count))
            })
            .collect();

        let chips_box = div()
            .w_full()
            .min_h(px(36.))
            .p(SPACING.inset_compact)
            .rounded(RADIUS.control)
            .bg(gpui_kit::rgb(palette.background))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(SPACING.inline)
            .when(assigned_tags.is_empty(), |box_el| {
                box_el.child(
                    div()
                        .text_xs()
                        .text_color(gpui_kit::rgb(palette.muted))
                        .child(crate::i18n::tags::NO_ASSIGNED_TAGS.get()),
                )
            })
            .children(assigned_tags.into_iter().map(|(tag, count)| {
                let id_remove = tag.id.clone();
                let id_add = tag.id.clone();
                let (_, bg, fg) = COLORS.get(tag.color as usize).copied().unwrap_or(COLORS[0]);
                let partial = total > 1 && count < total;
                let label = if partial {
                    format!("{} {count}/{total}", tag.name)
                } else {
                    tag.name.clone()
                };
                div()
                    .id(SharedString::from(format!("assigned-chip-{}", tag.id)))
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .px(SPACING.inset_compact)
                    .py(SPACING.inline_tight)
                    .rounded_full()
                    .bg(rgb(bg))
                    .text_color(rgb(fg))
                    .text_xs()
                    .child(div().max_w(px(180.)).text_ellipsis().child(label))
                    .when(partial, |chip| {
                        chip.child(
                            div()
                                .id(SharedString::from(format!("chip-add-all-{}", tag.id)))
                                .size(px(15.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.7))
                                .folio_tooltip(
                                    "tags-bar",
                                    crate::i18n::tags::APPLY_TAG_TO_ALL.get(),
                                )
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.assign_tag(&id_add, true, cx);
                                }))
                                .child(crate::ui::icon(IconName::Plus).size(px(11.))),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("chip-remove-{}", tag.id)))
                            .size(px(15.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.7))
                            .folio_tooltip("tags-bar", crate::i18n::tags::REMOVE_TAG.get())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.assign_tag(&id_remove, false, cx);
                            }))
                            .child(crate::ui::icon(IconName::Close).size(px(11.))),
                    )
            }));

        let candidates = self.edit_candidates(&counts, total, input);
        let active_idx = (!candidates.is_empty()).then(|| self.tags.edit_index.min(candidates.len() - 1));
        let clear_on_pick = !input.is_empty();

        let inner_list = div()
            .id("tags-edit-candidates")
            .max_h(px(220.))
            .overflow_y_scroll()
            .track_scroll(&candidates_scroll)
            .pr(px(10.))
            .flex()
            .flex_col()
            .gap(SPACING.inline_tight)
            .when(candidates.is_empty(), |list| {
                list.child(
                    div()
                        .px(SPACING.inset_compact)
                        .py(SPACING.inset_compact)
                        .text_xs()
                        .text_color(gpui_kit::rgb(palette.muted))
                        .child(crate::i18n::tags::NO_MATCHING_TAGS.get()),
                )
            })
            .children(candidates.into_iter().enumerate().map(|(ix, candidate)| {
                let highlighted = active_idx == Some(ix);
                let row = div()
                    .id(SharedString::from(format!("tag-edit-cand-{ix}")))
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .px(SPACING.inset_compact)
                    .py(SPACING.inline_tight)
                    .rounded(RADIUS.chip)
                    .cursor_pointer()
                    .text_xs()
                    .when(highlighted, |row| row.bg(gpui_kit::rgb(palette.selection)))
                    .when(!highlighted, |row| {
                        row.hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                    });

                let row = match &candidate {
                    EditCandidate::CreateAndAdd(name) => {
                        row.child(
                            crate::ui::icon(IconName::Plus)
                                .size(px(13.))
                                .text_color(gpui_kit::rgb(palette.accent))
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_ellipsis()
                                .text_color(gpui_kit::rgb(palette.accent))
                                .font_medium()
                                .child(crate::i18n::tags::create_and_add_tag(name)),
                        )
                        .child(Self::render_tag_swatches(
                            "new",
                            self.tags.create_color,
                            |app, color, cx| {
                                app.tags.create_color = color;
                                app.tags.edit_index = 0;
                                cx.notify();
                            },
                            cx,
                        ))
                    }
                    EditCandidate::Tag {
                        name,
                        color,
                        count,
                        total,
                        ..
                    } => {
                        let (_, bg, fg) = COLORS.get(*color as usize).copied().unwrap_or(COLORS[0]);
                        let fully_assigned = count == total;
                        row.child(
                            div()
                                .px(SPACING.inset_compact)
                                .py(SPACING.inline_tight)
                                .rounded_full()
                                .bg(rgb(bg))
                                .text_color(rgb(fg))
                                .max_w(px(260.))
                                .text_ellipsis()
                                .child(name.clone()),
                        )
                        .child(div().flex_1().min_w_0())
                        .when(fully_assigned, |row| {
                            row.child(
                                crate::ui::icon(IconName::Check)
                                    .size(px(13.))
                                    .text_color(gpui_kit::rgb(palette.accent)),
                            )
                        })
                        .when(*total > 1 && *count > 0 && !fully_assigned, |row| {
                            row.child(
                                div()
                                    .text_xs()
                                    .text_color(gpui_kit::rgb(palette.muted))
                                    .child(format!("{count}/{total}")),
                            )
                        })
                    }
                };
                row.on_click(cx.listener(move |app, _, window, cx| {
                    app.activate_edit_candidate(&candidate, clear_on_pick, window, cx);
                }))
            }));

        let list = div()
            .relative()
            .child(inner_list)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(crate::ui::scrollbar_vertical_popover(&candidates_scroll)),
            );
        panel
            .children((!matches!(self.tags.mode, Mode::Edit { origin: EditOrigin::Markdown(_), .. })).then_some(chips_box))
            .child(crate::ui::TextField::new(&self.tags.input).compact())
            .child(list)
    }

    fn inline_tag_input_row(
        id: SharedString,
        input: &Entity<InputState>,
        save_id: &'static str,
        save_tip: &'static str,
        on_save: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
        cancel_id: &'static str,
        on_cancel: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(PROJECT_ROW_HEIGHT))
            .flex_shrink_0()
            .px(SPACING.inline_tight)
            .flex()
            .items_center()
            .gap(SPACING.inline_tight)
            .child(
                div().flex_1().min_w_0().child(
                    crate::ui::TextField::new(input)
                        .tiny()
                        .surface_bg(),
                ),
            )
            .child(
                tag_control(save_id, IconName::Check, save_tip)
                    .on_click(cx.listener(move |app, _, window, cx| on_save(app, window, cx))),
            )
            .child(
                tag_control(cancel_id, IconName::Close, crate::i18n::common::CANCEL.get())
                    .on_click(cx.listener(move |app, _, window, cx| on_cancel(app, window, cx))),
            )
    }

    fn render_browse_body(
        &self,
        panel: Div,
        palette: crate::theme::Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        const VISIBLE_TAG_ROWS: usize = 7;
        let tags_scroll = window
            .use_keyed_state(("tags-list-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let create_row = self.tags.creating.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(SPACING.inline_tight)
                .child(Self::inline_tag_input_row(
                    "tag-creating-row".into(),
                    &self.tags.input,
                    "save-new-tag",
                    crate::i18n::tags::NEW_TAG_BTN.get(),
                    |app, window, cx| app.create_browse_tag(window, cx),
                    "cancel-new-tag",
                    |app, window, cx| app.cancel_tag_create(window, cx),
                    cx,
                ))
                .child(
                    Self::render_tag_swatches(
                        "browse-new",
                        self.tags.create_color,
                        |app, color, cx| {
                            app.tags.create_color = color;
                            cx.notify();
                        },
                        cx,
                    )
                    .px(SPACING.inline_tight)
                    .pb(SPACING.inline_tight),
                )
        });

        let empty_hint = (self.tags.snapshot.tags.is_empty()
            && !self.tags.creating
            && self.tags.snapshot.missing.is_empty())
        .then(|| {
            div()
                .id("empty-new-tag-btn")
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .px(SPACING.inset_compact)
                .py(SPACING.inset_compact)
                .rounded(RADIUS.chip)
                .cursor_pointer()
                .text_xs()
                .text_color(gpui_kit::rgb(palette.muted))
                .hover(move |s| {
                    s.bg(gpui_kit::rgb(palette.hover))
                        .text_color(gpui_kit::rgb(palette.text))
                })
                .on_click(cx.listener(|app, _, window, cx| app.start_tag_create(window, cx)))
                .child(crate::ui::icon(IconName::Plus).size(px(13.)).flex_shrink_0())
                .child(crate::i18n::tags::NEW_TAG_BTN.get())
        });

        panel
            .children(create_row)
            .child(
                div()
                    .relative()
                    .on_scroll({
                        let scroll = tags_scroll.clone();
                        move |_, _, cx| {
                            if scroll.max_offset().y > px(0.) {
                                cx.stop_propagation();
                            }
                        }
                    })
                    .child(
                        div()
                            .id("tags-list")
                            .max_h(px(PROJECT_ROW_HEIGHT * VISIBLE_TAG_ROWS as f32))
                            .overflow_y_scroll()
                            .track_scroll(&tags_scroll)
                            .flex()
                            .flex_col()
                    .children(
                        self.tags
                            .snapshot
                            .tags
                            .iter()
                            .map(|tag| self.render_browse_tag_row(tag, self.tags.snapshot.count_for(&tag.id), palette, cx)),
                    )
                    .children(empty_hint)
                    .when(!self.tags.snapshot.missing.is_empty(), |list| {
                        list.child(
                            div()
                                .px(SPACING.inline_tight)
                                .pt(SPACING.stack_tight)
                                .text_xs()
                                .text_color(gpui_kit::rgb(palette.muted))
                                .child(crate::i18n::tags::PENDING_RELINK.get()),
                        )
                        .children(
                            self.tags
                                .snapshot
                                .missing
                                .iter()
                                .map(|(id, path)| {
                                    let id = id.clone();
                                    let title = SharedString::from(path.clone());
                                    div()
                                        .id(SharedString::from(format!("missing-{id}")))
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline_tight)
                                        .folio_tooltip("tags-bar", title.clone())
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .px(SPACING.inline_tight)
                                                .text_ellipsis()
                                                .text_xs()
                                                .text_color(gpui_kit::rgb(palette.text))
                                                .child(path.clone()),
                                        )
                                        .child(
                                            tag_control(
                                                "rebind",
                                                IconName::Link,
                                                crate::i18n::tags::RELINK_BTN.get(),
                                            )
                                            .on_click(cx.listener(
                                                move |app, _, window, cx| {
                                                    app.show_tag_panel(
                                                        Mode::Recover(id.clone()),
                                                        "",
                                                        window,
                                                        cx,
                                                    );
                                                },
                                            )),
                                        )
                                }),
                        )
                    }),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(crate::ui::scrollbar_vertical_popover(&tags_scroll)),
                    ),
            )
    }

    fn build_tag_action_menu(
        menu: FolioMenu,
        app: Entity<Workspace>,
        id: String,
        name: String,
    ) -> FolioMenu {
        let rename_app = app.clone();
        let rename_id = id.clone();
        let rename_name = name.clone();
        let color_app = app.clone();
        let color_id = id.clone();
        let delete_app = app;
        let delete_id = id;
        let delete_name = name;
        menu.min_w(px(148.))
            .item(
                FolioMenuItem::new(crate::i18n::tags::MODE_RENAME_TAG.get())
                    .icon(IconName::PencilLine)
                    .on_click(move |_, window, cx| {
                        rename_app.update(cx, |app, cx| {
                            app.start_tag_rename(rename_id.clone(), &rename_name, window, cx);
                        });
                    }),
            )
            .item(
                FolioMenuItem::new(crate::i18n::tags::CHANGE_TAG_COLOR.get())
                    .icon(IconName::Palette)
                    .on_click(move |_, _, cx| {
                        color_app.update(cx, |app, cx| {
                            app.toggle_tag_colors(color_id.clone(), cx);
                        });
                    }),
            )
            .separator()
            .item(
                FolioMenuItem::new(crate::i18n::tags::DELETE_TAG.get())
                    .icon(IconName::Trash)
                    .danger()
                    .on_click(move |_, _, cx| {
                        delete_app.update(cx, |app, cx| {
                            app.delete_tag(delete_id.clone(), delete_name.clone(), cx);
                        });
                    }),
            )
    }

    fn render_browse_tag_row(
        &self,
        tag: &tags::Tag,
        file_count: usize,
        palette: crate::theme::Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = tag.id.clone();
        let name = tag.name.clone();
        if self.tags.renaming.as_deref() == Some(&id) {
            return Self::inline_tag_input_row(
                SharedString::from(format!("tag-renaming-{id}")),
                &self.tags.rename_input,
                "save-tag-name",
                crate::i18n::tags::SAVE_TAG_NAME.get(),
                |app, window, cx| app.commit_tag_rename(window, cx),
                "cancel-tag-name",
                |app, _, cx| app.cancel_tag_rename(cx),
                cx,
            )
            .into_any_element();
        }

        let (_, bg, fg) = COLORS.get(tag.color as usize).copied().unwrap_or(COLORS[0]);
        let dot = rgb(bg).blend(rgb(fg).opacity(0.4));
        let active_filter = self.tags.filter.contains(&id);
        let showing_colors = self.tags.coloring.as_deref() == Some(&id);
        let row_group: SharedString = format!("tag-row-grp-{id}").into();
        let title = SharedString::from(name.clone());
        let select = id.clone();

        let ctx_app = cx.entity();
        let ctx_id = id.clone();
        let ctx_name = name.clone();
        let menu_app = cx.entity();
        let menu_id = id.clone();
        let menu_name = name.clone();

        let more_btn = div()
            .flex_shrink_0()
            .opacity(if showing_colors { 1.0 } else { 0.0 })
            .group_hover(row_group.clone(), |s| s.opacity(1.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(with_folio_tooltip(
                SharedString::from(format!("tag-more-tip-{id}")),
                "tags-bar",
                crate::i18n::tags::MORE_TAG_ACTIONS.get(),
                crate::ui::panel_toolbar_button(
                    SharedString::from(format!("tag-more-{id}")),
                    palette,
                    cx,
                )
                .w(px(22.))
                .h(px(22.))
                .rounded(RADIUS.chip)
                .icon(crate::ui::icon(IconName::Ellipsis).size(px(13.)))
                .accessibility_label(crate::i18n::tags::MORE_TAG_ACTIONS.get())
                .folio_dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    Self::build_tag_action_menu(
                        menu,
                        menu_app.clone(),
                        menu_id.clone(),
                        menu_name.clone(),
                    )
                }),
            ));

        let row = div()
            .id(SharedString::from(format!("tag-row-{id}")))
            .group(row_group)
            .flex()
            .items_center()
            .gap(SPACING.inline_tight)
            .min_w_0()
            .h(px(PROJECT_ROW_HEIGHT))
            .flex_shrink_0()
            .pl(px(8.))
            .pr(px(10.))
            .rounded(RADIUS.chip)
            .when(active_filter, |row| row.bg(gpui_kit::rgb(palette.selection)))
            .when(!active_filter, |row| {
                row.hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
            })
            .folio_context_menu(move |menu, _, _| {
                Self::build_tag_action_menu(menu, ctx_app.clone(), ctx_id.clone(), ctx_name.clone())
            })
            .child(
                div()
                    .id(SharedString::from(format!("tag-select-{id}")))
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .cursor_pointer()
                    .folio_tooltip("tags-bar", title.clone())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.toggle_tag_filter(select.clone(), cx);
                    }))
                    .child(
                        div().w(px(14.)).flex_shrink_0().flex().justify_center()
                            .child(div().size(px(8.)).rounded_full().bg(dot)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(gpui_kit::rgb(palette.text))
                            .text_ellipsis()
                            .child(name),
                    )
                    .when(active_filter, |row| {
                        row.child(
                            crate::ui::icon(IconName::Check)
                                .size(px(12.))
                                .flex_shrink_0()
                                .text_color(gpui_kit::rgb(palette.accent)),
                        )
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .child(format!("{file_count}")),
                    ),
            )
            .child(more_btn);

        if !showing_colors {
            return row.into_any_element();
        }

        let swatches = Self::render_tag_swatches(
            &id,
            tag.color,
            {
                let id = id.clone();
                move |app, color, cx| {
                    if app.change_tags(Change::Color { tag: &id, color }, cx) {
                        app.tags.coloring = None;
                        cx.notify();
                    }
                }
            },
            cx,
        )
        .px(SPACING.inset_compact)
        .py(SPACING.inline_tight);

        div()
            .flex()
            .flex_col()
            .gap(SPACING.inline_tight)
            .flex_shrink_0()
            .child(row)
            .child(swatches)
            .into_any_element()
    }

    fn render_tag_swatches(
        id: &str,
        selected: u8,
        on_select: impl Fn(&mut Self, u8, &mut Context<Self>) + Clone + 'static,
        cx: &Context<Self>,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(SPACING.inline)
            .children(COLORS.iter().enumerate().map(|(color, &(title, swatch_bg, swatch_fg))| {
                let on_select = on_select.clone();
                let color = color as u8;
                div()
                    .id(SharedString::from(format!("tag-color-{id}-{color}")))
                    .size(px(18.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(swatch_bg))
                    .text_color(rgb(swatch_fg))
                    .cursor_pointer()
                    .hover(|style| style.border_1().border_color(rgb(swatch_fg)))
                    .when(selected == color, |swatch| {
                        swatch.child(crate::ui::icon(IconName::Check).size(px(11.)))
                    })
                    .folio_tooltip("tags-bar", title.get())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        // A swatch inside the create row only picks a color.
                        cx.stop_propagation();
                        on_select(app, color, cx);
                    }))
            }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileTagLayout {
    Hidden,
    Dot,
    Icon,
    Chips { limit: usize, max_chip_width: u16 },
}

fn estimate_text_width(text: &str, font_size: f32) -> f32 {
    text.chars()
        .map(|ch| {
            if !ch.is_ascii() {
                font_size
            } else if matches!(
                ch,
                'i' | 'l' | 'I' | '.' | ',' | ':' | ';' | '!' | '|' | '\'' | ' ' | '-' | '1' | 't' | 'f' | 'r' | 'j'
            ) {
                font_size * 0.42
            } else {
                font_size * 0.60
            }
        })
        .sum()
}

fn chips_required_width(tag_names: &[&str], limit: usize, max_chip_width: f32, font_size: f32) -> f32 {
    let chip_font = (font_size - 2.0).max(10.0);
    let shown = tag_names.len().min(limit);
    // Row gap between filename and tag container is SPACING.inline (8px).
    let mut total = 8.0;
    for (idx, name) in tag_names.iter().take(shown).enumerate() {
        if idx > 0 {
            total += 4.0; // SPACING.inline_tight
        }
        // Each chip has px(SPACING.inset_compact) = 8px * 2 = 16px horizontal padding.
        let chip_w = (estimate_text_width(name, chip_font) + 16.0).min(max_chip_width);
        total += chip_w;
    }
    if tag_names.len() > limit {
        total += 4.0 + 32.0; // gap + "+N" badge (16px padding + digits)
    }
    total
}

/// Prioritize displaying the full filename over tag chips when horizontal space is tight.
fn file_tag_layout(
    sidebar_width: f32,
    depth: usize,
    name: &str,
    font_size: f32,
    tag_names: &[&str],
) -> FileTagLayout {
    if tag_names.is_empty() {
        return FileTagLayout::Hidden;
    }
    // Fixed horizontal chrome in a project tree row (excluding the optional tag container & its gap):
    // outer pr(4) + card border(2) + scroll pr(16) + row mx(16) + pl(8) + pr(8)
    // + checkbox(14) + icon(16) + split button(22) + 3 inner gaps(24) = 130px.
    let row_budget = (sidebar_width - depth as f32 * 15.0 - 130.0).max(0.0);
    let name_width = estimate_text_width(name, font_size) + 10.0;
    let remaining = row_budget - name_width;

    if tag_names.len() >= 2 && remaining >= chips_required_width(tag_names, 2, 64.0, font_size) {
        return FileTagLayout::Chips {
            limit: 2,
            max_chip_width: 64,
        };
    }
    if remaining >= chips_required_width(tag_names, 1, 56.0, font_size) {
        return FileTagLayout::Chips {
            limit: 1,
            max_chip_width: 56,
        };
    }
    // 8px row gap + 20px icon button
    if remaining >= 28.0 {
        return FileTagLayout::Icon;
    }
    // When the filename itself needs truncation, keep only a tiny 6px dot if enough width exists.
    if row_budget >= 96.0 {
        FileTagLayout::Dot
    } else {
        FileTagLayout::Hidden
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn prioritizes_filename_over_tag_chips_when_narrow() {
        // Regression: at default 240px sidebar, "a.md" with 2 tags ("Feat", "Pass") must not
        // render both chips and squeeze "a.md" down to ".".
        let a_two_tags = file_tag_layout(240.0, 0, "a.md", 14.0, &["Feat", "Pass"]);
        assert_eq!(a_two_tags, FileTagLayout::Icon);

        // Single short tag still fits cleanly alongside "a.md" at 240px.
        let a_one_tag = file_tag_layout(240.0, 0, "a.md", 14.0, &["Feat"]);
        assert_eq!(
            a_one_tag,
            FileTagLayout::Chips {
                limit: 1,
                max_chip_width: 56,
            }
        );

        // Wider sidebar (300px): "a.md" fits alongside 2 tag chips without truncation.
        let a_wide = file_tag_layout(300.0, 0, "a.md", 14.0, &["Feat", "Pass"]);
        assert_eq!(
            a_wide,
            FileTagLayout::Chips {
                limit: 2,
                max_chip_width: 64,
            }
        );

        // Default 240px sidebar, Chinese filename: must not show chips that crowd filename.
        let cn_layout = file_tag_layout(240.0, 1, "宽表格渲染.md", 14.0, &["Feat", "UI", "P1"]);
        assert!(
            matches!(cn_layout, FileTagLayout::Dot | FileTagLayout::Hidden),
            "expected compact indicator when chips would crowd filename, got {cn_layout:?}"
        );

        // Wide sidebar: long filename and tags both fit.
        let wide_layout = file_tag_layout(420.0, 1, "卡片样式验收.md", 14.0, &["Pass", "UI"]);
        assert!(
            matches!(wide_layout, FileTagLayout::Chips { limit: 2, .. }),
            "expected 2 chips in wide sidebar, got {wide_layout:?}"
        );

        // Extremely narrow sidebar: hide tags completely so filename gets all space.
        assert_eq!(
            file_tag_layout(190.0, 2, "卡片样式验收.md", 14.0, &["Pass"]),
            FileTagLayout::Hidden
        );
    }
}
