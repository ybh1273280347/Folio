//! GPUI inline Front Matter Properties preview, popovers, and editing state.

use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    rc::Rc,
    sync::Arc,
};

use chrono::{Datelike, Local, NaiveDate};
use folio_ui::DropdownSearchField;
use gpui_kit::{
    Anchor, Bounds, ClickEvent, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle,
    SharedString, anchored, canvas, deferred, point,
};

use super::yaml::{
    FrontMatterEntry, FrontMatterValue, append_key_in_yaml,
    convert_field_to_property_type_in_yaml, days_in_ym, parse_entries, remove_key_in_yaml,
    rename_key_in_yaml, resolve_entry_property_type, set_list_in_yaml, set_text_value_in_yaml,
    toggle_bool_in_yaml,
};
use crate::database::model::{PropertySchema, PropertyType};
use crate::ui::{RADIUS, SPACING};

pub(crate) type TagColorLookup =
    Arc<dyn Fn(&str, &gpui_kit::App) -> Option<(u32, u32)> + Send + Sync>;
pub(crate) type TagPicker =
    Arc<dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App) + Send + Sync>;

#[derive(Clone)]
pub(crate) struct PropertySchemaBridge {
    pub list: Arc<
        dyn Fn(&gpui_kit::App) -> Vec<crate::database::model::PropertySchema> + Send + Sync,
    >,
    pub upsert: Arc<
        dyn Fn(crate::database::model::PropertySchema, &mut gpui_kit::App) + Send + Sync,
    >,
}


#[derive(Clone, Debug, PartialEq, Eq)]
enum InlineTarget {
    Key(String),
    TextValue(String),
    AddListItem(String),
    NewRowKey,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FmPopover {
    TypeMenu(String),
    SelectPicker { key: String, multi: bool },
    DatePicker { key: String, year: i32, month: u32 },
}

struct FrontMatterInlineState {
    editing: Option<InlineTarget>,
    popover: Option<FmPopover>,
    popover_anchor: Option<Point<Pixels>>,
    popover_trigger_key: Option<SharedString>,
    popover_seq: usize,
    anchors: Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>,
    input: gpui_kit::Entity<gpui_kit::component::input::InputState>,
    picker_input: gpui_kit::Entity<gpui_kit::component::input::InputState>,
    yaml_snapshot: SharedString,
    parsed_yaml: Option<(SharedString, Arc<[FrontMatterEntry]>)>,
    block: markdown_editor::BlockId,
    editor: gpui_kit::WeakEntity<markdown_editor::BlockEditorState>,
    pick_tags: TagPicker,
    schema_bridge: Option<PropertySchemaBridge>,
    _sub: gpui_kit::Subscription,
    _picker_sub: gpui_kit::Subscription,
}

impl FrontMatterInlineState {
    fn new(
        block: markdown_editor::BlockId,
        editor: gpui_kit::WeakEntity<markdown_editor::BlockEditorState>,
        pick_tags: TagPicker,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> Self {
        use gpui_kit::AppContext as _;
        use gpui_kit::component::input::{InputEvent, InputState};
        let input = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe_in(&input, window, |this, state, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    if this.editing == Some(InlineTarget::NewRowKey) {
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let val = state.read(cx).value().to_string();
                    this.commit_value(val, true, window, cx);
                }
                InputEvent::Blur => {
                    if this.editing.is_some() {
                        let val = state.read(cx).value().to_string();
                        this.commit_value(val, false, window, cx);
                    }
                }
                _ => {}
            }
        });

        let picker_input = cx.new(|cx| InputState::new(window, cx));
        let picker_sub = cx.subscribe_in(
            &picker_input,
            window,
            |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    let raw = state.read(cx).value().trim().to_owned();
                    match this.popover.clone() {
                        Some(FmPopover::SelectPicker { key, multi }) => {
                            if raw.is_empty() {
                                return;
                            }
                            this.pick_or_create_select_option(&key, &raw, multi, window, cx);
                            if multi {
                                state.update(cx, |i, cx| i.set_value(String::new(), window, cx));
                            }
                        }
                        Some(FmPopover::DatePicker { key, .. }) => {
                            let next_yaml = set_text_value_in_yaml(&this.yaml_snapshot, &key, &raw);
                            this.apply_yaml(next_yaml, cx);
                            this.close_popover(cx);
                        }
                        _ => {}
                    }
                }
                _ => {}
            },
        );

        Self {
            editing: None,
            popover: None,
            popover_anchor: None,
            popover_trigger_key: None,
            popover_seq: 0,
            anchors: Rc::new(RefCell::new(HashMap::new())),
            input,
            picker_input,
            yaml_snapshot: SharedString::default(),
            parsed_yaml: None,
            block,
            editor,
            pick_tags,
            schema_bridge: None,
            _sub: sub,
            _picker_sub: picker_sub,
        }
    }

    fn apply_yaml(&mut self, next_yaml: String, cx: &mut gpui_kit::Context<Self>) {
        if next_yaml.as_str() == self.yaml_snapshot.as_ref() {
            return;
        }
        self.yaml_snapshot = next_yaml.clone().into();
        let block = self.block;
        let _ = self.editor.update(cx, |ed, cx| {
            ed.replace_plain_block_text(block, next_yaml, cx);
        });
    }

    fn schema_for(&self, key: &str, cx: &gpui_kit::App) -> Option<PropertySchema> {
        let bridge = self.schema_bridge.as_ref()?;
        (bridge.list)(cx).into_iter().find(|s| s.key == key)
    }

    fn upsert_schema(&self, schema: PropertySchema, cx: &mut gpui_kit::App) {
        if let Some(bridge) = &self.schema_bridge {
            (bridge.upsert)(schema, cx);
        }
    }

    fn anchor_marker(&self, key: impl Into<SharedString>) -> gpui_kit::AnyElement {
        use gpui_kit::{IntoElement as _, Styled as _};
        let record = self.anchors.clone();
        let key: SharedString = key.into();
        canvas(
            move |bounds, _, _| {
                record.borrow_mut().insert(key.clone(), bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    fn open_popover(
        &mut self,
        trigger_key: &str,
        next: FmPopover,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.popover.is_some() && self.popover_trigger_key.as_deref() == Some(trigger_key) {
            self.close_popover(cx);
            return;
        }
        let pos = self
            .anchors
            .borrow()
            .get(trigger_key)
            .copied()
            .map(|b| point(b.left(), b.bottom() + gpui_kit::px(4.)))
            .unwrap_or_else(|| point(gpui_kit::px(160.), gpui_kit::px(120.)));
        self.popover_seq = self.popover_seq.wrapping_add(1);
        self.popover = Some(next);
        self.popover_anchor = Some(pos);
        self.popover_trigger_key = Some(trigger_key.to_owned().into());
        self.editing = None;
        cx.notify();
    }

    fn close_popover(&mut self, cx: &mut gpui_kit::Context<Self>) {
        if self.popover.take().is_some() {
            self.popover_anchor = None;
            self.popover_trigger_key = None;
            cx.notify();
        }
    }

    fn pick_or_create_select_option(
        &mut self,
        key: &str,
        option: &str,
        multi: bool,
        _window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let clean = option.trim();
        if clean.is_empty() {
            return;
        }
        let mut schema = self.schema_for(key, cx).unwrap_or_else(|| {
            PropertySchema::new(
                key.to_owned(),
                if multi {
                    PropertyType::MultiSelect
                } else {
                    PropertyType::Select
                },
            )
        });
        let matched = schema
            .options
            .iter()
            .find(|o| o.value.eq_ignore_ascii_case(clean))
            .map(|o| o.value.clone());
        let chosen = match matched {
            Some(existing) => existing,
            None => {
                if schema.ensure_option(clean) {
                    self.upsert_schema(schema, cx);
                }
                clean.to_owned()
            }
        };
        if multi {
            let mut items = parse_entries(&self.yaml_snapshot)
                .into_iter()
                .find(|e| e.key == key)
                .and_then(|e| match e.value {
                    FrontMatterValue::List(v) => Some(v.to_vec()),
                    FrontMatterValue::Text(t) if !t.trim().is_empty() => t
                        .split(',')
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .into(),
                    _ => None,
                })
                .unwrap_or_default();
            if let Some(pos) = items.iter().position(|x| x.eq_ignore_ascii_case(&chosen)) {
                items.remove(pos);
            } else {
                items.push(chosen);
            }
            let next_yaml = set_list_in_yaml(&self.yaml_snapshot, key, &items);
            self.apply_yaml(next_yaml, cx);
        } else {
            let next_yaml = set_text_value_in_yaml(&self.yaml_snapshot, key, &chosen);
            self.apply_yaml(next_yaml, cx);
            self.close_popover(cx);
        }
        cx.notify();
    }

    fn start(
        &mut self,
        target: InlineTarget,
        initial: String,
        placeholder: &'static str,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.popover = None;
        self.popover_anchor = None;
        self.popover_trigger_key = None;
        self.editing = Some(target);
        self.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(initial, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut gpui_kit::Context<Self>) {
        self.editing = None;
        cx.notify();
    }

    fn add_row_with_key(
        &mut self,
        raw_key: &str,
        from_enter: bool,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.editing = None;
        let key = raw_key.trim().to_owned();
        if key.is_empty() {
            cx.notify();
            return;
        }
        let is_tags = key.eq_ignore_ascii_case("tags");
        let schema_ty = self.schema_for(&key, cx).map(|s| s.ty);
        let as_list = is_tags
            || key.eq_ignore_ascii_case("aliases")
            || schema_ty == Some(PropertyType::MultiSelect);
        let mut next_yaml = append_key_in_yaml(&self.yaml_snapshot, &key, as_list);
        if schema_ty == Some(PropertyType::Bool) {
            next_yaml = toggle_bool_in_yaml(&next_yaml, &key, false);
        }
        self.apply_yaml(next_yaml, cx);
        if from_enter {
            if is_tags {
                let pick_tags = self.pick_tags.clone();
                window.defer(cx, move |window, cx| pick_tags(window, cx));
                cx.notify();
            } else if matches!(schema_ty, Some(PropertyType::Bool | PropertyType::Select | PropertyType::Date)) {
                cx.notify();
            } else if as_list && schema_ty != Some(PropertyType::MultiSelect) {
                self.start(
                    InlineTarget::AddListItem(key),
                    String::new(),
                    crate::i18n::markdown::FM_ADD_ITEM_PLACEHOLDER.get(),
                    window,
                    cx,
                );
            } else if !as_list {
                self.start(
                    InlineTarget::TextValue(key),
                    String::new(),
                    "",
                    window,
                    cx,
                );
            }
        }
    }

    fn commit_value(
        &mut self,
        raw: String,
        from_enter: bool,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let Some(target) = self.editing.take() else {
            return;
        };
        let yaml = self.yaml_snapshot.clone();
        match target {
            InlineTarget::Key(old_key) => {
                let next_yaml = rename_key_in_yaml(&yaml, &old_key, &raw);
                self.apply_yaml(next_yaml, cx);
            }
            InlineTarget::TextValue(key) => {
                let next_yaml = set_text_value_in_yaml(&yaml, &key, &raw);
                self.apply_yaml(next_yaml, cx);
            }
            InlineTarget::AddListItem(key) => {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    let mut items = parse_entries(&yaml)
                        .into_iter()
                        .find(|e| e.key == key)
                        .and_then(|e| match e.value {
                            FrontMatterValue::List(v) => Some(v.to_vec()),
                            _ => None,
                        })
                        .unwrap_or_default();
                    for part in trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        if !items.iter().any(|existing| existing.eq_ignore_ascii_case(part)) {
                            items.push(part.to_owned());
                        }
                    }
                    let next_yaml = set_list_in_yaml(&yaml, &key, &items);
                    self.apply_yaml(next_yaml, cx);
                    if from_enter {
                        self.start(
                            InlineTarget::AddListItem(key),
                            String::new(),
                            crate::i18n::markdown::FM_ADD_ITEM_PLACEHOLDER.get(),
                            window,
                            cx,
                        );
                        return;
                    }
                }
            }
            InlineTarget::NewRowKey => {
                self.add_row_with_key(&raw, from_enter, window, cx);
                return;
            }
        }
        cx.notify();
    }
}

/// Render an Obsidian-style Properties view inside the block editor, unified with
/// project-level `.base` property schemas across all 7 database property types.
pub(crate) fn render_preview(
    block: markdown_editor::BlockId,
    yaml: SharedString,
    editor: gpui_kit::WeakEntity<markdown_editor::BlockEditorState>,
    editor_font: &str,
    tag_colors: Option<TagColorLookup>,
    pick_tags: TagPicker,
    schema_bridge: Option<PropertySchemaBridge>,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) -> gpui_kit::AnyElement {
    use crate::database::cell_editor::{property_type_icon, render_colored_pill};
    use crate::i18n::database as i18n_db;
    use crate::ui::{PopoverDirection, popover_card, popover_enter};
    use gpui_kit::assets::IconName;
    use gpui_kit::base::StyledExt as _;
    use gpui_kit::component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        input::Input,
    };
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::{
        AnyElement, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
        StatefulInteractiveElement, Styled, div, px, relative,
    };

    let inline_state = window.use_keyed_state(
        ("fm-inline-state", block.as_u64() as usize),
        cx,
        |window, cx| FrontMatterInlineState::new(block, editor.clone(), pick_tags.clone(), window, cx),
    );
    let entries = inline_state.update(cx, |state, _| {
        state.yaml_snapshot = yaml.clone();
        state.schema_bridge = schema_bridge.clone();
        if let Some((source, entries)) = &state.parsed_yaml && *source == yaml {
            return entries.clone();
        }
        let entries: Arc<[FrontMatterEntry]> = parse_entries(&yaml).into();
        state.parsed_yaml = Some((yaml.clone(), entries.clone()));
        entries
    });

    let project_schemas: Vec<PropertySchema> = schema_bridge
        .as_ref()
        .map(|b| (b.list)(cx))
        .unwrap_or_default();

    let (
        editing_target,
        active_popover,
        popover_anchor,
        popover_trigger_key,
        popover_seq,
        anchors_ref,
        input_entity,
        picker_input_entity,
    ) = {
        let s = inline_state.read(cx);
        (
            s.editing.clone(),
            s.popover.clone(),
            s.popover_anchor,
            s.popover_trigger_key.clone(),
            s.popover_seq,
            s.anchors.clone(),
            s.input.clone(),
            s.picker_input.clone(),
        )
    };

    let palette = crate::theme::palette();
    let dark = palette.is_dark();
    let muted = gpui_kit::rgb(palette.muted);
    let text_color = gpui_kit::rgb(palette.text);
    let accent = gpui_kit::rgb(palette.accent);
    let danger = gpui_kit::rgb(palette.danger);
    let hover_bg = gpui_kit::rgb(palette.hover);
    let row_hover = gpui_kit::rgb(palette.text).opacity(if dark { 0.04 } else { 0.025 });
    let subtle_tint = gpui_kit::rgb(palette.text).opacity(if dark { 0.045 } else { 0.022 });
    let divider = palette.divider();
    let mono_font: SharedString = crate::model::monospace_family(editor_font).to_owned().into();

    let body_px = f32::from(window.text_style().font_size.to_pixels(window.rem_size())).max(12.0);
    let key_px = (body_px * 0.82).max(11.0);
    let val_px = (body_px * 0.88).max(11.5);
    let pill_px = (body_px * 0.78).max(10.5);
    let icon_px = (body_px * 0.80).max(11.0);
    let check_px = (body_px * 0.88).max(13.0);

    let max_key_chars = entries
        .iter()
        .map(|e| e.key.chars().count())
        .max()
        .unwrap_or(6);
    let key_col_w = ((max_key_chars as f32) * key_px * 0.56 + body_px * 2.1)
        .clamp(body_px * 6.5, body_px * 12.5);

    let mut rows = div()
        .group("fm-block")
        .w_full()
        .pb(px(body_px * 0.4))
        .mb(px(body_px * 0.15))
        .flex()
        .flex_col()
        .gap(px(2.));

    let esc_state = inline_state.clone();
    rows = rows.on_key_down(move |ev: &KeyDownEvent, _, cx| {
        if ev.keystroke.key == "escape" {
            esc_state.update(cx, |s, cx| {
                s.close_popover(cx);
                s.cancel(cx);
            });
            cx.stop_propagation();
        }
    });

    for (ix, entry) in entries.iter().enumerate() {
        let key_name = entry.key.clone();
        let is_tags_field = key_name.eq_ignore_ascii_case("tags");
        let schema_opt = project_schemas.iter().find(|s| s.key == key_name);
        let prop_ty = resolve_entry_property_type(entry, schema_opt);
        let key_icon = if is_tags_field {
            IconName::Tag
        } else if let Some(ty) = prop_ty {
            property_type_icon(ty)
        } else {
            IconName::Code
        };

        let is_editing_key = editing_target == Some(InlineTarget::Key(key_name.clone()));
        let is_editing_text = editing_target == Some(InlineTarget::TextValue(key_name.clone()));
        let is_adding_item = editing_target == Some(InlineTarget::AddListItem(key_name.clone()));

        let row_group_name = SharedString::from(format!("fm-row-grp-{ix}"));
        let value_el: AnyElement = match &entry.value {
            FrontMatterValue::Raw(raw) => div()
                .flex_1()
                .min_w_0()
                .px(px(8.))
                .py(px(3.))
                .rounded(RADIUS.chip)
                .bg(subtle_tint)
                .font_family(mono_font.clone())
                .text_size(px(pill_px))
                .line_height(relative(1.45))
                .text_color(text_color.opacity(0.9))
                .child(raw.clone())
                .into_any_element(),
            _ if is_tags_field => {
                let items = match &entry.value {
                    FrontMatterValue::List(items) => items.to_vec(),
                    FrontMatterValue::Text(t) if !t.trim().is_empty() => t
                        .split(',')
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect(),
                    _ => Vec::new(),
                };
                render_fm_list_value(
                    block,
                    ix,
                    key_name.clone(),
                    true,
                    &items,
                    None,
                    is_adding_item,
                    yaml.clone(),
                    editor.clone(),
                    inline_state.clone(),
                    input_entity.clone(),
                    picker_input_entity.clone(),
                    tag_colors.as_ref(),
                    pick_tags.clone(),
                    palette,
                    body_px,
                    pill_px,
                    cx,
                )
            }
            _ => match prop_ty.unwrap_or(PropertyType::Text) {
                PropertyType::Bool => {
                    let val = match &entry.value {
                        FrontMatterValue::Bool(b) => *b,
                        FrontMatterValue::Text(t) => t.trim().eq_ignore_ascii_case("true"),
                        _ => false,
                    };
                    let toggle_editor = editor.clone();
                    let toggle_yaml = yaml.clone();
                    let toggle_key = key_name.clone();
                    let next_val = !val;
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .pt(px(2.))
                        .child(
                            div()
                                .id(("fm-bool", (block.as_u64() as usize).wrapping_add(ix + 1)))
                                .size(px(check_px))
                                .rounded(RADIUS.chip)
                                .border_1()
                                .border_color(if val { accent } else { muted.opacity(0.45) })
                                .bg(if val { accent } else { accent.opacity(0.0) })
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    let next_yaml =
                                        toggle_bool_in_yaml(&toggle_yaml, &toggle_key, next_val);
                                    let _ = toggle_editor.update(cx, |editor, cx| {
                                        editor.replace_plain_block_text(block, next_yaml, cx);
                                    });
                                })
                                .children(val.then(|| {
                                    crate::ui::icon(IconName::Check)
                                        .size(px(check_px * 0.72))
                                        .text_color(gpui_kit::white())
                                })),
                        )
                        .into_any_element()
                }
                PropertyType::Select => {
                    let current = match &entry.value {
                        FrontMatterValue::Text(t) => t.trim().to_owned(),
                        FrontMatterValue::List(items) => items.first().cloned().unwrap_or_default(),
                        FrontMatterValue::Bool(b) => b.to_string(),
                        FrontMatterValue::Raw(r) => r.trim().to_owned(),
                    };
                    let trigger_key = format!("fm-sel:{}:{}", block.as_u64(), key_name);
                    let marker = inline_state.read(cx).anchor_marker(trigger_key.clone());
                    let open_state = inline_state.clone();
                    let open_key = key_name.clone();
                    let picker = picker_input_entity.clone();
                    let color = schema_opt.and_then(|s| s.option_color(&current)).unwrap_or(0);

                    div()
                        .id(("fm-sel-btn", (block.as_u64() as usize).wrapping_mul(37).wrapping_add(ix)))
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .min_h(px(val_px * 1.45))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .child(marker)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            picker.update(cx, |i, cx| {
                                i.set_placeholder(i18n_db::PLACEHOLDER_OPTION_SEARCH.get(), window, cx);
                                i.set_value(String::new(), window, cx);
                                i.focus(window, cx);
                            });
                            open_state.update(cx, |s, cx| {
                                s.open_popover(
                                    &trigger_key,
                                    FmPopover::SelectPicker {
                                        key: open_key.clone(),
                                        multi: false,
                                    },
                                    cx,
                                );
                            });
                        })
                        .child(if current.is_empty() {
                            div()
                                .text_size(px(pill_px))
                                .text_color(muted.opacity(0.45))
                                .opacity(0.)
                                .group_hover(row_group_name.clone(), |s| s.opacity(1.))
                                .child(i18n_db::PLACEHOLDER_PICK_OPTION.get())
                                .into_any_element()
                        } else {
                            render_colored_pill(&current, color, None, dark, pill_px)
                        })
                        .into_any_element()
                }
                PropertyType::MultiSelect => {
                    let items: Vec<String> = match &entry.value {
                        FrontMatterValue::List(items) => items.to_vec(),
                        FrontMatterValue::Text(t) if !t.trim().is_empty() => t
                            .split(',')
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                            .collect(),
                        FrontMatterValue::Bool(b) => vec![b.to_string()],
                        _ => Vec::new(),
                    };
                    render_fm_list_value(
                        block,
                        ix,
                        key_name.clone(),
                        false,
                        &items,
                        schema_opt,
                        is_adding_item,
                        yaml.clone(),
                        editor.clone(),
                        inline_state.clone(),
                        input_entity.clone(),
                        picker_input_entity.clone(),
                        tag_colors.as_ref(),
                        pick_tags.clone(),
                        palette,
                        body_px,
                        pill_px,
                        cx,
                    )
                }
                PropertyType::Date => {
                    let current = match &entry.value {
                        FrontMatterValue::Text(t) => t.trim().to_owned(),
                        FrontMatterValue::List(items) => items.first().cloned().unwrap_or_default(),
                        FrontMatterValue::Bool(b) => b.to_string(),
                        FrontMatterValue::Raw(r) => r.trim().to_owned(),
                    };
                    let trigger_key = format!("fm-date:{}:{}", block.as_u64(), key_name);
                    let marker = inline_state.read(cx).anchor_marker(trigger_key.clone());
                    let open_state = inline_state.clone();
                    let open_key = key_name.clone();
                    let cur_for_click = current.clone();
                    let picker = picker_input_entity.clone();
                    let today = Local::now().date_naive();
                    let parsed = NaiveDate::parse_from_str(
                        current.get(..10).unwrap_or(""),
                        "%Y-%m-%d",
                    )
                    .unwrap_or(today);

                    div()
                        .id(("fm-date-btn", (block.as_u64() as usize).wrapping_mul(41).wrapping_add(ix)))
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .min_h(px(val_px * 1.45))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(val_px))
                        .child(marker)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            picker.update(cx, |i, cx| {
                                i.set_placeholder(i18n_db::PLACEHOLDER_DATE.get(), window, cx);
                                i.set_value(cur_for_click.clone(), window, cx);
                                i.focus(window, cx);
                            });
                            open_state.update(cx, |s, cx| {
                                s.open_popover(
                                    &trigger_key,
                                    FmPopover::DatePicker {
                                        key: open_key.clone(),
                                        year: parsed.year(),
                                        month: parsed.month(),
                                    },
                                    cx,
                                );
                            });
                        })
                        .child(if current.is_empty() {
                            div()
                                .text_size(px(pill_px))
                                .text_color(muted.opacity(0.45))
                                .opacity(0.)
                                .group_hover(row_group_name.clone(), |s| s.opacity(1.))
                                .child(i18n_db::PLACEHOLDER_DATE.get())
                                .into_any_element()
                        } else {
                            div().text_color(text_color).child(current).into_any_element()
                        })
                        .into_any_element()
                }
                PropertyType::Url => {
                    let text = entry_as_scalar(&entry.value);
                    if is_editing_text {
                        render_inline_text_input(&input_entity, val_px, text_color)
                    } else {
                        let click_state = inline_state.clone();
                        let click_key = key_name.clone();
                        let click_text = text.clone();
                        let open_url = text.clone();
                        let can_open = open_url.starts_with("http://") || open_url.starts_with("https://");
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .id(("fm-val", (block.as_u64() as usize).wrapping_mul(31).wrapping_add(ix)))
                                    .flex_1()
                                    .min_w_0()
                                    .min_h(px(val_px * 1.45))
                                    .cursor_text()
                                    .text_size(px(val_px))
                                    .line_height(relative(1.5))
                                    .text_color(palette.link_color())
                                    .when(!text.is_empty(), |d| d.underline())
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(move |ev: &ClickEvent, window, cx| {
                                        cx.stop_propagation();
                                        if (ev.modifiers().control || ev.modifiers().platform)
                                            && (click_text.starts_with("http://")
                                                || click_text.starts_with("https://"))
                                        {
                                            cx.open_url(&click_text);
                                            return;
                                        }
                                        click_state.update(cx, |s, cx| {
                                            s.start(
                                                InlineTarget::TextValue(click_key.clone()),
                                                click_text.clone(),
                                                "",
                                                window,
                                                cx,
                                            );
                                        });
                                    })
                                    .child(text),
                            )
                            .when(can_open, |d| {
                                d.child(
                                    div()
                                        .id(("fm-url-open", (block.as_u64() as usize).wrapping_mul(47).wrapping_add(ix)))
                                        .size(px(20.))
                                        .flex_shrink_0()
                                        .rounded(RADIUS.chip)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .opacity(0.)
                                        .group_hover(row_group_name.clone(), |s| s.opacity(1.))
                                        .text_color(muted)
                                        .hover(move |s| s.bg(row_hover).text_color(text_color))
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            cx.open_url(&open_url);
                                        })
                                        .child(crate::ui::icon(IconName::ExternalLink).size(px(11.5))),
                                )
                            })
                            .into_any_element()
                    }
                }
                PropertyType::Text | PropertyType::Number => {
                    let text = entry_as_scalar(&entry.value);
                    if is_editing_text {
                        render_inline_text_input(&input_entity, val_px, text_color)
                    } else {
                        let click_state = inline_state.clone();
                        let click_key = key_name.clone();
                        let click_text = text.clone();
                        div()
                            .id(("fm-val", (block.as_u64() as usize).wrapping_mul(31).wrapping_add(ix)))
                            .flex_1()
                            .min_w_0()
                            .min_h(px(val_px * 1.45))
                            .cursor_text()
                            .text_size(px(val_px))
                            .line_height(relative(1.5))
                            .text_color(text_color)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                click_state.update(cx, |s, cx| {
                                    s.start(
                                        InlineTarget::TextValue(click_key.clone()),
                                        click_text.clone(),
                                        "",
                                        window,
                                        cx,
                                    );
                                });
                            })
                            .child(text)
                            .into_any_element()
                    }
                }
            },
        };

        let icon_state = inline_state.clone();
        let icon_key = key_name.clone();
        let type_trigger_key = format!("fm-type:{}:{}", block.as_u64(), key_name);
        let type_marker = inline_state.read(cx).anchor_marker(type_trigger_key.clone());
        let key_el: AnyElement = if is_editing_key {
            div()
                .flex_1()
                .min_w_0()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Input::new(&input_entity)
                        .appearance(false)
                        .bordered(false)
                        .px_0()
                        .py_0()
                        .h(px(key_px * 1.45))
                        .text_size(px(key_px))
                        .text_color(text_color),
                )
                .into_any_element()
        } else {
            let rename_state = inline_state.clone();
            let rename_key = key_name.clone();
            div()
                .id(("fm-key", (block.as_u64() as usize).wrapping_mul(29).wrapping_add(ix)))
                .flex_1()
                .min_w_0()
                .cursor_text()
                .text_size(px(key_px))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    rename_state.update(cx, |s, cx| {
                        s.start(
                            InlineTarget::Key(rename_key.clone()),
                            rename_key.clone(),
                            crate::i18n::markdown::FM_KEY_PLACEHOLDER.get(),
                            window,
                            cx,
                        );
                    });
                })
                .child(key_name.clone())
                .into_any_element()
        };

        rows = rows.child(
            div()
                .id(("fm-row", (block.as_u64() as usize).wrapping_mul(13).wrapping_add(ix)))
                .group(row_group_name.clone())
                .w_full()
                .px(px(4.))
                .py(px(body_px * 0.22))
                .rounded(RADIUS.chip)
                .hover(move |s| s.bg(row_hover))
                .flex()
                .items_start()
                .gap(px(body_px * 0.75))
                .child(
                    div()
                        .w(px(key_col_w))
                        .flex_shrink_0()
                        .pt(px(body_px * 0.12))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_color(muted)
                        .child(
                            div()
                                .id(("fm-type-btn", (block.as_u64() as usize).wrapping_mul(19).wrapping_add(ix)))
                                .relative()
                                .size(px(icon_px * 1.4))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(row_hover).text_color(text_color))
                                .child(type_marker)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    icon_state.update(cx, |s, cx| {
                                        s.open_popover(
                                            &type_trigger_key,
                                            FmPopover::TypeMenu(icon_key.clone()),
                                            cx,
                                        );
                                    });
                                })
                                .child(
                                    crate::ui::icon(key_icon)
                                        .size(px(icon_px))
                                        .text_color(muted.opacity(0.7)),
                                ),
                        )
                        .child(key_el),
                )
                .child(value_el),
        );
    }

    // Bottom "+ Add property" trigger (or inline key input + schema suggestions when active)
    if editing_target == Some(InlineTarget::NewRowKey) {
        let new_key_anchor = format!("fm-new-key:{}", block.as_u64());
        let new_key_marker = inline_state.read(cx).anchor_marker(new_key_anchor.clone());
        let query = input_entity.read(cx).value().trim().to_lowercase();
        let existing_keys: BTreeSet<String> = entries
            .iter()
            .map(|e| e.key.to_lowercase())
            .collect();
        let suggestions: Vec<PropertySchema> = project_schemas
            .iter()
            .filter(|s| {
                !existing_keys.contains(&s.key.to_lowercase())
                    && (query.is_empty() || s.key.to_lowercase().contains(&query))
            })
            .take(6)
            .cloned()
            .collect();

        rows = rows.child(
            div()
                .relative()
                .w_full()
                .px(px(4.))
                .py(px(body_px * 0.22))
                .flex()
                .items_center()
                .gap(px(5.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    crate::ui::icon(IconName::Plus)
                        .size(px(icon_px))
                        .text_color(muted.opacity(0.6)),
                )
                .child(
                    div()
                        .relative()
                        .w(px(key_col_w))
                        .child(new_key_marker)
                        .child(
                            Input::new(&input_entity)
                                .appearance(false)
                                .bordered(false)
                                .px_0()
                                .py_0()
                                .h(px(key_px * 1.45))
                                .text_size(px(key_px))
                                .text_color(text_color),
                        ),
                ),
        );

        if !suggestions.is_empty()
            && let Some(pos) = anchors_ref
                .borrow()
                .get(new_key_anchor.as_str())
                .copied()
                .map(|b| point(b.left(), b.bottom() + px(4.)))
        {
            let mut sug_card = popover_card("fm-new-key-suggestions")
                .w(px(210.))
                .p(SPACING.inline_tight)
                .flex()
                .flex_col()
                .gap(SPACING.inline_tight);
            for (six, sch) in suggestions.iter().enumerate() {
                let pick_state = inline_state.clone();
                let pick_key = sch.key.clone();
                sug_card = sug_card.child(
                    div()
                        .id(("fm-sug", six))
                        .h(px(26.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .cursor_pointer()
                        .text_size(px(key_px))
                        .text_color(text_color)
                        .hover(move |s| s.bg(hover_bg))
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            cx.stop_propagation();
                            pick_state.update(cx, |s, cx| {
                                s.add_row_with_key(&pick_key, true, window, cx);
                            });
                        })
                        .child(
                            crate::ui::icon(property_type_icon(sch.ty))
                                .size(px(12.))
                                .text_color(muted),
                        )
                        .child(sch.key.clone()),
                );
            }
            rows = rows.child(
                deferred(
                    anchored()
                        .position(pos)
                        .anchor(Anchor::TopLeft)
                        .snap_to_window_with_margin(SPACING.inline)
                        .child(popover_enter(
                            div().child(sug_card),
                            "fm-sug-anim",
                            PopoverDirection::Down,
                        )),
                )
                .with_priority(gpui_kit::base::POPUP_PRIORITY),
            );
        }
    } else {
        let new_row_state = inline_state.clone();
        rows = rows.child(
            div()
                .id(("fm-add-prop", block.as_u64() as usize))
                .px(px(4.))
                .py(px(2.))
                .rounded(RADIUS.chip)
                .flex()
                .items_center()
                .gap(px(5.))
                .cursor_pointer()
                .text_size(px(pill_px))
                .text_color(muted.opacity(0.65))
                .opacity(0.)
                .group_hover("fm-block", |s| s.opacity(0.85))
                .hover(move |s| s.bg(row_hover).text_color(text_color))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    new_row_state.update(cx, |s, cx| {
                        s.start(
                            InlineTarget::NewRowKey,
                            String::new(),
                            crate::i18n::markdown::FM_KEY_PLACEHOLDER.get(),
                            window,
                            cx,
                        );
                    });
                })
                .child(crate::ui::icon(IconName::Plus).size(px(pill_px)))
                .child(crate::i18n::markdown::FM_ADD_PROPERTY.get()),
        );
    }

    // Anchored Frontmatter Popover (TypeMenu / SelectPicker / DatePicker)
    if let (Some(pop), Some(pos)) = (active_popover, popover_anchor) {
        let anchors_out = anchors_ref;
        let trig_out = popover_trigger_key;
        let dismiss_state = inline_state.clone();

        let attach_out = move |card: gpui_kit::Stateful<gpui_kit::Div>| {
            let st = dismiss_state.clone();
            let a = anchors_out.clone();
            let tk = trig_out.clone();
            card.on_mouse_down_out(move |ev: &MouseDownEvent, _, cx| {
                if let Some(ref k) = tk
                    && let Some(b) = a.borrow().get(k)
                    && b.contains(&ev.position)
                {
                    return;
                }
                st.update(cx, |s, cx| s.close_popover(cx));
            })
        };

        let pop_card: AnyElement = match pop {
            FmPopover::TypeMenu(key_name) => {
                let entry_ref = entries.iter().find(|e| e.key == key_name);
                let schema_opt = project_schemas.iter().find(|s| s.key == key_name);
                let cur_ty = entry_ref.and_then(|e| resolve_entry_property_type(e, schema_opt));

                let mut card = attach_out(popover_card("fm-type-popover"))
                    .w(px(186.))
                    .p(SPACING.inset_compact)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight);

                for &target_ty in PropertyType::ALL {
                    let active = cur_ty == Some(target_ty);
                    let st = inline_state.clone();
                    let y = yaml.clone();
                    let k = key_name.clone();
                    let existing_sch = schema_opt.cloned();
                    let seed_val = entry_ref.map(|e| e.value.clone());
                    card = card.child(
                        div()
                            .id(("fm-ty-item", target_ty as usize))
                            .h(px(26.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(text_color)
                            .hover(move |s| s.bg(hover_bg))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                let next_yaml =
                                    convert_field_to_property_type_in_yaml(&y, &k, target_ty);
                                let mut next_schema = existing_sch
                                    .clone()
                                    .unwrap_or_else(|| PropertySchema::new(k.clone(), target_ty));
                                next_schema.ty = target_ty;
                                if matches!(target_ty, PropertyType::Select | PropertyType::MultiSelect)
                                    && let Some(ref val) = seed_val
                                {
                                    match val {
                                        FrontMatterValue::List(items) => {
                                            for it in items.iter() {
                                                next_schema.ensure_option(it);
                                            }
                                        }
                                        FrontMatterValue::Text(t) if !t.trim().is_empty() => {
                                            if target_ty == PropertyType::MultiSelect {
                                                for part in t.split(',') {
                                                    next_schema.ensure_option(part);
                                                }
                                            } else {
                                                next_schema.ensure_option(t);
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                st.update(cx, |s, cx| {
                                    s.upsert_schema(next_schema, cx);
                                    s.apply_yaml(next_yaml, cx);
                                    s.close_popover(cx);
                                });
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        crate::ui::icon(property_type_icon(target_ty))
                                            .size(px(13.))
                                            .text_color(muted),
                                    )
                                    .child(i18n_db::property_type_label(target_ty)),
                            )
                            .when(active, |d| {
                                d.child(
                                    crate::ui::icon(IconName::Check)
                                        .size(px(13.))
                                        .text_color(accent),
                                )
                            }),
                    );
                }

                let del_st = inline_state.clone();
                let del_y = yaml.clone();
                let del_k = key_name;
                card = card
                    .child(
                        div()
                            .h(px(1.))
                            .my(SPACING.inline_tight)
                            .bg(divider),
                    )
                    .child(
                        div()
                            .id("fm-ty-delete")
                            .h(px(26.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(danger)
                            .hover(move |s| s.bg(palette.danger_surface()))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                let next_yaml = remove_key_in_yaml(&del_y, &del_k);
                                del_st.update(cx, |s, cx| {
                                    s.apply_yaml(next_yaml, cx);
                                    s.close_popover(cx);
                                });
                            })
                            .child(crate::ui::icon(IconName::Trash).size(px(13.)).text_color(danger))
                            .child(crate::i18n::markdown::FM_DELETE_ROW.get()),
                    );

                card.into_any_element()
            }
            FmPopover::SelectPicker { key, multi } => {
                let current_values: Vec<String> = entries
                    .iter()
                    .find(|e| e.key == key)
                    .map(|e| match &e.value {
                        FrontMatterValue::List(items) => items.to_vec(),
                        FrontMatterValue::Text(t) if !t.trim().is_empty() => {
                            if multi {
                                t.split(',')
                                    .map(|s| s.trim().to_owned())
                                    .filter(|s| !s.is_empty())
                                    .collect()
                            } else {
                                vec![t.trim().to_owned()]
                            }
                        }
                        _ => Vec::new(),
                    })
                    .unwrap_or_default();

                let filter = picker_input_entity.read(cx).value().trim().to_owned();
                let filter_lower = filter.to_lowercase();
                let options = project_schemas
                    .iter()
                    .find(|s| s.key == key)
                    .map(|s| s.options.clone())
                    .unwrap_or_default();
                let exact_exists = !filter.is_empty()
                    && options
                        .iter()
                        .any(|o| o.value.eq_ignore_ascii_case(&filter));

                let list_scroll = window
                    .use_keyed_state(
                        (SharedString::from(format!("fm-select-scroll-{key}")), 5usize),
                        cx,
                        |_, _| ScrollHandle::new(),
                    )
                    .read(cx)
                    .clone();
                let mut inner_list = div()
                    .id("fm-select-list")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .track_scroll(&list_scroll)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .pr(px(10.));

                for (oix, opt) in options.iter().enumerate() {
                    if !filter_lower.is_empty()
                        && !opt.value.to_lowercase().contains(&filter_lower)
                    {
                        continue;
                    }
                    let selected = current_values
                        .iter()
                        .any(|v| v.eq_ignore_ascii_case(&opt.value));
                    let st = inline_state.clone();
                    let k = key.clone();
                    let val = opt.value.clone();
                    inner_list = inner_list.child(
                        div()
                            .id(("fm-sel-opt", oix))
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                st.update(cx, |s, cx| {
                                    s.pick_or_create_select_option(&k, &val, multi, window, cx);
                                });
                            })
                            .child(render_colored_pill(&opt.value, opt.color, None, dark, 12.0))
                            .when(selected, |d| {
                                d.child(
                                    crate::ui::icon(IconName::Check)
                                        .size(px(13.))
                                        .flex_shrink_0()
                                        .text_color(accent),
                                )
                            }),
                    );
                }

                let list = div()
                    .relative()
                    .child(inner_list)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(crate::ui::scrollbar_vertical_popover(&list_scroll)),
                    );
                let mut card = attach_out(popover_card("fm-select-popover"))
                    .w(px(248.))
                    .p(SPACING.inset_compact)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .child(DropdownSearchField::new(&picker_input_entity))
                    .child(list);

                if !filter.is_empty() && !exact_exists {
                    let st = inline_state.clone();
                    let k = key.clone();
                    let new_opt = filter.clone();
                    let picker = picker_input_entity.clone();
                    card = card.child(
                        div()
                            .id("fm-sel-create")
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(accent)
                            .hover(move |s| s.bg(hover_bg))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                st.update(cx, |s, cx| {
                                    s.pick_or_create_select_option(&k, &new_opt, multi, window, cx);
                                });
                                if multi {
                                    picker.update(cx, |i, cx| i.set_value(String::new(), window, cx));
                                }
                            })
                            .child(crate::ui::icon(IconName::Plus).size(px(13.)))
                            .child(format!("{} \"{filter}\"", i18n_db::BTN_CREATE.get())),
                    );
                }

                if !current_values.is_empty() {
                    let st = inline_state.clone();
                    let y = yaml.clone();
                    let k = key;
                    card = card.child(
                        Button::new("fm-sel-clear")
                            .ghost()
                            .compact()
                            .with_size(px(12.))
                            .label(i18n_db::BTN_CLEAR.get())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                let next_yaml = if multi {
                                    set_list_in_yaml(&y, &k, &[])
                                } else {
                                    set_text_value_in_yaml(&y, &k, "")
                                };
                                st.update(cx, |s, cx| {
                                    s.apply_yaml(next_yaml, cx);
                                    s.close_popover(cx);
                                });
                            }),
                    );
                }

                card.into_any_element()
            }
            FmPopover::DatePicker { key, year, month } => {
                let current_date_str = picker_input_entity.read(cx).value().trim().to_owned();
                let today = Local::now().date_naive();
                let first_of_month = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(today);
                let leading_blanks = first_of_month.weekday().num_days_from_monday() as usize;
                let days_in_month = days_in_ym(year, month);

                let mut grid = div().flex().flex_col().gap(SPACING.inline_tight);
                grid = grid.child(div().flex().children(
                    ["一", "二", "三", "四", "五", "六", "日"]
                        .into_iter()
                        .map(|w| {
                            div()
                                .w(px(30.))
                                .h(px(22.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.))
                                .text_color(muted)
                                .child(w)
                        }),
                ));

                let total_cells = leading_blanks + days_in_month as usize;
                for r in 0..total_cells.div_ceil(7) {
                    let mut week = div().flex();
                    for c in 0..7 {
                        let cell_idx = r * 7 + c;
                        if cell_idx < leading_blanks
                            || cell_idx >= leading_blanks + days_in_month as usize
                        {
                            week = week.child(div().w(px(30.)).h(px(26.)));
                            continue;
                        }
                        let day = (cell_idx - leading_blanks + 1) as u32;
                        let iso = format!("{year:04}-{month:02}-{day:02}");
                        let is_selected = current_date_str.starts_with(&iso);
                        let is_today =
                            today.year() == year && today.month() == month && today.day() == day;
                        let st = inline_state.clone();
                        let y = yaml.clone();
                        let k = key.clone();
                        week = week.child(
                            div()
                                .id(("fm-day", day as usize))
                                .w(px(30.))
                                .h(px(26.))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(12.))
                                .cursor_pointer()
                                .when(is_selected, |d| {
                                    d.bg(accent).text_color(gpui_kit::rgb(palette.on_accent))
                                })
                                .when(!is_selected && is_today, |d| {
                                    d.border_1().border_color(accent).text_color(accent)
                                })
                                .when(!is_selected && !is_today, |d| {
                                    d.text_color(text_color).hover(move |s| s.bg(hover_bg))
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    let next_yaml = set_text_value_in_yaml(&y, &k, &iso);
                                    st.update(cx, |s, cx| {
                                        s.apply_yaml(next_yaml, cx);
                                        s.close_popover(cx);
                                    });
                                })
                                .child(format!("{day}")),
                        );
                    }
                    grid = grid.child(week);
                }

                let (prev_y, prev_m) = if month == 1 { (year - 1, 12) } else { (year, month - 1) };
                let (next_y, next_m) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
                let prev_st = inline_state.clone();
                let next_st = inline_state.clone();
                let prev_k = key.clone();
                let next_k = key.clone();

                let today_st = inline_state.clone();
                let clear_st = inline_state.clone();
                let today_y = yaml.clone();
                let clear_y = yaml.clone();
                let today_k = key.clone();
                let clear_k = key;
                let today_iso = today.format("%Y-%m-%d").to_string();

                let card = attach_out(popover_card("fm-date-popover"))
                    .w(px(238.))
                    .p(SPACING.inset)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .child(Input::new(&picker_input_entity))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("fm-cal-prev")
                                    .ghost()
                                    .compact()
                                    .with_size(px(13.))
                                    .icon(crate::ui::icon(IconName::ChevronLeft).size(px(13.)))
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        prev_st.update(cx, |s, cx| {
                                            s.popover = Some(FmPopover::DatePicker {
                                                key: prev_k.clone(),
                                                year: prev_y,
                                                month: prev_m,
                                            });
                                            cx.notify();
                                        });
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_medium()
                                    .text_color(text_color)
                                    .child(format!("{year}-{month:02}")),
                            )
                            .child(
                                Button::new("fm-cal-next")
                                    .ghost()
                                    .compact()
                                    .with_size(px(13.))
                                    .icon(crate::ui::icon(IconName::ChevronRight).size(px(13.)))
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        next_st.update(cx, |s, cx| {
                                            s.popover = Some(FmPopover::DatePicker {
                                                key: next_k.clone(),
                                                year: next_y,
                                                month: next_m,
                                            });
                                            cx.notify();
                                        });
                                    }),
                            ),
                    )
                    .child(grid)
                    .child(
                        div()
                            .pt(SPACING.stack_tight)
                            .border_t_1()
                            .border_color(divider)
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("fm-date-today")
                                    .ghost()
                                    .compact()
                                    .with_size(px(12.))
                                    .label(i18n_db::BTN_TODAY.get())
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        let next_yaml =
                                            set_text_value_in_yaml(&today_y, &today_k, &today_iso);
                                        today_st.update(cx, |s, cx| {
                                            s.apply_yaml(next_yaml, cx);
                                            s.close_popover(cx);
                                        });
                                    }),
                            )
                            .child(
                                Button::new("fm-date-clear")
                                    .ghost()
                                    .compact()
                                    .with_size(px(12.))
                                    .label(i18n_db::BTN_CLEAR.get())
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        let next_yaml =
                                            set_text_value_in_yaml(&clear_y, &clear_k, "");
                                        clear_st.update(cx, |s, cx| {
                                            s.apply_yaml(next_yaml, cx);
                                            s.close_popover(cx);
                                        });
                                    }),
                            ),
                    );

                card.into_any_element()
            }
        };

        rows = rows.child(
            deferred(
                anchored()
                    .position(pos)
                    .anchor(Anchor::TopLeft)
                    .snap_to_window_with_margin(SPACING.inline)
                    .child(popover_enter(
                        div().child(pop_card),
                        ("fm-pop-anim", popover_seq),
                        PopoverDirection::Down,
                    )),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY),
        );
    }

    rows.into_any_element()
}

fn entry_as_scalar(value: &FrontMatterValue) -> String {
    match value {
        FrontMatterValue::Text(t) => t.clone(),
        FrontMatterValue::List(items) => items.join(", "),
        FrontMatterValue::Bool(b) => b.to_string(),
        FrontMatterValue::Raw(r) => r.trim().to_owned(),
    }
}

fn render_inline_text_input(
    input_entity: &gpui_kit::Entity<gpui_kit::component::input::InputState>,
    val_px: f32,
    text_color: gpui_kit::Rgba,
) -> gpui_kit::AnyElement {
    use gpui_kit::component::input::Input;
    use gpui_kit::{InteractiveElement, IntoElement, ParentElement, Styled, div, px};
    div()
        .flex_1()
        .min_w_0()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Input::new(input_entity)
                .appearance(false)
                .bordered(false)
                .px_0()
                .py_0()
                .h(px(val_px * 1.5))
                .text_size(px(val_px))
                .text_color(text_color),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_fm_list_value(
    block: markdown_editor::BlockId,
    ix: usize,
    key_name: String,
    is_tags_field: bool,
    items: &[String],
    schema_opt: Option<&PropertySchema>,
    is_adding_item: bool,
    yaml: SharedString,
    editor: gpui_kit::WeakEntity<markdown_editor::BlockEditorState>,
    inline_state: gpui_kit::Entity<FrontMatterInlineState>,
    input_entity: gpui_kit::Entity<gpui_kit::component::input::InputState>,
    picker_input_entity: gpui_kit::Entity<gpui_kit::component::input::InputState>,
    tag_colors: Option<&TagColorLookup>,
    pick_tags: TagPicker,
    palette: crate::theme::Palette,
    body_px: f32,
    pill_px: f32,
    cx: &gpui_kit::App,
) -> gpui_kit::AnyElement {
    use crate::database::cell_editor::pill_colors;
    use crate::i18n::database as i18n_db;
    use gpui_kit::assets::IconName;
    use gpui_kit::component::input::Input;
    use gpui_kit::{
        InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
    };

    let dark = palette.is_dark();
    let muted = gpui_kit::rgb(palette.muted);
    let text_color = gpui_kit::rgb(palette.text);
    let row_hover = gpui_kit::rgb(palette.text).opacity(if dark { 0.04 } else { 0.025 });
    let subtle_tint = gpui_kit::rgb(palette.text).opacity(if dark { 0.045 } else { 0.022 });

    let mut list_row = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(5.));

    for (item_ix, item) in items.iter().enumerate() {
        let (item_bg, item_fg) = if is_tags_field {
            if let Some((bg, fg)) = tag_colors.and_then(|lookup| lookup(item, cx)) {
                (
                    gpui_kit::rgb(bg).opacity(if dark { 0.22 } else { 0.72 }),
                    gpui_kit::rgb(if dark { bg } else { fg }),
                )
            } else {
                (subtle_tint, text_color.opacity(0.9))
            }
        } else if let Some(color) = schema_opt.and_then(|s| s.option_color(item)) {
            pill_colors(color, dark)
        } else {
            pill_colors((item_ix % 6) as u8, dark)
        };

        let remove_editor = editor.clone();
        let remove_yaml = yaml.clone();
        let remove_key = key_name.clone();
        let remove_items = items.to_vec();
        let pill_group = SharedString::from(format!("fm-pill-{ix}-{item_ix}"));

        list_row = list_row.child(
            div()
                .group(pill_group.clone())
                .relative()
                .h(px(pill_px * 1.75))
                .px(px(pill_px * 0.85))
                .rounded(if is_tags_field { px(999.) } else { RADIUS.chip })
                .bg(item_bg)
                .border_1()
                .border_color(item_fg.opacity(if dark { 0.2 } else { 0.12 }))
                .flex()
                .items_center()
                .gap(px(2.))
                .text_size(px(pill_px))
                .text_color(item_fg)
                .children(is_tags_field.then(|| {
                    div()
                        .text_color(item_fg.opacity(0.5))
                        .child("#")
                }))
                .child(item.clone())
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "fm-pill-rm-{}-{ix}-{item_ix}",
                            block.as_u64(),
                        )))
                        .absolute()
                        .right(px(2.))
                        .top(px((pill_px * 1.75 - pill_px * 1.2) * 0.5))
                        .size(px(pill_px * 1.2))
                        .rounded_full()
                        .bg(item_bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .opacity(0.)
                        .group_hover(pill_group, |s| s.opacity(0.95))
                        .hover(|s| s.opacity(1.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let mut remaining = remove_items.clone();
                            remaining.remove(item_ix);
                            let next_yaml = set_list_in_yaml(&remove_yaml, &remove_key, &remaining);
                            let _ = remove_editor.update(cx, |ed, cx| {
                                ed.replace_plain_block_text(block, next_yaml, cx);
                            });
                        })
                        .child(crate::ui::icon(IconName::Close).size(px(pill_px * 0.78))),
                ),
        );
    }

    if is_adding_item {
        list_row = list_row.child(
            div()
                .w(px(body_px * 6.5))
                .h(px(pill_px * 1.65))
                .px(px(4.))
                .flex()
                .items_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Input::new(&input_entity)
                        .appearance(false)
                        .bordered(false)
                        .px_0()
                        .py_0()
                        .h(px(pill_px * 1.45))
                        .text_size(px(pill_px))
                        .text_color(text_color),
                ),
        );
    } else {
        let add_state = inline_state.clone();
        let add_key = key_name.clone();
        let trigger_key = format!("fm-msel:{}:{}", block.as_u64(), key_name);
        let marker = inline_state.read(cx).anchor_marker(trigger_key.clone());
        let use_picker = !is_tags_field
            && (schema_opt.is_some() || !key_name.eq_ignore_ascii_case("aliases"));
        list_row = list_row.child(
            div()
                .id(("fm-list-add", (block.as_u64() as usize).wrapping_mul(17).wrapping_add(ix)))
                .relative()
                .size(px(pill_px * 1.6))
                .rounded(RADIUS.chip)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(muted.opacity(0.6))
                .opacity(if items.is_empty() { 0.8 } else { 0.0 })
                .group_hover("fm-block", |s| s.opacity(0.85))
                .hover(move |s| s.bg(row_hover).text_color(text_color))
                .child(marker)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    if is_tags_field {
                        pick_tags(window, cx);
                        return;
                    }
                    if use_picker {
                        picker_input_entity.update(cx, |i, cx| {
                            i.set_placeholder(i18n_db::PLACEHOLDER_OPTION_SEARCH.get(), window, cx);
                            i.set_value(String::new(), window, cx);
                            i.focus(window, cx);
                        });
                        add_state.update(cx, |s, cx| {
                            s.open_popover(
                                &trigger_key,
                                FmPopover::SelectPicker {
                                    key: add_key.clone(),
                                    multi: true,
                                },
                                cx,
                            );
                        });
                    } else {
                        add_state.update(cx, |s, cx| {
                            s.start(
                                InlineTarget::AddListItem(add_key.clone()),
                                String::new(),
                                crate::i18n::markdown::FM_ADD_ITEM_PLACEHOLDER.get(),
                                window,
                                cx,
                            );
                        });
                    }
                })
                .child(crate::ui::icon(IconName::Plus).size(px(pill_px * 0.9))),
        );
    }

    list_row.into_any_element()
}