//! Live document buffers and their editor/reader projections.

#[cfg(test)]
mod base_source_tests;
mod buffer;
mod canvas_links;
mod links;
#[cfg(test)]
mod relocation_tests;
mod save_batch;
mod view;

pub(super) use save_batch::SaveOpenBuffersError;

use self::buffer::{DocumentBuffer, SaveOutcome};
use super::{Save, Workspace, button, dialogs::{Dialog, DialogButtons}};
use crate::{
    files::{self, FileKind, ProjectFile},
    model::{AppSettings, Project},
};
use gpui_kit::{
    assets::IconName, base::StyledExt, component::{Sizable, button::{Button, ButtonVariants}},
    prelude::FluentBuilder, *,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap},
    io,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};
use crate::annotations::{self, AnnotationItem, Failure};
use crate::canvas::{CanvasEvent, CanvasPane};
use crate::database::DatabasePane;
use crate::drawio::{DrawioPane, DrawioPaneEvent};
use crate::markdown::{MarkdownEvent, MarkdownPane};
use crate::pdf::{PdfPane, PdfPaneEvent};
use crate::rag::SearchHit;
use crate::web_view::{HtmlPane, HtmlPaneEvent};
use crate::ui::{RADIUS, SPACING};
use gpui_kit::component::input::{
    BufferPoint, EditorState, InputEvent, RangeDecoration, RangeDecorationCollection, RangeDecorationStyle,
    RopeExt,
};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::mpsc;

#[derive(Debug)]
pub(super) enum BaseSourceError {
    Deleted,
    OpenDraft,
    DiskChanged,
    Io(io::Error),
}

fn overwrite_base_at(
    path: &Path,
    text: &str,
    buffer: Option<&mut DocumentBuffer>,
) -> Result<(), BaseSourceError> {
    let revision = if let Some(buffer) = &buffer {
        if buffer.is_dirty() {
            return Err(BaseSourceError::OpenDraft);
        }
        buffer.replacement_revision(None).ok_or(BaseSourceError::OpenDraft)?.to_owned()
    } else {
        files::read_document_at(path).map_err(BaseSourceError::Io)?.revision
    };
    let saved = files::save_document_at(path, text, &revision)
        .map_err(BaseSourceError::Io)?
        .map_err(|_| BaseSourceError::DiskChanged)?;
    if let Some(buffer) = buffer {
        buffer.apply_save(SaveOutcome::Saved(saved));
    }
    Ok(())
}

/// A prepared Markdown edit uses the current draft and the revision it was based on.
pub(super) struct MarkdownSnapshot {
    pub(super) text: String,
    target: MarkdownWriteTarget,
}

pub(super) struct MarkdownWriteTarget {
    open_key: Option<String>,
    revision: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum PaneRole {
    Tab,
    Reading,
}

/// A pane's role is independent of the path persisted in workspace sessions.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct PaneKey {
    path: String,
    role: PaneRole,
}

impl PaneKey {
    fn new(path: &str, role: PaneRole) -> Self {
        Self { path: path.to_owned(), role }
    }

    fn tab(path: &str) -> Self {
        Self::new(path, PaneRole::Tab)
    }

    fn reading(path: &str) -> Self {
        Self::new(path, PaneRole::Reading)
    }
}

struct OpenDocument {
    path: PathBuf,
    buffer: DocumentBuffer,
    editor: Entity<EditorState>,
    line_highlight: RangeDecorationCollection,
    line_highlight_timer: Task<()>,
    last_edit: Instant,
    subscription: Subscription,
}

impl OpenDocument {
    fn reload_editors(
        &self,
        reading_editor: Option<&(Entity<EditorState>, Subscription)>,
        window: &mut Window,
        cx: &mut App,
    ) {
        for editor in std::iter::once(&self.editor).chain(reading_editor.map(|(editor, _)| editor)) {
            editor.update(cx, |editor, cx| editor.set_value(self.buffer.text(), window, cx));
        }
    }
}

pub(super) struct PendingCanvasInsert {
    pub(super) preview: String,
    pub(super) anchor: crate::canvas::KnowledgeAnchor,
    pub(super) source_folder: Option<String>,
    pub(super) name_input: Entity<gpui_kit::component::input::InputState>,
    pub(super) _submit_sub: Subscription,
}

#[derive(Clone, Debug)]
pub(super) struct TabDragState {
    pub(super) path: String,
    pub(super) from_visible_idx: usize,
    pub(super) visible_tabs: Vec<String>,
    pub(super) start_x: f32,
    pub(super) current_x: f32,
    pub(super) follower: folio_ui::PointerFollower,
    pub(super) grab_offset_x: f32,
    pub(super) tab_width: f32,
    pub(super) tab_top: f32,
    pub(super) started_at: Option<Instant>,
    pub(super) active: bool,
    pub(super) outside: bool,
    pub(super) target_slot: usize,
}

#[derive(Clone, Debug)]
pub(super) struct TabDropSettle {
    pub(super) path: String,
    pub(super) release_x: f32,
    pub(super) fallback_target_x: f32,
    pub(super) previous_source_x: f32,
    pub(super) tab_top: f32,
    pub(super) tab_width: f32,
    pub(super) started_at: Instant,
}

pub(super) struct TabReorderMotion {
    pub(super) drag: Option<TabDragState>,
    pub(super) drop_settle: Option<TabDropSettle>,
    pub(super) anchors: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    pub(super) strip_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) ripple: RefCell<folio_ui::RippleField<String>>,
    pub(super) drop_indicator: RefCell<folio_ui::DropIndicatorMotion>,
    pub(super) suppress_click: Option<(String, Instant)>,
}

impl Default for TabReorderMotion {
    fn default() -> Self {
        Self {
            drag: None,
            drop_settle: None,
            anchors: Rc::new(RefCell::new(HashMap::new())),
            strip_bounds: Rc::new(Cell::new(Bounds::default())),
            ripple: RefCell::new(folio_ui::RippleField::new(folio_ui::RipplePreset::Custom(6.0))),
            drop_indicator: RefCell::new(folio_ui::DropIndicatorMotion::new()),
            suppress_click: None,
        }
    }
}

impl TabReorderMotion {
    pub(super) fn reset(&mut self) {
        self.drag = None;
        self.drop_settle = None;
        self.ripple.borrow_mut().reset();
        self.drop_indicator.borrow_mut().reset();
        self.suppress_click = None;
    }

    pub(super) fn take_suppressed_click(&mut self, path: &str) -> bool {
        let Some((suppressed_path, at)) = self.suppress_click.as_ref() else {
            return false;
        };
        if at.elapsed() > Duration::from_millis(250) {
            self.suppress_click = None;
            return false;
        }
        if suppressed_path == path {
            self.suppress_click = None;
            return true;
        }
        false
    }

    pub(super) fn clear_for_path(&mut self, path: &str) {
        let touches_drag = self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.path == path || drag.visible_tabs.iter().any(|tab| tab == path));
        let touches_settle = self
            .drop_settle
            .as_ref()
            .is_some_and(|settle| settle.path == path);
        if touches_drag || touches_settle {
            self.reset();
        }
        self.anchors.borrow_mut().remove(path);
    }
}

/// The open buffer is shared by all panes for the same document. Navigation
/// stores paths only, so workspace-session files remain independent of GPUI.
#[derive(Default)]
pub(super) struct Documents {
    open: BTreeMap<String, OpenDocument>,
    tabs: Vec<String>,
    recent_tabs: Vec<String>,
    active: String,
    tab_direction: f32,
    tab_anim_gen: u64,
    tab_reorder: TabReorderMotion,
    reading_panes: Vec<String>,
    reading_pane_initial_widths: BTreeMap<String, f32>,
    focused_markdown: Option<String>,
    focused_reading_editor: Option<String>,
    reading_editors: BTreeMap<String, (Entity<EditorState>, Subscription)>,
    markdown_panes: BTreeMap<PaneKey, Entity<MarkdownPane>>,
    canvas_panes: BTreeMap<PaneKey, Entity<CanvasPane>>,
    base_panes: BTreeMap<PaneKey, Entity<DatabasePane>>,
    pdf_panes: BTreeMap<PaneKey, Entity<PdfPane>>,
    html_panes: BTreeMap<PaneKey, Entity<HtmlPane>>,
    drawio_panes: BTreeMap<PaneKey, Entity<DrawioPane>>,
    image_panes: BTreeMap<PaneKey, Entity<crate::image::ImagePane>>,
    canvas_changed: BTreeSet<String>,
    base_changed: BTreeSet<String>,
    active_canvas_backlinks: Vec<crate::canvas::CanvasBacklink>,
    active_markdown_backlinks: Vec<crate::markdown::links::MarkdownBacklink>,
    pending_canvas_insert: Option<PendingCanvasInsert>,
    canvas_picker_open: bool,
    canvas_picker_presence: crate::ui::MotionPresence,
    source_version: u64,
    document_watch: DocumentWatch,
    canvas_links_indexed: bool,
}

impl Documents {
    fn viewer(&self, key: &PaneKey) -> Option<AnyView> {
        self.pdf_panes.get(key).map(|pane| pane.clone().into())
            .or_else(|| self.html_panes.get(key).map(|pane| pane.clone().into()))
            .or_else(|| self.drawio_panes.get(key).map(|pane| pane.clone().into()))
            .or_else(|| self.image_panes.get(key).map(|pane| pane.clone().into()))
    }

    pub(super) fn active(&self) -> &str {
        &self.active
    }

    pub(super) fn tabs(&self) -> &[String] {
        &self.tabs
    }

    pub(super) fn recent_tabs(&self, limit: usize) -> Vec<String> {
        let recent: BTreeSet<_> = self.recent_tabs.iter().take(limit).collect();
        let visible: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| recent.contains(tab))
            .cloned()
            .collect();
        if visible.is_empty() {
            self.tabs.iter().take(limit).cloned().collect()
        } else {
            visible
        }
    }

    fn touch_recent_tab(&mut self, path: &str) {
        self.recent_tabs.retain(|tab| tab != path);
        if self.tabs.iter().any(|tab| tab == path) {
            self.recent_tabs.insert(0, path.to_owned());
        }
    }

    pub(super) fn reorder_visible_tab(
        &mut self,
        from_path: &str,
        visible_tabs: &[String],
        target_slot: usize,
    ) -> bool {
        let Some(from_visible_idx) = visible_tabs.iter().position(|tab| tab == from_path) else {
            return false;
        };
        let target_slot = target_slot.min(visible_tabs.len());
        if target_slot == from_visible_idx || target_slot == from_visible_idx + 1 {
            return false;
        }
        let Some(from_tab_idx) = self.tabs.iter().position(|tab| tab == from_path) else {
            return false;
        };
        let insert_before_anchor = visible_tabs.get(target_slot).cloned();
        let insert_after_anchor = if insert_before_anchor.is_none() {
            visible_tabs
                .iter()
                .rev()
                .find(|tab| tab.as_str() != from_path)
                .cloned()
        } else {
            None
        };
        let moved = self.tabs.remove(from_tab_idx);
        let insert_idx = if let Some(anchor) = insert_before_anchor {
            self.tabs
                .iter()
                .position(|tab| tab == &anchor)
                .unwrap_or(self.tabs.len())
        } else if let Some(anchor) = insert_after_anchor {
            self.tabs
                .iter()
                .position(|tab| tab == &anchor)
                .map(|idx| idx + 1)
                .unwrap_or(self.tabs.len())
        } else {
            self.tabs.len()
        };
        self.tabs.insert(insert_idx, moved);
        true
    }

    pub(super) fn reading_panes(&self) -> &[String] {
        &self.reading_panes
    }

    pub(super) fn reading_pane_initial_width(&self, path: &str) -> Option<f32> {
        self.reading_pane_initial_widths.get(path).copied()
    }

    pub(super) fn focused_markdown(&self) -> Option<&str> {
        self.focused_markdown.as_deref()
    }

    pub(super) fn focused_reading_document(&self) -> Option<&str> {
        self.focused_markdown
            .as_deref()
            .or(self.focused_reading_editor.as_deref())
    }

    pub(super) fn clear_reading_focus(&mut self) {
        self.focused_markdown = None;
        self.focused_reading_editor = None;
    }

    fn clear_reading_focus_for(&mut self, path: &str) {
        if self.focused_markdown.as_deref() == Some(path) {
            self.focused_markdown = None;
        }
        if self.focused_reading_editor.as_deref() == Some(path) {
            self.focused_reading_editor = None;
        }
    }

    pub(super) fn clear_pending_canvas_insert(&mut self) {
        if self.pending_canvas_insert.is_some() {
            self.canvas_picker_open = false;
        }
    }

    fn open_buffers(&self) -> impl Iterator<Item = (&str, &DocumentBuffer)> {
        self.open.iter().map(|(path, doc)| (path.as_str(), &doc.buffer))
    }

    pub(super) fn has_unsaved_drafts(&self) -> bool {
        self.open_buffers().any(|(_, buffer)| buffer.is_dirty())
    }

    /// Query overlays include unsaved edits, but cannot resurrect removed documents.
    pub(super) fn live_drafts(&self) -> impl Iterator<Item = (&str, &str)> {
        self.open_buffers()
            .filter_map(|(path, buffer)| buffer.live_draft_text().map(|text| (path, text)))
    }

    /// Database rows use forward slashes, including for standalone absolute paths.
    pub(super) fn open_key_for_row(&self, row_path: &str) -> Option<&str> {
        self.open.keys().map(String::as_str).find(|key| key.replace('\\', "/") == row_path)
    }

    pub(super) fn has_base_panes(&self) -> bool {
        !self.base_panes.is_empty()
    }

    pub(super) fn apply_base_schema(&self, schema: &crate::database::model::PropertySchema, cx: &mut App) {
        for pane in self.base_panes.values() {
            pane.update(cx, |pane, cx| pane.apply_project_schema(schema, cx));
        }
    }

    pub(super) fn active_drawio(&self) -> Option<&Entity<DrawioPane>> {
        self.drawio_panes.get(&PaneKey::tab(&self.active))
    }

    pub(super) fn has_fast_poll_work(&self) -> bool {
        !self.canvas_changed.is_empty()
            || !self.base_changed.is_empty()
            || self.document_watch.changed_at.is_some()
            || !self.html_panes.is_empty()
            || !self.drawio_panes.is_empty()
            || self.open.values().any(|doc| {
                doc.buffer.is_dirty() && !doc.buffer.is_deleted() && doc.buffer.conflict().is_none()
            })
    }

    pub(super) fn has_active_webview(&self) -> bool {
        let active_key = PaneKey::tab(&self.active);
        if self.html_panes.contains_key(&active_key) || self.drawio_panes.contains_key(&active_key) {
            return true;
        }
        self.reading_panes.iter().any(|path| {
            let key = PaneKey::reading(path);
            self.html_panes.contains_key(&key) || self.drawio_panes.contains_key(&key)
        })
    }

    pub(super) fn is_document_deleted(&self, path: &str) -> bool {
        self.open_buffer(path).is_some_and(DocumentBuffer::is_deleted)
    }

    pub(super) fn open_buffer(&self, path: &str) -> Option<&DocumentBuffer> {
        self.open.get(path).map(|doc| &doc.buffer)
    }

    pub(super) fn canvas_pane(&self, path: &str) -> Option<&Entity<CanvasPane>> {
        self.canvas_panes
            .get(&PaneKey::tab(path))
            .or_else(|| self.canvas_panes.get(&PaneKey::reading(path)))
    }

    pub(super) fn path_for_full_path(&self, full: &Path) -> Option<String> {
        self.open
            .iter()
            .find(|(_, doc)| doc.path == full)
            .map(|(k, _)| k.clone())
    }

    pub(super) fn active_canvas(&self) -> Option<(String, &Entity<CanvasPane>)> {
        if let Some(pane) = self.canvas_panes.get(&PaneKey::tab(&self.active)) {
            return Some((self.active.clone(), pane));
        }
        self.reading_panes.iter().rev().find_map(|path| {
            self.canvas_panes
                .get(&PaneKey::reading(path))
                .map(|pane| (path.clone(), pane))
        })
    }

    pub(super) fn canvas_gesture_in_progress(&self, path: &str, cx: &App) -> bool {
        [PaneRole::Tab, PaneRole::Reading].into_iter().any(|role| {
            self.canvas_panes
                .get(&PaneKey::new(path, role))
                .is_some_and(|pane| pane.read(cx).is_editing())
        })
    }

    pub(super) fn active_markdown_search_open(&self, cx: &App) -> bool {
        self.markdown_panes.get(&PaneKey::tab(&self.active))
            .is_some_and(|pane| pane.read(cx).is_search_open())
    }

    pub(super) fn markdown_export_pane(&self, path: &str) -> &Entity<MarkdownPane> {
        self.markdown_panes.get(&PaneKey::reading(path))
            .unwrap_or_else(|| &self.markdown_panes[&PaneKey::tab(path)])
    }

    pub(super) fn set_backdrop_visible(&self, visible: bool, cx: &mut App) {
        for pane in self.markdown_panes.values() {
            pane.update(cx, |pane, cx| pane.set_backdrop_visible(visible, cx));
        }
    }

    pub(super) fn set_zen_mode(&self, zen: bool, cx: &mut App) {
        for pane in self.markdown_panes.values() {
            pane.update(cx, |pane, cx| pane.set_zen_mode(zen, cx));
        }
    }

    pub(super) fn notify_markdown_panes(&self, cx: &mut App) {
        for pane in self.markdown_panes.values() {
            pane.update(cx, |_, cx| cx.notify());
        }
    }

    pub(super) fn apply_editor_appearance(&self, previous: &AppSettings, settings: &AppSettings, window: &mut Window, cx: &mut App) {
        if previous.show_line_numbers != settings.show_line_numbers {
            for document in self.open.values() {
                document.editor.update(cx, |editor, cx| editor.set_line_number(settings.show_line_numbers, window, cx));
            }
            for (editor, _) in self.reading_editors.values() {
                editor.update(cx, |editor, cx| editor.set_line_number(settings.show_line_numbers, window, cx));
            }
        }
        if previous.show_line_numbers != settings.show_line_numbers || previous.line_width_limited != settings.line_width_limited
            || previous.markdown_line_height != settings.markdown_line_height
            || previous.editor_font != settings.editor_font || previous.editor_font_size != settings.editor_font_size
            || previous.markdown_font != settings.markdown_font || previous.markdown_font_size != settings.markdown_font_size
            || previous.interface_font != settings.interface_font
            || previous.inline_code_font != settings.inline_code_font || previous.block_code_font != settings.block_code_font
            || previous.inline_code_scale != settings.inline_code_scale || previous.block_code_scale != settings.block_code_scale
            // Open panes keep their code fills in the editor's style refinements.
            || previous.theme.palette.code_background != settings.theme.palette.code_background
            || previous.text_color_presets != settings.text_color_presets
        {
            for pane in self.markdown_panes.values() {
                pane.update(cx, |pane, cx| pane.apply_settings(settings, window, cx));
            }
        }
    }

    pub(super) fn refresh_locale(&self, window: &mut Window, cx: &mut App) {
        for pane in self.markdown_panes.values() {
            pane.update(cx, |pane, cx| pane.refresh_locale(window, cx));
        }
        for pane in self.pdf_panes.values() {
            pane.update(cx, |pane, cx| pane.refresh_locale(window, cx));
        }
        for pane in self.base_panes.values() {
            pane.update(cx, |pane, cx| pane.refresh_locale(window, cx));
        }
    }

    pub(super) fn poll_web_panes(&self, window: &mut Window, cx: &mut App) {
        for pane in self.html_panes.values() {
            pane.update(cx, |pane, cx| pane.poll(window, cx));
        }
        for pane in self.drawio_panes.values() {
            pane.update(cx, |pane, cx| pane.poll(window, cx));
        }
    }

    /// Native web surfaces must be hidden behind in-window overlays.
    pub(super) fn sync_pane_visibility(&self, zen: bool, trash_open: bool, modal_open: bool, window: &mut Window, cx: &mut App) {
        let visible = |key: &PaneKey| (!zen && key.role == PaneRole::Reading) || key.path == self.active;
        for (key, pane) in &self.markdown_panes {
            pane.update(cx, |pane, cx| pane.set_visible(!trash_open && visible(key), cx));
        }
        for (key, pane) in &self.image_panes {
            pane.update(cx, |pane, cx| pane.set_visible(!trash_open && visible(key), window, cx));
        }
        for (key, pane) in &self.pdf_panes {
            pane.update(cx, |pane, cx| pane.set_visible(!trash_open && visible(key), window, cx));
        }
        for (key, pane) in &self.html_panes {
            pane.update(cx, |pane, cx| pane.set_visible(!modal_open && visible(key), window, cx));
        }
        for (key, pane) in &self.drawio_panes {
            pane.update(cx, |pane, cx| pane.set_visible(!modal_open && visible(key), window, cx));
        }
    }

    pub(super) fn replace_watch(&mut self, watch: DocumentWatch) {
        self.document_watch = watch;
    }

    pub(super) fn restore_active_tab(&mut self, saved: &str) {
        if self.tabs.iter().any(|tab| tab == saved) {
            self.active = saved.to_owned();
            self.touch_recent_tab(saved);
        }
    }

    pub(super) fn select_last_tab_if_closed(&mut self) {
        if !self.tabs.contains(&self.active) {
            self.active = self.tabs.last().cloned().unwrap_or_default();
            let active = self.active.clone();
            self.touch_recent_tab(&active);
        }
    }

    fn tracked_paths(&self) -> impl Iterator<Item = &String> {
        self.tabs.iter().chain(&self.reading_panes).chain(self.open.keys())
    }

    pub(super) fn needs_save_before_removal(&self, path: &str) -> bool {
        self.open.get(path).is_some_and(|document| {
            document.buffer.is_dirty() || document.buffer.conflict().is_some()
        })
    }

    fn open_buffer_at(&self, path: &Path) -> Option<(&str, &DocumentBuffer)> {
        self.open.iter().find_map(|(key, document)| {
            (dunce::canonicalize(&document.path).ok().as_deref() == Some(path))
                .then_some((key.as_str(), &document.buffer))
        })
    }

    pub(super) fn source_version(&self) -> u64 {
        self.source_version
    }

    fn source_changed(&mut self, path: &str) {
        if files::is_canvas(path) {
            self.canvas_changed.insert(path.to_owned());
        } else if files::is_base(path) {
            self.base_changed.insert(path.to_owned());
        }
        self.source_version += 1;
    }
}

/// One watcher and its pending changes belong to the same workspace selection.
#[derive(Default)]
pub(super) struct DocumentWatch {
    transport: Option<(RecommendedWatcher, mpsc::Receiver<notify::Result<notify::Event>>)>,
    parents: BTreeSet<PathBuf>,
    changed_at: Option<Instant>,
    paths: BTreeSet<PathBuf>,
    tree: bool,
}

impl DocumentWatch {
    pub(super) fn new(root: Option<&Path>) -> io::Result<Self> {
        let (sender, receiver) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |event| {
            let _ = sender.send(event);
        }).map_err(io::Error::other)?;
        if let Some(root) = root {
            watcher.watch(root, RecursiveMode::Recursive).map_err(io::Error::other)?;
        }
        Ok(Self { transport: Some((watcher, receiver)), ..Self::default() })
    }

    fn invalidate_tree(&mut self) {
        self.paths.clear();
        self.tree = true;
    }
}

impl Workspace {
    /// Materialize any debounced visual Markdown edits for `path` into its shared `DocumentBuffer`.
    pub(in crate::workspace) fn flush_markdown_pane(&mut self, path: &str, cx: &mut Context<Self>) {
        // Paired panes publish synchronously. Only a lone pane can have a pending draft.
        let flushed = [PaneRole::Tab, PaneRole::Reading].into_iter().find_map(|role| {
            self.documents.markdown_panes.get(&PaneKey::new(path, role))
                .and_then(|pane| pane.update(cx, |pane, cx| pane.flush_pending_text(cx)))
        });
        if let Some(text) = flushed {
            self.edit_document(path, text, cx);
            cx.notify();
        }
    }

    /// Materialize all debounced visual Markdown edits across open panes.
    pub(in crate::workspace) fn flush_all_markdown_panes(&mut self, cx: &mut Context<Self>) {
        let drafts: Vec<_> = self
            .documents
            .markdown_panes
            .iter()
            .filter_map(|(key, pane)| {
                pane.update(cx, |pane, cx| pane.flush_pending_text(cx))
                    .map(|text| (key.path.clone(), text))
            })
            .collect();
        if !drafts.is_empty() {
            for (path, text) in drafts {
                self.edit_document(&path, text, cx);
            }
            cx.notify();
        }
    }

    /// Editable document panes and the plain editor submit to the shared draft.
    pub(super) fn edit_document(&mut self, path: &str, text: String, cx: &mut Context<Self>) {
        let document = self.documents.open.get_mut(path).expect("editor owns an open document");
        let properties_changed = files::is_markdown(path)
            && markdown_editor::split_frontmatter(document.buffer.text()).map(|header| header.yaml)
                != markdown_editor::split_frontmatter(&text).map(|header| header.yaml);
        if document.buffer.set_text(text) {
            document.last_edit = Instant::now();
            self.documents.source_changed(path);
        }
        if properties_changed {
            self.mark_database_dirty(cx);
        }
    }

    /// Draft writers without a window publish to both panes in the current GPUI
    /// effect cycle, before either editor can receive another input event.
    pub(super) fn edit_markdown_draft(&mut self, path: &str, text: String, cx: &mut Context<Self>) {
        self.edit_document(path, text, cx);
        let workspace = cx.weak_entity();
        let window = self.window_handle;
        let path = path.to_owned();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = workspace.update(cx, |app, cx| app.sync_markdown_panes(&path, window, cx));
            });
        });
    }

    pub(super) fn edit_canvas_document(&mut self, path: &str, text: String, cx: &mut Context<Self>) {
        self.edit_document(path, text, cx);
        self.documents.canvas_changed.remove(path);
        self.sync_canvas_panes(path, cx);
    }

    fn sync_canvas_panes(&self, path: &str, cx: &mut Context<Self>) {
        if let Some(document) = self.documents.open.get(path) {
            for role in [PaneRole::Tab, PaneRole::Reading] {
                if let Some(pane) = self.documents.canvas_panes.get(&PaneKey::new(path, role)) {
                    pane.update(cx, |pane, cx| pane.sync_text(document.buffer.text(), cx));
                }
            }
        }
    }

    pub(super) fn edit_base_document(&mut self, path: &str, text: String, cx: &mut Context<Self>) {
        self.edit_document(path, text, cx);
        self.documents.base_changed.remove(path);
        self.sync_base_panes(path, cx);
    }

    pub(super) fn publish_base_panes(&self, cx: &mut Context<Self>) {
        for pane in self.documents.base_panes.values() {
            self.publish_database_snapshot(pane, cx);
        }
    }

    pub(super) fn read_base_source(&self, path: &Path) -> Result<String, BaseSourceError> {
        if let Some((_, buffer)) = self.documents.open_buffer_at(path) {
            if buffer.is_deleted() {
                return Err(BaseSourceError::Deleted);
            }
            return Ok(buffer.text().to_owned());
        }
        files::read_document_at(path).map(|disk| disk.text).map_err(BaseSourceError::Io)
    }

    pub(super) fn overwrite_base_source(
        &mut self,
        path: &Path,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), BaseSourceError> {
        let key = self.documents.open_buffer_at(path).map(|(key, _)| key.to_owned());
        let buffer = key.as_ref().map(|key| &mut self.documents.open.get_mut(key).expect("opened .base document").buffer);
        overwrite_base_at(path, text, buffer)?;
        if let Some(key) = key {
            self.documents.source_changed(&key);
            self.documents.base_changed.remove(&key);
            self.sync_base_panes(&key, cx);
        }
        Ok(())
    }

    fn sync_base_panes(&self, path: &str, cx: &mut Context<Self>) {
        if let Some(document) = self.documents.open.get(path) {
            for role in [PaneRole::Tab, PaneRole::Reading] {
                if let Some(pane) = self.documents.base_panes.get(&PaneKey::new(path, role)) {
                    pane.update(cx, |pane, cx| pane.sync_json(document.buffer.text(), cx));
                }
            }
        }
    }

    pub(in crate::workspace) fn sync_markdown_panes(
        &self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(document) = self.documents.open.get(path) {
            for role in [PaneRole::Tab, PaneRole::Reading] {
                if let Some(pane) = self.documents.markdown_panes.get(&PaneKey::new(path, role)) {
                    pane.update(cx, |pane, cx| {
                        pane.sync(document.buffer.text(), None, window, cx);
                    });
                }
            }
        }
    }
}

impl Workspace {
    fn html_root_dir(&self, full: &Path) -> PathBuf {
        self.projects.directory()
            .map(Project::root_path)
            .unwrap_or_else(|| {
                full.parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."))
            })
    }

    fn add_html_pane(
        &mut self,
        key: PaneKey,
        file_path: PathBuf,
        root_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_reading = key.role == PaneRole::Reading;
        let pane = cx.new(|cx| HtmlPane::new(file_path, root_dir, is_reading, cx));
        let close_key = key.path.clone();
        cx.subscribe_in(
            &pane,
            window,
            move |app, pane, event: &HtmlPaneEvent, window, cx| match event {
                HtmlPaneEvent::Close => {
                    if app.documents.html_panes.get(&PaneKey::reading(&close_key)) == Some(pane) {
                        app.close_reading_pane(&close_key, window, cx);
                    } else {
                        app.close_tab(&close_key, window, cx);
                    }
                }
                HtmlPaneEvent::OpenExternal(url) => {
                    cx.open_url(url);
                }
            },
        )
        .detach();
        self.documents.html_panes.insert(key, pane);
    }

    fn release_html_pane(&mut self, key: &PaneKey, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.documents.html_panes.remove(key) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
    }

    pub(super) fn release_all_html_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (_, pane) in std::mem::take(&mut self.documents.html_panes) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
    }

    fn add_drawio_pane(
        &mut self,
        key: PaneKey,
        file_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_reading = key.role == PaneRole::Reading;
        let pane = cx.new(|cx| DrawioPane::new(file_path, is_reading, cx));
        let close_key = key.path.clone();
        cx.subscribe_in(
            &pane,
            window,
            move |app, pane, event: &DrawioPaneEvent, window, cx| match event {
                DrawioPaneEvent::Close => {
                    if app.documents.drawio_panes.get(&PaneKey::reading(&close_key)) == Some(pane) {
                        app.close_reading_pane(&close_key, window, cx);
                    } else {
                        app.close_tab(&close_key, window, cx);
                    }
                }
                DrawioPaneEvent::OpenExternal(url) => cx.open_url(url),
                DrawioPaneEvent::Notice(message) => app.report(message.clone(), cx),
                DrawioPaneEvent::Error(message) => app.report(message.clone(), cx),
                DrawioPaneEvent::ToolResult { request_id, result } => {
                    app.drawio_tool_result(request_id, result.clone(), cx)
                }
            },
        )
        .detach();
        self.documents.drawio_panes.insert(key, pane);
    }

    fn release_drawio_pane(&mut self, key: &PaneKey, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.documents.drawio_panes.remove(key) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
    }

    pub(super) fn release_all_drawio_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (_, pane) in std::mem::take(&mut self.documents.drawio_panes) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
    }

    fn release_pdf_pane(&mut self, key: &PaneKey, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.documents.pdf_panes.remove(key) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
    }

    pub(super) fn release_all_pdf_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (_, pane) in std::mem::take(&mut self.documents.pdf_panes) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
    }

    pub(super) fn new_pdf_pane(
        &self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PdfPane> {
        let pane = cx.new(|cx| PdfPane::new(path, self.math.clone(), window, cx));
        cx.subscribe_in(&pane, window, |app, _, event: &PdfPaneEvent, window, cx| match event {
            PdfPaneEvent::AskAi { path, text } => {
                let source = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "PDF".to_owned());
                app.open_ai_with_selection(source, Some(path.clone()), text.clone(), window, cx);
            }
            PdfPaneEvent::SendToCanvas {
                path,
                annotation_id,
                page_1based,
                quote,
                rects,
            } => {
                app.send_pdf_annotation_to_canvas(
                    path,
                    *annotation_id,
                    *page_1based,
                    quote.clone(),
                    rects,
                    window,
                    cx,
                );
            }
            PdfPaneEvent::OpenCanvasBacklink(link) => {
                app.open_canvas_backlink(link, window, cx);
            }
            PdfPaneEvent::MarksSaved { path, items } => {
                app.sync_document_annotations(path, items, cx);
                app.schedule_rag_sync();
            }
            PdfPaneEvent::SaveFailed(error) => app.report(error, cx),
        })
        .detach();
        pane
    }

    pub(super) fn document_path(&self, key: &str) -> PathBuf {
        self.projects.directory()
            .map(|project| project.root_path().join(key))
            .unwrap_or_else(|| PathBuf::from(key))
    }

    pub(super) fn ask_ai_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (path, role) = self.documents.focused_reading_document()
            .map(|path| (path, PaneRole::Reading))
            .unwrap_or((&self.documents.active, PaneRole::Tab));
        if path.is_empty() {
            return;
        }
        let full = self.document_path(path);
        let source = full
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| crate::i18n::workspace::SOURCE_LABEL.get().to_owned());
        let text = if let Some(md_pane) = self.documents.markdown_panes.get(&PaneKey::new(path, role)) {
            md_pane.read(cx).selected_text_for_ai(cx)
        } else {
            let editor = match role {
                PaneRole::Tab => self.documents.open.get(path).map(|document| &document.editor),
                PaneRole::Reading => self.documents.reading_editors.get(path).map(|(editor, _)| editor),
            };
            editor.map(|editor| editor.read(cx).selected_text().to_string()).unwrap_or_default()
        };
        self.open_ai_with_selection(source, Some(full), text, window, cx);
    }

    fn release_document_pane(&mut self, key: &PaneKey, window: &mut Window, cx: &mut Context<Self>) {
        self.release_pdf_pane(key, window, cx);
        self.release_html_pane(key, window, cx);
        self.release_drawio_pane(key, window, cx);
        if let Some(pane) = self.documents.image_panes.remove(key) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
        if let Some(pane) = self.documents.markdown_panes.remove(key) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
        self.documents.canvas_panes.remove(key);
        self.documents.base_panes.remove(key);
        if key.role == PaneRole::Reading {
            self.documents.reading_editors.remove(&key.path);
        }
    }

    /// The file tree calls this only after moving the file to trash succeeds.
    pub(super) fn detach_removed_document(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.documents.open.remove(path);
        for role in [PaneRole::Tab, PaneRole::Reading] {
            self.release_document_pane(&PaneKey::new(path, role), window, cx);
        }
        self.documents.reading_panes.retain(|pane| pane != path);
        self.documents.reading_pane_initial_widths.remove(path);
        self.documents.tabs.retain(|tab| tab != path);
        self.documents.recent_tabs.retain(|tab| tab != path);
        self.documents.tab_reorder.clear_for_path(path);
        self.documents.canvas_changed.remove(path);
        self.documents.base_changed.remove(path);
        self.documents.clear_reading_focus_for(path);
        if files::is_canvas(path) {
            self.refresh_active_canvas_backlinks();
            self.push_canvas_backlinks_to_open_panes(cx);
        }
        self.mark_database_dirty(cx);
    }

    pub(super) fn invalidate_document_tree(&mut self) {
        self.documents.document_watch.invalidate_tree();
    }

    pub(super) fn refresh_all_files(&mut self, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        // Manual refresh reconciles all drafts, regardless of watcher event filtering.
        self.documents.document_watch.invalidate_tree();
        self.documents.document_watch.changed_at = None;
        self.refresh_files(window, cx)
    }

    pub(super) fn clear_open_documents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_more_open = false;
        self.tab_selection.reset();
        self.documents.tab_reorder.reset();
        self.documents.tab_reorder.anchors.borrow_mut().clear();
        self.release_all_pdf_panes(window, cx);
        self.release_all_html_panes(window, cx);
        self.release_all_drawio_panes(window, cx);
        for (_, pane) in std::mem::take(&mut self.documents.image_panes) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
        self.documents.open.clear();
        self.documents.reading_editors.clear();
        self.documents.tabs.clear();
        self.documents.recent_tabs.clear();
        self.documents.active.clear();
        self.documents.reading_panes.clear();
        self.documents.reading_pane_initial_widths.clear();
        for (_, pane) in std::mem::take(&mut self.documents.markdown_panes) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
        self.documents.canvas_panes.clear();
        self.documents.base_panes.clear();
        self.documents.clear_reading_focus();
        self.documents.canvas_changed.clear();
        self.documents.base_changed.clear();
    }

    pub(super) fn prepare_standalone_file(&mut self, path: &Path) -> io::Result<ProjectFile> {
        let full = dunce::canonicalize(path)?;
        if !full.is_file() || !files::is_relevant(&full) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::i18n::workspace::ERR_SELECT_SUPPORTED_LOCAL_FILE.get(),
            ));
        }
        self.watch_standalone_parent(full.parent().expect("canonical file has a parent"))?;
        let key = full.to_string_lossy().into_owned();
        Ok(ProjectFile {
            kind: FileKind::for_open_path(&full),
            path: key,
        })
    }

    pub(super) fn watch_standalone_parent(&mut self, parent: &Path) -> io::Result<()> {
        if self.documents.document_watch.transport.is_none() {
            self.documents.document_watch = DocumentWatch::new(None)?;
        }
        if !self.documents.document_watch.parents.contains(parent) {
            self.documents.document_watch.transport
                .as_mut()
                .expect("independent files have a watcher")
                .0
                .watch(parent, RecursiveMode::NonRecursive)
                .map_err(io::Error::other)?;
            self.documents.document_watch.parents.insert(parent.to_owned());
        }
        Ok(())
    }

    pub(super) fn open_standalone_file(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let file = self.prepare_standalone_file(path)?;
        self.open_file(&file, window, cx)
    }

    fn resolve_dropped_files(
        &mut self,
        dragged: &crate::terminal::DraggedPaths,
        split_only: bool,
        cx: &mut Context<Self>,
    ) -> Vec<ProjectFile> {
        // A mixed selection contributes only supported files to the reading panes.
        let paths = dragged.0.iter().filter(|path| {
            !split_only || files::is_relevant(path)
        });
        if let Some(source_project) = dragged.1.as_deref() {
            let Some(project) = self.projects.directory() else {
                self.report(crate::i18n::workspace::ERR_SOURCE_PROJECT_CHANGED.get(), cx);
                return Vec::new();
            };
            if project.id != source_project {
                self.report(crate::i18n::workspace::ERR_SOURCE_PROJECT_CHANGED.get(), cx);
                return Vec::new();
            }
            let root = project.root_path();
            let mut resolved = Vec::new();
            for path in paths {
                // Tree drags construct paths by joining the same project root to the file key.
                let Ok(relative) = path.strip_prefix(&root) else {
                    self.report(crate::i18n::workspace::ERR_SOURCE_NOT_IN_PROJECT.get(), cx);
                    continue;
                };
                if !path.is_file() {
                    self.report(crate::i18n::workspace::err_file_not_found(path), cx);
                    continue;
                }
                resolved.push(ProjectFile {
                    kind: FileKind::for_open_path(path),
                    path: relative.to_string_lossy().replace('\\', "/"),
                });
            }
            return resolved;
        }
        let mut resolved = Vec::new();
        for path in paths {
            match self.prepare_standalone_file(path) {
                Ok(file) => resolved.push(file),
                Err(error) => self.report(error, cx),
            }
        }
        resolved
    }

    pub(super) fn drop_files_to_main_tab(
        &mut self,
        dragged: &crate::terminal::DraggedPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files = self.resolve_dropped_files(dragged, false, cx);
        for file in &files {
            if let Err(error) = self.open_file(file, window, cx) {
                self.report(error, cx);
            }
        }
    }

    pub(super) fn drop_files_to_split_pane(
        &mut self,
        dragged: &crate::terminal::DraggedPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.zen_mode {
            self.drop_files_to_main_tab(dragged, window, cx);
            return;
        }
        let files = self.resolve_dropped_files(dragged, true, cx);
        for file in &files {
            self.open_reading_pane(file, window, cx);
        }
    }

    fn subscribe_editor(
        &mut self,
        path: String,
        role: PaneRole,
        editor: &Entity<EditorState>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(editor, window, move |app, state, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Focus => {
                    app.documents.focused_markdown = None;
                    app.documents.focused_reading_editor = (role == PaneRole::Reading).then(|| path.clone());
                }
                InputEvent::Change => {
                    let text = state.read(cx).text();
                    if text == app.documents.open[&path].buffer.text() {
                        return;
                    }
                    app.edit_document(&path, text.to_string(), cx);
                    let document = &app.documents.open[&path];
                    let peer = match role {
                        PaneRole::Tab => app.documents.reading_editors.get(&path).map(|(editor, _)| editor),
                        PaneRole::Reading => Some(&document.editor),
                    };
                    // Publish to the peer before the next input event. set_value is silent.
                    if let Some(peer) = peer {
                        peer.update(cx, |editor, cx| editor.set_value(document.buffer.text(), window, cx));
                    }
                    cx.notify();
                }
                _ => {}
            }
        })
    }
    pub(super) fn open_file(
        &mut self,
        file: &ProjectFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        self.open_file_with_focus(file, true, window, cx)
    }

    pub(super) fn open_file_with_focus(
        &mut self,
        file: &ProjectFile,
        focus_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        self.tree.cancel_pending_selection(cx);
        self.trash.dismiss();
        self.graph.dismiss();
        self.database.dismiss();
        self.documents.clear_reading_focus();
        let tab = PaneKey::tab(&file.path);
        self.mount_document_pane(&tab, window, cx)?;
        if !self.documents.tabs.contains(&file.path) {
            self.documents.tabs.push(file.path.clone());
        }
        self.documents.active = file.path.clone();
        self.documents.touch_recent_tab(&file.path);
        self.sync_graph_active_document(&file.path, cx);
        if self.projects.directory().is_none() {
            self.mark_graph_dirty(cx);
            self.mark_database_dirty(cx);
        }
        self.refresh_active_backlinks(cx);
        if focus_editor {
            if let Some(pane) = self.documents.markdown_panes.get(&tab) {
                pane.update(cx, |pane, cx| pane.focus(window, cx));
            } else if let Some(pane) = self.documents.canvas_panes.get(&tab) {
                pane.update(cx, |pane, cx| pane.focus(window, cx));
            } else if let Some(pane) = self.documents.base_panes.get(&tab) {
                pane.update(cx, |pane, cx| pane.focus(window, cx));
            } else if let Some(document) = self.documents.open.get(&file.path) {
                document.editor.update(cx, |editor, cx| editor.focus(window, cx));
            }
        }
        if let Err(error) = self.remember_session() {
            self.report(error, cx);
        }
        cx.notify();
        Ok(())
    }

    pub(in crate::workspace) fn open_kb_location(
        &mut self,
        rel_path: &str,
        page_1based: Option<usize>,
        hit: Option<&SearchHit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(canonical_root) = self.canonical_project_root() else {
            return;
        };
        let clean = rel_path.strip_suffix("#annotations").unwrap_or(rel_path);
        let abs = canonical_root.join(clean.replace('/', "\\"));
        let Ok(resolved) = dunce::canonicalize(&abs) else {
            self.report(crate::i18n::workspace::err_file_not_found(&abs), cx);
            return;
        };
        if !resolved.is_file() || !files::is_relevant(&resolved) {
            self.report(crate::i18n::workspace::err_unsupported_open(&resolved), cx);
            return;
        }
        let Ok(relative) = resolved.strip_prefix(&canonical_root) else {
            return;
        };
        if self.right_panel.is_maximized() {
            self.right_panel.restore_size();
        }
        let key_path = relative.to_string_lossy().replace('\\', "/");
        let file = ProjectFile {
            kind: FileKind::for_open_path(&resolved),
            path: key_path.clone(),
        };
        if let Err(error) = self.open_file(&file, window, cx) {
            self.report(error, cx);
            return;
        }
        let pane_key = PaneKey::tab(&key_path);
        if let Some(page) = page_1based
            && let Some(pdf) = self.documents.pdf_panes.get(&pane_key).cloned()
        {
            pdf.update(cx, |pane, cx| pane.jump_to_page(page, cx));
        } else if let Some(hit) = hit {
            if let Some(md) = self.documents.markdown_panes.get(&pane_key) {
                md.update(cx, |pane, cx| pane.jump_to_kb_hit(hit, window, cx));
            } else if let Some(line) = hit.line_start {
                self.jump_to_document_hit(&key_path, line, hit, window, cx);
            }
        }
        cx.notify();
    }

    fn jump_to_document_hit(
        &mut self,
        path: &str,
        line_1based: usize,
        hit: &SearchHit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(document) = self.documents.open.get_mut(path) else {
            return;
        };
        let line0 = line_1based.saturating_sub(1);
        let mut highlight_range = None;
        document.editor.update(cx, |editor, cx| {
            let text = editor.value().to_string();
            highlight_range = hit.source_keyword(&text)
                .or_else(|| files::line_byte_range(&text, line0));
            let Some(range) = &highlight_range else {
                return;
            };
            let point = editor.text().offset_to_point(range.start);
            editor.set_cursor_position(editor.text().offset_to_position(range.start), window, cx);
            if let Some(line_height) = editor.line_height() {
                let row = editor
                    .display_map()
                    .buffer_pos_to_display_pos(BufferPoint::new(point.row, point.column))
                    .row;
                let mut offset = editor.scroll_offset();
                offset.y = editor.input_bounds().size.height * 0.25 - line_height * row;
                editor.set_scroll_offset(offset, cx);
            }
        });
        if let Some(range) = highlight_range {
            document.line_highlight.set(
                vec![RangeDecoration::new(range)
                    .with_style(RangeDecorationStyle::Fill)
                    .with_color(gpui_kit::base::Theme::global(cx).tokens.colors.selection)],
                cx,
            );
            let key = path.to_owned();
            document.line_highlight_timer = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1400))
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if let Some(doc) = app.documents.open.get(&key) {
                        doc.line_highlight.clear(cx);
                    }
                });
            });
        }
    }

    fn mount_viewer_pane(
        &mut self,
        key: &PaneKey,
        kind: FileKind,
        full: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            FileKind::Pdf if !self.documents.pdf_panes.contains_key(key) => {
                let pane = self.new_pdf_pane(full, window, cx);
                let links = self.canvas_backlinks_for_source(&key.path, cx);
                pane.update(cx, |pane, cx| pane.set_canvas_backlinks(links, cx));
                self.documents.pdf_panes.insert(key.clone(), pane);
            }
            FileKind::Html if !self.documents.html_panes.contains_key(key) => {
                let root = self.html_root_dir(&full);
                self.add_html_pane(key.clone(), full, root, window, cx);
            }
            FileKind::Drawio if !self.documents.drawio_panes.contains_key(key) => {
                self.add_drawio_pane(key.clone(), full, window, cx);
            }
            FileKind::Image if !self.documents.image_panes.contains_key(key) => {
                self.documents.image_panes.insert(
                    key.clone(), cx.new(|cx| crate::image::ImagePane::new(full, cx)),
                );
            }
            _ => {}
        }
    }

    fn mount_document_pane(
        &mut self,
        key: &PaneKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let path = &key.path;
        self.flush_markdown_pane(path, cx);
        let full = self.document_path(path);
        let kind = FileKind::for_open_path(Path::new(path));
        if !kind.is_text() {
            self.mount_viewer_pane(key, kind, full, window, cx);
            return Ok(());
        }
        if !self.documents.open.contains_key(path) {
            let disk = if self.projects.directory().is_some() {
                files::read_document(
                    &self.projects.directory().expect("project was checked").root_path(),
                    path,
                )?
            } else {
                files::read_document_at(&full)?
            };
            if self.projects.directory().is_none() {
                self.sync_markdown_links_from_text(path, &disk.text, cx);
            }
            if kind == FileKind::Markdown {
                self.sync_tags_from_markdown_text(path, &disk.text, cx);
            }
            let language = files::editor_language(Path::new(path), kind);
            let editor = cx.new(|cx| {
                EditorState::new(window, cx)
                    .language(language)
                    .line_number(self.settings.show_line_numbers)
                    .searchable(true)
                    .context_menu(false)
                    .default_value(
                        if kind != FileKind::Text {
                            String::new()
                        } else {
                            disk.text.clone()
                        },
                    )
            });
            let line_highlight = editor.update(cx, |editor, cx| {
                editor.create_range_decorations_collection(Vec::new(), cx)
            });
            let subscription = self.subscribe_editor(path.clone(), PaneRole::Tab, &editor, window, cx);
            self.documents.open.insert(
                path.clone(),
                OpenDocument {
                    path: full.clone(),
                    buffer: DocumentBuffer::from_disk(disk),
                    editor,
                    line_highlight,
                    line_highlight_timer: Task::ready(()),
                    last_edit: Instant::now(),
                    subscription,
                },
            );
        }
        if kind == FileKind::Markdown
            && !self.documents.markdown_panes.contains_key(key)
        {
            self.add_markdown_pane(path, key.role == PaneRole::Reading, window, cx);
        }
        if kind == FileKind::Canvas && !self.documents.canvas_panes.contains_key(key) {
            self.add_canvas_pane(path, key.role == PaneRole::Reading, window, cx);
        }
        if kind == FileKind::Base && !self.documents.base_panes.contains_key(key) {
            self.add_base_pane(path, key.role == PaneRole::Reading, window, cx);
        }
        if kind == FileKind::Text
            && key.role == PaneRole::Reading
            && !self.documents.reading_editors.contains_key(path)
        {
            let text = self.documents.open[path].buffer.text().to_owned();
            let language = files::editor_language(Path::new(path), kind);
            let editor = cx.new(|cx| {
                EditorState::new(window, cx)
                    .language(language)
                    .line_number(self.settings.show_line_numbers)
                    .searchable(true)
                    .context_menu(false)
                    .default_value(text)
            });
            let subscription = self.subscribe_editor(path.clone(), PaneRole::Reading, &editor, window, cx);
            self.documents
                .reading_editors
                .insert(path.clone(), (editor, subscription));
        }
        Ok(())
    }

    fn add_canvas_pane(
        &mut self,
        path: &str,
        reading: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.documents.open[path].buffer.text().to_owned();
        let full = self.documents.open[path].path.clone();
        let math = self.math.clone();
        let pane = cx.new(|cx| CanvasPane::new(&text, full, math, window, cx));
        cx.subscribe_in(&pane, window, move |app, pane, event: &CanvasEvent, window, cx| {
            let full = pane.read(cx).file_path().to_path_buf();
            let Some(file) = app
                .documents
                .open
                .iter()
                .find(|(_, doc)| doc.path == full)
                .map(|(k, _)| k.clone())
            else {
                return;
            };
            match event {
                CanvasEvent::Change(next_text) => {
                    if pane.read(cx).is_current_draft(next_text) {
                        app.edit_canvas_document(&file, next_text.clone(), cx);
                    }
                }
                CanvasEvent::Focus => {
                    app.documents.clear_reading_focus();
                }
                CanvasEvent::FilesChanged => {
                    if let Err(error) = app.refresh_files(window, cx) {
                        app.report(error, cx);
                    }
                }
                CanvasEvent::Notice(message) => {
                    app.report(message.clone(), cx);
                }
                CanvasEvent::JumpToAnchor {
                    anchor,
                    fallback_file,
                    fallback_subpath,
                } => {
                    app.jump_from_canvas_anchor(
                        &full,
                        anchor.as_ref(),
                        fallback_file.as_deref(),
                        fallback_subpath.as_deref(),
                        window,
                        cx,
                    );
                }
                CanvasEvent::DropExcerpt { drag, world_pos } => {
                    let mut anchor = drag.anchor.clone();
                    let rel_path = if let Some(root) = app.canonical_project_root()
                        && let Ok(canon_src) = dunce::canonicalize(&drag.source_full_path)
                        && let Ok(rel) = canon_src.strip_prefix(&root)
                    {
                        rel.to_string_lossy().replace('\\', "/")
                    } else {
                        drag.source_full_path.to_string_lossy().replace('\\', "/")
                    };
                    anchor.set_target_path(rel_path);
                    let note = if anchor.excerpt_text().is_some() {
                        String::new()
                    } else {
                        drag.preview.clone()
                    };
                    pane.update(cx, |pane, cx| {
                        pane.add_anchor_node(note, anchor, Some(*world_pos), cx);
                    });
                    let canvas_name = full
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| file.clone());
                    app.report(crate::i18n::canvas::toast_added_to_canvas(&canvas_name), cx);
                }
            }
            cx.notify();
        })
        .detach();
        self.documents.canvas_panes.insert(
            PaneKey::new(path, if reading { PaneRole::Reading } else { PaneRole::Tab }),
            pane,
        );
        let saved_text = self.documents.open[path].buffer.saved().text.clone();
        self.sync_canvas_index_from_text(path, &saved_text, cx);
    }

    fn add_base_pane(
        &mut self,
        path: &str,
        reading: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.documents.open[path].buffer.text().to_owned();
        let full = self.documents.open[path].path.clone();
        let pane = cx.new(|cx| DatabasePane::new_file(&text, full, window, cx));
        self.subscribe_base_pane(&pane, window, cx);
        self.ensure_project_property_schemas_loaded(cx);
        self.publish_database_snapshot(&pane, cx);
        self.documents.base_panes.insert(
            PaneKey::new(path, if reading { PaneRole::Reading } else { PaneRole::Tab }),
            pane,
        );
        self.schedule_database_refresh(cx);
    }

    fn add_markdown_pane(
        &mut self,
        path: &str,
        reading: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Restored and newly opened tabs and reading panes all typeset the mounted document here.
        self.ensure_project_property_schemas_loaded(cx);
        let text = self.documents.open[path].buffer.text().to_owned();
        let full = self.documents.open[path].path.clone();
        let project_root = self.projects.directory().map(Project::root_path);
        let settings = self.settings.clone();
        let math = self.math.clone();
        let workspace = cx.weak_entity();
        let tag_workspace = cx.weak_entity();
        let schema_list_ws = cx.weak_entity();
        let schema_upsert_ws = cx.weak_entity();
        let pane = cx.new(|cx| {
            MarkdownPane::new(text, full, settings, math, reading, window, cx)
                .with_project_files(project_root, Box::new(move |cx| {
                    // Completion uses the same file listing as the sidebar.
                    workspace.upgrade().map_or(&[], |app| app.read(cx).tree.files())
                }))
                .with_tag_colors(std::sync::Arc::new(move |tag_name, cx| {
                    let app = tag_workspace.upgrade()?;
                    let key = crate::tags::name_key(tag_name);
                    let tags = &app.read(cx).tags.snapshot().tags;
                    // Store snapshots order tags by the same normalized name key.
                    let index = tags
                        .binary_search_by(|tag| crate::tags::name_key(&tag.name).cmp(&key))
                        .ok()?;
                    let (_, bg, fg) = crate::ui::TAG_COLORS
                        .get(tags[index].color as usize)
                        .copied()
                        .unwrap_or(crate::ui::TAG_COLORS[0]);
                    Some((bg, fg))
                }))
                .with_property_schemas(crate::markdown::frontmatter::PropertySchemaBridge {
                    list: std::sync::Arc::new(move |cx| {
                        schema_list_ws
                            .upgrade()
                            .map(|app| app.read(cx).project_property_schemas())
                            .unwrap_or_default()
                    }),
                    upsert: std::sync::Arc::new(move |schema, cx| {
                        let ws = schema_upsert_ws.clone();
                        cx.defer(move |cx| {
                            let _ = ws.update(cx, |app, cx| {
                                app.upsert_project_property_schema(schema, cx);
                            });
                        });
                    }),
                })
        });
        if self.has_visible_background() {
            pane.update(cx, |pane, cx| pane.set_backdrop_visible(true, cx));
        }
        if self.zen_mode {
            pane.update(cx, |pane, cx| pane.set_zen_mode(true, cx));
        }
        cx.subscribe_in(&pane, window, move |app, pane, event: &MarkdownEvent, window, cx| {
            // Resolve identity from the live pane; a rename keeps this subscription alive.
            let full = pane.read(cx).path().to_path_buf();
            let file = app.documents.open.iter().find(|(_, doc)| doc.path == full)
                .expect("Markdown pane owns open document").0.clone();
            let peer_role = if reading { PaneRole::Tab } else { PaneRole::Reading };
            match event {
                MarkdownEvent::RenameTitle { title, focus_editor } => {
                    let name = format!("{title}.md");
                    if title.is_empty() {
                        app.report(crate::i18n::workspace::ERR_EMPTY_TITLE.get(), cx);
                    } else if let Err(error) = app.rename_document(&file, &name, window, cx) {
                        app.report(error, cx);
                    } else if *focus_editor {
                        pane.update(cx, |pane, cx| pane.focus(window, cx));
                    }
                }
                MarkdownEvent::VisualDirty => {
                    if let Some(peer) = app.documents.markdown_panes.get(&PaneKey::new(&file, peer_role)).cloned() {
                        // Flush before a second editor can edit a stale copy.
                        if let Some(text) = pane.update(cx, |pane, cx| pane.flush_pending_text(cx)) {
                            app.edit_document(&file, text, cx);
                            peer.update(cx, |pane, cx| pane.sync(app.documents.open[&file].buffer.text(), None, window, cx));
                        }
                    } else {
                        let document = app.documents.open.get_mut(&file).expect("Markdown pane owns open document");
                        let was_dirty = document.buffer.is_dirty();
                        document.buffer.mark_dirty_pending();
                        document.last_edit = Instant::now();
                        if was_dirty {
                            return;
                        }
                    }
                }
                MarkdownEvent::Change(text) => {
                    app.edit_document(&file, text.clone(), cx);
                    if let Some(peer) = app.documents.markdown_panes.get(&PaneKey::new(&file, peer_role)) {
                        peer.update(cx, |pane, cx| pane.sync(text, None, window, cx));
                    }
                }
                MarkdownEvent::PickTags => {
                    app.pick_markdown_tags(file, window, cx);
                }
                MarkdownEvent::DeleteAnnotation(id) => {
                    let result = dunce::canonicalize(&full).map_err(Failure::from)
                        .and_then(|path| app.delete_document_annotation(&path, *id, window, cx));
                    if let Err(error) = result {
                        app.report(error.0["error"]["message"].as_str().expect("annotation error message"), cx);
                    }
                }
                MarkdownEvent::SetAnnotationPinned { id, pinned } => {
                    let result = (|| -> Result<(), Failure> {
                        let mut items = annotations::try_load_annotations(&full)?;
                        let item = items.iter_mut().find(|item| item.id == *id).ok_or_else(|| {
                            Failure::new("annotation_not_found", crate::i18n::tags::ERR_ANN_ID_NOT_FOUND.get())
                        })?;
                        item.pinned = *pinned;
                        annotations::save_annotations(&full, &items)?;
                        app.sync_document_annotations(&full, &items, cx);
                        Ok(())
                    })();
                    if let Err(error) = result {
                        app.report(error.0["error"]["message"].as_str().expect("annotation error message"), cx);
                    }
                }
                MarkdownEvent::Focus => {
                    app.documents.focused_reading_editor = None;
                    app.documents.focused_markdown = reading.then(|| file.clone());
                }
                MarkdownEvent::Zoom(size) => {
                    let mut settings = app.settings.clone();
                    settings.markdown_font_size = *size;
                    app.apply_settings(settings, window, cx);
                }
                MarkdownEvent::OpenLink(url) => {
                    app.open_markdown_link(&full, url, window, cx);
                }
                MarkdownEvent::AskAi(text) => {
                    let source = full
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| file.clone());
                    app.open_ai_with_selection(source, Some(full.clone()), text.clone(), window, cx);
                }
                MarkdownEvent::SendToCanvas {
                    quote,
                    occurrence,
                    heading_path,
                    line_hint,
                } => {
                    app.send_markdown_selection_to_canvas(
                        &file,
                        quote.clone(),
                        *occurrence,
                        heading_path.clone(),
                        *line_hint,
                        window,
                        cx,
                    );
                }
                MarkdownEvent::OpenCanvasBacklink(link) => {
                    app.open_canvas_backlink(link, window, cx);
                }
                MarkdownEvent::FilesChanged => {
                    if let Err(error) = app.refresh_files(window, cx) {
                        app.report(error, cx);
                    }
                }
                MarkdownEvent::UpdateTextColorPresets(presets) => {
                    let mut settings = app.settings.clone();
                    settings.text_color_presets.clone_from(presets);
                    app.apply_settings(settings, window, cx);
                }
                MarkdownEvent::OpenMermaidLightbox { tree, image } => {
                    app.open_svg_lightbox(tree.clone(), image.clone(), window, cx);
                }
                MarkdownEvent::OpenImageLightbox { doc_dir, uri } => {
                    app.open_image_lightbox(doc_dir.clone(), uri.clone(), window, cx);
                }
                MarkdownEvent::OpenTableLightbox { markdown } => {
                    app.open_table_lightbox(markdown.clone(), window, cx);
                }
            }
            cx.notify();
        })
        .detach();
        let links = self.canvas_backlinks_for_source(path, cx);
        pane.update(cx, |pane, cx| pane.set_canvas_backlinks(links, cx));
        self.documents.markdown_panes.insert(
            PaneKey::new(path, if reading { PaneRole::Reading } else { PaneRole::Tab }),
            pane,
        );
    }
    pub(super) fn save_file(
        &mut self,
        path: &str,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) -> io::Result<bool> {
        self.flush_markdown_pane(path, cx);
        let root = self.projects.directory().map(Project::root_path);
        let document = self.documents.open
            .get_mut(path)
            .expect("save only opened text files");
        if document.buffer.is_deleted() {
            return Err(io::Error::other(
                crate::i18n::workspace::ERR_FILE_DELETED_RESTORE_FIRST.get(),
            ));
        }
        if document.buffer.conflict().is_some() && !overwrite {
            return Ok(false);
        }
        let revision = if overwrite {
            &document
                .buffer
                .conflict()
                .expect("overwrite needs conflict")
                .revision
        } else {
            &document.buffer.saved().revision
        };
        let result = if let Some(root) = root {
            files::save_document(&root, path, document.buffer.text(), revision)?
        } else {
            files::save_document_at(&document.path, document.buffer.text(), revision)?
        };
        match result {
            Ok(saved) => {
                let saved_text = saved.text.clone();
                document.buffer.apply_save(SaveOutcome::Saved(saved));
                self.sync_canvas_index_from_text(path, &saved_text, cx);
                if files::is_markdown(path) {
                    self.sync_markdown_links_from_text(path, &saved_text, cx);
                    self.sync_tags_from_markdown_text(path, &saved_text, cx);
                    self.refresh_active_markdown_backlinks(cx);
                    self.mark_database_dirty(cx);
                }
                self.schedule_rag_sync();
                cx.notify();
                Ok(true)
            }
            Err(disk) => {
                document.buffer.apply_save(SaveOutcome::Conflict(disk));
                // A split-only document shows the conflict in its own pane.
                if self.documents.tabs.iter().any(|tab| tab == path) {
                    self.documents.active = path.to_owned();
                    self.sync_graph_active_document(path, cx);
                    self.refresh_active_backlinks(cx);
                }
                cx.notify();
                Ok(false)
            }
        }
    }

    pub(super) fn read_workspace_document(&self, path: &str) -> io::Result<files::DiskDocument> {
        if let Some(root) = self.projects.directory().map(Project::root_path) {
            files::read_document(&root, path)
        } else {
            files::read_document_at(Path::new(path))
        }
    }

    pub(super) fn save_workspace_document(
        &self,
        path: &str,
        text: &str,
        expected_revision: &str,
    ) -> io::Result<Result<files::DiskDocument, files::DiskDocument>> {
        if let Some(root) = self.projects.directory().map(Project::root_path) {
            files::save_document(&root, path, text, expected_revision)
        } else {
            files::save_document_at(Path::new(path), text, expected_revision)
        }
    }

    pub(super) fn save_open_buffers(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), SaveOpenBuffersError> {
        self.save_document_batch(save_batch::Policy::Preflight, cx)
    }

    fn save_document_batch(
        &mut self,
        policy: save_batch::Policy,
        cx: &mut Context<Self>,
    ) -> Result<(), SaveOpenBuffersError> {
        self.flush_all_markdown_panes(cx);
        save_batch::prepare(self.documents.open_buffers(), policy)?
            .save_with(|path| self.save_file(path, false, cx))
    }

    /// Resolve a canonical file to its current open buffer after publishing pending edits.
    fn flushed_buffer_at(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Option<(String, &DocumentBuffer)> {
        let (key, _) = self.documents.open_buffer_at(path)?;
        let key = key.to_owned();
        self.flush_markdown_pane(&key, cx);
        self.documents.open_buffer(&key).map(|buffer| (key, buffer))
    }

    pub(super) fn markdown_snapshot(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Result<MarkdownSnapshot, Failure> {
        let (text, open_key, revision) = if let Some((key, buffer)) = self.flushed_buffer_at(path, cx) {
            let revision = buffer.replacement_revision(None).ok_or_else(|| {
                Failure::new("document_conflict", crate::i18n::tags::ERR_ANN_DOC_CONFLICT.get())
            })?;
            (buffer.text().to_owned(), Some(key), revision.to_owned())
        } else {
            let disk = files::read_document_at(path)?;
            (disk.text, None, disk.revision)
        };
        Ok(MarkdownSnapshot { text, target: MarkdownWriteTarget { open_key, revision } })
    }

    /// Recheck an edit prepared off-thread against the draft that is now open.
    pub(super) fn revalidate_markdown_snapshot(
        &mut self,
        path: &Path,
        snapshot: &MarkdownSnapshot,
        cx: &mut Context<Self>,
    ) -> Result<MarkdownWriteTarget, Failure> {
        if let Some((key, buffer)) = self.flushed_buffer_at(path, cx) {
            let revision = buffer.replacement_revision(Some(&snapshot.text)).ok_or_else(|| {
                Failure::new("document_changed", crate::i18n::tags::ERR_ANN_DOC_CHANGED.get())
            })?;
            Ok(MarkdownWriteTarget { open_key: Some(key), revision: revision.to_owned() })
        } else {
            Ok(MarkdownWriteTarget { open_key: None, revision: snapshot.target.revision.clone() })
        }
    }

    /// Publish a prepared Markdown replacement only after the disk revision matches.
    /// Update both editable views immediately without changing tabs or keyboard focus.
    pub(super) fn save_markdown_snapshot(
        &mut self,
        path: &Path,
        target: MarkdownWriteTarget,
        text: &str,
        removed_annotation: Option<&AnnotationItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<bool> {
        let open_key = target.open_key.as_deref();
        let outcome = match files::save_document_at(path, text, &target.revision)? {
            Ok(saved) => SaveOutcome::Saved(saved),
            Err(disk) => SaveOutcome::Conflict(disk),
        };
        let saved = matches!(&outcome, SaveOutcome::Saved(_));
        if let Some(key) = open_key {
            let document = self.documents.open.get_mut(key).expect("opened document");
            if !document.buffer.apply_save(outcome) {
                return Ok(false);
            }
            self.documents.source_changed(key);
        } else if !saved {
            return Ok(false);
        }
        for pane in self.documents.markdown_panes.values() {
            if dunce::canonicalize(pane.read(cx).path()).ok().as_deref() == Some(path) {
                pane.update(cx, |pane, cx| pane.sync(text, removed_annotation, window, cx));
            }
        }
        if let Some(key) = open_key {
            self.sync_markdown_links_from_text(key, text, cx);
        } else if let Some(canon_root) = self.canonical_project_root()
            && let Ok(rel) = path.strip_prefix(&canon_root)
        {
            let rel_key = rel.to_string_lossy().replace('\\', "/");
            self.sync_markdown_links_from_text(&rel_key, text, cx);
        }
        self.refresh_active_markdown_backlinks(cx);
        self.schedule_rag_sync();
        Ok(true)
    }

    /// Commit deletion from the UI or AI using the current shared buffer and sidecar.
    pub(super) fn delete_document_annotation(
        &mut self,
        path: &Path,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), Failure> {
        let mut items = annotations::try_load_annotations(path)?;
        let pdf = files::is_pdf(path);
        let item = if pdf {
            annotations::delete_pdf_note(&mut items, id)?;
            None
        } else {
            let index = items.iter().position(|item| item.id == id).ok_or_else(|| {
                Failure::new("annotation_not_found", crate::i18n::tags::ERR_ANN_ID_NOT_FOUND.get())
            })?;
            Some(items.remove(index))
        };
        let mut markdown_saved = false;
        if let Some(item) = item
            && files::is_markdown(&path.to_string_lossy())
        {
            let snapshot = self.markdown_snapshot(path, cx)?;
            let extensions = crate::markdown::extensions::markdown_extensions(
                &self.math, crate::math::MathDisplaySize::Markdown, cx,
            );
            // Save the inline mark removal before deleting its anchor from the sidecar.
            if let Some(text) = annotations::remove_markdown_highlight(&snapshot.text, &item, extensions)? {
                if !self.save_markdown_snapshot(path, snapshot.target, &text, Some(&item), window, cx)? {
                    return Err(Failure::new("document_changed", crate::i18n::tags::ERR_ANN_DISK_CHANGED.get()));
                }
                markdown_saved = true;
            }
        }
        annotations::save_annotations(path, &items).map_err(|error| {
            let prefix = if markdown_saved {
                cx.notify();
                crate::i18n::tags::ERR_ANN_REMOVE_HIGHLIGHT_ONLY.get()
            } else {
                crate::i18n::tags::ERR_ANN_SAVE_RECORD.get()
            };
            Failure::new("save_failed", format!("{prefix}: {error}"))
        })?;
        self.sync_document_annotations(path, &items, cx);
        self.schedule_rag_sync();
        cx.notify();
        Ok(())
    }

    /// Refresh every open projection after the annotation sidecar has been saved.
    pub(super) fn sync_document_annotations(
        &self,
        path: &Path,
        items: &[AnnotationItem],
        cx: &mut Context<Self>,
    ) {
        let canonical_path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let matches = |pane_path: &Path| {
            pane_path == path || dunce::canonicalize(pane_path).ok().as_ref() == Some(&canonical_path)
        };
        for pane in self.documents.markdown_panes.values() {
            if matches(pane.read(cx).path()) {
                pane.update(cx, |pane, cx| pane.sync_annotations(items, cx));
            }
        }
        for pane in self.documents.pdf_panes.values().chain(self.build.preview()) {
            if matches(pane.read(cx).path()) {
                pane.update(cx, |pane, cx| pane.sync_annotations(items, cx));
            }
        }
    }

    pub(super) fn save_active(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        let path = self.documents.focused_reading_document()
            .map(str::to_owned)
            .unwrap_or_else(|| self.documents.active.clone());
        if self.documents.open.contains_key(&path) {
            if let Err(error) = self.save_file(&path, false, cx) {
                self.report(error, cx);
            }
        } else if let Some(pane) = self.documents.drawio_panes.get(&PaneKey::tab(&path)).cloned() {
            pane.update(cx, |pane, cx| pane.save(cx));
        }
    }
    pub(super) fn save_all(&mut self, cx: &mut Context<Self>) -> bool {
        match self.save_document_batch(save_batch::Policy::InOrder, cx) {
            Ok(()) => true,
            Err(SaveOpenBuffersError::Failed { error, .. }) => {
                self.report(error, cx);
                false
            }
            Err(SaveOpenBuffersError::Blocked(_) | SaveOpenBuffersError::Conflict(_)) => false,
        }
    }
    pub(super) fn focus_document_tab(&self, path: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(pane) = self.documents.markdown_panes.get(&PaneKey::tab(path)) {
            pane.update(cx, |pane, cx| pane.focus(window, cx));
        } else if let Some(pane) = self.documents.canvas_panes.get(&PaneKey::tab(path)) {
            pane.update(cx, |pane, cx| pane.focus(window, cx));
        } else if let Some(pane) = self.documents.base_panes.get(&PaneKey::tab(path)) {
            pane.update(cx, |pane, cx| pane.focus(window, cx));
        } else if let Some(document) = self.documents.open.get(path) {
            document.editor.update(cx, |editor, cx| editor.focus(window, cx));
        } else {
            return false;
        }
        true
    }

    fn record_tab_switch(&mut self, next: &str) {
        if self.documents.active == next {
            return;
        }
        let old = self.documents.tabs.iter().position(|p| p == &self.documents.active);
        let new = self.documents.tabs.iter().position(|p| p == next);
        self.documents.tab_direction = match (old, new) {
            (Some(old), Some(new)) if new < old => -1.0,
            _ => 1.0,
        };
        self.documents.tab_anim_gen = self.documents.tab_anim_gen.wrapping_add(1);
    }

    pub(super) fn select_tab_from_tree(&mut self, path: &str, focus_editor: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.graph.dismiss();
        self.database.dismiss();
        self.record_tab_switch(path);
        self.documents.active = path.to_owned();
        self.documents.touch_recent_tab(path);
        self.sync_graph_active_document(path, cx);
        self.refresh_active_backlinks(cx);
        if focus_editor {
            self.focus_document_tab(path, window, cx);
        } else {
            self.tree.focus(window, cx);
        }
        if let Err(error) = self.remember_session() {
            self.report(error, cx);
        }
        cx.notify();
    }

    pub(super) fn activate_tab(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.tree.cancel_pending_selection(cx);
        if self.documents.active == path
            && !self.graph.is_open()
            && !self.database.is_open()
        {
            self.trash.dismiss();
            return;
        }
        self.trash.dismiss();
        self.graph.dismiss();
        self.database.dismiss();
        self.documents.clear_reading_focus();
        self.record_tab_switch(path);
        self.documents.active = path.to_owned();
        self.documents.touch_recent_tab(path);
        self.sync_graph_active_document(path, cx);
        self.refresh_active_backlinks(cx);
        self.focus_document_tab(path, window, cx);
        if let Err(error) = self.remember_session() {
            self.report(error, cx);
        }
        cx.notify();
    }

    /// When the main editor tab bar is empty, promote the first split pane into the main editor.
    pub(super) fn promote_first_reading_pane_if_tabs_empty(
        &mut self,
        focus_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.documents.tabs.is_empty() || self.documents.reading_panes.is_empty() {
            return false;
        }
        let path = self.documents.reading_panes[0].clone();
        let reading = PaneKey::reading(&path);
        let tab = PaneKey::tab(&path);
        // Move live viewers with their navigation and pending WebView saves.
        if let Some(pane) = self.documents.drawio_panes.remove(&reading) {
            pane.update(cx, |pane, cx| pane.promote_to_tab(cx));
            self.documents.drawio_panes.insert(tab, pane);
        } else if let Some(pane) = self.documents.html_panes.remove(&reading) {
            pane.update(cx, |pane, cx| pane.promote_to_tab(cx));
            self.documents.html_panes.insert(tab, pane);
        } else if let Some(pane) = self.documents.pdf_panes.remove(&reading) {
            self.documents.pdf_panes.insert(tab, pane);
        } else if let Some(pane) = self.documents.image_panes.remove(&reading) {
            self.documents.image_panes.insert(tab, pane);
        } else if let Err(error) = self.mount_document_pane(
            &tab,
            window,
            cx,
        ) {
            self.report(error, cx);
            return false;
        }
        self.documents.reading_panes.remove(0);
        self.documents.reading_pane_initial_widths.remove(&path);
        self.release_document_pane(&reading, window, cx);
        self.documents.clear_reading_focus_for(&path);
        self.documents.tabs.push(path.clone());
        self.documents.active = path.clone();
        self.documents.touch_recent_tab(&path);
        self.sync_graph_active_document(&path, cx);
        self.refresh_active_backlinks(cx);
        if focus_editor {
            self.focus_document_tab(&path, window, cx);
        }
        true
    }

    pub(super) fn close_tab(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.tree.cancel_pending_selection(cx);
        self.close_document_pane(path, PaneRole::Tab, window, cx);
    }

    fn close_document_pane(
        &mut self,
        path: &str,
        role: PaneRole,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_markdown_pane(path, cx);
        let other_panes = match role {
            PaneRole::Tab => &self.documents.reading_panes,
            PaneRole::Reading => &self.documents.tabs,
        };
        let has_other_pane = other_panes.iter().any(|pane| pane == path);
        // Keep the pane in place until the last view's draft has been resolved.
        if !has_other_pane
            && (self.documents.open
                .get(path)
                .is_some_and(|document| document.buffer.is_dirty())
                || self.dialogs.has_response(Dialog::CloseTab))
        {
            let retry_path = path.to_owned();
            match self.ask(
                Dialog::CloseTab,
                crate::i18n::workspace::dialog_close_unsaved_title(path),
                String::new(),
                DialogButtons::SaveDiscardCancel,
                cx,
                move |app, window, cx| app.close_document_pane(&retry_path, role, window, cx),
            ) {
                Some(rfd::MessageDialogResult::Yes) => match self.save_file(path, false, cx) {
                    Ok(true) => {}
                    Ok(false) => return,
                    Err(error) => {
                        self.report(error, cx);
                        return;
                    }
                },
                Some(rfd::MessageDialogResult::No) => {}
                _ => return,
            }
        }
        match role {
            PaneRole::Tab => {
                self.documents.tabs.retain(|tab| tab != path);
                self.documents.recent_tabs.retain(|tab| tab != path);
                self.documents.tab_reorder.clear_for_path(path);
            }
            PaneRole::Reading => {
                self.documents.reading_panes.retain(|pane| pane != path);
                self.documents.reading_pane_initial_widths.remove(path);
                self.documents.clear_reading_focus_for(path);
            }
        }
        self.release_document_pane(&PaneKey::new(path, role), window, cx);
        if !has_other_pane {
            if self.projects.directory().is_none()
                || (files::is_markdown(path) && self.documents.needs_save_before_removal(path))
            {
                self.mark_database_dirty(cx);
            }
            self.documents.open.remove(path);
        }
        if role == PaneRole::Tab && self.documents.active == path {
            self.documents.active = self.documents.tabs.last().cloned().unwrap_or_default();
            let active = self.documents.active.clone();
            self.documents.touch_recent_tab(&active);
            self.sync_graph_active_document(&active, cx);
            if !self.graph.is_open() && !self.database.is_open() && !self.documents.active.is_empty() {
                self.focus_document_tab(&active, window, cx);
            }
        }
        if role == PaneRole::Tab && self.projects.directory().is_none() {
            self.mark_graph_dirty(cx);
        }
        if self.graph.is_open() || self.database.is_open() || !self.promote_first_reading_pane_if_tabs_empty(true, window, cx) {
            self.refresh_active_backlinks(cx);
        }
        if let Err(error) = self.remember_session() {
            self.report(error, cx);
        }
        cx.notify();
    }
    pub(super) fn reload_disk(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let disk = if let Some(project) = self.projects.directory() {
            files::read_document(&project.root_path(), path)
        } else {
            files::read_document_at(&self.documents.open[path].path)
        };
        match disk {
            Ok(disk) => {
                let document = self.documents.open
                    .get_mut(path)
                    .expect("reload only open documents");
                document.buffer.replace_from_disk(disk);
                if !files::is_markdown(path) && !files::is_canvas(path) {
                    document.reload_editors(self.documents.reading_editors.get(path), window, cx);
                }
                self.documents.source_changed(path);
                self.sync_markdown_panes(path, window, cx);
                cx.notify();
            }
            Err(error) => self.report(error, cx),
        }
    }
    pub(super) fn refresh_files(&mut self, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        let root = self.projects.directory().map(Project::root_path);
        let previous: BTreeSet<_> = self.tree.files().iter().map(|file| file.path.clone()).collect();
        let refresh_tree = self.documents.document_watch.paths.is_empty() || self.documents.document_watch.tree;
        if let Some(root) = &root {
            if refresh_tree {
                self.tree.reload_watched_listing(root)?;
            }
        }
        if refresh_tree || self.documents.document_watch.paths.iter().any(|path| {
            let key = root.as_ref().and_then(|root| path.strip_prefix(root).ok())
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            self.tags.snapshot().assigned.contains_key(&key)
        }) {
            self.refresh_tags(cx);
        }
        let changed = std::mem::take(&mut self.documents.document_watch.paths);
        let mut changed_link_sources: BTreeSet<_> = changed.iter()
            .filter(|path| files::is_markdown(&path.to_string_lossy()) || files::is_canvas(&path.to_string_lossy()))
            .map(|path| {
                if let Some(root) = &root {
                    path.strip_prefix(root)
                        .expect("watch paths are scoped to the current project")
                        .to_string_lossy()
                        .replace('\\', "/")
                } else {
                    // Standalone buffers and tag bindings use the native absolute key.
                    path.to_string_lossy().into_owned()
                }
            })
            .collect();
        if refresh_tree && root.is_some() {
            // Folder notifications may omit their individual files.
            let current: BTreeSet<_> = self.tree.files().iter().map(|file| &file.path).collect();
            let previous: BTreeSet<_> = previous.iter().collect();
            changed_link_sources.extend(
                current.symmetric_difference(&previous).copied()
                    .filter(|path| files::is_canvas(path) || files::is_markdown(path))
                    .cloned(),
            );
            if current != previous {
                self.mark_graph_dirty(cx);
            }
        }
        let mut refresh_markdown_backlinks = false;
        let mut indexed_open_documents = BTreeMap::new();
        for key in changed_link_sources {
            let is_markdown = files::is_markdown(&key);
            let disk = if let Some(root) = &root {
                files::read_document(root, &key)
            } else {
                files::read_document_at(Path::new(&key))
            };
            match &disk {
                Ok(disk) if self.documents.open_buffer(&key).is_none_or(|buffer| buffer.saved().revision != disk.revision) => {
                    if is_markdown {
                        self.sync_markdown_links_from_text(&key, &disk.text, cx);
                        self.sync_tags_from_markdown_text(&key, &disk.text, cx);
                        refresh_markdown_backlinks = true;
                    } else {
                        self.sync_canvas_index_from_text(&key, &disk.text, cx);
                    }
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    if is_markdown {
                        self.remove_markdown_links_index(&key, cx);
                        refresh_markdown_backlinks = true;
                    } else {
                        self.remove_canvas_index(&key, cx);
                    }
                }
                Err(error) if !is_markdown && error.kind() == io::ErrorKind::InvalidData => {
                    self.remove_canvas_index(&key, cx);
                    self.report(error, cx);
                }
                Err(error) => self.report(error, cx),
            }
            // Refresh the editor from the same disk snapshot used by the backlink index.
            if self.documents.open.contains_key(&key) {
                indexed_open_documents.insert(key, disk);
            }
        }
        if refresh_markdown_backlinks {
            self.refresh_active_markdown_backlinks(cx);
        }
        if refresh_tree {
            self.reconcile_rag_on_tree_change(&previous);
        }
        if refresh_tree || !changed.is_empty() {
            self.schedule_rag_sync();
            self.mark_database_dirty(cx);
        }
        self.documents.document_watch.tree = false;
        let mut updated_sources = Vec::new();
        let open_paths: Vec<_> = self.documents.open.keys().cloned().collect();
        for path in open_paths {
            let document = &self.documents.open[&path];
            let disk = match indexed_open_documents.remove(&path) {
                Some(disk) => disk,
                // Folder notifications can omit files. Those identified by their change in the
                // tree have already been read above.
                None if !changed.is_empty() && !changed.contains(&document.path) => continue,
                None if let Some(root) = &root => files::read_document(root, &path),
                None => files::read_document_at(&document.path),
            };
            let disk = match disk {
                Ok(disk) => Some(disk),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            if files::is_markdown(&path) {
                self.flush_markdown_pane(&path, cx);
            }
            let document = self.documents.open.get_mut(&path).expect("open document was just selected");
            if document.buffer.observe_disk(disk) {
                if !files::is_markdown(&path) && !files::is_canvas(&path) && !files::is_base(&path) {
                    document.reload_editors(self.documents.reading_editors.get(&path), window, cx);
                }
                updated_sources.push(path);
            }
        }
        for path in updated_sources {
            self.documents.source_changed(&path);
            if files::is_markdown(&path) {
                self.sync_markdown_panes(&path, window, cx);
            }
        }
        let pdf_keys: Vec<_> = self.documents.pdf_panes
            .keys()
            .filter(|key| {
                let file = &key.path;
                let path = root
                    .as_ref()
                    .map(|root| root.join(file))
                    .unwrap_or_else(|| PathBuf::from(file));
                changed.contains(&path)
            })
            .cloned()
            .collect();
        for key in pdf_keys {
            let file = &key.path;
            let full = root
                .as_ref()
                .map(|root| root.join(file))
                .unwrap_or_else(|| PathBuf::from(file));
            self.release_pdf_pane(&key, window, cx);
            self.documents.pdf_panes
                .insert(key, self.new_pdf_pane(full, window, cx));
        }
        if !changed.is_empty() {
            for pane in self.documents.html_panes.values() {
                let file_path = pane.read(cx).file_path().to_path_buf();
                if changed.contains(&file_path) {
                    pane.update(cx, |pane, cx| pane.reload(window, cx));
                }
            }
            for pane in self.documents.drawio_panes.values() {
                let file_path = pane.read(cx).file_path().to_path_buf();
                if changed.contains(&file_path) {
                    pane.update(cx, |pane, cx| pane.reload_if_external(cx));
                }
            }
            for pane in self.documents.image_panes.values() {
                let file_path = pane.read(cx).file_path().to_path_buf();
                if changed.contains(&file_path) {
                    pane.update(cx, |pane, cx| pane.reload(cx));
                }
            }
        }
        cx.notify();
        Ok(())
    }

    pub(super) fn poll_documents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for path in std::mem::take(&mut self.documents.canvas_changed) {
            self.sync_canvas_panes(&path, cx);
        }
        for path in std::mem::take(&mut self.documents.base_changed) {
            self.sync_base_panes(&path, cx);
        }
        let events: Vec<_> = self.documents.document_watch.transport
            .iter()
            .flat_map(|(_, receiver)| receiver.try_iter())
            .collect();
        for event in events {
            match event {
                Ok(event) if !matches!(event.kind, notify::EventKind::Access(_)) => {
                    let directory_event = matches!(
                        event.kind,
                        notify::EventKind::Create(notify::event::CreateKind::Folder)
                            | notify::EventKind::Remove(notify::event::RemoveKind::Folder)
                    );
                    let tree = matches!(
                        event.kind,
                        notify::EventKind::Create(_)
                            | notify::EventKind::Remove(_)
                            | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
                    );
                    let root = self.projects.directory().map(Project::root_path);
                    let paths: Vec<_> = event
                        .paths
                        .into_iter()
                        .filter(|path| {
                            if let Some(root) = &root {
                                path.strip_prefix(root).is_ok_and(|relative| {
                                    !relative.components().any(|part| {
                                        files::EXCLUDED_DIRECTORIES
                                            .iter()
                                            .any(|name| part.as_os_str() == *name)
                                    })
                                    && (directory_event || files::is_relevant(path)
                                        || self.documents.open.values().any(|document| document.path == *path)
                                        || path.is_dir()
                                        || (tree && self.tree.folders().iter().any(|folder| root.join(folder) == *path)))
                                })
                            } else {
                                (tree && files::is_relevant(path) && path.parent().is_some_and(|parent| self.documents.document_watch.parents.contains(parent)))
                                    || self.documents.open
                                        .values()
                                        .any(|document| document.path == *path)
                                        || self.documents.pdf_panes.keys().any(|key| {
                                            Path::new(&key.path) == path
                                        })
                                        || self.documents.html_panes.values().any(|pane| {
                                            pane.read(cx).file_path() == *path
                                        })
                                        || self.documents.drawio_panes.values().any(|pane| {
                                            pane.read(cx).file_path() == *path
                                        })
                                        || self.documents.image_panes.values().any(|pane| {
                                            pane.read(cx).file_path() == *path
                                        })
                            }
                        })
                        .collect();
                    if !paths.is_empty() {
                        self.documents.document_watch.paths.extend(paths);
                        self.documents.document_watch.tree |= tree;
                        self.documents.document_watch.changed_at = Some(Instant::now());
                    }
                }
                Ok(_) => {}
                Err(error) => self.report(error, cx),
            }
        }
        if self.documents.document_watch.changed_at
            .is_some_and(|time| time.elapsed() >= Duration::from_millis(200))
        {
            self.documents.document_watch.changed_at = None;
            if let Err(error) = self.refresh_files(window, cx) {
                self.report(error, cx);
            }
        }
        // Autosave only idle, conflict-free drafts. Manual saves and builds share this revision path.
        if !self.tree.name_dialog_open() && !self.dialogs.is_open() {
            let paths: Vec<_> = self.documents.open
                .iter()
                .filter(|(_, document)| {
                    document.buffer.is_dirty()
                        && !document.buffer.is_deleted()
                        && document.buffer.conflict().is_none()
                        && document.last_edit.elapsed() >= Duration::from_millis(800)
                })
                .map(|(path, _)| path.clone())
                .collect();
            for path in paths {
                if let Err(error) = self.save_file(&path, false, cx) {
                    self.documents.open
                        .get_mut(&path)
                        .expect("autosave document exists")
                        .last_edit = Instant::now();
                    self.report(error, cx);
                }
            }
        }
    }

    pub(super) fn rename_document(&mut self, key: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        self.flush_markdown_pane(key, cx);
        let old = self.document_path(key);
        if old.file_name().unwrap() == name { return Ok(()); }
        let parent = old.parent().unwrap();
        let new_kind = files::relevant_kind(Path::new(name)).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::i18n::workspace::ERR_INVALID_FILENAME_EXT.get(),
            )
        })?;
        if !new_kind.is_text() && self.documents.open.get(key).is_some_and(|doc| doc.buffer.is_dirty()) {
            return Err(io::Error::other(crate::i18n::workspace::ERR_SAVE_DRAFT_BEFORE_FORMAT_CHANGE.get()));
        }
        if new_kind.is_text() && !FileKind::for_open_path(&old).is_text()
            && (self.documents.tabs.iter().any(|tab| tab == key) || self.documents.reading_panes.iter().any(|pane| pane == key))
        {
            // An open viewer may hold binary content that the destination editor cannot read.
            files::read_document_at(&old)?;
        }
        files::rename_file(parent, &old.file_name().unwrap().to_string_lossy(), name)?;
        let full = parent.join(name);
        let renamed = if let Some(workspace) = self.projects.directory() {
            full.strip_prefix(workspace.root_path()).expect("same workspace").to_string_lossy().replace('\\', "/")
        } else { full.to_string_lossy().into_owned() };
        self.relocate_file_state(key, &renamed, window, cx);
        let annotation_result = crate::annotations::relocate_annotations(&old, &full);
        let relocated = [(key.to_owned(), renamed.clone())];
        self.relocate_document_references(&relocated, false, window, cx);
        if let Some(workspace) = self.projects.directory() {
            let root = workspace.root_path();
            self.tree.reload_files(&root)?;
            self.projects.save()?;
        }
        self.remember_session()?;
        cx.notify();
        if new_kind.is_text() {
            let open_roles = [
                (PaneRole::Tab, self.documents.tabs.contains(&renamed)),
                (PaneRole::Reading, self.documents.reading_panes.contains(&renamed)),
            ];
            for (role, open) in open_roles {
                if open {
                    self.mount_document_pane(&PaneKey::new(&renamed, role), window, cx)?;
                }
            }
        }
        annotation_result
    }

    /// Coordinate file moves from both the tree and database without reloading live drafts.
    pub(super) fn move_project_document_files<'a>(
        &mut self,
        root: &Path,
        sources: impl IntoIterator<Item = &'a str>,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let plan = files::plan_project_file_moves(root, sources, folder)?;
        let mut relocated = Vec::new();
        // A late filesystem or sidecar error must not hide earlier successful moves.
        let result = plan.into_iter().try_for_each(|item| {
            item.apply()?;
            self.relocate_file_state(&item.old_key, &item.new_key, window, cx);
            self.expand_ancestors(&item.new_key);
            let (source, target) = item.paths();
            let annotation_result = annotations::relocate_annotations(source, target);
            relocated.push((item.old_key, item.new_key));
            annotation_result
        });
        let listing = files::list_project(root).map(|(files, folders)| {
            self.tree.replace_listing(files, folders);
        });
        // Even a failed listing must not discard the identities already moved on disk.
        self.relocate_document_references(&relocated, false, window, cx);
        listing?;
        self.projects.save()?;
        self.remember_session()?;
        cx.notify();
        result
    }

    /// Update feature-owned references for paths that have already moved on disk.
    pub(super) fn relocate_document_references(
        &mut self,
        moves: &[(String, String)],
        is_folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.relocate_tags(moves, is_folder, cx);
        self.relocate_rag_paths(moves, is_folder, cx);
        self.relocate_canvas_links(moves, is_folder, cx);
        self.relocate_markdown_links(moves, is_folder, window, cx);
        self.relocate_database_properties(moves, is_folder, cx);
    }

    /// Re-key the open descendants, including drafts whose backing file was deleted.
    pub(super) fn relocate_folder_documents(&mut self, old: &str, renamed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let keys: BTreeSet<_> = self.tree.files().iter().map(|file| &file.path)
            .chain(self.documents.tracked_paths())
            .filter_map(|key| {
                if key == old { return None; }
                files::remap_project_path_by(key, std::iter::once((old, renamed)), true, str::eq)
                    .map(|target| (key.clone(), target))
            }).collect();
        for (key, target) in keys {
            self.relocate_file_state(&key, &target, window, cx);
        }
        self.invalidate_document_tree();
    }

    fn relocate_file_state(&mut self, key: &str, renamed: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.relocate_document(key, renamed, window, cx);
        self.tree.relocate_file(key, renamed);
        self.projects.relocate_main_file(key, renamed);
    }

    // Keep live buffers and Markdown panes: moving a file must not reload unsaved edits.
    fn relocate_document(&mut self, key: &str, renamed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let full = self.document_path(renamed);
        let old_kind = FileKind::for_open_path(Path::new(key));
        let new_kind = FileKind::for_open_path(Path::new(renamed));
        let renamed = renamed.to_owned();
        if let Some(mut document) = self.documents.open.remove(key)
            && new_kind.is_text()
        {
            document.path = full.clone();
            if matches!(old_kind, FileKind::Markdown | FileKind::Canvas | FileKind::Base)
                && new_kind == FileKind::Text
            {
                // The dormant code editor must start from the live Markdown or canvas draft.
                document.reload_editors(None, window, cx);
            }
            let language = files::editor_language(Path::new(&renamed), new_kind);
            if document.editor.read(cx).language_name().as_ref() != language {
                document.editor.update(cx, |editor, cx| editor.set_highlighter(language, cx));
            }
            document.subscription = self.subscribe_editor(renamed.clone(), PaneRole::Tab, &document.editor, window, cx);
            self.documents.open.insert(renamed.clone(), document);
        }
        if let Some((editor, _)) = self.documents.reading_editors.remove(key)
            && new_kind == FileKind::Text
        {
            let language = files::editor_language(Path::new(&renamed), new_kind);
            if editor.read(cx).language_name().as_ref() != language {
                editor.update(cx, |editor, cx| editor.set_highlighter(language, cx));
            }
            let subscription = self.subscribe_editor(renamed.clone(), PaneRole::Reading, &editor, window, cx);
            self.documents
                .reading_editors
                .insert(renamed.clone(), (editor, subscription));
        }
        for role in [PaneRole::Tab, PaneRole::Reading] {
            let old_key = PaneKey::new(key, role);
            let new_key = PaneKey::new(&renamed, role);
            if let Some(pane) = self.documents.markdown_panes.remove(&old_key)
                && new_kind == FileKind::Markdown
            {
                pane.update(cx, |pane, cx| pane.set_path(full.clone(), window, cx));
                self.documents.markdown_panes.insert(new_key.clone(), pane);
            }
            if let Some(pane) = self.documents.canvas_panes.remove(&old_key)
                && new_kind == FileKind::Canvas
            {
                pane.update(cx, |pane, cx| pane.set_path(full.clone(), cx));
                self.documents.canvas_panes.insert(new_key.clone(), pane);
            }
            if let Some(pane) = self.documents.base_panes.remove(&old_key)
                && new_kind == FileKind::Base
            {
                pane.update(cx, |pane, cx| pane.set_path(full.clone(), window, cx));
                self.documents.base_panes.insert(new_key.clone(), pane);
            }
            if let Some(pane) = self.documents.image_panes.remove(&old_key)
                && new_kind == FileKind::Image
            {
                pane.update(cx, |pane, cx| pane.set_path(full.clone(), cx));
                self.documents.image_panes.insert(new_key.clone(), pane);
            }
            let remount = (role == PaneRole::Tab && self.documents.tabs.iter().any(|tab| tab == key))
                || (role == PaneRole::Reading && self.documents.reading_panes.iter().any(|pane| pane == key));
            self.release_pdf_pane(&old_key, window, cx);
            self.release_html_pane(&old_key, window, cx);
            self.release_drawio_pane(&old_key, window, cx);
            if remount && !new_kind.is_text() {
                // Native viewers are path-bound, so release them before mounting the moved file.
                self.mount_viewer_pane(&new_key, new_kind, full.clone(), window, cx);
            }
        }
        for path in self.documents.tabs.iter_mut().chain(self.documents.reading_panes.iter_mut()) {
            if path == key { *path = renamed.clone(); }
        }
        for path in &mut self.documents.recent_tabs {
            if path == key { *path = renamed.clone(); }
        }
        self.documents.tab_reorder.clear_for_path(key);
        if self.documents.active == key {
            self.documents.active = renamed.clone();
            self.sync_graph_active_document(&renamed, cx);
        }
        if self.documents.focused_markdown.as_deref() == Some(key) {
            self.documents.focused_markdown = (new_kind == FileKind::Markdown).then(|| renamed.clone());
        }
        if self.documents.focused_reading_editor.as_deref() == Some(key) {
            self.documents.focused_reading_editor = (new_kind == FileKind::Text).then(|| renamed.clone());
        }
        if let Some(width) = self.documents.reading_pane_initial_widths.remove(key) {
            self.documents.reading_pane_initial_widths.insert(renamed.clone(), width);
        }
        if self.documents.canvas_changed.remove(key) {
            self.documents.canvas_changed.insert(renamed.clone());
        }
        if self.documents.base_changed.remove(key) {
            self.documents.base_changed.insert(renamed.clone());
        }
    }

    pub(super) fn open_reading_pane(
        &mut self,
        file: &ProjectFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneKey> {
        self.open_reading_pane_with_width(file, None, window, cx)
    }

    pub(super) fn open_reading_pane_with_width(
        &mut self,
        file: &ProjectFile,
        initial_width: Option<f32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneKey> {
        if self.documents.tabs.is_empty() {
            return match self.open_file(file, window, cx) {
                Ok(()) => Some(PaneKey::tab(&file.path)),
                Err(error) => {
                    self.report(error, cx);
                    None
                }
            };
        }
        if self.documents.reading_panes.contains(&file.path) {
            let key = PaneKey::reading(&file.path);
            if let Some(pane) = self.documents.markdown_panes.get(&key) {
                pane.update(cx, |pane, cx| pane.focus(window, cx));
            } else if let Some(pane) = self.documents.canvas_panes.get(&key) {
                pane.update(cx, |pane, cx| pane.focus(window, cx));
            } else if let Some(pane) = self.documents.base_panes.get(&key) {
                pane.update(cx, |pane, cx| pane.focus(window, cx));
            } else if let Some((editor, _)) = self.documents.reading_editors.get(&file.path) {
                editor.update(cx, |editor, cx| editor.focus(window, cx));
            }
            return Some(key);
        }
        let key = PaneKey::reading(&file.path);
        if let Err(error) = self.mount_document_pane(&key, window, cx) {
            self.report(error, cx);
            return None;
        }
        if self.projects.directory().is_none() && files::is_markdown(&file.path) {
            self.refresh_active_markdown_backlinks(cx);
        }
        if let Some(width) = initial_width {
            self.documents
                .reading_pane_initial_widths
                .insert(file.path.clone(), width);
        }
        self.documents.reading_panes.push(file.path.clone());
        if self.projects.directory().is_none() {
            self.mark_database_dirty(cx);
        }
        self.documents.clear_reading_focus();
        if let Some(pane) = self.documents.markdown_panes.get(&key) {
            pane.update(cx, |pane, cx| pane.focus(window, cx));
        } else if let Some(pane) = self.documents.canvas_panes.get(&key) {
            pane.update(cx, |pane, cx| pane.focus(window, cx));
        } else if let Some((editor, _)) = self.documents.reading_editors.get(&file.path) {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
        if let Err(error) = self.remember_session() {
            self.report(error, cx);
        }
        cx.notify();
        Some(key)
    }

    pub(super) fn close_reading_pane(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_document_pane(path, PaneRole::Reading, window, cx);
    }

    pub(super) fn render_reading_pane(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let palette = crate::theme::palette();
        let close = path.to_owned();
        let key = PaneKey::reading(path);
        let pdf = self.documents.pdf_panes.get(&key);
        let is_pdf = pdf.is_some();
        let markdown = self.documents.markdown_panes.get(&key);
        let html = self.documents.html_panes.get(&key);
        let canvas = self.documents.canvas_panes.get(&key);
        let base = self.documents.base_panes.get(&key);
        let reading_editor = self.documents.reading_editors.get(path).map(|(editor, _)| editor);
        let document = self.documents.open.get(path);
        let show_background =
            self.has_visible_background() && (markdown.is_some() || reading_editor.is_some());
        let source = self.document_path(path);
        let filename = Path::new(path)
            .file_name()
            .expect("reading pane has filename")
            .to_string_lossy()
            .into_owned();
        let active_tab_bg = if palette.is_dark() {
            gpui_kit::rgb(palette.selection)
        } else {
            gpui_kit::rgb(palette.hover)
        };
        let translucent_tab_bg = gpui_kit::rgb(palette.text).opacity(if palette.is_dark() {
            0.08
        } else {
            0.06
        });

        let mut pane = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .when(!show_background, |pane| pane.bg(gpui_kit::rgb(palette.surface)));

        let mut titlebar = div()
            .h(px(crate::ui::PANE_HEADER_HEIGHT))
            .px(SPACING.inset_compact)
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(SPACING.inline_tight)
            .when(!show_background, |bar| bar.bg(gpui_kit::rgb(palette.surface)))
            .border_b_1()
            .border_color(gpui_kit::rgb(palette.divider));

        if let Some(md_pane) = markdown {
            let outline_open = md_pane.read(cx).is_outline_open();
            let outline_pane = md_pane.clone();
            let hover_pane = md_pane.clone();
            titlebar = titlebar.child(
                div()
                    .id(SharedString::from(format!("reading-md-outline-hover-{path}")))
                    .on_hover(move |hovered, _, cx| {
                        hover_pane.update(cx, |pane, cx| {
                            pane.on_outline_peek_trigger_hover(*hovered, cx);
                        });
                    })
                    .child(
                        Button::new(SharedString::from(format!("reading-md-outline-{path}")))
                            .ghost()
                            .compact()
                            .with_size(px(16.))
                            .w(px(26.))
                            .h(px(26.))
                            .rounded(RADIUS.chip)
                            .when(outline_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
                            .icon(crate::ui::icon(IconName::ListTree).size(px(15.)))
                            .tooltip(if outline_open {
                                crate::i18n::workspace::TOOLTIP_COLLAPSE_OUTLINE.get()
                            } else {
                                crate::i18n::workspace::TOOLTIP_EXPAND_OUTLINE.get()
                            })
                            .on_click(move |_, window, cx| {
                                outline_pane.update(cx, |pane, cx| {
                                    pane.dismiss_outline_peek(cx);
                                    pane.toggle_outline(cx);
                                    if pane.is_outline_open() && !pane.is_focused(window, cx) {
                                        pane.focus(window, cx);
                                    }
                                });
                            }),
                    ),
            );
        } else if let Some(pdf_pane) = pdf {
            let outline_open = pdf_pane.read(cx).is_outline_open(cx);
            let outline_pane = pdf_pane.clone();
            titlebar = titlebar.child(
                Button::new(SharedString::from(format!("reading-pdf-outline-{path}")))
                    .ghost()
                    .compact()
                    .with_size(px(16.))
                    .w(px(26.))
                    .h(px(26.))
                    .rounded(RADIUS.chip)
                    .when(outline_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
                    .icon(crate::ui::icon(IconName::ListTree).size(px(15.)))
                    .tooltip(if outline_open {
                        crate::i18n::workspace::TOOLTIP_COLLAPSE_OUTLINE.get()
                    } else {
                        crate::i18n::workspace::TOOLTIP_EXPAND_OUTLINE.get()
                    })
                    .on_click(cx.listener(move |_, _, window, cx| {
                        outline_pane.update(cx, |pane, cx| pane.toggle_outline(window, cx));
                        cx.notify();
                    })),
            );
        } else if let Some(html_pane) = html {
            let back_pane = html_pane.clone();
            let fwd_pane = html_pane.clone();
            let reload_pane = html_pane.clone();
            titlebar = titlebar
                .child(
                    crate::ui::control_sized(
                        SharedString::from(format!("reading-html-back-{path}")),
                        IconName::ChevronLeft,
                        26.,
                        15.,
                    )
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(
                            crate::i18n::media::HTML_BACK.get(),
                        )
                        .build(window, cx)
                    })
                    .on_click(move |_, _, cx| {
                        back_pane.update(cx, |pane, cx| pane.go_back(cx));
                    }),
                )
                .child(
                    crate::ui::control_sized(
                        SharedString::from(format!("reading-html-forward-{path}")),
                        IconName::ChevronRight,
                        26.,
                        15.,
                    )
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(
                            crate::i18n::media::HTML_FORWARD.get(),
                        )
                        .build(window, cx)
                    })
                    .on_click(move |_, _, cx| {
                        fwd_pane.update(cx, |pane, cx| pane.go_forward(cx));
                    }),
                )
                .child(
                    crate::ui::control_sized(
                        SharedString::from(format!("reading-html-reload-{path}")),
                        IconName::RotateCcw,
                        26.,
                        15.,
                    )
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(
                            crate::i18n::media::HTML_REFRESH.get(),
                        )
                        .build(window, cx)
                    })
                    .on_click(move |_, window, cx| {
                        reload_pane.update(cx, |pane, cx| pane.reload(window, cx));
                    }),
                );
        }

        let html_status = html.and_then(|p| p.read(cx).status_label());
        let tooltip_path = path.to_owned();
        let tab_pill = div()
            .id(SharedString::from(format!("reading-tab-{path}")))
            .h(px(crate::ui::TAB_HEIGHT))
            .max_w(relative(0.68))
            .min_w_0()
            .px(SPACING.inset)
            .rounded(RADIUS.chip)
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .overflow_hidden()
            .bg(if show_background {
                translucent_tab_bg
            } else {
                active_tab_bg
            })
            .text_color(gpui_kit::rgb(palette.text))
            .font_medium()
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tooltip_path.clone()).build(window, cx)
            })
            .child(crate::ui::file_icon(path, false, false))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(filename),
            )
            .when_some(html_status, |pill, status| {
                pill.child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .font_normal()
                        .text_color(gpui_kit::rgb(palette.muted))
                        .child(format!("· {status}")),
                )
            })
            .child(
                Button::new(SharedString::from(format!("close-reading-{path}")))
                    .ghost()
                    .compact()
                    .with_size(px(16.))
                    .w(px(18.))
                    .h(px(18.))
                    .flex_shrink_0()
                    .icon(crate::ui::icon(IconName::Close).size(px(12.)))
                    .tooltip(crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get())
                    .on_click(cx.listener(move |app, _, window, cx| {
                        cx.stop_propagation();
                        app.close_reading_pane(&close, window, cx);
                    })),
            );

        titlebar = titlebar.child(tab_pill).child(div().flex_1().min_w(px(4.)));

        if let Some(md_pane) = markdown {
            titlebar = view::markdown_toolbar_actions(
                titlebar, md_pane,
                SharedString::from(format!("reading-md-annotations-{path}")),
                SharedString::from(format!("reading-md-copy-{path}")),
                SharedString::from(format!("reading-md-source-{path}")),
                palette, cx,
            );
        } else if is_pdf {
            if let Some(pdf_pane) = pdf {
                titlebar = view::pdf_toolbar_actions(
                    titlebar,
                    pdf_pane,
                    SharedString::from(format!("reading-pdf-search-{path}")),
                    SharedString::from(format!("reading-pdf-annotations-{path}")),
                    palette,
                    cx,
                );
            }
            let source = source.clone();
            titlebar = titlebar.child(
                button(
                    SharedString::from(format!("export-reading-pdf-{path}")),
                    crate::i18n::workspace::EXPORT_BTN.get(),
                )
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.export_pdf(source.clone(), window, cx)
                })),
            );
        } else if let Some(html_pane) = html {
            let ext_pane = html_pane.clone();
            titlebar = titlebar.child(
                crate::ui::control_sized(
                    SharedString::from(format!("reading-html-external-{path}")),
                    IconName::ExternalLink,
                    26.,
                    15.,
                )
                .tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(
                        crate::i18n::media::HTML_OPEN_BROWSER.get(),
                    )
                    .build(window, cx)
                })
                .on_click(move |_, _, cx| {
                    ext_pane.update(cx, |pane, cx| pane.open_external(cx));
                }),
            );
        } else if let Some(canvas_pane) = canvas {
            let copy_pane = canvas_pane.clone();
            titlebar = titlebar.child(crate::ui::copy_document_button(
                SharedString::from(format!("reading-canvas-copy-{path}")),
                move |cx| copy_pane.read(cx).document().to_json_pretty().unwrap_or_default(),
            ));
        } else if let Some(base_pane) = base {
            let copy_pane = base_pane.clone();
            titlebar = titlebar.child(crate::ui::copy_document_button(
                SharedString::from(format!("reading-base-copy-{path}")),
                move |cx| copy_pane.read(cx).document().to_json().unwrap_or_default(),
            ));
        } else if let Some(editor) = reading_editor {
            let editor = editor.clone();
            titlebar = titlebar.child(crate::ui::copy_document_button(
                SharedString::from(format!("reading-text-copy-{path}")),
                move |cx| editor.read(cx).value().to_string(),
            ));
        }

        pane = pane.child(titlebar);
        if let Some(viewer) = self.documents.viewer(&key) {
            pane = pane.child(div().flex_1().min_h_0().child(viewer));
        } else if let Some(markdown) = markdown {
            pane = pane.child(div().flex_1().min_h_0().child(markdown.clone()));
        } else if let Some(canvas) = canvas {
            pane = pane.child(div().flex_1().min_h_0().child(canvas.clone()));
        } else if let Some(base) = base {
            pane = pane.child(div().flex_1().min_h_0().child(base.clone()));
        } else if let (Some(editor), Some(document)) = (reading_editor, document) {
            if let Some(banner) = self.render_document_status_banner(path, document, cx) {
                pane = pane.child(banner);
            }
            pane = pane.child(self.render_code_editor_surface(
                SharedString::from(format!("reading-code-editor-{path}")),
                editor,
                document,
                (self.documents.focused_reading_editor.as_deref() == Some(path))
                    .then_some("reading-editor-zoom-hud"),
                cx,
            ));
        }
        pane.into_any_element()
    }
}

#[cfg(test)]
mod tab_reorder_tests {
    use super::Documents;

    fn docs_with(tabs: &[&str], recent: &[&str]) -> Documents {
        let mut docs = Documents::default();
        docs.tabs = tabs.iter().map(|s| (*s).to_owned()).collect();
        docs.recent_tabs = recent.iter().map(|s| (*s).to_owned()).collect();
        docs
    }

    #[test]
    fn reorder_visible_tab_moves_forward_backward_and_to_end_preserving_hidden_tabs() {
        let mut docs = docs_with(
            &["h0", "a.md", "h1", "b.md", "h2", "c.md", "h3"],
            &["c.md", "b.md", "a.md", "h1"],
        );
        let visible = docs.recent_tabs(3);
        assert_eq!(visible, vec!["a.md", "b.md", "c.md"]);

        // Move a.md before c.md (slot 2)
        assert!(docs.reorder_visible_tab("a.md", &visible, 2));
        assert_eq!(
            docs.tabs,
            vec!["h0", "h1", "b.md", "h2", "a.md", "c.md", "h3"]
        );
        assert_eq!(docs.recent_tabs(3), vec!["b.md", "a.md", "c.md"]);

        // Move c.md to front (slot 0)
        let visible = docs.recent_tabs(3);
        assert!(docs.reorder_visible_tab("c.md", &visible, 0));
        assert_eq!(
            docs.tabs,
            vec!["h0", "h1", "c.md", "b.md", "h2", "a.md", "h3"]
        );
        assert_eq!(docs.recent_tabs(3), vec!["c.md", "b.md", "a.md"]);

        // Move c.md to end of visible tabs (slot 3)
        let visible = docs.recent_tabs(3);
        assert!(docs.reorder_visible_tab("c.md", &visible, 3));
        assert_eq!(
            docs.tabs,
            vec!["h0", "h1", "b.md", "h2", "a.md", "c.md", "h3"]
        );
        assert_eq!(docs.recent_tabs(3), vec!["b.md", "a.md", "c.md"]);
    }

    #[test]
    fn reorder_visible_tab_ignores_unchanged_slots() {
        let mut docs = docs_with(&["a.md", "b.md", "c.md"], &["a.md", "b.md", "c.md"]);
        let visible = docs.recent_tabs(3);
        assert!(!docs.reorder_visible_tab("b.md", &visible, 1));
        assert!(!docs.reorder_visible_tab("b.md", &visible, 2));
        assert_eq!(docs.tabs, vec!["a.md", "b.md", "c.md"]);
    }
}
