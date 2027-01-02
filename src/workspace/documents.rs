//! Live document buffers and their editor/reader projections.

#[cfg(test)]
mod base_source_tests;
mod buffer;
mod canvas_links;
mod find_bar;
mod history;
mod restore;
mod turn;
mod links;
#[cfg(test)]
mod relocation_tests;
mod save_batch;
mod self_echo;
mod view;
mod lifecycle;
mod mount;
mod reading_pane;


pub(super) use mount::QuestionPopover;
pub(super) use restore::{
    RestoreGuard, RestoreOutcome, RestorePreflight, RestoreRequest, RestoreTarget,
};
pub(super) use save_batch::SaveOpenBuffersError;

use self::buffer::{DocumentBuffer, SaveOutcome};
use super::{Save, Workspace, button, dialogs::{Dialog, DialogButtons}};
use crate::{
    storage,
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

pub(super) fn create_canvas_in(
    root: &Path,
    folder: Option<&str>,
    make_name: impl Fn(Option<usize>) -> String,
) -> io::Result<ProjectFile> {
    files::create_initialized_in(root, folder, make_name, |_| folio_canvas::SceneFile::empty_json())
}

pub(super) fn create_base_in(
    root: &Path,
    folder: Option<&str>,
    make_name: impl Fn(Option<usize>) -> String,
) -> io::Result<ProjectFile> {
    let json = crate::database::model::BaseDocument::default_for_folder(folder)
        .to_json()
        .map_err(io::Error::other)?;
    files::create_initialized_in(root, folder, make_name, |_| &json)
}

#[cfg(test)]
mod creation_tests {
    use super::{create_base_in, create_canvas_in};
    use crate::database::model::BaseDocument;
    use crate::i18n::workspace::{untitled_base, untitled_canvas};
    use folio_canvas::SceneFile;
    use std::fs;

    #[test]
    fn named_and_untitled_canvases_reopen_in_the_native_format() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("notes")).unwrap();
        let named = create_canvas_in(root, Some("notes"), |_| "board.canvas".into()).unwrap();
        let untitled = create_canvas_in(root, None, untitled_canvas).unwrap();
        let json = fs::read_to_string(root.join("notes/board.canvas")).unwrap();
        assert_eq!(named.path, "notes/board.canvas");
        assert_eq!(json, fs::read_to_string(root.join(untitled.path)).unwrap());
        assert!(!json.trim().is_empty() && json.trim() != "{}");
        assert!(SceneFile::parse(&json).unwrap().elements.is_empty());
    }

    #[test]
    fn databases_reopen_with_their_creation_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("notes")).unwrap();
        let top = create_base_in(root, None, untitled_base).unwrap();
        create_base_in(root, Some("notes"), |_| "index.base".into()).unwrap();
        let top = fs::read_to_string(root.join(top.path)).unwrap();
        let nested = fs::read_to_string(root.join("notes/index.base")).unwrap();
        assert_eq!(BaseDocument::from_json(&top).unwrap().source.folder, None);
        assert_eq!(BaseDocument::from_json(&nested).unwrap().source.folder.as_deref(), Some("notes"));
    }
}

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
    expected_revision: &str,
    buffer: Option<&mut DocumentBuffer>,
) -> Result<(), BaseSourceError> {
    if let Some(buffer) = &buffer {
        if buffer.is_dirty() {
            return Err(BaseSourceError::OpenDraft);
        }
        if buffer.replacement_revision(None).ok_or(BaseSourceError::OpenDraft)? != expected_revision {
            return Err(BaseSourceError::DiskChanged);
        }
    }
    let saved = files::save_document_at(path, text, expected_revision)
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
    pub(super) target: MarkdownWriteTarget,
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

struct ReadingEditorSubs {
    _input: Subscription,
    _brackets: [Subscription; 2],
    question_highlight: RangeDecorationCollection,
    _question_observe: Subscription,
}

struct OpenDocument {
    path: PathBuf,
    buffer: DocumentBuffer,
    editor: Entity<EditorState>,
    line_highlight: RangeDecorationCollection,
    question_highlight: RangeDecorationCollection,
    line_highlight_timer: Task<()>,
    last_edit: Instant,
    subscription: Subscription,
    _question_observe: Subscription,
    _bracket_highlight: [Subscription; 2],
}

enum SaveMode<'a> {
    Auto,
    Explicit,
    Overwrite,
    Restore(&'a str),
}

impl OpenDocument {
    fn reload_editors(
        &self,
        reading_editor: Option<&(Entity<EditorState>, ReadingEditorSubs)>,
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

pub(super) struct PendingCanvasNotePick {
    pub(super) canvas_path: String,
    pub(super) world_pos: (f32, f32),
    pub(super) attach_to_element: Option<folio_canvas::ElementId>,
    pub(super) query_input: Entity<gpui_kit::component::input::InputState>,
    pub(super) _query_sub: Subscription,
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
    history: Option<history::Drawer>,
    review: Option<turn::Review>,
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
    reading_editors: BTreeMap<String, (Entity<EditorState>, ReadingEditorSubs)>,
    code_find_bars: BTreeMap<PaneKey, Entity<find_bar::CodeEditorFindBar>>,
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
    markdown_backlink_task: Option<gpui_kit::Task<()>>,
    pending_canvas_insert: Option<PendingCanvasInsert>,
    canvas_picker_open: bool,
    canvas_picker_presence: crate::ui::MotionPresence,
    pending_canvas_note_pick: Option<PendingCanvasNotePick>,
    canvas_note_picker_open: bool,
    canvas_note_picker_presence: crate::ui::MotionPresence,
    source_version: u64,
    document_watch: DocumentWatch,
    canvas_links_indexed: bool,
    canvas_index: crate::canvas::index::CanvasIndex,
}

impl Documents {
    pub(super) fn register_new_file(&mut self, path: &str, stamp: Option<files::NewFileStamp>) {
        if let Some(doc) = self.open.get_mut(path)
            && doc.buffer.text().is_empty()
        {
            doc.buffer.unused = stamp;
        }
    }

    pub(super) fn keep_document(&mut self, path: &str) {
        if let Some(doc) = self.open.get_mut(path) {
            doc.buffer.unused = None;
        }
    }

    pub(super) fn keep_all_documents(&mut self) {
        for doc in self.open.values_mut() {
            doc.buffer.unused = None;
        }
    }

    fn viewer(&self, key: &PaneKey) -> Option<AnyView> {
        self.pdf_panes.get(key).map(|pane| pane.clone().into())
            .or_else(|| self.html_panes.get(key).map(|pane| pane.clone().into()))
            .or_else(|| self.drawio_panes.get(key).map(|pane| pane.clone().into()))
            .or_else(|| self.image_panes.get(key).map(|pane| pane.clone().into()))
    }

    pub(super) fn active(&self) -> &str {
        &self.active
    }

    pub(super) fn open_editors(&self) -> impl Iterator<Item = (&str, &Entity<EditorState>)> {
        self.open.iter().map(|(k, d)| (k.as_str(), &d.editor))
    }

    pub(super) fn open_editor(&self, path: &str) -> Option<&Entity<EditorState>> {
        self.open.get(path).map(|d| &d.editor)
    }

    pub(super) fn reading_editor(&self, path: &str) -> Option<&Entity<EditorState>> {
        self.reading_editors.get(path).map(|(ed, _)| ed)
    }

    pub(super) fn open_buffer_text(&self, path: &str) -> Option<&str> {
        self.open.get(path).map(|d| d.buffer.text())
    }

    pub(super) fn open_buffers_snapshot(&self) -> BTreeMap<String, String> {
        self.open
            .iter()
            .map(|(k, d)| (k.clone(), d.buffer.text().to_owned()))
            .collect()
    }

    pub(super) fn tabs(&self) -> &[String] {
        &self.tabs
    }

    pub(super) fn other_tabs(&self, keep: &str) -> Vec<String> {
        self.tabs
            .iter()
            .filter(|tab| tab.as_str() != keep)
            .cloned()
            .collect()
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

    pub(super) fn history_drawer_path(&self) -> Option<&str> {
        self.history.as_ref().map(|drawer| drawer.path.as_str())
    }

    pub(super) fn open_buffers(&self) -> impl Iterator<Item = (&str, &DocumentBuffer)> {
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

    pub(super) fn active_base_pane(&self) -> Option<&Entity<DatabasePane>> {
        self.base_panes.get(&PaneKey::tab(&self.active))
    }

    pub(super) fn reading_base_pane(&self, path: &str) -> Option<&Entity<DatabasePane>> {
        self.base_panes.get(&PaneKey::reading(path))
    }

    pub(super) fn apply_base_schema(&self, schema: &folio_properties::PropertySchema, cx: &mut App) {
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

    #[allow(dead_code)]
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

    #[allow(dead_code)]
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

    /// Notify all open Markdown panes (embedded sticky cards) and Canvas panes (sticky nodes)
    /// that one or more `.card.md` notes changed. Optionally skips `skip_path` so live typing
    /// inside a `.card.md` tab does not invalidate its own projection cache.
    pub(super) fn notify_card_consumers(&self, cx: &mut App) {
        self.notify_card_consumers_except(None, cx);
    }

    pub(super) fn notify_card_consumers_except(&self, skip_path: Option<&str>, cx: &mut App) {
        for (key, pane) in &self.markdown_panes {
            if skip_path.is_some_and(|p| key.path == p) {
                continue;
            }
            pane.update(cx, |pane, cx| pane.notify_card_embeds_changed(cx));
        }
        for pane in self.canvas_panes.values() {
            pane.update(cx, |pane, cx| pane.notify_cards_changed(cx));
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
            || previous.markdown_font_weight != settings.markdown_font_weight
            || previous.interface_font != settings.interface_font
            || previous.inline_code_font != settings.inline_code_font || previous.block_code_font != settings.block_code_font
            || previous.inline_code_scale != settings.inline_code_scale || previous.block_code_scale != settings.block_code_scale
            // Open panes keep their code fills in the editor's style refinements.
            || previous.theme.palette.code_background != settings.theme.palette.code_background
            || previous.theme.palette != settings.theme.palette
            || previous.handwritten_font != settings.handwritten_font
            || previous.card_use_handwritten_font != settings.card_use_handwritten_font
            || previous.text_color_presets != settings.text_color_presets
        {
            for pane in self.markdown_panes.values() {
                pane.update(cx, |pane, cx| pane.apply_settings(settings, window, cx));
            }
        }
        if previous.interface_font != settings.interface_font
            || previous.cjk_fallback_font != settings.cjk_fallback_font
            || previous.handwritten_font != settings.handwritten_font
        {
            for pane in self.canvas_panes.values() {
                pane.update(cx, |pane, cx| pane.refresh_typography(cx));
            }
        }
        if previous.card_use_handwritten_font != settings.card_use_handwritten_font
            || previous.markdown_font != settings.markdown_font
        {
            for pane in self.canvas_panes.values() {
                pane.update(cx, |pane, cx| {
                    pane.apply_card_appearance(
                        settings.card_use_handwritten_font,
                        settings.markdown_font.clone(),
                        cx,
                    );
                });
            }
        }
        if previous.pdf_default_two_page != settings.pdf_default_two_page {
            for pane in self.pdf_panes.values() {
                pane.update(cx, |pane, _| pane.set_default_two_page(settings.pdf_default_two_page));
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
        for pane in self.canvas_panes.values() {
            pane.update(cx, |_, cx| cx.notify());
        }
        for bar in self.code_find_bars.values() {
            bar.update(cx, |bar, cx| bar.refresh_locale(window, cx));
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

    /// Compute whether a document pane is currently visible on screen.
    /// Special primary-slot views (Scholar / Cards / Graph / Database) only occlude
    /// `PaneRole::Tab` panes; side-by-side `PaneRole::Reading` panes remain visible
    /// unless zen mode or a full-workspace overlay hides them.
    fn pane_is_visible(&self, key: &PaneKey, zen: bool, tab_occluded: bool, full_occluded: bool) -> bool {
        if full_occluded {
            return false;
        }
        match key.role {
            PaneRole::Reading => !zen,
            PaneRole::Tab => !tab_occluded && key.path == self.active,
        }
    }

    /// Native web surfaces must be hidden behind in-window overlays.
    pub(super) fn sync_pane_visibility(
        &self,
        zen: bool,
        tab_occluded: bool,
        full_occluded: bool,
        web_overlay_open: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        for (key, pane) in &self.markdown_panes {
            let show = self.pane_is_visible(key, zen, tab_occluded, full_occluded);
            pane.update(cx, |pane, cx| pane.set_visible(show, cx));
        }
        for (key, pane) in &self.image_panes {
            let show = self.pane_is_visible(key, zen, tab_occluded, full_occluded);
            pane.update(cx, |pane, cx| pane.set_visible(show, window, cx));
        }
        for (key, pane) in &self.pdf_panes {
            let show = self.pane_is_visible(key, zen, tab_occluded, full_occluded);
            pane.update(cx, |pane, cx| pane.set_visible(show, window, cx));
        }
        for (key, pane) in &self.html_panes {
            let show = !web_overlay_open && self.pane_is_visible(key, zen, tab_occluded, full_occluded);
            pane.update(cx, |pane, cx| pane.set_visible(show, window, cx));
        }
        for (key, pane) in &self.drawio_panes {
            let show = !web_overlay_open && self.pane_is_visible(key, zen, tab_occluded, full_occluded);
            pane.update(cx, |pane, cx| pane.set_visible(show, window, cx));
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

    pub(super) fn record_local_write(&mut self, path: &Path) {
        self.document_watch.self_echoes.record_write(path);
    }

    pub(super) fn record_local_tree_path(&mut self, path: &Path) {
        self.document_watch.self_echoes.record_tree_path(path);
    }

    pub(super) fn record_local_folder(&mut self, root: &Path, rel_folder: &str) {
        self.document_watch
            .self_echoes
            .record_folder_and_ancestors(root, rel_folder);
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
    self_echoes: self_echo::SelfEchoTracker,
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

    fn invalidate_stale_paths_on_folder_move(&mut self) {
        if !self.paths.is_empty() {
            self.invalidate_tree();
        }
    }
}

impl Workspace {
    /// Editable document panes and the plain editor submit to the shared draft.
    pub(super) fn edit_document(&mut self, path: &str, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        let document = self.documents.open.get_mut(path).expect("editor owns an open document");
        let properties_changed = files::is_markdown(path)
            && document.buffer.frontmatter_yaml().as_deref()
                != markdown_editor::split_frontmatter(&text).map(|header| header.yaml);
        let changed = document.buffer.set_text(text);
        if changed {
            document.last_edit = Instant::now();
            self.documents.source_changed(path);
        }
        if properties_changed {
            self.mark_database_file_dirty(path, cx);
        }
        if changed && files::is_card_markdown_path(path) {
            self.cards.mark_dirty_only();
            self.documents.notify_card_consumers_except(Some(path), cx);
        }
    }

    /// Zero-copy Markdown visual editor publish path: keeps the Rope snapshot
    /// unmaterialized on keystrokes while synchronously updating dirty state,
    /// frontmatter detection, and the shared draft.
    pub(super) fn edit_document_snapshot(
        &mut self,
        path: &str,
        snapshot: markdown_editor::SourceSnapshot,
        cx: &mut Context<Self>,
    ) {
        let document = self.documents.open.get_mut(path).expect("editor owns an open document");
        let properties_changed = files::is_markdown(path)
            && document.buffer.frontmatter_yaml().as_deref()
                != snapshot.frontmatter_yaml().as_deref();
        let changed = document.buffer.set_snapshot(snapshot);
        if changed {
            document.last_edit = Instant::now();
            self.documents.source_changed(path);
        }
        if properties_changed {
            self.mark_database_file_dirty(path, cx);
        }
        if changed && files::is_card_markdown_path(path) {
            self.cards.mark_dirty_only();
            self.documents.notify_card_consumers_except(Some(path), cx);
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

    pub(super) fn edit_canvas_document(&mut self, path: &str, draft: std::sync::Arc<crate::canvas::CanvasDraft>, cx: &mut Context<Self>) {
        let document = self.documents.open.get_mut(path).unwrap();
        let snapshot = draft.clone();
        let delay = cx.background_executor().timer(Duration::from_millis(120));
        let prepare = cx.background_executor().spawn(async move {
            delay.await;
            snapshot.links();
            snapshot.text();
        });
        document.buffer.set_canvas(draft, prepare);
        document.last_edit = Instant::now();
        self.documents.source_version += 1;
        self.documents.canvas_changed.remove(path);
        self.sync_canvas_panes(path, cx);
    }

    fn sync_canvas_panes(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(document) = self.documents.open.get_mut(path) {
            for role in [PaneRole::Tab, PaneRole::Reading] {
                if let Some(pane) = self.documents.canvas_panes.get(&PaneKey::new(path, role)) {
                    let draft = document.buffer.canvas_draft();
                    pane.update(cx, |pane, cx| pane.sync_draft(draft, cx));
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

    pub(super) fn writable_base_snapshot(&self, path: &Path) -> Result<files::DiskDocument, BaseSourceError> {
        if let Some((_, buffer)) = self.documents.open_buffer_at(path) {
            if buffer.is_deleted() {
                return Err(BaseSourceError::Deleted);
            }
            if buffer.is_dirty() || buffer.conflict().is_some() {
                return Err(BaseSourceError::OpenDraft);
            }
            return Ok(buffer.saved().clone());
        }
        files::read_document_at(path).map_err(BaseSourceError::Io)
    }

    pub(super) fn overwrite_base_source(
        &mut self,
        path: &Path,
        text: &str,
        expected_revision: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), BaseSourceError> {
        let key = self.documents.open_buffer_at(path).map(|(key, _)| key.to_owned());
        let buffer = key.as_ref().map(|key| &mut self.documents.open.get_mut(key).expect("opened .base document").buffer);
        overwrite_base_at(path, text, expected_revision, buffer)?;
        self.documents.record_local_write(path);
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
    pub(super) fn save_file(
        &mut self,
        path: &str,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) -> io::Result<bool> {
        self.save_with_mode(path, if overwrite { SaveMode::Overwrite } else { SaveMode::Explicit }, cx)
    }

    fn save_with_mode(&mut self, path: &str, mode: SaveMode, cx: &mut Context<Self>) -> io::Result<bool> {
        let project = self.projects.directory();
        let overwrite = matches!(mode, SaveMode::Overwrite);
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
        let token = if matches!(mode, SaveMode::Auto) {
            Some(document.buffer.history_group.get_or_insert_with(|| uuid::Uuid::new_v4().to_string()).clone())
        } else {
            document.buffer.history_group = None;
            None
        };
        let revision = if overwrite {
            &document
                .buffer
                .conflict()
                .expect("overwrite needs conflict")
                .revision
        } else {
            &document.buffer.saved().revision
        };
        let full = if let Some(project) = project {
            files::project_path(&project.root_path(), path)?
        } else {
            document.path.clone()
        };
        let mut warning = None;
        let result = if files::supports_history(&full) {
            let database = storage::history_path(project.map(|p| p.id.as_str()))?;
            let (text, source) = match mode {
                SaveMode::Auto => (document.buffer.text(), folio_history::Source::Auto(token.as_deref().unwrap())),
                SaveMode::Restore(text) => (text, folio_history::Source::Restore),
                _ => (document.buffer.text(), folio_history::Source::Save),
            };
            let write = files::write_document(&full, text, revision,
                Some(files::HistoryWrite { database: &database, key: path, source }))?;
            warning = write.warning;
            write.outcome
        } else {
            files::save_document_at(&full, document.buffer.text(), revision)?
        };
        match result {
            Ok(saved) => {
                let saved_full_path = document.path.clone();
                let draft = document.buffer.canvas().cloned();
                let saved_text = if draft.is_some() { String::new() } else { saved.text.clone() };
                document.buffer.apply_save(SaveOutcome::Saved(saved));
                if let Some(warning) = warning {
                    self.report(warning, cx);
                }
                self.documents.record_local_write(&saved_full_path);
                if let Some(draft) = draft {
                    self.sync_saved_canvas(path, &draft, cx);
                } else {
                    self.sync_canvas_index_from_text(path, &saved_text, cx);
                }
                if files::is_markdown(path) {
                    self.sync_markdown_links_from_text(path, &saved_text, cx);
                    self.sync_tags_from_markdown_text(path, &saved_text, cx);
                    self.refresh_active_markdown_backlinks(cx);
                    if files::is_card_markdown_path(path) {
                        self.mark_cards_dirty(cx);
                    }
                }
                self.mark_database_file_dirty(path, cx);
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
        &mut self,
        path: &str,
        text: &str,
        expected_revision: &str,
        cx: &mut Context<Self>,
    ) -> io::Result<Result<files::DiskDocument, files::DiskDocument>> {
        let full = if let Some(root) = self.projects.directory().map(Project::root_path) {
            files::project_path(&root, path)?
        } else {
            PathBuf::from(path)
        };
        let database = storage::history_path(self.projects.directory().map(|p| p.id.as_str()))?;
        let write = files::write_document(&full, text, expected_revision, Some(files::HistoryWrite {
            database: &database, key: path, source: folio_history::Source::Save,
        }))?;
        if let Some(warning) = write.warning {
            self.report(warning, cx);
        }
        let result = write.outcome;
        if result.is_ok() {
            self.documents.record_local_write(&full);
            if files::is_card_markdown_path(path) && self.documents.open_buffer(path).is_none() {
                self.mark_cards_dirty(cx);
            }
            self.schedule_rag_sync();
        }
        Ok(result)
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
        save_batch::prepare(self.documents.open_buffers(), policy)?
            .save_with(|path| self.save_file(path, false, cx))
    }

    pub(super) fn markdown_snapshot(
        &self,
        path: &Path,
    ) -> Result<MarkdownSnapshot, Failure> {
        self.try_markdown_snapshot(path)?.ok_or_else(|| {
            Failure::new("document_conflict", crate::i18n::tags::ERR_ANN_DOC_CONFLICT.get())
        })
    }

    pub(super) fn try_markdown_snapshot(&self, path: &Path) -> io::Result<Option<MarkdownSnapshot>> {
        let (text, open_key, revision) = if let Some((key, buffer)) = self.documents.open_buffer_at(path) {
            let Some(revision) = buffer.replacement_revision(None) else {
                return Ok(None);
            };
            (buffer.text().to_owned(), Some(key.to_owned()), revision.to_owned())
        } else {
            let disk = files::read_document_at(path)?;
            (disk.text, None, disk.revision)
        };
        Ok(Some(MarkdownSnapshot { text, target: MarkdownWriteTarget { open_key, revision } }))
    }

    /// Recheck an edit prepared off-thread against the draft that is now open.
    pub(super) fn revalidate_markdown_snapshot(
        &self,
        path: &Path,
        snapshot: &MarkdownSnapshot,
    ) -> Result<MarkdownWriteTarget, Failure> {
        if let Some((key, buffer)) = self.documents.open_buffer_at(path) {
            let revision = buffer.replacement_revision(Some(&snapshot.text)).ok_or_else(|| {
                Failure::new("document_changed", crate::i18n::tags::ERR_ANN_DOC_CHANGED.get())
            })?;
            Ok(MarkdownWriteTarget { open_key: Some(key.to_owned()), revision: revision.to_owned() })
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
        let key = if let Some(key) = open_key {
            key.to_owned()
        } else if let Some(root) = self.canonical_project_root() {
            path.strip_prefix(root).map_err(io::Error::other)?.to_string_lossy().replace('\\', "/")
        } else {
            path.to_string_lossy().into_owned()
        };
        let outcome = match self.save_workspace_document(&key, text, &target.revision, cx)? {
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
            if files::is_card_markdown_path(key) {
                self.mark_cards_dirty(cx);
            }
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
        Ok(true)
    }

    pub(super) fn delete_document_annotation(
        &mut self,
        path: &Path,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), Failure> {
        self.delete_document_annotations(path, &[id], window, cx)?.pop().unwrap()
    }

    /// Commit deletion from the UI or AI using the current shared buffer and sidecar.
    pub(super) fn delete_document_annotations(
        &mut self,
        path: &Path,
        ids: &[u64],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Vec<Result<(), Failure>>, Failure> {
        let mut items = annotations::try_load_annotations(path)?;
        let pdf = files::is_pdf(path);
        let mut removed = Vec::new();
        let results: Vec<_> = ids.iter().map(|&id| {
            if pdf {
                return annotations::delete_pdf_note(&mut items, id);
            }
            let index = items.iter().position(|item| item.id == id).ok_or_else(|| {
                Failure::new("annotation_not_found", crate::i18n::tags::ERR_ANN_ID_NOT_FOUND.get())
            })?;
            removed.push(items.remove(index));
            Ok(())
        }).collect();
        if results.iter().all(Result::is_err) {
            return Ok(results);
        }
        let mut markdown_saved = false;
        if !removed.is_empty() && files::is_markdown(&path.to_string_lossy()) {
            let snapshot = self.markdown_snapshot(path)?;
            let extensions = crate::markdown::extensions::markdown_extensions(
                &self.math, crate::math::MathDisplaySize::Markdown, cx,
            );
            // Save the inline mark removal before deleting its anchor from the sidecar.
            if let Some(text) = annotations::remove_markdown_highlights(&snapshot.text, &removed, extensions)? {
                // Only a single cleared mark can be replayed in place by the visual editor.
                let single = match removed.as_slice() { [item] => Some(item), _ => None };
                if !self.save_markdown_snapshot(path, snapshot.target, &text, single, window, cx)? {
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
        Ok(results)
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

    pub(super) fn can_save_tab(&self, path: &str) -> bool {
        self.documents.open.contains_key(path)
            || self.documents.drawio_panes.contains_key(&PaneKey::tab(path))
    }

    pub(super) fn save_tab(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(doc) = self.documents.open.get_mut(path) {
            doc.buffer.unused = None;
            if let Err(error) = self.save_file(path, false, cx) {
                self.report(error, cx);
            } else if files::is_tex(Path::new(path))
                || Path::new(path)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("bib"))
            {
                self.refresh_latex_index(cx);
            }
        } else if let Some(pane) = self.documents.drawio_panes.get(&PaneKey::tab(path)).cloned() {
            pane.update(cx, |pane, cx| pane.save(cx));
        }
    }

    pub(super) fn save_active(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        let path = self.documents.focused_reading_document()
            .map(str::to_owned)
            .unwrap_or_else(|| self.documents.active.clone());
        self.save_tab(&path, cx);
    }
    pub(super) fn save_all(&mut self, cx: &mut Context<Self>) -> bool {
        match self.save_document_batch(save_batch::Policy::InOrder, cx) {
            Ok(()) => {
                self.refresh_latex_index(cx);
                true
            }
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
        self.cards.dismiss();
        self.graph.dismiss();
        self.database.dismiss();
        self.scholar.dismiss();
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
            && !self.cards.is_open()
            && !self.graph.is_open()
            && !self.database.is_open()
            && !self.scholar.is_open()
        {
            self.trash.dismiss();
            return;
        }
        self.trash.dismiss();
        self.cards.dismiss();
        self.graph.dismiss();
        self.database.dismiss();
        self.scholar.dismiss();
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
        self.close_document_pane(path, PaneRole::Tab, false, window, cx);
    }

    pub(super) fn remove_loose_file(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.tree.cancel_pending_selection(cx);
        self.close_document_pane(path, PaneRole::Tab, true, window, cx);
    }

    pub(super) fn close_other_tabs(&mut self, keep_path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut pending = self.documents.other_tabs(keep_path);
        if pending.is_empty() {
            return;
        }
        self.tree.cancel_pending_selection(cx);
        pending.reverse();
        self.close_tab_queue_reversed(pending, window, cx);
    }

    pub(super) fn close_all_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut pending = self.documents.tabs.clone();
        if pending.is_empty() {
            return;
        }
        self.tree.cancel_pending_selection(cx);
        pending.reverse();
        self.close_tab_queue_reversed(pending, window, cx);
    }

    fn close_tab_queue_reversed(
        &mut self,
        mut pending: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut batch = None;
        while let Some(path) = pending.pop() {
            if !self.documents.tabs.iter().any(|tab| tab == &path) {
                continue;
            }
            let has_other_pane = self.documents.reading_panes.iter().any(|pane| pane == &path);
            if !has_other_pane
                && (self.documents.open
                    .get(&path)
                    .is_some_and(|document| document.buffer.is_dirty())
                    || self.dialogs.has_response(Dialog::CloseTab))
            {
                let mut resume = pending.clone();
                resume.push(path.clone());
                match self.ask(
                    Dialog::CloseTab,
                    crate::i18n::workspace::dialog_close_unsaved_title(&path),
                    String::new(),
                    DialogButtons::SaveDiscardCancel,
                    cx,
                    move |app, window, cx| app.close_tab_queue_reversed(resume, window, cx),
                ) {
                    Some(rfd::MessageDialogResult::Yes) => match self.save_file(&path, false, cx) {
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
            self.finalize_close_document_pane(&path, PaneRole::Tab, has_other_pane, &mut batch, window, cx);
        }
    }

    fn close_document_pane(
        &mut self,
        path: &str,
        role: PaneRole,
        remove_from_list: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
                move |app, window, cx| app.close_document_pane(&retry_path, role, remove_from_list, window, cx),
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
        if remove_from_list {
            match storage::update_loose_files(|paths| { paths.remove(path); }) {
                Ok(paths) => self.projects.loose_files = paths,
                Err(error) => return self.report(error, cx),
            }
            if !self.documents.tabs.iter().any(|tab| tab == path) {
                cx.notify();
                return;
            }
        }
        self.finalize_close_document_pane(path, role, has_other_pane, &mut None, window, cx);
    }

    fn finalize_close_document_pane(
        &mut self,
        path: &str,
        role: PaneRole,
        has_other_pane: bool,
        batch: &mut Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.documents.history.as_ref().is_some_and(|h| h.path == path && h.role == role) {
            self.documents.history = None;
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
            self.recycle_unused_document(path, batch, cx);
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
            if !self.cards.is_open()
                && !self.graph.is_open()
                && !self.database.is_open()
                && !self.scholar.is_open()
                && !self.documents.active.is_empty()
            {
                self.focus_document_tab(&active, window, cx);
            }
        }
        if role == PaneRole::Tab && self.projects.directory().is_none() {
            self.mark_graph_dirty(cx);
        }
        if self.cards.is_open()
            || self.graph.is_open()
            || self.database.is_open()
            || self.scholar.is_open()
            || !self.promote_first_reading_pane_if_tabs_empty(true, window, cx)
        {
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
                document.buffer.history_group = None;
                document.buffer.replace_from_disk(disk);
                if !files::is_markdown(path) && !files::is_canvas(path) {
                    document.reload_editors(self.documents.reading_editors.get(path), window, cx);
                }
                self.documents.source_changed(path);
                self.sync_markdown_panes(path, window, cx);
                if files::is_card_markdown_path(path) {
                    self.mark_cards_dirty(cx);
                }
                cx.notify();
            }
            Err(error) => self.report(error, cx),
        }
    }
    pub(super) fn refresh_files(&mut self, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        self.reconcile_files(true, window, cx)
    }

    fn reconcile_files(&mut self, force_tree: bool, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        let root = self.projects.directory().map(Project::root_path);
        let had_watch_paths = !self.documents.document_watch.paths.is_empty();
        let watch_tree = self.documents.document_watch.tree;
        if had_watch_paths
            && self
                .documents
                .document_watch
                .self_echoes
                .filter_confirmed_echoes(&mut self.documents.document_watch.paths)
            && !force_tree
        {
            self.documents.document_watch.tree = false;
            return Ok(());
        }
        // An explicit tree mutation can race with a pending content-only watch batch.
        let refresh_tree = force_tree || self.documents.document_watch.paths.is_empty() || watch_tree;
        let previous: BTreeSet<String> = if refresh_tree {
            self.tree.files().iter().map(|file| file.path.clone()).collect()
        } else {
            BTreeSet::new()
        };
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
        if refresh_tree || changed.iter().any(|path| files::is_tex(path)) {
            self.build.invalidate_compile_target();
        }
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
        let mut card_changed = (refresh_tree && changed.is_empty())
            || changed_link_sources.iter().any(|key| files::is_card_markdown_path(key));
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
            self.schedule_rag_sync();
            self.mark_database_dirty(cx);
            self.refresh_scholar_imported_map(cx);
            self.refresh_latex_index(cx);
        } else if !changed.is_empty() {
            if changed.iter().any(|path| files::is_tex(path)
                || path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("bib")))
            {
                self.refresh_latex_index(cx);
            }
            self.schedule_rag_sync();
            for path in &changed {
                let key = if let Some(root) = &root {
                    path.strip_prefix(root)
                        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
                } else {
                    path.to_string_lossy().into_owned()
                };
                self.mark_database_file_dirty(&key, cx);
            }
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
            let previous = document.buffer.conflict().unwrap_or_else(|| document.buffer.saved());
            if let Some(disk) = &disk
                && previous.revision != disk.revision
                && files::supports_history(&document.path)
            {
                let result = storage::history_path(self.projects.directory().map(|p| p.id.as_str()))
                    .and_then(|database| {
                        let _guard = folio_history::lock_writer(&database)?;
                        folio_history::with_history(&database, |db| {
                            db.observe(&path, previous.text.as_bytes(), disk.text.as_bytes())
                        })
                        .map_err(io::Error::other)
                    });
                if let Err(error) = result {
                    self.report(format!("未能记录外部修改：{error}"), cx);
                }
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
                if files::is_card_markdown_path(&path) {
                    card_changed = true;
                }
            }
        }
        if card_changed {
            self.mark_cards_dirty(cx);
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
                .insert(key, self.new_pdf_pane(full, self.settings.pdf_default_two_page, window, cx));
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

    #[test]
    fn other_tabs_excludes_only_kept_tab_in_order() {
        let docs = docs_with(&["a.md", "b.md", "c.md"], &["a.md", "b.md", "c.md"]);
        assert_eq!(docs.other_tabs("b.md"), vec!["a.md", "c.md"]);
        assert!(docs_with(&["a.md"], &["a.md"]).other_tabs("a.md").is_empty());
    }

    #[test]
    fn special_primary_tab_keeps_side_by_side_reading_pane_visible() {
        let mut docs = docs_with(&["a.pdf"], &["a.pdf"]);
        docs.active = "a.pdf".to_owned();
        let tab_key = super::PaneKey::tab("a.pdf");
        let reading_key = super::PaneKey::reading("papers/ref.pdf");

        // When Scholar/Cards/Graph/Database occupies the primary tab slot, the primary tab is
        // hidden while the side-by-side reading pane stays visible.
        assert!(!docs.pane_is_visible(&tab_key, false, true, false));
        assert!(docs.pane_is_visible(&reading_key, false, true, false));

        // Zen mode or full-workspace occlusion hides the reading pane.
        assert!(!docs.pane_is_visible(&reading_key, true, true, false));
        assert!(!docs.pane_is_visible(&reading_key, false, true, true));

        // Normal mode shows both active tab and reading pane.
        assert!(docs.pane_is_visible(&tab_key, false, false, false));
        assert!(docs.pane_is_visible(&reading_key, false, false, false));
    }
}
