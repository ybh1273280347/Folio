//! Top-level Render implementation for DatabasePane.

use gpui::{MouseButton, Render, Window};
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{Theme as ComponentTheme, input::Input},
    prelude::FluentBuilder,
    *,
};

use super::{ActiveOverlay, DatabaseEvent, DatabasePane, DatabaseRowDrag, DbType, PaneMode, ViewState};
use crate::{
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{FolioTooltipExt, RADIUS, SPACING, popover_enter},
};

impl Render for DatabasePane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Evict anchors from cells scrolled offscreen >= 2 frames ago while keeping the
        // immediately preceding painted frame intact for render-phase reads.
        self.anchor_gen = self.anchor_gen.wrapping_add(1);
        let min_keep = self.anchor_gen.saturating_sub(2);
        {
            let mut seen = self.anchor_seen.borrow_mut();
            if seen.len() > 96 {
                let mut anchors = self.anchors.borrow_mut();
                seen.retain(|k, &mut gen_seen| {
                    if gen_seen >= min_keep {
                        true
                    } else {
                        anchors.remove(k);
                        false
                    }
                });
            }
        }
        let board_dragging = self
            .board_opt()
            .is_some_and(|b| b.card_drag.as_ref().is_some_and(|d| d.active));
        if !cx.has_active_drag() && !board_dragging {
            self.dragged_paths.clear();
            self.dragged_from_lane = None;
        }
        let is_dragging_rows = !self.dragged_paths.is_empty();
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let ui_font = ComponentTheme::global(cx).font_family.clone();
        let bg = gpui_kit::rgb(palette.surface);
        let header_surface = palette.paper_header();
        let divider = palette.divider();
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let hover_bg = palette.paper_hover();

        if let Some(error) = &self.parse_error {
            return div()
                .size_full()
                .font_family(ui_font)
                .bg(bg)
                .p(SPACING.group)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .max_w(px(520.))
                        .p(SPACING.inset_surface)
                        .rounded(RADIUS.card)
                        .bg(header_surface)
                        .border_1()
                        .border_color(palette.card_border())
                        .shadow(palette.card_shadow())
                        .text_size(px(db_type.body))
                        .text_color(text_color)
                        .child(format!("{}{error}", i18n_db::PARSE_ERROR_PREFIX.get())),
                )
                .into_any_element();
        }

        let measured_pane_w = self.pane_width.get();
        let compact = measured_pane_w > 1.0 && measured_pane_w < 680.0;
        let ultra_compact = measured_pane_w > 1.0 && measured_pane_w < 430.0;
        let h_pad = if ultra_compact {
            SPACING.inset
        } else {
            SPACING.inset_surface
        };

        let active_view = self.current_view().clone();
        let is_board = active_view.is_board();
        let is_unknown = active_view.is_unknown();
        let fields_badge = match &active_view.layout {
            super::super::model::ViewLayout::Table(t) => {
                let n = t.columns.iter().filter(|c| c.hidden).count();
                (n > 0).then_some(n)
            }
            super::super::model::ViewLayout::Board(b) => {
                let n = b.card_fields.len();
                (n > 0).then_some(n)
            }
            super::super::model::ViewLayout::Unknown { .. } => None,
        };
        let fields_active = match &active_view.layout {
            super::super::model::ViewLayout::Table(t) => t.columns.iter().any(|c| c.hidden),
            super::super::model::ViewLayout::Board(_) => false,
            super::super::model::ViewLayout::Unknown { .. } => false,
        };
        let filter_count = active_view.filters.conditions.len();
        let sort_count = active_view.sorts.len();
        let has_group = !is_board && active_view.group_by().is_some();
        let group_label_override = if is_board {
            active_view.group_by().map(|col| {
                let schema = match col {
                    super::super::model::ColumnKey::Property(k) => self.document.property_schema(k),
                    _ => None,
                };
                super::super::cell_editor::column_label(col, schema)
            })
        } else {
            None
        };
        let quick_filter_count = self.quick_filters.len();

        // 1. Folio Page Header
        let is_instant = matches!(self.mode, PaneMode::Instant { .. });
        let is_manual = self.document.source.is_manual();
        let has_missing_files = is_manual && !self.missing_files.is_empty();
        let header_title = self.document_title();
        let count_text = i18n_db::doc_count_label(
            self.matched_rows.filtered_rows(),
            self.matched_rows.total_rows,
        );

        let source_capsule = (!is_instant).then(|| {
            let open_here = self.overlay == ActiveOverlay::SourceConfig;
            let capsule_label = if is_manual {
                i18n_db::SOURCE_MODE_MANUAL.get().to_owned()
            } else {
                i18n_db::source_folder_capsule(self.document.source.folder.as_deref())
            };
            let capsule_icon = if is_manual {
                IconName::ListTodo
            } else {
                IconName::Folder
            };
            let highlighted = is_manual || open_here;
            div()
                .id("db-btn-source")
                .relative()
                .h(px(23.))
                .max_w(px(200.))
                .px(SPACING.inset_compact)
                .flex_shrink_0()
                .rounded_full()
                .border_1()
                .border_color(if highlighted {
                    palette.accent_alpha(0.30)
                } else {
                    palette.paper_border()
                })
                .bg(if highlighted {
                    palette.accent_alpha(0.10)
                } else {
                    palette.paper_surface()
                })
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .cursor_pointer()
                .text_size(px(db_type.meta))
                .font_medium()
                .text_color(if highlighted { accent } else { muted })
                .hover(move |s| {
                    s.bg(palette.accent_alpha(0.15))
                        .border_color(palette.accent_alpha(0.40))
                        .text_color(accent)
                })
                .child(self.anchor_marker("db-btn-source"))
                .child(
                    crate::ui::icon(capsule_icon)
                        .size(px(11.5))
                        .flex_shrink_0()
                        .text_color(if highlighted { accent } else { muted }),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(capsule_label),
                )
                .when(has_missing_files, |d| {
                    d.child(
                        div()
                            .size(px(6.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(gpui_kit::rgb(palette.danger)),
                    )
                })
                .child(
                    crate::ui::icon(IconName::ChevronDown)
                        .size(px(11.))
                        .flex_shrink_0(),
                )
                .folio_tooltip("db-toolbar", i18n_db::SOURCE_POP_TITLE.get())
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_anchored_overlay(
                        "db-btn-source",
                        false,
                        ActiveOverlay::SourceConfig,
                        cx,
                    );
                }))
        });

        let save_base_btn = if let PaneMode::Instant {
            scope_label,
            default_folder,
            ..
        } = &self.mode
        {
            let suggested_name = scope_label.clone();
            let folder = default_folder.clone();
            Some(
                div()
                    .id("save-instant-base")
                    .h(px(26.))
                    .px(SPACING.inset)
                    .rounded(RADIUS.control)
                    .bg(palette.paper_surface())
                    .border_1()
                    .border_color(palette.paper_border())
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .cursor_pointer()
                    .text_size(px(db_type.meta))
                    .font_medium()
                    .text_color(text_color)
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.emit(DatabaseEvent::SaveInstantAsBase {
                            suggested_name: suggested_name.clone(),
                            folder: folder.clone(),
                            json: this.document.to_json(),
                        });
                    }))
                    .child(
                        crate::ui::icon(IconName::Table2)
                            .size(px(12.5))
                            .text_color(accent),
                    )
                    .when(!ultra_compact, |d| d.child(i18n_db::BTN_SAVE_AS_BASE.get()))
                    .folio_tooltip("db-toolbar", i18n_db::BTN_SAVE_AS_BASE.get()),
            )
        } else {
            None
        };

        let header_bar = div()
            .w_full()
            .flex_shrink_0()
            .px(h_pad)
            .pt(SPACING.stack)
            .pb(SPACING.stack_tight)
            .bg(header_surface)
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.stack)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .size(px(28.))
                            .flex_shrink_0()
                            .rounded(RADIUS.chip)
                            .bg(palette.accent_alpha(0.11))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                crate::ui::icon(if is_instant {
                                    IconName::Folder
                                } else {
                                    IconName::Table2
                                })
                                .size(px(14.5))
                                .text_color(accent),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(if is_instant {
                                div()
                                    .min_w_0()
                                    .text_size(px(db_type.title))
                                    .font_semibold()
                                    .text_color(text_color)
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(header_title)
                                    .into_any_element()
                            } else {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        Input::new(&self.title_input)
                                            .appearance(false)
                                            .bordered(false)
                                            .w_full()
                                            .px(SPACING.none)
                                            .py(SPACING.none)
                                            .text_size(px(db_type.title))
                                            .font_semibold()
                                            .text_color(text_color),
                                    )
                                    .into_any_element()
                            })
                            .when_some(source_capsule, |d, capsule| d.child(capsule))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(db_type.meta))
                                    .text_color(muted)
                                    .child(count_text),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .when_some(save_base_btn, |d, btn| d.child(btn))
                    .child(
                        crate::ui::control_sized("db-refresh", IconName::RefreshCw, 26., 13.5)
                            .folio_tooltip("db-toolbar", i18n_db::BTN_REFRESH.get())
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(DatabaseEvent::RequestRefresh);
                            })),
                    ),
            );

        // 2. Responsive Single-Line Toolbar: Left = View Tabs, Right = View Tools + Primary Create
        let tool_btn = |id: &'static str,
                        icon_name: IconName,
                        label_text: String,
                        tooltip_text: &'static str,
                        active: bool,
                        badge: Option<usize>,
                        overlay_kind: ActiveOverlay,
                        cx: &mut Context<Self>| {
            let open_here = self.overlay != ActiveOverlay::None
                && self.overlay_trigger_key.as_deref() == Some(id);
            let highlighted = active || open_here;
            let text_fg = if highlighted { accent } else { muted };
            div()
                .id(id)
                .relative()
                .h(px(26.))
                .px(SPACING.inset_compact)
                .rounded(RADIUS.control)
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .cursor_pointer()
                .text_size(px(db_type.header))
                .when(highlighted, |d| d.bg(palette.accent_alpha(0.11)).font_medium())
                .when(!highlighted, |d| {
                    d.hover(move |s| s.bg(gpui_kit::rgb(palette.hover)).text_color(text_color))
                })
                .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)))
                .text_color(text_fg)
                .child(self.anchor_marker(id))
                .child(crate::ui::icon(icon_name).size(px(13.)).text_color(text_fg))
                .when(!compact, |d| d.child(label_text))
                .when_some(badge.filter(|&n| n > 0), |d, n| {
                    d.child(
                        div()
                            .h(px(15.))
                            .min_w(px(15.))
                            .px(SPACING.inline_tight)
                            .rounded_full()
                            .bg(if highlighted {
                                palette.accent_alpha(0.15)
                            } else {
                                gpui_kit::rgb(palette.text).opacity(if palette.is_dark() { 0.09 } else { 0.06 })
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(if highlighted { accent } else { muted })
                            .child(format!("{n}")),
                    )
                })
                .folio_tooltip("db-toolbar", tooltip_text)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_anchored_overlay(id, true, overlay_kind.clone(), cx);
                }))
        };

        let view_icon = |view: &super::super::model::BaseView| match &view.layout {
            super::super::model::ViewLayout::Table(_) => IconName::Table2,
            super::super::model::ViewLayout::Board(_) => IconName::Columns2,
            super::super::model::ViewLayout::Unknown { .. } => IconName::LayoutGrid,
        };

        let views_snapshot = self.document.views.clone();
        let cur_view_id = self.current_view().id.clone();
        let add_view_open = self.overlay == ActiveOverlay::AddView;
        let view_switcher: AnyElement = if compact {
            let cur_icon = view_icon(&active_view);
            let cur_name = active_view.name.clone();
            let views_for_drop = views_snapshot.clone();
            let cur_id_for_drop = cur_view_id.clone();
            div()
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .child(
                    div()
                        .id("db-view-compact-picker")
                        .relative()
                        .h(px(26.))
                        .max_w(px(160.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.control)
                        .bg(palette.paper_surface())
                        .border_1()
                        .border_color(palette.paper_border())
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .cursor_pointer()
                        .text_size(px(db_type.header))
                        .font_medium()
                        .text_color(text_color)
                        .hover(move |s| s.bg(hover_bg))
                        .child(self.anchor_marker("db-view-compact-picker"))
                        .child(
                            crate::ui::icon(cur_icon)
                                .size(px(12.5))
                                .flex_shrink_0()
                                .text_color(accent),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(cur_name),
                        )
                        .child(
                            crate::ui::icon(IconName::ChevronDown)
                                .size(px(11.))
                                .flex_shrink_0()
                                .text_color(muted),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let items = views_for_drop
                                .iter()
                                .map(|v| super::DropdownItem {
                                    label: v.name.clone(),
                                    icon: Some(view_icon(v)),
                                    pill_color: None,
                                    pill_prefix: None,
                                    checked: v.id == cur_id_for_drop,
                                })
                                .collect();
                            let ids: Vec<String> =
                                views_for_drop.iter().map(|v| v.id.clone()).collect();
                            this.open_dropdown_from_anchor(
                                "db-view-compact-picker",
                                180.0,
                                false,
                                items,
                                move |this, ix, _, cx| {
                                    if let Some(vid) = ids.get(ix) {
                                        this.switch_view(vid, cx);
                                    }
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    div()
                        .id("db-btn-add-view")
                        .relative()
                        .size(px(26.))
                        .rounded(RADIUS.control)
                        .when(add_view_open, |d| d.bg(palette.accent_alpha(0.11)))
                        .when(!add_view_open, |d| {
                            d.hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(self.anchor_marker("db-btn-add-view"))
                        .child(
                            crate::ui::icon(IconName::Plus)
                                .size(px(13.))
                                .text_color(if add_view_open { accent } else { muted }),
                        )
                        .folio_tooltip("db-toolbar", i18n_db::VIEW_ADD_TOOLTIP.get())
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_anchored_overlay(
                                "db-btn-add-view",
                                false,
                                ActiveOverlay::AddView,
                                cx,
                            );
                        })),
                )
                .into_any_element()
        } else {
            let mut tab_strip = div()
                .relative()
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .child(
                    self.view_tab_indicator
                        .layer(
                            cur_view_id.clone(),
                            gpui_kit::rgb(palette.text)
                                .opacity(if palette.is_dark() { 0.10 } else { 0.065 }),
                        )
                        .radius(px(999.)),
                );
            for view in &views_snapshot {
                let vid = view.id.clone();
                let vid_click = vid.clone();
                let vid_menu = vid.clone();
                let is_active = vid == cur_view_id;
                let trigger_key = format!("db-vtab-{}", view.id);
                let trigger_for_click = trigger_key.clone();
                let trigger_for_rclick = trigger_key.clone();
                let icon_name = view_icon(view);
                tab_strip = tab_strip.child(
                    div()
                        .id(SharedString::from(trigger_key.clone()))
                        .relative()
                        .h(px(26.))
                        .max_w(px(148.))
                        .px(SPACING.inset)
                        .rounded_full()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .cursor_pointer()
                        .text_size(px(db_type.header))
                        .when(is_active, |d| d.font_medium().text_color(text_color))
                        .when(!is_active, |d| {
                            d.text_color(muted)
                                .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)).text_color(text_color))
                        })
                        .when(is_active, |d| d.child(self.view_tab_indicator.marker()))
                        .child(self.anchor_marker(trigger_key))
                        .child(
                            crate::ui::icon(icon_name)
                                .size(px(12.5))
                                .flex_shrink_0()
                                .text_color(if is_active { text_color } else { muted }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(view.name.clone()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.active_view_id == vid_click {
                                this.toggle_anchored_overlay(
                                    &trigger_for_click,
                                    false,
                                    ActiveOverlay::ViewMenu {
                                        view_id: vid_click.clone(),
                                        renaming: false,
                                    },
                                    cx,
                                );
                            } else {
                                this.switch_view(&vid_click, cx);
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_anchored_overlay(
                                    &trigger_for_rclick,
                                    false,
                                    false,
                                    ActiveOverlay::ViewMenu {
                                        view_id: vid_menu.clone(),
                                        renaming: false,
                                    },
                                    cx,
                                );
                            }),
                        ),
                );
            }
            tab_strip
                .child(
                    div()
                        .id("db-btn-add-view")
                        .relative()
                        .size(px(26.))
                        .rounded(RADIUS.control)
                        .when(add_view_open, |d| d.bg(palette.accent_alpha(0.11)))
                        .when(!add_view_open, |d| {
                            d.hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(self.anchor_marker("db-btn-add-view"))
                        .child(
                            crate::ui::icon(IconName::Plus)
                                .size(px(13.))
                                .text_color(if add_view_open { accent } else { muted }),
                        )
                        .folio_tooltip("db-toolbar", i18n_db::VIEW_ADD_TOOLTIP.get())
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_anchored_overlay(
                                "db-btn-add-view",
                                false,
                                ActiveOverlay::AddView,
                                cx,
                            );
                        })),
                )
                .into_any_element()
        };

        let find_active = self.find_open || !self.search_query.is_empty();
        let toolbar = div()
            .w_full()
            .h(px(38.))
            .flex_shrink_0()
            .px(h_pad)
            .bg(header_surface)
            .border_b_1()
            .border_color(palette.subtle_divider())
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.inline)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .child(view_switcher),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .when(quick_filter_count > 0, |bar| {
                        bar.child(
                            div()
                                .id("db-btn-clear-quick-filters")
                                .h(px(24.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .bg(palette.accent_alpha(0.11))
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .cursor_pointer()
                                .text_size(px(db_type.meta))
                                .font_medium()
                                .text_color(accent)
                                .hover(move |s| s.bg(palette.accent_alpha(0.17)))
                                .folio_tooltip("db-toolbar", i18n_db::QF_CLEAR_ALL_TOOLTIP.get())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.quick_filters.clear();
                                    this.recompute_query();
                                    cx.notify();
                                }))
                                .child(
                                    crate::ui::icon(IconName::SlidersHorizontal)
                                        .size(px(11.5))
                                        .text_color(accent),
                                )
                                .child(format!("{quick_filter_count}"))
                                .child(crate::ui::icon(IconName::X).size(px(11.)).text_color(accent)),
                        )
                    })
                    .when(!is_unknown, |bar| {
                        bar.child(tool_btn(
                            "db-btn-columns",
                            IconName::Columns2,
                            i18n_db::BTN_COLUMNS.get().to_owned(),
                            i18n_db::BTN_COLUMNS.get(),
                            fields_active,
                            fields_badge,
                            ActiveOverlay::Columns,
                            cx,
                        ))
                        .child(tool_btn(
                            "db-btn-filter",
                            IconName::SlidersHorizontal,
                            i18n_db::BTN_FILTER.get().to_owned(),
                            i18n_db::BTN_FILTER.get(),
                            filter_count > 0,
                            Some(filter_count),
                            ActiveOverlay::Filter,
                            cx,
                        ))
                        .child(tool_btn(
                            "db-btn-group",
                            IconName::ListTree,
                            group_label_override
                                .unwrap_or_else(|| i18n_db::BTN_GROUP.get().to_owned()),
                            i18n_db::BTN_GROUP.get(),
                            has_group,
                            None,
                            ActiveOverlay::Group,
                            cx,
                        ))
                        .child(tool_btn(
                            "db-btn-sort",
                            IconName::ArrowDown,
                            i18n_db::BTN_SORT.get().to_owned(),
                            i18n_db::BTN_SORT.get(),
                            false,
                            Some(sort_count),
                            ActiveOverlay::Sort,
                            cx,
                        ))
                    })
                    .child(
                        div()
                            .w(px(1.))
                            .h(px(14.))
                            .mx(SPACING.inline_tight)
                            .bg(divider),
                    )
                    .child(
                        div()
                            .id("db-btn-search")
                            .size(px(26.))
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(find_active, |d| d.bg(palette.accent_alpha(0.11)))
                            .when(!find_active, |d| {
                                d.hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                            })
                            .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)))
                            .child(
                                crate::ui::icon(IconName::Search)
                                    .size(px(13.5))
                                    .text_color(if find_active { accent } else { muted }),
                            )
                            .folio_tooltip("db-toolbar", i18n_db::BTN_SEARCH_TOOLTIP.get())
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.toggle_find_bar(window, cx);
                            })),
                    )
                    .child({
                        let is_fullscreen = self.fullscreen;
                        div()
                            .id("db-btn-fullscreen")
                            .size(px(26.))
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(is_fullscreen, |d| d.bg(palette.accent_alpha(0.11)))
                            .when(!is_fullscreen, |d| {
                                d.hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                            })
                            .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)))
                            .child(
                                crate::ui::icon(if is_fullscreen {
                                    IconName::Close
                                } else {
                                    IconName::Maximize2
                                })
                                .size(px(13.5))
                                .text_color(if is_fullscreen { accent } else { muted }),
                            )
                            .folio_tooltip(
                                "db-toolbar",
                                if is_fullscreen {
                                    i18n_db::BTN_EXIT_FULLSCREEN.get()
                                } else {
                                    i18n_db::BTN_FULLSCREEN.get()
                                },
                            )
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(DatabaseEvent::ToggleFullscreen);
                            }))
                    })
                    .child(
                        div()
                            .w(px(1.))
                            .h(px(14.))
                            .mx(SPACING.inline_tight)
                            .bg(divider),
                    )
                    .when(is_manual, |right| {
                        right.child(
                            div()
                                .id("db-btn-add-files")
                                .relative()
                                .h(px(26.))
                                .px(if ultra_compact {
                                    SPACING.inset_compact
                                } else {
                                    SPACING.inset
                                })
                                .rounded(RADIUS.control)
                                .bg(palette.accent_alpha(0.11))
                                .border_1()
                                .border_color(palette.accent_alpha(0.18))
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .cursor_pointer()
                                .text_size(px(db_type.header))
                                .font_medium()
                                .text_color(accent)
                                .hover(move |s| s.bg(palette.accent_alpha(0.17)))
                                .active(move |s| s.bg(palette.accent_alpha(0.22)))
                                .child(self.anchor_marker("db-btn-add-files"))
                                .child(
                                    crate::ui::icon(IconName::Plus)
                                        .size(px(13.))
                                        .text_color(accent),
                                )
                                .when(!ultra_compact, |d| d.child(i18n_db::BTN_ADD_FILES.get()))
                                .folio_tooltip("db-toolbar", i18n_db::BTN_ADD_FILES.get())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_add_files_overlay("db-btn-add-files", window, cx);
                                })),
                        )
                    })
                    .child(
                        div()
                            .id("db-btn-new-note")
                            .relative()
                            .h(px(26.))
                            .px(if ultra_compact || is_manual {
                                SPACING.inset_compact
                            } else {
                                SPACING.inset
                            })
                            .rounded(RADIUS.control)
                            .when(!is_manual, |d| {
                                d.bg(accent)
                                    .font_medium()
                                    .text_color(gpui_kit::rgb(palette.on_accent))
                                    .hover(|s| s.opacity(0.92))
                                    .active(|s| s.opacity(0.84))
                            })
                            .when(is_manual, |d| {
                                d.text_color(muted)
                                    .hover(move |s| {
                                        s.bg(gpui_kit::rgb(palette.hover)).text_color(text_color)
                                    })
                                    .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)))
                            })
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .cursor_pointer()
                            .text_size(px(db_type.header))
                            .child(self.anchor_marker("db-btn-new-note"))
                            .child(
                                crate::ui::icon(if is_manual {
                                    IconName::FileText
                                } else {
                                    IconName::Plus
                                })
                                .size(px(13.))
                                .text_color(if is_manual {
                                    muted
                                } else {
                                    gpui_kit::rgb(palette.on_accent)
                                }),
                            )
                            .when(!compact && !is_manual, |d| d.child(i18n_db::BTN_NEW_SHORT.get()))
                            .folio_tooltip("db-toolbar", i18n_db::BTN_NEW_NOTE.get())
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_new_note_overlay("db-btn-new-note", window, cx);
                            })),
                    ),
            );

        // 3. Active View Content + Floating Find Bar + Floating Batch Bar
        let table_content = match &self.view_state {
            ViewState::Table(_) => self.render_table_view(window, cx),
            ViewState::Board(_) => self.render_board_view(window, cx),
            ViewState::Unknown { kind } => self.render_unknown_view(kind.clone(), db_type, cx),
        };
        let find_bar = self.render_floating_find_bar(db_type, cx);
        if !is_manual || self.selected_rows.is_empty() {
            *self.batch_untrack_bounds.lock().expect("batch untrack bounds") = None;
        }
        let batch_bar = (!self.selected_rows.is_empty()).then(|| {
            let count = self.selected_rows.len();
            let dark = palette.is_dark();
            let danger = gpui_kit::rgb(palette.danger);
            let hover_bg = gpui_kit::rgb(palette.hover);
            let shadow = vec![
                gpui::BoxShadow::new(
                    px(0.),
                    px(6.),
                    gpui::hsla(0., 0., 0., if dark { 0.35 } else { 0.10 }),
                )
                .blur_radius(px(16.)),
            ];
            div()
                .absolute()
                .bottom(SPACING.inset_surface)
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("db-batch-bar")
                        .rounded(RADIUS.card)
                        .bg(palette.paper_surface())
                        .border_1()
                        .border_color(palette.paper_border())
                        .shadow(shadow)
                        .px(SPACING.inset)
                        .py(SPACING.stack_tight)
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .px(SPACING.inline_tight)
                                .text_size(px(db_type.meta))
                                .font_medium()
                                .text_color(text_color)
                                .child(i18n_db::selected_count(count)),
                        )
                        .child(div().w(px(1.)).h(px(16.)).bg(gpui_kit::rgb(palette.divider)))
                        .when(is_manual, |bar| {
                            bar.child(
                                div()
                                    .id("db-batch-untrack")
                                    .relative()
                                    .h(px(if is_dragging_rows { 38. } else { 26. }))
                                    .px(if is_dragging_rows {
                                        SPACING.inset_surface
                                    } else {
                                        SPACING.inset
                                    })
                                    .rounded(RADIUS.chip)
                                    .bg(if is_dragging_rows {
                                        palette.accent_alpha(0.14)
                                    } else {
                                        palette.accent_alpha(0.12)
                                    })
                                    .border_1()
                                    .border_color(if is_dragging_rows {
                                        accent
                                    } else {
                                        palette.accent_alpha(0.24)
                                    })
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .cursor_pointer()
                                    .text_size(px(db_type.meta))
                                    .font_medium()
                                    .text_color(accent)
                                    .when(!is_dragging_rows, |d| {
                                        d.hover(move |s| s.bg(palette.accent_alpha(0.18)))
                                    })
                                    .drag_over::<DatabaseRowDrag>(move |style, _, _, _| {
                                        style.bg(palette.accent_alpha(0.24))
                                    })
                                    .child({
                                        let bounds = self.batch_untrack_bounds.clone();
                                        canvas(
                                            move |area, _, _| {
                                                *bounds.lock().expect("batch untrack bounds") =
                                                    Some(area);
                                            },
                                            |_, _, _, _| {},
                                        )
                                        .absolute()
                                        .size_full()
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        let paths = this.selected_paths_in_order();
                                        this.remove_tracked_files(&paths, cx);
                                        this.clear_row_selection(cx);
                                    }))
                                    .on_drop(cx.listener(
                                        |this, dragged: &DatabaseRowDrag, _, cx| {
                                            let Some(paths) = this.take_dragged_paths(dragged, cx) else { return; };
                                            this.remove_tracked_files(&paths, cx);
                                            this.clear_row_selection(cx);
                                        },
                                    ))
                                    .child(
                                        crate::ui::icon(IconName::Close)
                                            .size(px(if is_dragging_rows { 14. } else { 12.5 }))
                                            .text_color(accent),
                                    )
                                    .child(i18n_db::BTN_BATCH_UNTRACK.get()),
                            )
                        })
                        .child(
                            div()
                                .id("db-batch-move")
                                .relative()
                                .h(px(if is_dragging_rows { 38. } else { 26. }))
                                .px(if is_dragging_rows {
                                    SPACING.inset_surface
                                } else {
                                    SPACING.inset
                                })
                                .rounded(RADIUS.chip)
                                .bg(if is_dragging_rows {
                                    palette.accent_alpha(0.14)
                                } else {
                                    accent
                                })
                                .text_color(if is_dragging_rows {
                                    accent
                                } else {
                                    gpui_kit::rgb(palette.on_accent)
                                })
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .cursor_pointer()
                                .text_size(px(db_type.meta))
                                .font_medium()
                                .when(is_dragging_rows, |d| {
                                    d.border_1().border_color(accent)
                                })
                                .when(!is_dragging_rows, |d| {
                                    d.hover(|s| s.opacity(0.90)).active(|s| s.opacity(0.82))
                                })
                                .drag_over::<DatabaseRowDrag>(move |style, _, _, _| {
                                    style.bg(palette.accent_alpha(0.24))
                                })
                                .child({
                                    let bounds = self.batch_move_bounds.clone();
                                    canvas(
                                        move |area, _, _| {
                                            *bounds.lock().expect("batch move bounds") = Some(area);
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .size_full()
                                })
                                .child(self.anchor_marker("db-batch-move"))
                                .child(
                                    crate::ui::icon(IconName::Folder)
                                        .size(px(if is_dragging_rows { 14. } else { 12.5 }))
                                        .text_color(if is_dragging_rows {
                                            accent
                                        } else {
                                            gpui_kit::rgb(palette.on_accent)
                                        }),
                                )
                                .child(i18n_db::BTN_BATCH_MOVE.get())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    let paths = this.selected_paths_in_order();
                                    this.open_folder_editor(
                                        paths,
                                        "db-batch-move",
                                        true,
                                        window,
                                        cx,
                                    );
                                }))
                                .on_drop(cx.listener(
                                    move |this, dragged: &DatabaseRowDrag, window, cx| {
                                        let Some(paths) = this.take_dragged_paths(dragged, cx) else { return; };
                                        this.open_folder_editor(
                                            paths,
                                            "db-batch-move",
                                            true,
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                        )
                        .child(
                            div()
                                .id("db-batch-tags")
                                .relative()
                                .h(px(26.))
                                .px(SPACING.inset)
                                .rounded(RADIUS.chip)
                                .border_1()
                                .border_color(palette.paper_border())
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .cursor_pointer()
                                .text_size(px(db_type.meta))
                                .font_medium()
                                .text_color(text_color)
                                .hover(move |s| s.bg(hover_bg))
                                .child(self.anchor_marker("db-batch-tags"))
                                .child(
                                    crate::ui::icon(IconName::Tag)
                                        .size(px(12.5))
                                        .text_color(text_color),
                                )
                                .child(i18n_db::BTN_BATCH_TAGS.get())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    let paths = this.selected_paths_in_order();
                                    this.open_tags_editor(
                                        paths,
                                        "db-batch-tags",
                                        true,
                                        window,
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            div()
                                .id("db-batch-delete")
                                .relative()
                                .h(px(if is_dragging_rows { 38. } else { 26. }))
                                .px(if is_dragging_rows {
                                    SPACING.inset_surface
                                } else {
                                    SPACING.inset
                                })
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .cursor_pointer()
                                .text_size(px(db_type.meta))
                                .font_medium()
                                .text_color(danger)
                                .when(is_dragging_rows, |d| {
                                    d.bg(palette.danger_surface())
                                        .border_1()
                                        .border_color(danger)
                                })
                                .when(!is_dragging_rows, |d| {
                                    d.hover(move |s| s.bg(palette.danger_surface()))
                                })
                                .drag_over::<DatabaseRowDrag>(move |style, _, _, _| {
                                    style.bg(danger.opacity(0.20))
                                })
                                .child({
                                    let bounds = self.batch_trash_bounds.clone();
                                    canvas(
                                        move |area, _, _| {
                                            *bounds.lock().expect("batch trash bounds") = Some(area);
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .size_full()
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let paths = this.selected_paths_in_order();
                                    cx.emit(DatabaseEvent::DeleteFiles { paths });
                                }))
                                .on_drop(cx.listener(
                                    move |this, dragged: &DatabaseRowDrag, _, cx| {
                                        let Some(paths) = this.take_dragged_paths(dragged, cx) else { return; };
                                        cx.emit(DatabaseEvent::DeleteFiles { paths });
                                    },
                                ))
                                .child(
                                    crate::ui::icon(IconName::Trash)
                                        .size(px(if is_dragging_rows { 14. } else { 12.5 }))
                                        .text_color(danger),
                                )
                                .child(i18n_db::BTN_BATCH_DELETE.get()),
                        )
                        .child(div().w(px(1.)).h(px(16.)).bg(gpui_kit::rgb(palette.divider)))
                        .child(
                            div()
                                .id("db-batch-clear")
                                .size(px(24.))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(muted)
                                .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                .folio_tooltip("db-toolbar", i18n_db::BTN_CLEAR_SELECTION.get())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.clear_row_selection(cx);
                                }))
                                .child(crate::ui::icon(IconName::X).size(px(13.))),
                        ),
                )
                .into_any_element()
        });

        // 4. Anchored Popover Overlay
        let overlay = self.render_cell_overlay(window, cx).map(|card| {
            let (pos, corner) = self
                .overlay_anchor
                .unwrap_or((point(px(160.), px(96.)), Anchor::TopLeft));
            deferred(
                anchored()
                    .position(pos)
                    .anchor(corner)
                    .snap_to_window_with_margin(px(8.))
                    .child(popover_enter(
                        div().child(card),
                        ("db-pop-anim", self.overlay_seq),
                        crate::ui::PopoverDirection::Down,
                    )),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY)
            .into_any_element()
        });

        // 5. Nested Dropdown Overlay (priority above popover)
        let dropdown = self.render_dropdown(window, cx).map(|(pos, corner, seq, card)| {
            deferred(
                anchored()
                    .position(pos)
                    .anchor(corner)
                    .snap_to_window_with_margin(px(8.))
                    .child(popover_enter(
                        div().child(card),
                        ("db-drop-anim", seq),
                        crate::ui::PopoverDirection::Down,
                    )),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY + 1)
            .into_any_element()
        });

        let pane_width_cell = self.pane_width.clone();
        let last_pane_w = self.last_measured_pane_w;
        let weak_pane = cx.weak_entity();
        let measure_root = canvas(
            move |bounds, window, cx| {
                let w = f32::from(bounds.size.width);
                pane_width_cell.set(w);
                if w > 1.0 && (w - last_pane_w).abs() > 1.0 {
                    let weak = weak_pane.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.last_measured_pane_w = w;
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();

        div()
            .id("database-pane-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .font_family(ui_font)
            .bg(bg)
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(DatabaseEvent::Focus)),
            )
            .child(measure_root)
            .child(header_bar)
            .child(toolbar)
            .child(
                div()
                    .id("db-table-drop-area")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .when(!is_instant && is_manual, |area| {
                        area.drag_over::<crate::files::DraggedPaths>(move |style, _, _, _| {
                            style
                                .border_2()
                                .border_color(accent)
                                .bg(palette.accent_alpha(0.06))
                        })
                        .on_drop(cx.listener(
                            |_, dragged: &crate::files::DraggedPaths, _, cx| {
                                cx.stop_propagation();
                                cx.emit(DatabaseEvent::DropProjectPaths {
                                    paths: dragged.0.clone(),
                                    source_project: dragged.1.clone(),
                                });
                            },
                        ))
                    })
                    .when(!is_instant, |area| {
                        area.drag_over::<crate::files::DraggedFolder>(move |style, _, _, _| {
                            style
                                .border_2()
                                .border_color(accent)
                                .bg(palette.accent_alpha(0.06))
                        })
                        .on_drop(cx.listener(
                            |_, dragged: &crate::files::DraggedFolder, _, cx| {
                                cx.stop_propagation();
                                cx.emit(DatabaseEvent::DropProjectFolder {
                                    folder: dragged.0.clone(),
                                    source_project: dragged.1.clone(),
                                });
                            },
                        ))
                    })
                    .child(table_content)
                    .when_some(find_bar, |container, bar| container.child(bar))
                    .when_some(batch_bar, |container, bar| container.child(bar)),
            )
            .when_some(overlay, |root, modal| root.child(modal))
            .when_some(dropdown, |root, drop| root.child(drop))
            .into_any_element()
    }
}
