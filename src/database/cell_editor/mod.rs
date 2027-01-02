//! Shared property editors, nested dropdowns, and anchored property/column/stat overlays.

mod date_folder;
mod menus;
mod select_tags;

use gpui::{Anchor, MouseDownEvent, Pixels, Point, ScrollHandle};
use gpui_kit::{
    assets::IconName,
    prelude::FluentBuilder,
    *,
};

use folio_properties::{PropertySchema, PropertyType};
use super::{
    model::{BuiltInColumn, ColumnKey},
    pane::{ActiveOverlay, DatabasePane, DbType},
};
use crate::{
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{FolioTooltipExt as _, RADIUS, SPACING, TAG_COLORS, popover_card},
};

pub(crate) use crate::ui::{pill_colors, property_type_icon, render_colored_pill};

pub(crate) fn column_icon(col: &ColumnKey, ty: PropertyType) -> IconName {
    match col {
        ColumnKey::BuiltIn(BuiltInColumn::Title) => IconName::FileText,
        ColumnKey::BuiltIn(BuiltInColumn::Kind) => IconName::Code,
        ColumnKey::BuiltIn(BuiltInColumn::Folder) => IconName::Folder,
        ColumnKey::BuiltIn(BuiltInColumn::Tags) => IconName::Tag,
        ColumnKey::BuiltIn(BuiltInColumn::Modified) => IconName::Clock,
        ColumnKey::BuiltIn(BuiltInColumn::Backlinks) => IconName::Link,
        ColumnKey::Property(_) => property_type_icon(ty),
    }
}

pub(crate) fn column_label(col: &ColumnKey, schema: Option<&PropertySchema>) -> String {
    match col {
        ColumnKey::BuiltIn(b) => i18n_db::builtin_label(*b).to_owned(),
        ColumnKey::Property(key) => schema
            .map(|s| s.display_name().to_owned())
            .unwrap_or_else(|| key.clone()),
    }
}

pub(crate) fn tag_color_swatches(
    id_prefix: &'static str,
    selected: u8,
    dark: bool,
    on_select: impl Fn(&mut DatabasePane, u8, &mut Context<DatabasePane>) + Clone + 'static,
    cx: &Context<DatabasePane>,
) -> Div {
    let mut swatches = div()
        .flex()
        .items_center()
        .gap(SPACING.inline)
        .px(SPACING.inset_compact)
        .pb(SPACING.inline_tight);
    for slot in 0..TAG_COLORS.len() as u8 {
        let (bg, fg) = pill_colors(slot, dark);
        let is_cur = selected == slot;
        let title = TAG_COLORS[slot as usize].0.get();
        let on_select = on_select.clone();
        swatches = swatches.child(
            div()
                .id(SharedString::from(format!("{id_prefix}-{slot}")))
                .size(px(18.))
                .rounded_full()
                .bg(bg)
                .border_1()
                .border_color(if is_cur { fg } else { fg.opacity(0.22) })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.border_color(fg))
                .folio_tooltip("db-cell-editor", title)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    on_select(this, slot, cx);
                }))
                .when(is_cur, |d| {
                    d.child(
                        crate::ui::icon(IconName::Check)
                            .size(px(11.))
                            .text_color(fg),
                    )
                }),
        );
    }
    swatches
}

impl DatabasePane {
    pub(crate) fn tag_color_for_name(&self, name: &str) -> u8 {
        self.tags
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(name))
            .map(|t| t.color)
            .unwrap_or(0)
    }

    pub(crate) fn attach_dismiss_outside(
        &self,
        card: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let anchors = self.anchors.clone();
        let trigger_key = self.overlay_trigger_key.clone();
        card.on_mouse_down_out(cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
            if this.dropdown.is_some() {
                return;
            }
            if let Some(key) = &trigger_key
                && let Some(b) = anchors.borrow().get(key)
                && b.contains(&ev.position)
            {
                return;
            }
            this.close_overlay(None, cx);
        }))
    }

    pub(crate) fn render_dropdown(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Point<Pixels>, Anchor, usize, AnyElement)> {
        let d = self.dropdown.as_ref()?;
        let dropdown_scroll = window
            .use_keyed_state(("db-dropdown-list", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let palette = active_palette();
        let dark = palette.is_dark();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);

        let anchors = self.anchors.clone();
        let trigger_key = d.trigger_key.clone();
        let keep_open = d.keep_open;
        let on_pick = d.on_pick.clone();

        let mut inner_list = div()
            .id("db-dropdown-list")
            .max_h(px(260.))
            .overflow_y_scroll()
            .track_scroll(&dropdown_scroll)
            .pr(px(10.))
            .flex()
            .flex_col()
            .gap(SPACING.none);

        for (ix, item) in d.items.iter().enumerate() {
            let pick = on_pick.clone();
            inner_list = inner_list.child(
                div()
                    .id(SharedString::from(format!("db-drop-item-{ix}")))
                    .h(px(28.))
                    .px(SPACING.inset_compact)
                    .rounded(RADIUS.control)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        pick(this, ix, window, cx);
                        if !keep_open {
                            this.dropdown = None;
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .when_some(item.icon, |row, ic| {
                                row.child(
                                    crate::ui::icon(ic)
                                        .size(px(13.))
                                        .flex_shrink_0()
                                        .text_color(muted),
                                )
                            })
                            .child(if let Some(color) = item.pill_color {
                                render_colored_pill(
                                    &item.label,
                                    color,
                                    item.pill_prefix,
                                    dark,
                                    db_type.pill,
                                )
                            } else {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_size(px(db_type.header))
                                    .text_color(text_color)
                                    .child(item.label.clone())
                                    .into_any_element()
                            }),
                    )
                    .when(item.checked, |row| {
                        row.child(
                            crate::ui::icon(IconName::Check)
                                .size(px(13.))
                                .flex_shrink_0()
                                .text_color(accent),
                        )
                    }),
            );
        }

        let card = popover_card("db-dropdown")
            .w(px(d.width))
            .p(SPACING.inline_tight)
            .on_mouse_down_out(cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                if let Some(b) = anchors.borrow().get(&trigger_key)
                    && b.contains(&ev.position)
                {
                    return;
                }
                this.close_dropdown(cx);
            }))
            .child(crate::ui::scroll_with_bar(inner_list, &dropdown_scroll, true));

        Some((d.pos, d.corner, d.seq, card.into_any_element()))
    }

    pub(crate) fn render_cell_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match self.overlay.clone() {
            ActiveOverlay::SelectEditor {
                path,
                key,
                multi,
                editing_option,
            } => self.render_select_editor_overlay(path, key, multi, editing_option, window, cx),
            ActiveOverlay::TagsEditor { paths } => {
                self.render_tags_editor_overlay(paths, window, cx)
            }
            ActiveOverlay::TagManager => self.render_tag_manager_overlay(window, cx),
            ActiveOverlay::DateEditor {
                path,
                key,
                year,
                month,
            } => self.render_date_editor_overlay(path, key, year, month, cx),
            ActiveOverlay::ColumnMenu {
                col: col_key,
                renaming,
            } => self.render_column_menu_overlay(col_key, renaming, window, cx),
            ActiveOverlay::StatMenu(col_key) => self.render_stat_menu_overlay(col_key, cx),
            ActiveOverlay::FolderEditor { paths } => {
                self.render_folder_editor_overlay(paths, window, cx)
            }
            ActiveOverlay::RowMenu { path, group } => {
                self.render_row_menu_overlay(path, group, cx)
            }
            _ => self.render_toolbar_overlays(window, cx),
        }
    }

    pub(crate) fn menu_action_row(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        font_size: f32,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let hover_bg = gpui_kit::rgb(palette.hover);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        div()
            .id(id)
            .h(px(26.))
            .px(SPACING.inset_compact)
            .rounded(RADIUS.chip)
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .cursor_pointer()
            .text_size(px(font_size))
            .text_color(text_color)
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(move |this, _, _, cx| {
                on_click(this, cx);
            }))
            .child(crate::ui::icon(icon).size(px(13.)).text_color(muted))
            .child(label)
            .into_any_element()
    }
}
