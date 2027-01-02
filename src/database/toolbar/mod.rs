//! Anchored configuration popovers for Filter, Quick Filter, Sort, Group, Columns, Add Property, and New Note.

mod columns_note;
mod file_picker;
mod filter;
mod quick_filter;
mod sort_group;
mod source;
mod views;

use gpui_kit::{component::input::Input, *};

use folio_properties::{PropertySchema, PropertyType};
use super::{
    model::{BuiltInColumn, ColumnConfig, ColumnKey, FilterCondition},
    pane::{ActiveOverlay, DatabasePane, DbType},
};
use crate::{
    theme::palette as active_palette,
    ui::{RADIUS, SPACING},
};

impl DatabasePane {
    pub(crate) fn all_available_columns(&self) -> Vec<ColumnKey> {
        let mut keys = Vec::new();
        for col in BuiltInColumn::ALL {
            keys.push(ColumnKey::BuiltIn(*col));
        }
        for schema in &self.document.properties {
            let ck = ColumnKey::Property(schema.key.clone());
            if !keys.contains(&ck) {
                keys.push(ck);
            }
        }
        keys
    }

    pub(crate) fn render_toolbar_overlays(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match self.overlay.clone() {
            ActiveOverlay::SourceConfig => self.render_source_config_overlay(cx),
            ActiveOverlay::AddFiles => self.render_add_files_overlay(cx),
            ActiveOverlay::AddView => self.render_add_view_overlay(cx),
            ActiveOverlay::ViewMenu { view_id, renaming } => {
                self.render_view_menu_overlay(view_id, renaming, cx)
            }
            ActiveOverlay::BoardLaneMenu {
                lane_key,
                option_value,
                renaming,
            } => self.render_board_lane_menu_overlay(lane_key, option_value, renaming, cx),
            ActiveOverlay::BoardAddLane => self.render_board_add_lane_overlay(cx),
            ActiveOverlay::RenameFile { path } => self.render_rename_file_overlay(path, cx),
            ActiveOverlay::Filter => self.render_filter_overlay(window, cx),
            ActiveOverlay::Sort => self.render_sort_overlay(cx),
            ActiveOverlay::Group => self.render_group_overlay(window, cx),
            ActiveOverlay::Columns => self.render_columns_overlay(window, cx),
            ActiveOverlay::AddProperty {
                selected_type,
                insert_at,
            } => self.render_add_property_overlay(selected_type, insert_at, cx),
            ActiveOverlay::NewNote => self.render_new_note_overlay(cx),
            _ => None,
        }
    }

    pub(super) fn render_filter_text_input(
        &self,
        idx: usize,
        cond: &FilterCondition,
        db_type: DbType,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let subtle_border = palette.subtle_border();

        if self.filter_editing_idx == Some(idx) {
            div()
                .flex_1()
                .min_w(px(110.))
                .child(Input::new(&self.filter_value_input))
                .into_any_element()
        } else {
            let val_display = cond.value.as_text();
            let initial = val_display.clone();
            div()
                .id(SharedString::from(format!("db-f-val-{idx}")))
                .flex_1()
                .min_w(px(110.))
                .h(px(28.))
                .px(SPACING.inset_compact)
                .rounded(RADIUS.chip)
                .bg(palette.paper_surface())
                .border_1()
                .border_color(subtle_border)
                .flex()
                .items_center()
                .cursor_text()
                .hover(move |s| s.bg(hover_bg))
                .text_size(px(db_type.header))
                .text_color(if initial.is_empty() {
                    muted
                } else {
                    text_color
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.dropdown = None;
                    this.filter_editing_idx = Some(idx);
                    this.filter_value_input.update(cx, |input, cx| {
                        input.set_value(initial.clone(), window, cx);
                        input.focus(window, cx);
                    });
                    cx.notify();
                }))
                .child(if val_display.is_empty() {
                    "…".to_owned()
                } else {
                    val_display
                })
                .into_any_element()
        }
    }

    pub(crate) fn insert_view_column(
        &mut self,
        key: ColumnKey,
        width: f32,
        visible_insert_at: Option<usize>,
    ) {
        let active_id = self.current_view().id.clone();
        for view in &mut self.document.views {
            let is_active = view.id == active_id;
            if let Some(table) = view.table_config_mut() {
                if is_active && let Some(vis_idx) = visible_insert_at {
                    let mut col_cfg = if let Some(pos) = table.columns.iter().position(|c| c.key == key) {
                        let mut c = table.columns.remove(pos);
                        c.hidden = false;
                        c
                    } else {
                        ColumnConfig::new(key.clone(), width)
                    };
                    col_cfg.hidden = false;
                    let phys_idx = table
                        .columns
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| !c.hidden)
                        .nth(vis_idx)
                        .map(|(i, _)| i)
                        .unwrap_or(table.columns.len());
                    table.columns.insert(phys_idx, col_cfg);
                } else if !table.columns.iter().any(|c| c.key == key) {
                    table.columns.push(ColumnConfig::new(key.clone(), width));
                }
            }
        }
    }

    pub(crate) fn add_property_schema(
        &mut self,
        raw_name: &str,
        ty: PropertyType,
        insert_at: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let key = raw_name.trim();
        if key.is_empty() || key.starts_with('$') || key.eq_ignore_ascii_case("tags") {
            return;
        }
        if let Some(existing) = self.document.property_schema_mut(key) {
            existing.ty = ty;
        } else {
            self.document
                .properties
                .push(PropertySchema::new(key.to_owned(), ty));
        }
        self.insert_view_column(ColumnKey::Property(key.to_owned()), 140.0, insert_at);
        if ty == PropertyType::Select
            && let Some(board_cfg) = self.current_view_mut().board_config_mut()
            && board_cfg.group_by.is_none()
        {
            board_cfg.group_by = Some(ColumnKey::Property(key.to_owned()));
        }
        self.recompute_query();
        self.emit_schema_change(key, cx);
    }

    pub(crate) fn change_property_type(
        &mut self,
        key: &str,
        ty: PropertyType,
        cx: &mut Context<Self>,
    ) {
        if let Some(schema) = self.document.property_schema_mut(key) {
            schema.ty = ty;
        } else {
            self.document
                .properties
                .push(PropertySchema::new(key.to_owned(), ty));
        }
        self.document.sync_discovered_properties(&self.rows);
        self.recompute_query();
        self.emit_schema_change(key, cx);
    }
}
