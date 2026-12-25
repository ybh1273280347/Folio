//! Floating graph HUD overlays: search bar with result dropdown, local-focus pill,
//! view/filter settings popover, and bottom-right zoom pill.

use super::*;
use crate::ui::FolioTooltipExt as _;

impl GraphPane {
    pub(super) fn attach_hud_overlays<E: ParentElement>(
        &self,
        mut viewport: E,
        palette: Palette,
        percent: u32,
        has_search_query: bool,
        cx: &mut Context<Self>,
    ) -> E {
        let mut hud_bg = palette.elevated_surface();
        hud_bg.a = 0.92;
        let mut hud_border = palette.card_border();
        hud_border.a = 0.90;
        let hud_shadow = vec![
            BoxShadow::new(
                px(0.),
                px(2.),
                hsla(0., 0., 0., if palette.is_dark() { 0.28 } else { 0.06 }),
            )
            .blur_radius(px(10.)),
        ];

        if !self.local_mode {
            // Top-left floating search capsule + dropdown matches + local-focus pill.
            let search_col = div()
                .id("graph-search-stack")
                .absolute()
                .top(SPACING.inset)
                .left(SPACING.inset)
                .flex()
                .flex_col()
                .gap(SPACING.inline)
                .child(Self::occlude_overlay(
                    div()
                        .id("graph-search-hud")
                        .h(px(34.))
                        .px(SPACING.inset)
                        .rounded(RADIUS.control)
                        .bg(hud_bg)
                        .border_1()
                        .border_color(hud_border)
                        .shadow(hud_shadow.clone())
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .child(
                            crate::ui::icon(IconName::Search)
                                .size(px(14.))
                                .text_color(gpui_kit::rgb(palette.muted)),
                        )
                        .child(
                            div().w(px(196.)).child(
                                Input::new(&self.search_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(26.))
                                    .text_xs(),
                            ),
                        )
                        .when(has_search_query, |row| {
                            row.child(
                                div()
                                    .text_xs()
                                    .text_color(gpui_kit::rgb(palette.muted))
                                    .whitespace_nowrap()
                                    .child(i18n_graph::search_matches_summary(
                                        self.visible.matched_nodes.len(),
                                    )),
                            )
                            .child(
                                Button::new("graph-search-clear")
                                    .ghost()
                                    .compact()
                                    .w(px(20.))
                                    .h(px(20.))
                                    .rounded(RADIUS.chip)
                                    .icon(crate::ui::icon(IconName::Close).size(px(12.)))
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        pane.search_input.update(cx, |input, cx| {
                                            input.set_value("", window, cx);
                                        });
                                        pane.set_search_query(String::new(), cx);
                                    })),
                            )
                        }),
                    cx,
                ));

            let search_matches: Vec<(usize, String, String, Rgba)> = if has_search_query {
                self.visible
                    .ordered_matches
                    .iter()
                    .take(8)
                    .filter_map(|&ni| {
                        let node = self.snapshot.nodes.get(ni)?;
                        Some((
                            ni,
                            node.label.clone(),
                            node.rel_path.clone(),
                            self.node_color(node, palette),
                        ))
                    })
                    .collect()
            } else {
                Vec::new()
            };

            let search_col = search_col.when(!search_matches.is_empty(), |col| {
                col.child(Self::occlude_overlay(
                    div()
                        .id("graph-search-results")
                        .w(px(286.))
                        .max_h(px(240.))
                        .p(SPACING.inline_tight)
                        .rounded(RADIUS.card)
                        .bg(hud_bg)
                        .border_1()
                        .border_color(hud_border)
                        .shadow(hud_shadow.clone())
                        .flex()
                        .flex_col()
                        .gap(SPACING.inline_tight)
                        .children(search_matches.into_iter().map(|(ni, label, rel_path, dot_col)| {
                            let is_sel = self.selected_node == Some(ni);
                            div()
                                .id(("graph-search-hit", ni))
                                .px(SPACING.inset_compact)
                                .py(SPACING.inline_tight)
                                .rounded(RADIUS.control)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(SPACING.inline)
                                .cursor_pointer()
                                .when(is_sel, |row| row.bg(gpui_kit::rgb(palette.selection)))
                                .when(!is_sel, |row| {
                                    row.hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                                })
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    pane.selected_node = Some(ni);
                                    pane.center_on_node(ni, None, cx);
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline)
                                        .min_w_0()
                                        .child(
                                            div()
                                                .w(px(7.))
                                                .h(px(7.))
                                                .rounded_full()
                                                .flex_shrink_0()
                                                .bg(dot_col),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_medium()
                                                .text_color(gpui_kit::rgb(palette.text))
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .whitespace_nowrap()
                                                .child(label),
                                        ),
                                )
                                .child(
                                    div()
                                        .max_w(px(110.))
                                        .text_size(px(10.5))
                                        .text_color(gpui_kit::rgb(palette.muted))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .child(rel_path),
                                )
                        })),
                    cx,
                ))
            });

            let focus_center_info = self
                .filter
                .focus_center
                .as_deref()
                .and_then(|id| self.snapshot.node_index(id))
                .and_then(|idx| self.snapshot.nodes.get(idx).map(|n| (idx, n.label.clone())));

            let search_col = search_col.when_some(focus_center_info, |col, (center_idx, center_name)| {
                let depth = self.filter.focus_depth;
                col.child(Self::occlude_overlay(
                    div()
                        .id("graph-local-focus-pill")
                        .h(px(30.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.control)
                        .bg(hud_bg)
                        .border_1()
                        .border_color(hud_border)
                        .shadow(hud_shadow.clone())
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .child(
                            crate::ui::icon(IconName::ChartNetwork)
                                .size(px(13.))
                                .text_color(gpui_kit::rgb(palette.accent)),
                        )
                        .child(
                            div()
                                .max_w(px(136.))
                                .text_xs()
                                .font_medium()
                                .text_color(gpui_kit::rgb(palette.text))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(i18n_graph::local_focus_label(&center_name)),
                        )
                        .child(
                            div()
                                .id("graph-focus-1hop")
                                .h(px(20.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(11.))
                                .when(depth == 1, |el| {
                                    el.bg(gpui_kit::rgb(palette.selection))
                                        .font_medium()
                                        .text_color(gpui_kit::rgb(palette.text))
                                })
                                .when(depth != 1, |el| {
                                    el.text_color(gpui_kit::rgb(palette.muted))
                                        .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                                })
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    pane.focus_local_neighborhood(center_idx, 1, cx);
                                }))
                                .child(i18n_graph::HOP_1.get()),
                        )
                        .child(
                            div()
                                .id("graph-focus-2hop")
                                .h(px(20.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(11.))
                                .when(depth == 2, |el| {
                                    el.bg(gpui_kit::rgb(palette.selection))
                                        .font_medium()
                                        .text_color(gpui_kit::rgb(palette.text))
                                })
                                .when(depth != 2, |el| {
                                    el.text_color(gpui_kit::rgb(palette.muted))
                                        .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                                })
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    pane.focus_local_neighborhood(center_idx, 2, cx);
                                }))
                                .child(i18n_graph::HOP_2.get()),
                        )
                        .child(crate::ui::with_folio_tooltip(
                            "graph-focus-exit-tip",
                            "graph-hud",
                            i18n_graph::BTN_EXIT_LOCAL.get(),
                            Button::new("graph-focus-exit")
                                .ghost()
                                .compact()
                                .w(px(20.))
                                .h(px(20.))
                                .rounded(RADIUS.chip)
                                .icon(crate::ui::icon(IconName::Close).size(px(11.)))
                                .accessibility_label(i18n_graph::BTN_EXIT_LOCAL.get())
                                .on_click(cx.listener(|pane, _, _, cx| {
                                    pane.clear_local_focus(cx);
                                })),
                        )),
                    cx,
                ))
            });

            viewport = viewport.child(search_col);

            // Top-right minimal view & filter trigger with collapsible popover.
            let has_custom_view = self.has_custom_view_settings();
            let view_open = self.view_settings_open;
            let relation_mode = self.relation_filter();
            let color_mode = self.filter.color_mode;

            let segment_track_bg = if palette.is_dark() {
                with_alpha(gpui_kit::rgb(palette.surface), 0.72)
            } else {
                with_alpha(gpui_kit::rgb(palette.hover), 0.75)
            };
            let segment_active_bg = if palette.is_dark() {
                with_alpha(gpui_kit::rgb(palette.accent), 0.22)
            } else {
                gpui_kit::rgb(palette.surface)
            };

            let relation_selection = self.relation_selection.clone();
            let relation_layer = relation_selection
                .layer(relation_mode, segment_active_bg)
                .radius(RADIUS.chip);

            let color_selection = self.color_selection.clone();
            let color_layer = color_selection
                .layer(color_mode, segment_active_bg)
                .radius(RADIUS.chip);

            let section_label = |text: &'static str| {
                div()
                    .text_size(px(11.))
                    .font_medium()
                    .text_color(gpui_kit::rgb(palette.muted))
                    .child(text)
            };

            let switch_colors = toggle_switch_colors(palette);
            let toggle_row = |id: &'static str, label: &'static str, checked: bool| {
                div()
                    .id(id)
                    .h(px(28.))
                    .px(SPACING.inline)
                    .rounded(RADIUS.control)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .cursor_pointer()
                    .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(gpui_kit::rgb(palette.text))
                            .child(label),
                    )
                    .child(ToggleSwitch::new((id, 1usize), checked, switch_colors).compact())
            };

            let trigger_btn = div()
                .id("graph-view-settings-trigger")
                .relative()
                .w(px(32.))
                .h(px(32.))
                .rounded(RADIUS.control)
                .bg(if view_open {
                    gpui_kit::rgb(palette.selection)
                } else {
                    hud_bg
                })
                .border_1()
                .border_color(if view_open {
                    with_alpha(gpui_kit::rgb(palette.accent), 0.45)
                } else {
                    hud_border
                })
                .shadow(hud_shadow.clone())
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .occlude()
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                    if *hovered {
                        pane.clear_hover_if_idle(cx);
                    }
                }))
                .text_color(if view_open {
                    gpui_kit::rgb(palette.accent)
                } else {
                    gpui_kit::rgb(palette.text)
                })
                .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                .folio_tooltip("graph-hud", i18n_graph::TOOLTIP_VIEW_SETTINGS.get())
                .on_click(cx.listener(|pane, _, _, cx| {
                    pane.view_settings_open = !pane.view_settings_open;
                    if pane.view_settings_open {
                        pane.relation_selection.reset();
                        pane.color_selection.reset();
                    }
                    cx.notify();
                }))
                .child(crate::ui::icon(IconName::SlidersHorizontal).size(px(14.)))
                .when(has_custom_view, |btn| {
                    btn.child(
                        div()
                            .absolute()
                            .top(px(5.))
                            .right(px(5.))
                            .w(px(6.))
                            .h(px(6.))
                            .rounded_full()
                            .bg(gpui_kit::rgb(palette.accent)),
                    )
                });

            let mut hud_col = div()
                .id("graph-filter-hud")
                .absolute()
                .top(SPACING.inset)
                .right(SPACING.inset)
                .flex()
                .flex_col()
                .items_end()
                .gap(SPACING.inline)
                .child(trigger_btn);

            if view_open {
                let relation_items = [
                    ("graph-rel-all", GraphRelationFilter::All, i18n_graph::FILTER_ALL.get()),
                    (
                        "graph-rel-connected",
                        GraphRelationFilter::Connected,
                        i18n_graph::FILTER_CONNECTED.get(),
                    ),
                    (
                        "graph-rel-orphans",
                        GraphRelationFilter::Orphans,
                        i18n_graph::FILTER_ORPHANS.get(),
                    ),
                ];

                let color_items = [
                    ("graph-color-folder", GraphColorMode::Folder, i18n_graph::COLOR_BY_FOLDER.get()),
                    ("graph-color-tag", GraphColorMode::Tag, i18n_graph::COLOR_BY_TAG.get()),
                    ("graph-color-kind", GraphColorMode::Kind, i18n_graph::COLOR_BY_KIND.get()),
                ];

                let relation_bar = div()
                    .relative()
                    .h(px(28.))
                    .p(px(2.))
                    .rounded(RADIUS.control)
                    .bg(segment_track_bg)
                    .border_1()
                    .border_color(gpui_kit::rgb(palette.divider))
                    .flex()
                    .items_center()
                    .child(relation_layer)
                    .children(relation_items.into_iter().map(|(id, mode, label)| {
                        let active = relation_mode == mode;
                        let marker = relation_selection.clone();
                        div()
                            .id(id)
                            .flex_1()
                            .h_full()
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_xs()
                            .whitespace_nowrap()
                            .when(active, |el| {
                                el.font_medium()
                                    .text_color(gpui_kit::rgb(palette.text))
                                    .child(marker.marker())
                            })
                            .when(!active, |el| {
                                el.text_color(gpui_kit::rgb(palette.muted))
                                    .hover(move |s| s.text_color(gpui_kit::rgb(palette.text)))
                            })
                            .on_click(cx.listener(move |pane, _, _, cx| {
                                pane.set_relation_filter(mode, cx);
                            }))
                            .child(label)
                    }));

                let color_bar = div()
                    .relative()
                    .h(px(28.))
                    .p(px(2.))
                    .rounded(RADIUS.control)
                    .bg(segment_track_bg)
                    .border_1()
                    .border_color(gpui_kit::rgb(palette.divider))
                    .flex()
                    .items_center()
                    .child(color_layer)
                    .children(color_items.into_iter().map(|(id, mode, label)| {
                        let active = color_mode == mode;
                        let marker = color_selection.clone();
                        div()
                            .id(id)
                            .flex_1()
                            .h_full()
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_xs()
                            .whitespace_nowrap()
                            .when(active, |el| {
                                el.font_medium()
                                    .text_color(gpui_kit::rgb(palette.text))
                                    .child(marker.marker())
                            })
                            .when(!active, |el| {
                                el.text_color(gpui_kit::rgb(palette.muted))
                                    .hover(move |s| s.text_color(gpui_kit::rgb(palette.text)))
                            })
                            .on_click(cx.listener(move |pane, _, _, cx| {
                                pane.set_color_mode(mode, cx);
                            }))
                            .child(label)
                    }));

                let footer = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .id("graph-relayout")
                                    .h(px(26.))
                                    .px(SPACING.inline)
                                    .rounded(RADIUS.control)
                                    .border_1()
                                    .border_color(gpui_kit::rgb(palette.divider))
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(gpui_kit::rgb(palette.text))
                                    .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                                    .folio_tooltip("graph-hud", i18n_graph::TOOLTIP_REHEAT.get())
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.sim.reset_positions(
                                            &pane.snapshot,
                                            &pane.visible,
                                            pane.filter.color_mode,
                                        );
                                        pane.needs_initial_fit = true;
                                        pane.ensure_animating(cx);
                                        cx.notify();
                                    }))
                                    .child(crate::ui::icon(IconName::RotateCcw).size(px(12.)))
                                    .child(i18n_graph::BTN_RELAYOUT.get()),
                            )
                            .child(
                                div()
                                    .id("graph-refresh-index")
                                    .h(px(26.))
                                    .px(SPACING.inline)
                                    .rounded(RADIUS.control)
                                    .border_1()
                                    .border_color(gpui_kit::rgb(palette.divider))
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(gpui_kit::rgb(palette.text))
                                    .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                                    .folio_tooltip("graph-hud", i18n_graph::TOOLTIP_REFRESH.get())
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(GraphPaneEvent::RefreshRequested);
                                    }))
                                    .child(crate::ui::icon(IconName::RefreshCw).size(px(12.)))
                                    .child(i18n_graph::BTN_REFRESH.get()),
                            ),
                    )
                    .when(has_custom_view, |row| {
                        row.child(
                            div()
                                .id("graph-filter-reset")
                                .h(px(26.))
                                .px(SPACING.inline_tight)
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_xs()
                                .font_medium()
                                .text_color(gpui_kit::rgb(palette.accent))
                                .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                                .on_click(cx.listener(|pane, _, _, cx| {
                                    pane.reset_view_settings(cx);
                                }))
                                .child(i18n_graph::BTN_RESET.get()),
                        )
                    });

                hud_col = hud_col.child(Self::occlude_overlay(
                    div()
                        .id("graph-view-settings-popover")
                        .w(px(236.))
                        .p(SPACING.inset)
                        .rounded(RADIUS.card)
                        .bg(hud_bg)
                        .border_1()
                        .border_color(hud_border)
                        .shadow(hud_shadow.clone())
                        .flex()
                        .flex_col()
                        .gap(SPACING.stack)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .child(section_label(i18n_graph::SECTION_RELATION.get()))
                                .child(relation_bar),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .child(section_label(i18n_graph::SECTION_NODES.get()))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            toggle_row(
                                                "graph-filter-canvas",
                                                i18n_graph::FILTER_CANVAS.get(),
                                                self.filter.show_canvas,
                                            )
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                pane.filter.show_canvas = !pane.filter.show_canvas;
                                                pane.apply_filter_change(true, cx);
                                            })),
                                        )
                                        .child(
                                            toggle_row(
                                                "graph-filter-unresolved",
                                                i18n_graph::FILTER_UNRESOLVED.get(),
                                                self.filter.show_unresolved,
                                            )
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                pane.filter.show_unresolved =
                                                    !pane.filter.show_unresolved;
                                                pane.apply_filter_change(true, cx);
                                            })),
                                        )
                                        .child(
                                            toggle_row(
                                                "graph-filter-attachments",
                                                i18n_graph::FILTER_ATTACHMENTS.get(),
                                                self.filter.show_attachments,
                                            )
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                pane.filter.show_attachments =
                                                    !pane.filter.show_attachments;
                                                pane.apply_filter_change(true, cx);
                                            })),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .child(section_label(i18n_graph::SECTION_COLOR.get()))
                                .child(color_bar),
                        )
                        .child(div().h(px(1.)).w_full().bg(gpui_kit::rgb(palette.divider)))
                        .child(footer),
                    cx,
                ));
            }

            viewport = viewport.child(hud_col);
        }

        // Bottom-right zoom control pill matching CanvasPane.
        viewport = viewport.child(Self::occlude_overlay(
            div()
                .id(if self.local_mode {
                    "local-graph-zoom-pill"
                } else {
                    "graph-zoom-pill"
                })
                .absolute()
                .bottom(SPACING.inset)
                .right(SPACING.inset)
                .h(px(28.))
                .px(SPACING.inset_compact)
                .rounded(RADIUS.control)
                .bg(hud_bg)
                .border_1()
                .border_color(hud_border)
                .shadow(hud_shadow)
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .child(crate::ui::with_folio_tooltip(
                    if self.local_mode {
                        "local-graph-zoom-out-tip"
                    } else {
                        "graph-zoom-out-tip"
                    },
                    "graph-zoom",
                    i18n_graph::TOOLTIP_ZOOM_OUT.get(),
                    Button::new(if self.local_mode {
                        "local-graph-zoom-out"
                    } else {
                        "graph-zoom-out"
                    })
                    .ghost()
                    .compact()
                    .with_size(px(14.))
                    .h(px(22.))
                    .w(px(22.))
                    .icon(crate::ui::icon(IconName::Minus))
                    .accessibility_label(i18n_graph::TOOLTIP_ZOOM_OUT.get())
                    .on_click(cx.listener(|pane, _, _, cx| {
                        let center = pane.viewport_bounds.get().center();
                        pane.zoom_around(center, 1.0 / ZOOM_STEP, cx);
                    })),
                ))
                .child(
                    div()
                        .id(if self.local_mode { "local-graph-zoom-fit" } else { "graph-zoom-fit" })
                        .px(SPACING.inset_compact)
                        .h(px(22.))
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(gpui_kit::rgb(palette.muted))
                        .hover(|s| s.bg(gpui_kit::rgb(palette.hover)))
                        .folio_tooltip("graph-zoom", i18n_graph::TOOLTIP_FIT_VIEW.get())
                        .on_click(cx.listener(|pane, _, _, cx| {
                            pane.fit_view(cx);
                        }))
                        .child(format!("{percent}%")),
                )
                .child(crate::ui::with_folio_tooltip(
                    if self.local_mode {
                        "local-graph-zoom-in-tip"
                    } else {
                        "graph-zoom-in-tip"
                    },
                    "graph-zoom",
                    i18n_graph::TOOLTIP_ZOOM_IN.get(),
                    Button::new(if self.local_mode {
                        "local-graph-zoom-in"
                    } else {
                        "graph-zoom-in"
                    })
                    .ghost()
                    .compact()
                    .with_size(px(14.))
                    .h(px(22.))
                    .w(px(22.))
                    .icon(crate::ui::icon(IconName::Plus))
                    .accessibility_label(i18n_graph::TOOLTIP_ZOOM_IN.get())
                    .on_click(cx.listener(|pane, _, _, cx| {
                        let center = pane.viewport_bounds.get().center();
                        pane.zoom_around(center, ZOOM_STEP, cx);
                    })),
                ))
                .child(div().w(px(1.)).h(px(14.)).bg(gpui_kit::rgb(palette.divider)))
                .child(
                    div()
                        .id(if self.local_mode { "local-graph-zoom-100" } else { "graph-zoom-100" })
                        .px(SPACING.inset_compact)
                        .h(px(22.))
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .text_xs()
                        .when(percent == 100, |btn| {
                            btn.cursor_default()
                                .text_color(gpui_kit::rgb(palette.muted))
                                .opacity(0.5)
                        })
                        .when(percent != 100, |btn| {
                            btn.cursor_pointer()
                                .text_color(gpui_kit::rgb(palette.text))
                                .hover(|s| s.bg(gpui_kit::rgb(palette.hover)))
                                .on_click(cx.listener(|pane, _, _, cx| {
                                    let viewport = pane.viewport_bounds.get();
                                    let center = viewport.center();
                                    let factor = 1.0 / pane.camera.zoom;
                                    pane.zoom_around(center, factor, cx);
                                }))
                        })
                        .folio_tooltip("graph-zoom", i18n_graph::TOOLTIP_ZOOM_100.get())
                        .child("100%"),
                ),
            cx,
        ));

        viewport
    }
}