//! Top-level Render implementation for Workspace, preferences/notice overlays, and lightboxes.

use super::*;

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.show_preferences
            && self.preferences_presence.resting_closed()
            && self.preferences.is_some()
        {
            self.preferences = None;
            self.preferences_sub = None;
            self.preferences_close_sub = None;
        }
        if !self.notice_open && self.notice_presence.resting_closed() && self.notice.is_some() {
            self.notice = None;
        }
        // New sessions follow the active workspace; live shells retain their cwd.
        let directory = self.terminal_directory();
        self.terminal.update(cx, |pane, _| pane.set_directory(directory.clone()));
        let active_file = self.focused_attached_file();
        let project_name = self.active_project_name();
        self.ai.update(cx, |pane, cx| {
            pane.set_directory(directory, cx);
            pane.set_project_name(project_name, cx);
            pane.set_active_file(active_file, cx);
        });
        let exports: Vec<_> = self
            .build
            .capture()
            .into_iter()
            .filter_map(|pane| pane.read(cx).export_element())
            .collect();
        let trash_open = self.trash.is_open();
        let cards_open = self.cards.is_open();
        let graph_open = self.graph.is_open();
        let database_open = self.database.is_open();
        let scholar_open = self.scholar.is_open();
        let special_tab_open = cards_open || graph_open || database_open || scholar_open;
        let full_overlay_open = self.database.is_fullscreen();
        let window_overlay_open = trash_open
            || gpui_kit::base::GlobalState::is_in_deferred_context(cx)
            || self.show_preferences
            || self.is_project_menu_open()
            || self.tags.is_editing()
            || self.tree.name_dialog_open()
            || self.dialogs.blocks_workspace()
            || self.latex.math_editor.is_some()
            || self.latex.bib_add.is_some()
            || self.image_lightbox.is_some()
            || self.table_lightbox.is_some()
            || full_overlay_open;
        let modal_open = special_tab_open || window_overlay_open;
        let right_panel_visible = self.right_panel.is_open();
        let maximized = right_panel_visible && self.right_panel.is_maximized();
        let has_active_drag = cx.has_active_drag();
        self.tree.sync_drag_state(has_active_drag);
        let dragging_files = self.tree.is_dragging_files(has_active_drag);
        let manual_base_accepts_drop = self.has_visible_manual_base_pane(cx);
        let show_work_area_drop =
            dragging_files && !modal_open && !maximized && !manual_base_accepts_drop;
        if dragging_files && !show_work_area_drop {
            self.tree.clear_work_area_drop_bounds();
        }
        // Native WebView2 child windows sit above GPUI and would intercept the drop.
        self.documents.sync_pane_visibility(
            self.zen_mode,
            special_tab_open,
            full_overlay_open,
            window_overlay_open || show_work_area_drop,
            window,
            cx,
        );
        self.build.sync_preview_visibility(!self.zen_mode && !full_overlay_open, window, cx);
        let resolved_target = self.compile_target();
        let engine = self.projects.directory().map(|project| {
            resolved_target
                .as_deref()
                .filter(|t| files::is_tex(Path::new(t)))
                .map(|t| project.effective_engine(t))
                .unwrap_or(project.engine)
        });
        let shell_escape = self.projects.directory().is_some_and(|p| p.shell_escape);
        let engine_app = cx.entity();
        let main_app = cx.entity();
        let options_app = cx.entity();
        let clean_app = cx.entity();
        let main_label = self.projects.directory()
            .map(|project| project.main_file.clone())
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| crate::i18n::workspace::SELECT_MAIN_FILE.get().into());
        if self.sidebar_drag.is_some() && !cx.has_active_drag() {
            self.finish_sidebar_drag(cx);
        }
        if self.right_panel_drag.is_some() && !cx.has_active_drag() {
            self.finish_right_panel_drag(window, cx);
        }
        let peek_locked = self.sidebar_peek_locked(window, cx);
        self.sidebar_peek_locked_cached = peek_locked;
        if self.sidebar_peek_open {
            if !self.can_peek_sidebar() {
                self.dismiss_sidebar_peek(cx);
            } else if !self.is_sidebar_peek_hovered()
                && !peek_locked
                && !self.sidebar_peek_close_scheduled
            {
                self.schedule_sidebar_peek_close(cx);
            }
        }
        let resize_app = cx.entity();
        let sidebar_visible = self.is_sidebar_open();
        let sidebar_will_collapse = self.sidebar_drag.is_some_and(|drag| drag.will_collapse);
        let right_will_collapse = self.right_panel_drag.is_some_and(|drag| drag.will_collapse);
        let sidebar_target_w = self
            .settings
            .sidebar_width
            .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
        let right_target_w = self.settings.terminal.panel_width;
        // Drag-to-collapse continues the user's closing gesture immediately;
        // button toggles ease into the first frames so the document doesn't jump.
        let sidebar_policy = if !sidebar_visible && self.sidebar_collapse_from_w.is_some() {
            Transition::new(Duration::from_millis(180)).easing(Easing::EaseOut)
        } else {
            Transition::new(Duration::from_millis(240)).easing(Easing::Ease)
        };
        let right_policy = if !right_panel_visible && self.right_panel.snaps_closed() {
            Transition::new(Duration::from_millis(0)).easing(Easing::Ease)
        } else if !right_panel_visible && self.right_panel_collapse_from_w.is_some() {
            Transition::new(Duration::from_millis(180)).easing(Easing::EaseOut)
        } else {
            let right_duration_ms = (200.0 + right_target_w * 0.16).clamp(240.0, 320.0) as u64;
            Transition::new(Duration::from_millis(right_duration_ms)).easing(Easing::Ease)
        };

        let sidebar_progress = transition_with_status(
            "workspace-left-sidebar-motion",
            if sidebar_visible { 1.0_f32 } else { 0.0_f32 },
            sidebar_policy,
            window,
            cx,
        )
        .value
        .clamp(0.0, 1.0);
        if sidebar_visible || sidebar_progress <= 0.001 {
            self.sidebar_collapse_from_w = None;
        }
        let sidebar_rendered = sidebar_visible || sidebar_progress > 0.001;
        let sidebar_anim_w = if !sidebar_visible {
            self.sidebar_collapse_from_w.unwrap_or(sidebar_target_w)
        } else {
            sidebar_target_w
        };
        let sidebar_now_w = sidebar_anim_w * sidebar_progress;
        let sidebar_opacity = if sidebar_will_collapse {
            0.45
        } else if !sidebar_visible && self.sidebar_collapse_from_w.is_some() {
            0.45 * sidebar_progress
        } else {
            1.0
        };

        let peek_active = !sidebar_rendered && self.sidebar_peek_open && self.can_peek_sidebar();
        let reduce_motion = cx.reduce_motion();
        let peek_sample = if !sidebar_rendered && self.sidebar_peek_presence.should_render(peek_active) {
            Some(crate::ui::sample_presence(
                &mut self.sidebar_peek_presence,
                peek_active,
                crate::ui::motion::HOVER_PREVIEW,
                window,
            ))
        } else {
            None
        };
        let peek_rendered =
            !sidebar_rendered && peek_sample.is_some_and(|s| peek_active || s.active || s.raw > 0.0);
        let (peek_progress, peek_opacity) = peek_sample
            .map(|s| (s.geometry, s.opacity))
            .unwrap_or((0.0, 0.0));

        let right_progress = transition_with_status(
            "workspace-right-panel-motion",
            if right_panel_visible {
                1.0_f32
            } else {
                0.0_f32
            },
            right_policy,
            window,
            cx,
        )
        .value
        .clamp(0.0, 1.0);
        if right_panel_visible || right_progress <= 0.001 {
            self.right_panel_collapse_from_w = None;
        }
        let right_rendered = right_panel_visible || right_progress > 0.001;
        let right_anim_w = if !right_panel_visible {
            self.right_panel_collapse_from_w.unwrap_or(right_target_w)
        } else {
            right_target_w
        };
        let right_now_w = if right_panel_visible && self.right_panel.is_maximized() {
            0.0
        } else {
            right_anim_w * right_progress
        };
        let right_drag_opacity = if right_will_collapse {
            0.45
        } else if !right_panel_visible && self.right_panel_collapse_from_w.is_some() {
            0.45 * right_progress
        } else {
            1.0
        };
        let log_open = self.build.panel_visibility().logs;
        let log_target_w = self.settings.log_width.clamp(220., 700.);
        let log_progress =
            crate::ui::sample_drawer("workspace-build-log-motion", log_open, window, cx);
        let log_rendered = log_open || log_progress > 0.001;
        let log_w = log_target_w * crate::ui::motion::resize_curve(log_progress);
        let area_width = (f32::from(window.viewport_size().width)
            - right_now_w
            - sidebar_now_w
            - log_w
            // Outer left and right shell gutters.
            - if self.zen_mode {
                0.
            } else {
                f32::from(SPACING.inline_tight) * 2.
            })
            .max(200.0);
        let mut work_area = h_resizable("work-area")
            .on_resize(move |state, _, cx| {
                let sizes = state.read(cx).sizes();
                if sizes.len() >= 2 {
                    let ratio = f32::from(sizes[0]) / (f32::from(sizes[0]) + f32::from(sizes[1]));
                    resize_app.update(cx, |app, cx| {
                        app.settings.editor_ratio = ratio;
                        app.persist_settings(cx);
                    });
                }
            })
            .child(
                resizable_panel()
                    .size(px(area_width * self.settings.editor_ratio))
                    .child(self.render_editor(window, cx)),
            );
        if self.build.panel_visibility().preview {
            work_area = work_area.child(
                resizable_panel()
                    .size(px(area_width * (1. - self.settings.editor_ratio)))
                    .child(div().relative().size_full().child(self.render_preview(cx))),
            );
        }
        if !self.zen_mode {
            for path in self.documents.reading_panes() {
                let mut panel = resizable_panel();
                if let Some(width) = self.documents.reading_pane_initial_width(path) {
                    panel = panel.size(px(width.min((area_width - 100.0).max(280.0))));
                }
                work_area =
                    work_area.child(panel.child(self.render_reading_pane(path, window, cx)));
            }
        }
        let label = if self.build.is_busy() {
            crate::i18n::workspace::BTN_STOP_BUILD.get()
        } else {
            crate::i18n::workspace::BTN_COMPILE_BUILD.get()
        };
        let status = self.build.status_label(self.documents.source_version());
        let log_drawer = log_rendered.then(|| {
            let drag_app = cx.entity();
            crate::ui::horizontal_drawer(
                crate::ui::DrawerSide::Right,
                log_open,
                log_progress,
                log_target_w,
                self.render_build_log(window, cx),
            )
            .when(log_open && log_progress >= 0.999, |drawer| {
                drawer.child(
                    resize_handle("build-log-resize", Axis::Horizontal)
                        .inside(HandleEdge::Leading)
                        .on_drag(BuildLogResizeDrag, move |_, _, window, cx| {
                            let start_x = f32::from(window.mouse_position().x);
                            drag_app.update(cx, |app, _| {
                                app.log_drag = Some((
                                    start_x,
                                    app.settings.log_width.clamp(220., 700.),
                                ));
                            });
                            cx.new(|_| BuildLogResizeDrag)
                        }),
                )
            })
        });
        let work_with_logs = div()
            .id("work-with-logs")
            .relative()
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .on_drag_move(cx.listener(
                |app, event: &DragMoveEvent<BuildLogResizeDrag>, _, cx| {
                    let Some((start_x, start_w)) = app.log_drag else {
                        return;
                    };
                    let delta = f32::from(event.event.position.x) - start_x;
                    let next_w = (start_w - delta).clamp(220., 700.).round();
                    if (app.settings.log_width - next_w).abs() >= 1.0 {
                        app.settings.log_width = next_w;
                        app.schedule_resize_save(cx);
                        cx.notify();
                    }
                },
            ))
            .child(
                div()
                    .id("work-area-drop-host")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .child(work_area)
                    .when(show_work_area_drop, |host| {
                        host.child(self.render_work_area_drop_overlay(cx))
                    }),
            )
            .children(log_drawer);
        let palette = self.settings.theme.palette;
        let shell_canvas = palette.island_canvas();
        let shell_hover = palette.island_shell_hover();
        let shell_active = palette.island_shell_active();
        let shell_text = gpui_kit::rgb(palette.text);
        let titlebar_control = |id, icon, box_size, icon_size| {
            crate::ui::control_sized_with_hover(id, icon, box_size, icon_size, move |s| {
                s.bg(shell_hover).text_color(shell_text)
            })
        };
        let zen_mode = self.zen_mode;
        let canvas_card = move |content: AnyElement| -> AnyElement {
            div()
                .relative()
                .size_full()
                .min_w_0()
                .min_h_0()
                .bg(gpui_kit::rgb(palette.surface))
                .when(!zen_mode, |card| {
                    card.rounded(px(PANEL_RADIUS))
                        .overflow_hidden()
                        .shadow(vec![
                            BoxShadow::new(
                                px(0.),
                                px(1.),
                                hsla(0., 0., 0., if palette.is_dark() { 0.22 } else { 0.04 }),
                            )
                            .blur_radius(px(3.)),
                        ])
                })
                .child(content)
                .when(!zen_mode, |card| {
                    card.child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(PANEL_RADIUS))
                            .border_1()
                            .border_color(gpui_kit::rgb(palette.border)),
                    )
                })
                .into_any_element()
        };
        let main_canvas = canvas_card(
            div()
                .relative()
                .size_full()
                .min_w_0()
                .min_h_0()
                // Paint once at work-area coordinates so text panes share the same crop as they scroll.
                .children(self.render_backdrop(cx))
                .child(work_with_logs)
                .into_any_element(),
        );
        let right_panel_content = right_rendered
            .then(|| canvas_card(self.render_right_panel(window, cx)));

        let editor_with_terminal: AnyElement = if maximized {
            div()
                .flex()
                .size_full()
                .min_w_0()
                .min_h_0()
                .children(right_panel_content)
                .into_any_element()
        } else {
            div()
                .id("editor-with-right-panel")
                .relative()
                .flex()
                .size_full()
                .min_w_0()
                .min_h_0()
                .on_drag_move(cx.listener(
                    |app, event: &DragMoveEvent<RightPanelResizeDrag>, _, cx| {
                        let Some(drag) = app.right_panel_drag.as_mut() else {
                            return;
                        };
                        let delta = f32::from(event.event.position.x) - drag.start_x;
                        let raw_w = drag.start_w - delta;
                        let min_w = *TERMINAL_PANEL_WIDTH.start();
                        let max_w = *TERMINAL_PANEL_WIDTH.end();
                        let collapse_threshold = min_w - RIGHT_PANEL_COLLAPSE_OFFSET;
                        if raw_w < collapse_threshold {
                            let changed = !drag.will_collapse;
                            drag.will_collapse = true;
                            if (app.settings.terminal.panel_width - min_w).abs() >= 1.0 {
                                app.settings.terminal.panel_width = min_w;
                                cx.notify();
                            } else if changed {
                                cx.notify();
                            }
                        } else {
                            let was_collapsing = drag.will_collapse;
                            drag.will_collapse = false;
                            let next_w = raw_w.clamp(min_w, max_w).round();
                            if (app.settings.terminal.panel_width - next_w).abs() >= 1.0 {
                                app.settings.terminal.panel_width = next_w;
                                app.schedule_resize_save(cx);
                                cx.notify();
                            } else if was_collapsing {
                                cx.notify();
                            }
                        }
                    },
                ))
                .on_drop(cx.listener(|app, _: &RightPanelResizeDrag, window, cx| {
                    app.finish_right_panel_drag(window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(main_canvas),
                )
                .when(right_rendered, |row| {
                    row.child(
                        div()
                            .relative()
                            .w(px(right_now_w))
                            .h_full()
                            .flex_shrink_0()
                            .when(right_progress < 0.999, |p| p.overflow_hidden())
                            .when(right_drag_opacity < 0.999, |p| p.opacity(right_drag_opacity))
                            .child(
                                div()
                                    .relative()
                                    .w(px(right_anim_w))
                                    .h_full()
                                    .when(!zen_mode, |wrap| wrap.pl(SPACING.inline_tight))
                                    .when(
                                        !right_will_collapse
                                            && self.right_panel_collapse_from_w.is_none(),
                                        |p| p.opacity(0.6 + 0.4 * right_progress),
                                    )
                                    .children(right_panel_content),
                            )
                            .when(right_panel_visible && right_progress >= 0.999, |panel| {
                                let drag_app = cx.entity();
                                panel.child(
                                    card_resize_handle("right-panel-resize", Axis::Horizontal, zen_mode)
                                        .inside(HandleEdge::Leading)
                                        .on_drag(RightPanelResizeDrag, move |_, _, window, cx| {
                                            let start_x = f32::from(window.mouse_position().x);
                                            drag_app.update(cx, |app, _| {
                                                app.right_panel_drag = Some(SidebarDragState {
                                                    start_x,
                                                    start_w: app
                                                        .settings
                                                        .terminal
                                                        .panel_width
                                                        .clamp(
                                                            *TERMINAL_PANEL_WIDTH.start(),
                                                            *TERMINAL_PANEL_WIDTH.end(),
                                                        ),
                                                    will_collapse: false,
                                                });
                                            });
                                            cx.new(|_| RightPanelResizeDrag)
                                        }),
                                )
                            }),
                    )
                })
                .into_any_element()
        };
        let mut app = div()
            .children(exports)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(shell_canvas)
            .text_color(rgb(0x37352f))
            .text_size(px(14.))
            .font_family(crate::ui::sans_font(&self.settings.interface_font))
            .track_focus(&self.focus)
            .key_context("FolioWorkspace")
            .on_modifiers_changed(cx.listener(|app, ev: &ModifiersChangedEvent, _, cx| {
                app.latex_handle_modifiers_changed(ev.modifiers, cx);
            }))
            .on_action(cx.listener(|app, _: &ToggleAi, window, cx| {
                if app.show_preferences {
                    cx.propagate();
                    return;
                }
                app.toggle_right_shortcut(RightPanelView::Ai, window, cx);
            }))
            .on_action(cx.listener(|app, _: &AskAi, window, cx| {
                if app.show_preferences
                    || app.dialogs.blocks_workspace()
                    || app.tree.name_dialog_open()
                    || app.tree.import_modal_open()
                {
                    cx.propagate();
                    return;
                }
                app.ask_ai_active(window, cx);
            }))
            .on_action(cx.listener(|app, _: &ToggleTerminal, window, cx| {
                if app.show_preferences {
                    cx.propagate();
                    return;
                }
                app.toggle_right_shortcut(RightPanelView::Terminal, window, cx);
            }))
            .on_action(cx.listener(|app, _: &ToggleZen, window, cx| {
                if app.show_preferences
                    || app.dialogs.blocks_workspace()
                    || app.tree.name_dialog_open()
                    || app.tree.import_modal_open()
                    || app.image_lightbox.is_some()
                    || app.table_lightbox.is_some()
                    || app.database.is_fullscreen()
                {
                    cx.propagate();
                    return;
                }
                app.toggle_zen_mode(window, cx);
            }))
            .on_action(cx.listener(Self::save_active))
            .on_action(cx.listener(Self::add_project))
            .on_action(
                cx.listener(|app, _: &OpenFile, window, cx| app.open_file_dialog(window, cx)),
            )
            .on_action(cx.listener(Self::compile))
            .on_action(cx.listener(Self::synctex_forward))
            .on_action(cx.listener(Self::latex_find_references))
            .on_action(cx.listener(Self::latex_start_rename))
            .on_action(cx.listener(Self::latex_toggle_bold))
            .on_action(cx.listener(Self::latex_toggle_emph))
            .on_action(cx.listener(Self::latex_toggle_inline_math))
            .on_action(cx.listener(Self::find_file))
            .on_action(cx.listener(|app, _: &Dismiss, window, cx| {
                app.dismiss_sidebar_peek(cx);
                app.close_preferences();
                app.close_image_lightbox(window, cx);
                app.close_table_lightbox(window, cx);
                app.latex_cancel_formula_editor(window, cx);
                app.latex_cancel_bib_add(window, cx);
                app.latex.dismiss_hover_preview();
                app.close_database_fullscreen(cx);
                app.close_project_menu(cx);
                app.dismiss_trash_overlay(cx);
                app.documents.clear_pending_canvas_insert();
                app.tree.dismiss_overlays();
                cx.notify();
            }))
            .on_action(cx.listener(|app, _: &SaveAll, _, cx| {
                app.documents.keep_all_documents();
                app.save_all(cx);
            }))
            .on_action(cx.listener(|app, _: &CloseTab, window, cx| {
                if app.cards.is_open() {
                    app.close_cards(window, cx);
                    return;
                }
                if app.graph.is_open() {
                    app.close_graph(window, cx);
                    return;
                }
                if app.database.is_open() {
                    app.close_database(window, cx);
                    return;
                }
                if app.scholar.is_open() {
                    app.close_scholar(window, cx);
                    return;
                }
                let path = app.documents.active().to_owned();
                app.close_tab(&path, window, cx);
            }))
            .on_action(cx.listener(|app, _: &ToggleSidebar, _, cx| {
                app.toggle_sidebar(cx);
            }))
            .when(!self.zen_mode, |app| {
                let panels = self.build.panel_visibility();
                let preview_open = panels.preview;
                let logs_open = panels.logs;
                let build_failed = self.build.failed();
                let sidebar_shortcut =
                    AppSettings::format_key_badge(&self.settings.key_for("toggle_sidebar"));
                let sidebar_tip = if sidebar_visible {
                    format!(
                        "{} · {sidebar_shortcut}",
                        crate::i18n::workspace::TOOLTIP_TOGGLE_SIDEBAR_CLOSE.get()
                    )
                } else {
                    format!(
                        "{} · {sidebar_shortcut}",
                        crate::i18n::workspace::TOOLTIP_TOGGLE_SIDEBAR_OPEN.get()
                    )
                };

                app.child(
                    div()
                        .flex()
                        .h(px(crate::ui::TITLEBAR_HEIGHT))
                    .flex_shrink_0()
                    .items_center()
                    .pl(SPACING.inline_tight)
                    .gap(SPACING.inline_tight)
                    .bg(shell_canvas)
                    .child(
                        div()
                            .id("top-toggle-sidebar-host")
                            .h_full()
                            .flex()
                            .items_center()
                            .on_hover(cx.listener(|app, hovered, window, cx| {
                                app.on_sidebar_peek_trigger_hover(*hovered, window, cx);
                            }))
                            .child(
                                titlebar_control(
                                    "top-toggle-sidebar",
                                    if sidebar_visible {
                                        IconName::PanelLeftClose
                                    } else {
                                        IconName::PanelLeftOpen
                                    },
                                    28.,
                                    16.,
                                )
                                .when(sidebar_visible, |c| {
                                    c.bg(shell_active).text_color(shell_text)
                                })
                                .when(!peek_active, |c| {
                                    c.folio_tooltip("workspace-titlebar", sidebar_tip.clone())
                                })
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.dismiss_sidebar_peek(cx);
                                    app.toggle_sidebar(cx);
                                })),
                            ),
                    )
                    .child(
                        div()
                            .id("window-drag")
                            .flex_1()
                            .min_w(px(48.))
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .text_color(rgb(MUTED))
                            .text_xs()
                            .window_control_area(WindowControlArea::Drag),
                    )
                    .when(resolved_target.is_some(), |header| {
                        header.child(
                            button("compile", label)
                                .h(px(28.))
                                .px(SPACING.inset_compact)
                                .text_size(px(12.5))
                                .text_color(rgb(0x4b7b59))
                                .folio_tooltip(
                                    "workspace-titlebar",
                                    self.build.compile_tooltip(
                                        resolved_target.as_deref().unwrap_or_else(|| {
                                            crate::i18n::workspace::MAIN_FILE_FALLBACK.get()
                                        }),
                                        self.documents.source_version(),
                                    ),
                                )
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.compile(&Compile, window, cx)
                                })),
                        )
                    })
                    .when(self.projects.active_id().is_some(), |header| {
                        header.child(with_folio_tooltip(
                            "compile-settings-tip",
                            "workspace-titlebar",
                            crate::i18n::workspace::TOOLTIP_BUILD_SETTINGS.get(),
                            Button::new("compile-settings")
                                .ghost()
                                .compact()
                                .with_size(px(16.))
                                .w(px(28.))
                                .h(px(28.))
                                .rounded(RADIUS.chip)
                                .icon(crate::ui::icon(IconName::SlidersHorizontal).size(px(15.)))
                                .accessibility_label(
                                    crate::i18n::workspace::TOOLTIP_BUILD_SETTINGS.get(),
                                )
                                .folio_dropdown_menu(move |menu, _, cx| {
                                    let menu =
                                        [Engine::Xelatex, Engine::Pdflatex, Engine::Lualatex]
                                            .into_iter()
                                            .fold(
                                                menu.min_w(px(220.)).label(
                                                    crate::i18n::workspace::LABEL_COMPILE_ENGINE.get(),
                                                ),
                                                |menu, choice| {
                                                    let app = engine_app.clone();
                                                    menu.item(
                                                        FolioMenuItem::new(choice.display_name())
                                                            .checked(engine == Some(choice))
                                                            .on_click(move |_, _, cx| {
                                                                app.update(cx, |app, cx| {
                                                                    app.set_engine(choice, cx)
                                                                })
                                                            }),
                                                    )
                                                },
                                            );
                                    let main_files: Vec<String> = main_app
                                        .read(cx)
                                        .tree
                                        .files()
                                        .iter()
                                        .filter(|file| files::is_tex(Path::new(&file.path)))
                                        .map(|file| file.path.clone())
                                        .collect();
                                    let menu = main_files.into_iter().fold(
                                        menu.separator().label(
                                            crate::i18n::workspace::LABEL_MAIN_FILE.get(),
                                        ),
                                        |menu, file| {
                                            let app = main_app.clone();
                                            menu.item(
                                                FolioMenuItem::new(file.clone())
                                                    .checked(file == main_label)
                                                    .on_click(move |_, _, cx| {
                                                        app.update(cx, |app, cx| {
                                                            app.set_main_file(&file, cx);
                                                        })
                                                    }),
                                            )
                                        },
                                    );
                                    let opt_app = options_app.clone();
                                    let rebuild_app = clean_app.clone();
                                    menu.separator()
                                        .label(crate::i18n::workspace::LABEL_BUILD_OPTIONS.get())
                                        .item(
                                            FolioMenuItem::new(
                                                crate::i18n::workspace::OPTION_SHELL_ESCAPE.get(),
                                            )
                                            .checked(shell_escape)
                                            .on_click(move |_, _, cx| {
                                                opt_app.update(cx, |app, cx| {
                                                    app.toggle_shell_escape(cx);
                                                })
                                            }),
                                        )
                                        .item(
                                            FolioMenuItem::new(
                                                crate::i18n::workspace::ACTION_CLEAN_REBUILD.get(),
                                            )
                                            .on_click(move |_, window, cx| {
                                                rebuild_app.update(cx, |app, cx| {
                                                    app.clean_rebuild(window, cx);
                                                })
                                            }),
                                        )
                                }),
                        ))
                    })
                    .when(!status.is_empty(), |header| {
                        header.child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_shrink_0()
                                .gap(SPACING.inline_tight)
                                .text_xs()
                                .text_color(if self.build.failed() {
                                    gpui_kit::rgb(palette.danger)
                                } else {
                                    rgb(MUTED)
                                })
                                .when(self.build.is_running(), |s| {
                                    s.w(px(120.))
                                        .text_color(rgb(crate::ui::MAIN_TEX_COLOR))
                                })
                                .child(status)
                                .when(self.build.is_running(), |s| {
                                    // latexmk has no reliable percentage; show activity without inventing one.
                                    s.child(
                                        Progress::new("build-progress")
                                            .loading(true)
                                            .accessibility_label(
                                                crate::i18n::workspace::STATUS_BUILDING.get(),
                                            )
                                            .color(rgb(crate::ui::MAIN_TEX_COLOR))
                                            .h(px(3.)),
                                    )
                                }),
                        )
                    })
                    .child(
                        titlebar_control("top-toggle-preview", IconName::Columns2, 28., 15.)
                            .when(preview_open, |c| {
                                c.bg(shell_active)
                                    .text_color(shell_text)
                            })
                            .folio_tooltip(
                                "workspace-titlebar",
                                if preview_open {
                                    format!(
                                        "{} ({})",
                                        crate::i18n::right_panel::ACTION_PDF_PREVIEW.get(),
                                        crate::i18n::right_panel::BADGE_OPENED.get()
                                    )
                                } else {
                                    crate::i18n::right_panel::ACTION_PDF_PREVIEW.get().to_owned()
                                },
                            )
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.build.toggle_preview();
                                cx.notify();
                            })),
                    )
                    .child(
                        titlebar_control("top-toggle-logs", IconName::ListTree, 28., 15.)
                            .relative()
                            .when(logs_open, |c| {
                                c.bg(shell_active)
                                    .text_color(shell_text)
                            })
                            .when(build_failed && !logs_open, |c| {
                                c.text_color(gpui_kit::rgb(palette.danger)).child(
                                    div()
                                        .absolute()
                                        .top(px(5.))
                                        .right(px(5.))
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(gpui_kit::rgb(palette.danger)),
                                )
                            })
                            .folio_tooltip(
                                "workspace-titlebar",
                                if logs_open {
                                    format!(
                                        "{} ({})",
                                        crate::i18n::right_panel::ACTION_BUILD_LOGS.get(),
                                        crate::i18n::right_panel::BADGE_EXPANDED.get()
                                    )
                                } else if build_failed {
                                    format!(
                                        "{} ({})",
                                        crate::i18n::right_panel::ACTION_BUILD_LOGS.get(),
                                        crate::i18n::right_panel::BADGE_BUILD_FAILED.get()
                                    )
                                } else {
                                    crate::i18n::right_panel::ACTION_BUILD_LOGS.get().to_owned()
                                },
                            )
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.build.toggle_logs();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .w(px(1.))
                            .h(px(14.))
                            .mx(SPACING.inline_tight)
                            .bg(gpui_kit::rgb(palette.divider)),
                    )
                    .child(
                        titlebar_control("toggle-right-panel", IconName::PanelRightOpen, 28., 15.)
                            .when(right_panel_visible, |c| {
                                c.bg(shell_active)
                                    .text_color(shell_text)
                            })
                            .folio_tooltip(
                                "workspace-titlebar",
                                if right_panel_visible {
                                    crate::i18n::workspace::TOOLTIP_COLLAPSE_RIGHT_HUB.get()
                                } else {
                                    crate::i18n::workspace::TOOLTIP_EXPAND_RIGHT_HUB.get()
                                },
                            )
                            .on_click(cx.listener(|app, _, window, cx| {
                                if app.right_panel.is_open() {
                                    app.close_right_panel(window, cx);
                                } else {
                                    app.open_right_panel(RightPanelView::Hub, window, cx);
                                }
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .h_full()
                            .flex_shrink_0()
                            .child(
                                titlebar_control("minimize", IconName::Minus, 40., 14.)
                                    .w(px(40.))
                                    .h_full()
                                    .rounded_none()
                                    .window_control_area(WindowControlArea::Min),
                            )
                            .child(
                                titlebar_control("maximize", IconName::Maximize2, 40., 14.)
                                    .w(px(40.))
                                    .h_full()
                                    .rounded_none()
                                    .window_control_area(WindowControlArea::Max),
                            )
                            .child(
                                crate::ui::control_sized_base("close-window", IconName::Close, 40., 14.)
                                    .w(px(40.))
                                    .h_full()
                                    .rounded_none()
                                    .hover(|s| s.bg(rgb(0xdf5151)).text_color(crate::theme::on_accent()))
                                    .active(|s| s.bg(rgb(0xb92d2d)).text_color(crate::theme::on_accent()))
                                    .window_control_area(WindowControlArea::Close),
                            ),
                    ),
                )
            })
            .child(
                // Constrain the resize group to the space below the title bar.
                div().flex_1().min_h_0().overflow_hidden().child({
                    let main_content = editor_with_terminal;
                    if !sidebar_rendered && !peek_rendered {
                        self.tree.clear_trash_bounds();
                    }
                    div()
                        .id("workspace-body")
                        .relative()
                        .flex()
                        .size_full()
                        .min_w_0()
                        .min_h_0()
                        .when(!zen_mode, |row| row.pl(SPACING.inline_tight))
                        .on_drag_move(cx.listener(
                            |app, event: &DragMoveEvent<SidebarResizeDrag>, _, cx| {
                                let Some(drag) = app.sidebar_drag.as_mut() else {
                                    return;
                                };
                                let delta = f32::from(event.event.position.x) - drag.start_x;
                                let raw_w = drag.start_w + delta;
                                if raw_w < SIDEBAR_COLLAPSE_THRESHOLD {
                                    let changed = !drag.will_collapse;
                                    drag.will_collapse = true;
                                    if (app.settings.sidebar_width - SIDEBAR_MIN_WIDTH).abs() >= 1.0 {
                                        app.settings.sidebar_width = SIDEBAR_MIN_WIDTH;
                                        cx.notify();
                                    } else if changed {
                                        cx.notify();
                                    }
                                } else {
                                    let was_collapsing = drag.will_collapse;
                                    drag.will_collapse = false;
                                    let next_w = raw_w
                                        .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
                                        .round();
                                    if (app.settings.sidebar_width - next_w).abs() >= 1.0 {
                                        app.settings.sidebar_width = next_w;
                                        app.schedule_resize_save(cx);
                                        cx.notify();
                                    } else if was_collapsing {
                                        cx.notify();
                                    }
                                }
                            },
                        ))
                        .on_drop(cx.listener(|app, _: &SidebarResizeDrag, _, cx| {
                            app.finish_sidebar_drag(cx);
                        }))
                        .when(sidebar_rendered, |row| {
                            row.child(
                                div()
                                    .relative()
                                    .w(px(sidebar_now_w))
                                    .h_full()
                                    .flex_shrink_0()
                                    .when(sidebar_progress < 0.999, |p| p.overflow_hidden())
                                    .when(!zen_mode, |p| p.pb(SPACING.inline_tight))
                                    .when(sidebar_opacity < 0.999, |p| p.opacity(sidebar_opacity))
                                    .child(
                                        div()
                                            .relative()
                                            .w(px(sidebar_anim_w))
                                            .h_full()
                                            .left(px(-sidebar_anim_w * (1.0 - sidebar_progress)))
                                            .when(!zen_mode, |inner| inner.pr(SPACING.inline_tight))
                                            .child(canvas_card(self.render_sidebar(window, cx))),
                                    )
                                    .when(
                                        sidebar_visible && sidebar_progress >= 0.999,
                                        |panel| {
                                            let drag_app = cx.entity();
                                            panel.child(
                                                card_resize_handle(
                                                    "sidebar-resize",
                                                    Axis::Horizontal,
                                                    zen_mode,
                                                )
                                                .inside(HandleEdge::Trailing)
                                                    .on_drag(
                                                        SidebarResizeDrag,
                                                        move |_, _, window, cx| {
                                                            let start_x = f32::from(
                                                                window.mouse_position().x,
                                                            );
                                                            drag_app.update(cx, |app, _| {
                                                                app.sidebar_drag =
                                                                    Some(SidebarDragState {
                                                                        start_x,
                                                                        start_w: app
                                                                            .settings
                                                                            .sidebar_width
                                                                            .clamp(
                                                                                SIDEBAR_MIN_WIDTH,
                                                                                SIDEBAR_MAX_WIDTH,
                                                                            ),
                                                                        will_collapse: false,
                                                                    });
                                                            });
                                                            cx.new(|_| SidebarResizeDrag)
                                                        },
                                                    ),
                                            )
                                        },
                                    ),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .min_h_0()
                                .when(!zen_mode, |host| {
                                    host.pr(SPACING.inline_tight).pb(SPACING.inline_tight)
                                })
                                .child(main_content),
                        )
                        .when(peek_rendered, |row| {
                            let mut peek_bg: Hsla = gpui_kit::rgb(palette.surface).into();
                            if palette.is_dark() {
                                peek_bg.l = (peek_bg.l + 0.04).min(1.0);
                                peek_bg.a = 0.91;
                            } else {
                                peek_bg.l = (peek_bg.l + 0.03).min(1.0);
                                peek_bg.a = 0.93;
                            }
                            let peek_border = if palette.is_dark() {
                                hsla(0., 0., 1., 0.12)
                            } else {
                                hsla(0., 0., 0., 0.09)
                            };
                            let slide = if reduce_motion {
                                0.0
                            } else {
                                -8.0 * (1.0 - peek_progress)
                            };
                            row.child(
                                div()
                                    .id("sidebar-peek-overlay")
                                    .absolute()
                                    .top(px(-6.))
                                    .pt(px(6.))
                                    .bottom(SPACING.inline_tight)
                                    .left(px(f32::from(SPACING.inline_tight) + slide))
                                    .w(px(sidebar_target_w))
                                    .opacity(peek_opacity.clamp(0.0, 1.0))
                                    .on_hover(cx.listener(|app, hovered, _, cx| {
                                        app.on_sidebar_peek_bridge_hover(*hovered, cx);
                                    }))
                                    .child(
                                        div()
                                            .id("sidebar-peek-card")
                                            .relative()
                                            .size_full()
                                            .min_w_0()
                                            .min_h_0()
                                            .bg(peek_bg)
                                            .rounded(px(PANEL_RADIUS))
                                            .border_1()
                                            .border_color(peek_border)
                                            .overflow_hidden()
                                            .occlude()
                                            .on_hover(cx.listener(|app, hovered, _, cx| {
                                                app.on_sidebar_peek_panel_hover(*hovered, cx);
                                            }))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_mouse_down(MouseButton::Right, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_scroll(|_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .shadow(vec![
                                                BoxShadow::new(
                                                    px(0.),
                                                    px(8.),
                                                    hsla(
                                                        0.,
                                                        0.,
                                                        0.,
                                                        if palette.is_dark() { 0.30 } else { 0.09 },
                                                    ),
                                                )
                                                .blur_radius(px(20.)),
                                                BoxShadow::new(
                                                    px(0.),
                                                    px(2.),
                                                    hsla(
                                                        0.,
                                                        0.,
                                                        0.,
                                                        if palette.is_dark() { 0.16 } else { 0.04 },
                                                    ),
                                                )
                                                .blur_radius(px(4.)),
                                            ])
                                            .child(self.render_sidebar(window, cx)),
                                    ),
                            )
                        })
                }),
            )
            .when(self.tags.editor_visible(), |app| app.child(self.render_tag_editor(window, cx)))
            .child({
                let app_weak = cx.entity().downgrade();
                crate::ui::on_instant_hover_press(move |window, cx| {
                    if let Some(app) = app_weak.upgrade() {
                        app.update(cx, |app, cx| app.flush_pending_sidebar_peek(window, cx));
                    }
                })
            })
            .children(self.render_notice(window, cx))
            .when_some(self.question.as_ref(), |app, popover| {
                let viewport = window.viewport_size();
                let width = px(320.).min(viewport.width - px(16.));
                let x = popover.anchor.x.clamp(px(8.), viewport.width - width - px(8.));
                let above = popover.anchor.y > px(188.);
                let y = if above { popover.anchor.y - px(26.) } else { popover.anchor.y + px(24.) };
                let card = if popover.editing {
                    crate::ai::question_editor(
                        &self.question_input,
                        cx,
                        cx.listener(|app, _, window, cx| app.confirm_question(window, cx)),
                        cx.listener(|app, _, window, cx| app.cancel_question(window, cx)),
                        cx.listener(|app, _, window, cx| app.remove_editing_question(window, cx)),
                    )
                    .w(width)
                } else {
                    crate::ai::question_input(
                        &self.question_input,
                        cx,
                        cx.listener(|app, _, window, cx| app.confirm_question(window, cx)),
                    )
                    .w(width)
                    .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                        app.question = None;
                        app.sync_questions(cx);
                        cx.notify();
                    }))
                };
                app.child(
                    deferred(
                        anchored()
                            .position(point(x, y))
                            .anchor(if above { Anchor::BottomLeft } else { Anchor::TopLeft })
                            .snap_to_window_with_margin(SPACING.inline)
                            .child(card),
                    )
                    .with_priority(6),
                )
            })
            .when(
                self.zen_mode
                    && !right_panel_visible
                    && !self.documents.active_markdown_search_open(cx),
                |app| {
                    let palette = crate::theme::palette();
                    let shortcut =
                        AppSettings::format_key_badge(&self.settings.key_for("toggle_zen"));
                    app.child(
                        div()
                            .id("zen-exit-pill")
                            .absolute()
                            .top(SPACING.stack)
                            .right(SPACING.inset)
                            .h(px(26.))
                            .px(SPACING.inset)
                            .rounded_full()
                            .bg(gpui_kit::rgb(palette.surface))
                            .border_1()
                            .border_color(gpui_kit::rgb(palette.border))
                            .shadow_sm()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .text_xs()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .opacity(0.28)
                            .hover(move |s| {
                                s.opacity(1.0)
                                    .bg(gpui_kit::rgb(palette.hover))
                                    .text_color(gpui_kit::rgb(palette.text))
                            })
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.toggle_zen_mode(window, cx);
                            }))
                            .child(crate::ui::icon(IconName::Close).size(px(12.)))
                            .child(crate::i18n::workspace::exit_zen_label(&shortcut)),
                    )
                },
            );
        app = app.children(self.render_name_dialog(window, cx));
        app = app.children(self.render_preferences_overlay(window, cx));
        app.children(self.render_project_menu_popover(window, cx))
            .children(self.render_trash_popover(window, cx))
            .when_some(self.render_database_fullscreen(cx), |app, overlay| {
                app.child(deferred(overlay).with_priority(8))
            })
            .when_some(self.render_dialog(window, cx), |app, dialog| {
                app.child(deferred(dialog).with_priority(10))
            })
            .when_some(self.render_import_modal(window, cx), |app, modal| {
                app.child(deferred(modal).with_priority(10))
            })
            .when_some(self.render_pdf_tools_dialog(window, cx), |app, dialog| {
                app.child(deferred(dialog).with_priority(10))
            })
            .when_some(self.render_canvas_target_picker(window, cx), |app, picker| {
                app.child(deferred(picker).with_priority(10))
            })
            .when_some(self.render_canvas_note_picker(window, cx), |app, picker| {
                app.child(deferred(picker).with_priority(10))
            })
            .when_some(self.image_lightbox.as_ref(), |app, (lightbox, _)| {
                app.child(deferred(lightbox.clone()).with_priority(20))
            })
            .when_some(self.table_lightbox.as_ref(), |app, (lightbox, _)| {
                app.child(deferred(lightbox.clone()).with_priority(20))
            })
            .when_some(self.render_latex_hover_preview(window, cx), |app, preview| {
                app.child(preview)
            })
            .when_some(self.render_latex_formula_modal(cx), |app, modal| {
                app.child(deferred(modal).with_priority(20))
            })
            .when_some(self.render_latex_bib_add_modal(cx), |app, modal| {
                app.child(deferred(modal).with_priority(20))
            })
    }
}

impl Workspace {
    pub(super) fn render_preferences_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.show_preferences;
        if !self.preferences_presence.should_render(open) {
            return None;
        }
        let preferences = self.preferences.clone()?;
        if cx.reduce_motion() {
            self.preferences_presence.snap(open);
        }
        let sample = crate::ui::sample_presence(
            &mut self.preferences_presence,
            open,
            crate::ui::motion::LARGE_MODAL,
            window,
        );
        if !open && !sample.active && sample.raw <= 0.0 {
            self.preferences = None;
            self.preferences_sub = None;
            self.preferences_close_sub = None;
            return None;
        }
        let palette = crate::theme::palette();
        let card = div()
            .id("preferences-modal-card")
            .w(px(925.))
            .h(px(650.))
            .max_w(relative(0.86))
            .max_h(relative(0.84))
            .rounded(RADIUS.dialog)
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.modal_shadow())
            .bg(rgb(palette.background))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("preferences-content")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .rounded(RADIUS.dialog)
                    .child(preferences),
            );
        let shell = crate::ui::modal_presence_shell("preferences-overlay", card, open, sample)
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .when(open, |shell| {
                shell.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, _, _, cx| {
                        app.close_preferences();
                        cx.notify();
                    }),
                )
            });
        Some(deferred(shell).with_priority(10).into_any_element())
    }

    pub(super) fn render_notice(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.notice_open;
        let notice = self.notice.clone()?;
        if !self.notice_presence.should_render(open) {
            return None;
        }
        if cx.reduce_motion() {
            self.notice_presence.snap(open);
        }
        let sample = crate::ui::sample_presence(
            &mut self.notice_presence,
            open,
            crate::ui::motion::TOAST,
            window,
        );
        if !open && !sample.active && sample.raw <= 0.0 {
            return None;
        }
        let rise = 12.0 * (1.0 - sample.geometry);
        Some(
            div()
                .id("notice-toast")
                .absolute()
                .bottom(SPACING.section - px(rise))
                .right(SPACING.inset - px(rise))
                .max_w(px(360.))
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .pl(SPACING.inset)
                .pr(SPACING.inline)
                .py(SPACING.stack_tight)
                .rounded(RADIUS.card)
                .bg(rgb(0xfffaf0))
                .border_1()
                .border_color(rgb(0xf0dec0))
                .shadow_md()
                .text_xs()
                .text_color(rgb(0x5c4628))
                .opacity(sample.opacity)
                .child(div().flex_1().min_w_0().child(notice))
                .child(
                    crate::ui::control("dismiss-notice", IconName::Close)
                        .size(px(20.))
                        .when(open, |control| {
                            control.on_click(cx.listener(|app, _, _, cx| {
                                app.notice_open = false;
                                app.notice_until = None;
                                cx.notify();
                            }))
                        }),
                )
                .into_any_element(),
        )
    }

    pub(super) fn show_lightbox(
        &mut self,
        lightbox: Entity<crate::image::ImageLightbox>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_image_lightbox(window, cx);
        self.close_table_lightbox(window, cx);
        let subscription = cx.subscribe_in(
            &lightbox,
            window,
            |app, _, _: &crate::image::LightboxClose, window, cx| {
                app.close_image_lightbox(window, cx);
            },
        );
        self.image_lightbox = Some((lightbox, subscription));
        cx.notify();
    }

    pub(super) fn open_table_lightbox(
        &mut self,
        markdown: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_image_lightbox(window, cx);
        self.close_table_lightbox(window, cx);
        let settings = self.settings.clone();
        let math = self.math.clone();
        let lightbox = cx.new(|cx| {
            crate::markdown::TableLightbox::new(markdown, settings, &math, window, cx)
        });
        let subscription = cx.subscribe_in(
            &lightbox,
            window,
            |app, _, _: &crate::markdown::TableLightboxClose, window, cx| {
                app.close_table_lightbox(window, cx);
            },
        );
        self.table_lightbox = Some((lightbox, subscription));
        cx.notify();
    }

    pub(super) fn close_table_lightbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((lightbox, _)) = self.table_lightbox.take() {
            lightbox.update(cx, |view, cx| view.release(window, cx));
            cx.notify();
        }
    }

    pub(super) fn open_svg_lightbox(
        &mut self,
        tree: Arc<usvg::Tree>,
        image: std::sync::Arc<RenderImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lightbox = cx.new(|cx| crate::image::ImageLightbox::new_svg(tree, image, window, cx));
        self.show_lightbox(lightbox, window, cx);
    }

    pub(super) fn open_image_lightbox(
        &mut self,
        doc_dir: PathBuf,
        uri: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lightbox =
            cx.new(|cx| crate::image::ImageLightbox::new_markdown_image(doc_dir, uri, window, cx));
        self.show_lightbox(lightbox, window, cx);
    }

    pub(super) fn close_image_lightbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((lightbox, _)) = self.image_lightbox.take() {
            lightbox.update(cx, |view, cx| view.release(window, cx));
            cx.notify();
        }
    }
}
