//! Folio native GPUI whiteboard pane built on `folio-canvas` (Boundless engine).

mod chrome;
mod icons;
mod input;
mod link_dialog;
mod note_card;
mod paint;
mod preview;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use super::CanvasDraft;

use folio_canvas::assets::{ImageCache, probe_image_dimensions};
use folio_canvas::export::{
    ExportFormat, ExportOptions, StickyCardExport, collect_export_elements, export_to_file,
};
use folio_canvas::platform::{init_pen_input, refresh_cursor};
use folio_canvas::render::cache::{RenderCache, TextCache};
use folio_canvas::render::{CanvasFontConfig, HANDWRITTEN_FONT, Handle, measure_text};
use folio_canvas::style::fit_image;
use folio_canvas::{
    ActiveTool, Camera, DEFAULT_FONT_SIZE, DragState, Element, ElementId, ElementKind, ElementLink,
    ElementStyle, History, KnowledgeAnchor, PointTarget, Scene, SceneFile, TextAlign,
    TextEditSession, WBounds, WPoint,
};
use gpui::{
    AnyElement, Bounds, EventEmitter, FocusHandle, Focusable, KeyBinding, MouseButton, Pixels,
    Point, Subscription, Window, actions, canvas, px,
};
use gpui_kit::{
    assets::IconName,
    component::input::{InputEvent, InputState},
    prelude::FluentBuilder,
    *,
};

use crate::i18n::canvas as i18n_canvas;
use crate::math::{MathDisplaySize, MathReady, MathRenderer};
use crate::theme::palette as active_palette;
use crate::ui::{RADIUS, SPACING};
use gpui_kit::base::text::MarkdownExtensions;

use link_dialog::{LinkDialogState, is_http_url};
use paint::{BoardItem, BoardPaint, paint_text_item, place_label};
use preview::ExcerptPreviewState;

actions!(
    folio_canvas_pane,
    [
        CanvasUndo,
        CanvasRedo,
        CanvasDelete,
        CanvasSelectAll,
        CanvasCopy,
        CanvasPaste,
        CanvasDuplicate,
        CanvasEditLink,
        CanvasFitView,
        CanvasZoomIn,
        CanvasZoomOut,
        CanvasEscape,
    ]
);

pub fn bind_shortcuts(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-z", CanvasUndo, Some("FolioCanvas")),
        KeyBinding::new("ctrl-shift-z", CanvasRedo, Some("FolioCanvas")),
        KeyBinding::new("ctrl-y", CanvasRedo, Some("FolioCanvas")),
        KeyBinding::new("delete", CanvasDelete, Some("FolioCanvas")),
        KeyBinding::new("backspace", CanvasDelete, Some("FolioCanvas")),
        KeyBinding::new("ctrl-a", CanvasSelectAll, Some("FolioCanvas")),
        KeyBinding::new("ctrl-c", CanvasCopy, Some("FolioCanvas")),
        KeyBinding::new("ctrl-v", CanvasPaste, Some("FolioCanvas")),
        KeyBinding::new("ctrl-d", CanvasDuplicate, Some("FolioCanvas")),
        KeyBinding::new("ctrl-k", CanvasEditLink, Some("FolioCanvas")),
        KeyBinding::new("ctrl-0", CanvasFitView, Some("FolioCanvas")),
        KeyBinding::new("ctrl-=", CanvasZoomIn, Some("FolioCanvas")),
        KeyBinding::new("ctrl--", CanvasZoomOut, Some("FolioCanvas")),
        KeyBinding::new("escape", CanvasEscape, Some("FolioCanvas")),
        KeyBinding::new("escape", CanvasEscape, Some("FolioCanvasEditing")),
    ]);
}

#[derive(Clone, Debug)]
pub struct CanvasExcerptDrag {
    pub source_full_path: PathBuf,
    pub anchor: KnowledgeAnchor,
    pub preview: String,
}

pub struct CanvasExcerptDragView {
    preview: String,
}

impl CanvasExcerptDragView {
    pub fn new(drag: &CanvasExcerptDrag) -> Self {
        Self {
            preview: drag.preview.chars().take(72).collect(),
        }
    }
}

impl Render for CanvasExcerptDragView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let palette = active_palette();
        let accent = gpui_kit::rgb(palette.accent);
        div()
            .w(px(230.))
            .px(SPACING.inset)
            .py(SPACING.stack_tight)
            .rounded(RADIUS.card)
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(accent)
            .shadow_md()
            .opacity(0.92)
            .flex()
            .items_start()
            .gap(SPACING.inline)
            .child(
                crate::ui::icon(IconName::LayoutGrid)
                    .size(px(13.))
                    .text_color(accent)
                    .mt(px(2.))
                    .flex_shrink_0(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .line_height(relative(1.45))
                    .text_color(gpui_kit::rgb(palette.text))
                    .child(if self.preview.is_empty() {
                        "拖入画布创建摘录".to_owned()
                    } else {
                        self.preview.clone()
                    }),
            )
    }
}

#[derive(Clone, Debug)]
pub enum CanvasEvent {
    Change(Arc<CanvasDraft>),
    Focus,
    FilesChanged,
    Notice(String),
    JumpToAnchor {
        anchor: Option<KnowledgeAnchor>,
        fallback_file: Option<String>,
        fallback_subpath: Option<String>,
    },
    OpenExternalUrl(String),
    DropExcerpt {
        drag: CanvasExcerptDrag,
        world_pos: (f32, f32),
    },
    RequestNotePicker {
        world_pos: (f32, f32),
    },
    RequestNewCard {
        world_pos: (f32, f32),
    },
    SaveCardNote {
        rel_path: String,
        body: String,
        color: crate::cards::CardColor,
        topics: Vec<String>,
    },
    RequestDocumentLinkPicker {
        element_id: ElementId,
    },
}

impl EventEmitter<CanvasEvent> for CanvasPane {}

pub(super) struct EditingState {
    pub(super) element_id: ElementId,
    pub(super) container_id: Option<ElementId>,
    pub(super) session: TextEditSession,
    pub(super) font_size: f64,
    pub(super) font_family: String,
    pub(super) wrap_width: Option<f64>,
    pub(super) min_height: Option<f64>,
    pub(super) text_align: TextAlign,
    pub(super) is_new: bool,
}

pub(super) struct StickyCardEditSession {
    pub(super) element_id: ElementId,
    pub(super) rel_path: String,
    pub(super) color: crate::cards::CardColor,
    pub(super) timestamp: i64,
    pub(super) topics: Vec<String>,
    pub(super) editor: Entity<markdown_editor::BlockEditorState>,
    pub(super) topic_input: Entity<InputState>,
    _sub: Subscription,
    _topic_sub: Subscription,
}

pub struct CanvasPane {
    file_path: PathBuf,
    published: Arc<CanvasDraft>,
    parse_error: Option<String>,

    pub(super) scene: Scene,
    pub(super) camera: Camera,
    pub(super) show_grid: bool,
    pub(super) canvas_background: Option<u32>,
    pub(super) history: History,

    pub(super) tool: ActiveTool,
    pub(super) tool_locked: bool,
    pub(super) style: ElementStyle,
    pub(super) font_size: f64,
    pub(super) font_family: String,
    pub(super) text_align: TextAlign,

    pub(super) selection: Vec<ElementId>,
    pub(super) drag: DragState,
    pub(super) draft: Option<Element>,
    pub(super) hover_point: Option<PointTarget>,
    pub(super) hover_handle: Option<Handle>,
    pub(super) hover_bind_target: Option<(ElementId, WPoint)>,
    pub(super) editing: Option<EditingState>,
    pub(super) selecting_text: bool,
    pub(super) note_card_editor: Option<(ElementId, Entity<InputState>)>,
    note_card_editor_sub: Option<Subscription>,
    pub(super) sticky_card_editor: Option<StickyCardEditSession>,
    link_dialog: Option<LinkDialogState>,
    pub(super) context_menu: Option<(Point<Pixels>, WPoint)>,
    pub(super) more_menu_open: bool,
    pub(super) stroke_palette_open: bool,
    pub(super) bg_palette_open: bool,
    pub(super) opacity_track_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) dragging_opacity: bool,
    pub(super) opacity_recorded: bool,
    pub(super) last_click: Option<(Instant, Point<Pixels>, Option<ElementId>)>,
    clipboard_elements: Vec<Element>,
    #[cfg(windows)]
    clipboard_sequence: u32,
    #[cfg(not(windows))]
    clipboard_text_snapshot: Option<String>,

    pending_measure: Vec<ElementId>,
    pending_focus_id: Option<ElementId>,
    needs_initial_fit: bool,
    pub(super) space_pressed: bool,
    pub(super) viewport_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) focus_handle: FocusHandle,

    pub(super) render_cache: RenderCache,
    grid_cache: folio_canvas::render::DotGrid,
    pub(super) text_cache: TextCache,
    pub(super) image_cache: ImageCache,

    pub(super) md_extensions: MarkdownExtensions,
    math: Entity<MathRenderer>,
    _math_sub: Subscription,
    pub(super) normalized_md_cache: RefCell<HashMap<String, SharedString>>,
    card_resolver: Option<crate::cards::CardContentResolver>,
    pub(super) card_use_handwritten: bool,
    pub(super) markdown_font: String,
    pub(super) pointer_velocity: crate::ui::PointerVelocityTracker,
    pub(super) last_mouse_pos: Option<Point<Pixels>>,
    excerpt_preview: Option<ExcerptPreviewState>,
    excerpt_preview_pending: Option<ElementId>,
    excerpt_preview_clock: crate::ui::HoverIntentClock,
    excerpt_preview_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    excerpt_preview_safe_triangle: Option<crate::ui::SafeTriangle>,
    excerpt_preview_swap: Option<crate::ui::InPlaceSwap>,
    excerpt_preview_last_origin: Option<Point<Pixels>>,
}

impl Focusable for CanvasPane {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl CanvasPane {
    pub fn new(
        published: Arc<CanvasDraft>,
        file_path: PathBuf,
        math: Entity<MathRenderer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        init_pen_input(window);
        let md_extensions = crate::markdown::extensions::preview_markdown_extensions(
            &math,
            MathDisplaySize::Ai,
            cx,
        );
        let math_sub = cx.subscribe(&math, |_, _, event: &MathReady, cx| {
            if matches!(event, MathReady::Ready) {
                cx.notify();
            }
        });
        let (scene, camera, show_grid, canvas_background, parse_error, needs_fit) =
            match &published.file {
                Ok(file) => {
                    let needs_fit =
                        !file.elements.is_empty() && file.camera == Camera::default();
                    (
                        Scene::from_elements(file.elements.clone()),
                        file.camera,
                        file.show_grid,
                        file.background,
                        None,
                        needs_fit,
                    )
                }
                Err(err) => (
                    Scene::new(),
                    Camera::default(),
                    false,
                    None,
                    Some(i18n_canvas::err_json_parse(&err)),
                    false,
                ),
            };

        let pending_measure: Vec<ElementId> = scene
            .elements()
            .iter()
            .filter(|e| e.is_text() && e.bounds.w <= 1.0)
            .map(|e| e.id)
            .collect();

        Self {
            file_path,
            published,
            parse_error,
            scene,
            camera,
            show_grid,
            canvas_background,
            history: History::new(),
            tool: ActiveTool::Select,
            tool_locked: false,
            style: ElementStyle::default(),
            font_size: DEFAULT_FONT_SIZE,
            font_family: HANDWRITTEN_FONT.to_owned(),
            text_align: TextAlign::Left,
            selection: Vec::new(),
            drag: DragState::Idle,
            draft: None,
            hover_point: None,
            hover_handle: None,
            hover_bind_target: None,
            editing: None,
            selecting_text: false,
            note_card_editor: None,
            note_card_editor_sub: None,
            sticky_card_editor: None,
            link_dialog: None,
            context_menu: None,
            more_menu_open: false,
            stroke_palette_open: false,
            bg_palette_open: false,
            opacity_track_bounds: Rc::new(Cell::new(Bounds::default())),
            dragging_opacity: false,
            opacity_recorded: false,
            last_click: None,
            clipboard_elements: Vec::new(),
            #[cfg(windows)]
            clipboard_sequence: 0,
            #[cfg(not(windows))]
            clipboard_text_snapshot: None,
            pending_measure,
            pending_focus_id: None,
            needs_initial_fit: needs_fit,
            space_pressed: false,
            viewport_bounds: Rc::new(Cell::new(Bounds::default())),
            focus_handle: cx.focus_handle(),
            render_cache: RenderCache::new(),
            grid_cache: Default::default(),
            text_cache: TextCache::new(),
            image_cache: ImageCache::new(),
            md_extensions,
            math,
            _math_sub: math_sub,
            normalized_md_cache: RefCell::new(HashMap::new()),
            card_resolver: None,
            card_use_handwritten: true,
            markdown_font: String::new(),
            pointer_velocity: crate::ui::PointerVelocityTracker::new(),
            last_mouse_pos: None,
            excerpt_preview: None,
            excerpt_preview_pending: None,
            excerpt_preview_clock: crate::ui::HoverIntentClock::new(),
            excerpt_preview_bounds: Rc::new(Cell::new(None)),
            excerpt_preview_safe_triangle: None,
            excerpt_preview_swap: None,
            excerpt_preview_last_origin: None,
        }
    }

    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    pub fn with_card_resolver(mut self, resolver: crate::cards::CardContentResolver) -> Self {
        self.card_resolver = Some(resolver);
        self
    }

    pub fn with_card_appearance(mut self, use_handwritten: bool, markdown_font: String) -> Self {
        self.card_use_handwritten = use_handwritten;
        self.markdown_font = markdown_font;
        self
    }

    pub fn apply_card_appearance(
        &mut self,
        use_handwritten: bool,
        markdown_font: String,
        cx: &mut Context<Self>,
    ) {
        if self.card_use_handwritten != use_handwritten || self.markdown_font != markdown_font {
            self.card_use_handwritten = use_handwritten;
            self.markdown_font = markdown_font;
            cx.notify();
        }
    }

    pub fn notify_cards_changed(&mut self, cx: &mut Context<Self>) {
        self.normalized_md_cache.borrow_mut().clear();
        cx.notify();
    }

    pub(super) fn resolve_card_doc(
        &self,
        rel_path: &str,
        cx: &App,
    ) -> Option<crate::cards::CardDocument> {
        self.card_resolver.as_ref()?(rel_path, cx)
    }

    pub fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.file_path = path;
        self.image_cache.clear();
        cx.notify();
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    #[allow(dead_code)]
    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
            || self.note_card_editor.is_some()
            || self.sticky_card_editor.is_some()
            || self.link_dialog.is_some()
            || !self.drag.is_idle()
    }

    fn has_active_overlay_editor(&self) -> bool {
        self.editing.is_some()
            || self.note_card_editor.is_some()
            || self.sticky_card_editor.is_some()
            || self.link_dialog.is_some()
    }

    pub fn canvas_font_config(&self) -> CanvasFontConfig {
        let (ui_font, cjk_fallback) = crate::theme::ui_font_pair();
        CanvasFontConfig {
            ui_font,
            cjk_fallback,
            handwritten_font: crate::theme::handwritten_font(),
        }
    }

    /// Clear shaped text cache and re-measure when interface/fallback font settings change.
    pub fn refresh_typography(&mut self, cx: &mut Context<Self>) {
        self.text_cache.clear();
        cx.notify();
    }

    pub fn is_current_draft(&self, draft: &Arc<CanvasDraft>) -> bool {
        Arc::ptr_eq(&self.published, draft)
    }

    pub fn show_grid(&self) -> bool {
        self.show_grid
    }

    pub fn toggle_grid(&mut self, cx: &mut Context<Self>) {
        if self.parse_error.is_some() {
            return;
        }
        self.show_grid = !self.show_grid;
        self.emit_change(cx);
        cx.notify();
    }

    pub fn to_json_pretty(&self) -> String {
        if self.parse_error.is_some() {
            return self.published.text().to_owned();
        }
        SceneFile::new(
            &self.scene,
            self.camera,
            self.show_grid,
            self.canvas_background,
        )
        .to_json_pretty()
        .expect("canvas scene serializes")
    }

    #[allow(dead_code)]
    pub fn selected_ids(&self) -> Vec<String> {
        self.selection.iter().map(|id| id.to_string()).collect()
    }

    pub fn sync_draft(&mut self, draft: Arc<CanvasDraft>, cx: &mut Context<Self>) {
        if self.is_current_draft(&draft) {
            return;
        }
        self.published = draft;
        match &self.published.file {
            Ok(file) => {
                if !file.same_elements(self.scene.elements()) {
                    self.history.clear();
                    self.drag = DragState::Idle;
                    self.draft = None;
                    self.scene = Scene::from_elements(file.elements.clone());
                    self.render_cache.retain_scene(&self.scene);
                }
                self.show_grid = file.show_grid;
                self.canvas_background = file.background;
                self.parse_error = None;
                self.selection.retain(|id| self.scene.get(*id).is_some());
                self.editing = None;
                self.selecting_text = false;
                self.note_card_editor = None;
                self.note_card_editor_sub = None;
                self.sticky_card_editor = None;
            }
            Err(err) => {
                self.parse_error = Some(i18n_canvas::err_json_parse(&err));
            }
        }
        cx.notify();
    }

    pub fn add_anchor_node(
        &mut self,
        note: String,
        anchor: KnowledgeAnchor,
        world_pos: Option<(f32, f32)>,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        if let Some(error) = &self.parse_error {
            return Err(error.clone());
        }
        self.history.record(&self.scene);
        let origin = match world_pos {
            Some((x, y)) => WPoint::new(f64::from(x), f64::from(y)),
            None => self.scene.next_free_origin(),
        };
        let mut style = ElementStyle::default();
        style.background = None;
        let is_card = crate::files::is_card_markdown_path(anchor.target_path());
        let mut el = Element::new_note_card(origin, anchor, Some(note), style);
        if is_card {
            el.bounds.w = 264.0;
            el.bounds.h = 176.0;
        }
        let id = self.scene.add(el);
        self.selection = vec![id];
        self.pending_focus_id = Some(id);
        self.emit_change(cx);
        cx.notify();
        Ok(id.to_string())
    }

    /// Add a `.card.md` sticky node using a pre-resolved `CardDocument` (avoiding re-entrant
    /// `Workspace` reads during `Workspace::update`) and optionally enter in-place editing.
    pub fn add_card_node(
        &mut self,
        card: crate::cards::CardDocument,
        world_pos: (f32, f32),
        edit_immediately: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        if let Some(error) = &self.parse_error {
            return Err(error.clone());
        }
        self.history.record(&self.scene);
        let origin = WPoint::new(f64::from(world_pos.0), f64::from(world_pos.1));
        let mut style = ElementStyle::default();
        style.background = None;
        let anchor = KnowledgeAnchor::MarkdownFile {
            path: card.rel_path.clone(),
        };
        let mut el = Element::new_note_card(origin, anchor, None, style);
        el.bounds.w = 264.0;
        let chars = card.metrics.effective_chars;
        let lines = card.body.lines().count().max(1);
        let est_lines = ((chars as f64 / 18.0).ceil()).max(lines as f64);
        let topics_h = if card.topics.is_empty() { 0.0 } else { 26.0 };
        el.bounds.h = (64.0 + est_lines * 23.0 + topics_h).clamp(144.0, 300.0);
        let id = self.scene.add(el);
        self.selection = vec![id];
        self.pending_focus_id = Some(id);
        self.emit_change(cx);
        if edit_immediately {
            let rel_path = card.rel_path.clone();
            self.begin_sticky_card_edit(id, rel_path, Some(card), window, cx);
        } else {
            cx.notify();
        }
        Ok(id.to_string())
    }

    pub fn focus_node(&mut self, node_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.scene.find_by_id_str(node_id) {
            self.selection = vec![id];
            self.pending_focus_id = Some(id);
            let vp = self.viewport_bounds.get();
            if f32::from(vp.size.width) > 10.0
                && let Some(el) = self.scene.get(id)
            {
                self.camera.focus_bounds(el.bounds, vp.size);
                self.pending_focus_id = None;
            }
            self.focus_handle.focus(window, cx);
            cx.notify();
        }
    }

    pub fn relocate_paths(
        &mut self,
        moves: &[(String, String)],
        is_folder: bool,
        cx: &mut Context<Self>,
    ) -> Option<Arc<CanvasDraft>> {
        self.history.relocate_paths(moves, is_folder);
        for el in &mut self.clipboard_elements {
            el.relocate_paths(moves, is_folder);
        }
        if self.parse_error.is_some() || !self.scene.relocate_paths(moves, is_folder) {
            return None;
        }
        self.published = CanvasDraft::new(SceneFile::new(&self.scene, self.camera,
            self.show_grid, self.canvas_background));
        cx.notify();
        Some(self.published.clone())
    }

    pub fn export_to(
        &mut self,
        format: ExportFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(error) = &self.parse_error {
            cx.emit(CanvasEvent::Notice(error.clone()));
            return;
        }
        if self.scene.elements().is_empty() {
            cx.emit(CanvasEvent::Notice(
                i18n_canvas::ERR_EXPORT_EMPTY.get().to_owned(),
            ));
            return;
        }
        let default_stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("canvas");
        let default_name = format!("{default_stem}.{}", format.ext());
        let start_dir = self
            .file_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let picker = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_directory(&start_dir)
            .set_file_name(&default_name)
            .add_filter(format.ext().to_uppercase(), &[format.ext()]);

        let scene = self.scene.clone();
        let bg = self.canvas_background;
        let selected = self.selection.clone();
        let palette = active_palette();
        let default_bg = if palette.is_dark() { 0x1e1d1b } else { 0xf7f7f5 };
        let dark_mode = palette.is_dark();
        let font_cfg = self.canvas_font_config();
        let mut sticky_cards: HashMap<String, StickyCardExport> = HashMap::new();
        for el in scene.elements() {
            if let ElementKind::NoteCard { anchor, .. } = &el.kind
                && crate::files::is_card_markdown_path(anchor.target_path())
            {
                let key = anchor.target_path().replace('\\', "/");
                if sticky_cards.contains_key(&key) {
                    continue;
                }
                if let Some(doc) = self.resolve_card_doc(&key, cx) {
                    let paper = doc.color.paper(dark_mode);
                    sticky_cards.insert(
                        key,
                        StickyCardExport {
                            badge: crate::i18n::cards::EMBED_BADGE.get().to_owned(),
                            bg: paper.bg,
                            border: paper.border,
                            text: paper.text,
                            muted: paper.muted,
                            lines: crate::cards::card_plain_lines(&doc.body),
                            topics: doc.topics.clone(),
                            use_handwritten: self.card_use_handwritten,
                        },
                    );
                }
            }
        }
        let pane = cx.entity();

        cx.spawn_in(window, async move |_, cx| {
            let Some(handle) = picker.save_file().await else {
                return;
            };
            let dest = handle.path().to_path_buf();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let usvg_opts = crate::svg::usvg_options();
                    let opts = ExportOptions {
                        canvas_dir: &start_dir,
                        default_bg,
                        dark_mode,
                        selected: &selected,
                        font_cfg: &font_cfg,
                        sticky_cards: (!sticky_cards.is_empty()).then_some(&sticky_cards),
                    };
                    export_to_file(&scene, bg, &opts, format, &dest, &usvg_opts)
                        .map(|_| dest)
                })
                .await;
            let _ = pane.update_in(cx, |_, _, cx| match result {
                Ok(dest) => {
                    let name = dest
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| dest.display().to_string());
                    cx.emit(CanvasEvent::Notice(format!("已导出：{name}")));
                    cx.emit(CanvasEvent::FilesChanged);
                }
                Err(err) => {
                    cx.emit(CanvasEvent::Notice(format!("导出失败：{err}")));
                }
            });
        })
        .detach();
    }

    pub fn insert_image_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_title(i18n_canvas::DIALOG_INSERT_IMAGE.get())
            .add_filter(
                i18n_canvas::IMAGE_FILTER_LABEL.get(),
                &["png", "jpg", "jpeg", "webp", "gif", "svg"],
            );
        let canvas_path = self.file_path.clone();
        let pane = cx.entity();
        cx.spawn_in(window, async move |_, cx| {
            let Some(handle) = picker.pick_file().await else {
                return;
            };
            let source = handle.path().to_path_buf();
            let canvas_dir = canvas_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
            let copied: Result<(String, PathBuf, bool), String> = (|| {
                if source.starts_with(&canvas_dir) {
                    let rel = crate::image::markdown_relative_image_ref(&canvas_path, &source);
                    return Ok((rel, source, false));
                }
                let target_dir = crate::image::markdown_paste_image_dir(&canvas_path);
                std::fs::create_dir_all(&target_dir)
                    .map_err(|e| i18n_canvas::err_create_image_dir(&e.to_string()))?;
                let dest = unique_image_destination(&target_dir, &source);
                std::fs::copy(&source, &dest)
                    .map_err(|e| i18n_canvas::err_copy_image(&e.to_string()))?;
                let rel = crate::image::markdown_relative_image_ref(&canvas_path, &dest);
                Ok((rel, dest, true))
            })();
            let _ = pane.update_in(cx, |pane, _, cx| match copied {
                Ok((rel, full_path, created_file)) => {
                    pane.add_image_element(rel, &full_path, cx);
                    if created_file {
                        cx.emit(CanvasEvent::FilesChanged);
                    }
                }
                Err(err) => {
                    cx.emit(CanvasEvent::Notice(err));
                }
            });
        })
        .detach();
    }

    pub fn add_image_element(
        &mut self,
        rel_asset: String,
        full_path: &Path,
        cx: &mut Context<Self>,
    ) {
        let (iw, ih) = probe_image_dimensions(full_path).unwrap_or((360.0, 240.0));
        let (w, h) = fit_image(iw, ih, 420.0, 360.0);
        let center = self.viewport_center_world();
        self.history.record(&self.scene);
        let el = Element::new(
            ElementKind::Image { asset: rel_asset },
            WBounds::new(center.x - w / 2.0, center.y - h / 2.0, w, h),
            ElementStyle::default(),
        );
        let id = self.scene.add(el);
        self.selection = vec![id];
        self.emit_change(cx);
        cx.notify();
    }

    pub fn paste_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(windows)]
        let unchanged = self.clipboard_sequence == folio_canvas::platform::clipboard_sequence();
        #[cfg(not(windows))]
        let unchanged = cx.read_from_clipboard().and_then(|i| i.text()) == self.clipboard_text_snapshot;
        if !self.clipboard_elements.is_empty() && unchanged {
            self.paste_copied_elements(cx);
            return;
        }
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        // 2. Clipboard images -> save into paste folder next to canvas.
        let target_dir = crate::image::markdown_paste_image_dir(&self.file_path);
        match crate::image::save_clipboard_images_to_dir(&item, &target_dir) {
            Ok(saved) if !saved.is_empty() => {
                for saved_path in saved {
                    let rel =
                        crate::image::markdown_relative_image_ref(&self.file_path, &saved_path);
                    self.add_image_element(rel, &saved_path, cx);
                }
                cx.emit(CanvasEvent::FilesChanged);
                return;
            }
            Err(err) => {
                cx.emit(CanvasEvent::Notice(err));
                return;
            }
            Ok(_) => {}
        }
        // 3. External URL -> attach to single selected non-card element, or create a LinkCard!
        if let Some(text) = item.text().filter(|t| !t.trim().is_empty()) {
            let trimmed = text.trim();
            if is_http_url(trimmed) {
                if self.selection.len() == 1
                    && let Some(el) = self.scene.get(self.selection[0])
                    && !el.is_card()
                {
                    let target_id = el.id;
                    self.set_element_link(
                        target_id,
                        Some(ElementLink::external(trimmed.to_owned(), None)),
                        cx,
                    );
                    return;
                }
                self.add_link_card(trimmed.to_owned(), None, None, None, cx);
                return;
            }

            // 4. Plain text -> insert as a standalone Text element at viewport center.
            self.history.record(&self.scene);
            let center = self.viewport_center_world();
            let font_cfg = self.canvas_font_config();
            let (w, h) = measure_text(
                &text,
                self.font_size,
                Some(420.0),
                None,
                &self.font_family,
                &font_cfg,
                window,
            );
            let mut style = self.style.clone();
            style.background = None;
            let mut el = Element::new_text(
                WPoint::new(center.x - w / 2.0, center.y - h / 2.0),
                text,
                self.font_size,
                self.font_family.clone(),
                self.text_align,
                style,
            );
            el.bounds.w = w.max(20.0);
            el.bounds.h = h.max(20.0);
            if let ElementKind::Text { wrap_width, .. } = &mut el.kind {
                *wrap_width = Some(420.0);
            }
            let id = self.scene.add(el);
            self.selection = vec![id];
            self.emit_change(cx);
            cx.notify();
        }
    }

    // --- Internal editing, style, layer & viewport helpers ---------------

    pub(super) fn viewport_center_world(&self) -> WPoint {
        let vp = self.viewport_bounds.get();
        if f32::from(vp.size.width) <= 10.0 || f32::from(vp.size.height) <= 10.0 {
            return self.scene.next_free_origin();
        }
        self.camera.center_world(vp.size)
    }

    pub(super) fn set_tool(&mut self, tool: ActiveTool, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.commit_text_edit(window, cx);
        }
        if matches!(self.drag, DragState::Erasing { .. }) {
            self.drag = DragState::Idle;
        }
        self.tool = tool;
        self.context_menu = None;
        refresh_cursor(window, self.cursor_style());
        cx.notify();
    }

    pub(super) fn begin_opacity_drag(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        self.dragging_opacity = true;
        self.opacity_recorded = false;
        self.update_opacity_from_point(pos, cx);
    }

    pub(super) fn update_opacity_from_point(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let track = self.opacity_track_bounds.get();
        let w = f32::from(track.size.width).max(1.0);
        let frac = ((f32::from(pos.x - track.origin.x)) / w).clamp(0.0, 1.0);
        // Snap to 5% increments for clean values while staying smooth.
        let snapped = (frac * 20.0).round() / 20.0;
        if (self.style.opacity - snapped).abs() < 0.001 {
            return;
        }
        self.style.opacity = snapped;
        if !self.selection.is_empty() {
            if !self.opacity_recorded {
                self.history.record(&self.scene);
                self.opacity_recorded = true;
            }
            let selected: std::collections::HashSet<_> = self.selection.iter().copied().collect();
            for el in self.scene.elements_mut() {
                if selected.contains(&el.container_id().unwrap_or(el.id)) {
                    Arc::make_mut(el).style.opacity = snapped;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn finish_opacity_drag(&mut self, cx: &mut Context<Self>) {
        self.dragging_opacity = false;
        if self.opacity_recorded {
            self.opacity_recorded = false;
            self.emit_change(cx);
        }
        cx.notify();
    }

    pub(super) fn sync_style_from_selection(&mut self) {
        let Some(first) = self.selection.first().and_then(|id| self.scene.get(*id)) else {
            return;
        };
        self.style = first.style.clone();
        if let ElementKind::Text {
            font_size,
            font_family,
            text_align,
            ..
        } = &first.kind
        {
            self.font_size = *font_size;
            self.font_family = font_family.clone();
            self.text_align = *text_align;
        }
    }

    pub(super) fn apply_style_to_selection(
        &mut self,
        f: impl Fn(&mut ElementStyle),
        cx: &mut Context<Self>,
    ) {
        f(&mut self.style);
        if self.selection.is_empty() {
            cx.notify();
            return;
        }
        self.history.record(&self.scene);
        let selected: std::collections::HashSet<_> = self.selection.iter().copied().collect();
        for el in self.scene.elements_mut() {
            if selected.contains(&el.id) {
                f(&mut Arc::make_mut(el).style);
            }
        }
        self.emit_change(cx);
        cx.notify();
    }

    pub(super) fn set_font_size(&mut self, size_w: f64, window: &Window, cx: &mut Context<Self>) {
        self.font_size = size_w;
        self.update_selected_text_props(
            |fs, _, _| *fs = size_w,
            window,
            cx,
        );
    }

    pub(super) fn set_font_family(
        &mut self,
        family: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.font_family = family.to_owned();
        let fam = family.to_owned();
        self.update_selected_text_props(
            |_, ff, _| *ff = fam.clone(),
            window,
            cx,
        );
    }

    pub(super) fn set_text_align(
        &mut self,
        align: TextAlign,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.text_align = align;
        self.update_selected_text_props(
            |_, _, ta| *ta = align,
            window,
            cx,
        );
    }

    fn update_selected_text_props(
        &mut self,
        mutate: impl Fn(&mut f64, &mut String, &mut TextAlign),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ed) = self.editing.as_mut() {
            mutate(&mut ed.font_size, &mut ed.font_family, &mut ed.text_align);
            cx.notify();
            return;
        }
        let target_ids: Vec<ElementId> = self
            .selection
            .iter()
            .filter_map(|id| {
                let el = self.scene.get(*id)?;
                if el.is_text() {
                    Some(*id)
                } else {
                    self.scene.bound_label_of(*id)
                }
            })
            .collect();
        if target_ids.is_empty() {
            cx.notify();
            return;
        }
        self.history.record(&self.scene);
        let font_cfg = self.canvas_font_config();
        for tid in target_ids {
            let cid = self.scene.get(tid).and_then(|e| e.container_id());
            let cb = cid.and_then(|c| self.scene.get(c)).map(|c| c.bounds);
            if let Some(el) = self.scene.get_mut(tid)
                && let ElementKind::Text {
                    text,
                    font_size,
                    font_family,
                    wrap_width,
                    min_height,
                    text_align,
                    ..
                } = &mut el.kind
            {
                mutate(font_size, font_family, text_align);
                let (mut w, h) = measure_text(
                    text,
                    *font_size,
                    *wrap_width,
                    *min_height,
                    font_family,
                    &font_cfg,
                    window,
                );
                if cid.is_none()
                    && let Some(ww) = *wrap_width
                {
                    w = ww.max(w);
                }
                el.bounds.w = w.max(8.0);
                el.bounds.h = h.max(8.0);
                if let Some(cb) = cb {
                    place_label(&mut el.bounds, cb, *text_align);
                }
            }
        }
        self.emit_change(cx);
        cx.notify();
    }

    pub(super) fn begin_edit_note_card(
        &mut self,
        id: ElementId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(rel_path) = self.scene.get(id).and_then(|e| match &e.kind {
            ElementKind::NoteCard { anchor, .. }
                if crate::files::is_card_markdown_path(anchor.target_path()) =>
            {
                Some(anchor.target_path().to_owned())
            }
            _ => None,
        }) {
            self.begin_sticky_card_edit(id, rel_path, None, window, cx);
            return;
        }
        let initial = match self.scene.get(id).map(|e| &e.kind) {
            Some(ElementKind::NoteCard { note, .. })
            | Some(ElementKind::LinkCard { note, .. }) => note.clone().unwrap_or_default(),
            _ => return,
        };
        let input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("输入卡片备注…");
            st.set_value(initial, window, cx);
            st.focus(window, cx);
            st
        });
        let sub = cx.subscribe_in(&input, window, |pane, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                pane.commit_note_card_edit(true, window, cx);
            }
        });
        self.note_card_editor = Some((id, input));
        self.note_card_editor_sub = Some(sub);
        cx.notify();
    }

    pub(super) fn commit_note_card_edit(
        &mut self,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, input)) = self.note_card_editor.take() else {
            return;
        };
        self.note_card_editor_sub = None;
        if save {
            let val = input.read(cx).value().trim().to_owned();
            let next_note = (!val.is_empty()).then_some(val);
            let changed = match self.scene.get(id).map(|e| &e.kind) {
                Some(ElementKind::NoteCard { note, .. })
                | Some(ElementKind::LinkCard { note, .. }) => *note != next_note,
                _ => false,
            };
            if changed {
                self.history.record(&self.scene);
                if let Some(el) = self.scene.get_mut(id) {
                    match &mut el.kind {
                        ElementKind::NoteCard { note, .. }
                        | ElementKind::LinkCard { note, .. } => {
                            *note = next_note;
                        }
                        _ => {}
                    }
                }
                self.emit_change(cx);
            }
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(super) fn begin_sticky_card_edit(
        &mut self,
        element_id: ElementId,
        rel_path: String,
        initial_card: Option<crate::cards::CardDocument>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_excerpt_preview(cx);
        let card_doc = initial_card.or_else(|| self.resolve_card_doc(&rel_path, cx));
        let color = card_doc
            .as_ref()
            .map_or(crate::cards::CardColor::Wheat, |c| c.color);
        let timestamp = card_doc.as_ref().map_or(0, |c| c.sort_timestamp);
        let topics = card_doc
            .as_ref()
            .map(|c| c.topics.clone())
            .unwrap_or_default();
        let initial_body = card_doc.map(|c| c.body).unwrap_or_default();
        let palette = active_palette();
        let style = crate::cards::sticky::StickyCardStyle::resolve(
            color,
            palette,
            self.card_use_handwritten,
            &self.markdown_font,
            crate::cards::sticky::StickySurfaceMode::CanvasNode,
        );
        let editor = crate::cards::sticky::new_tweet_card_editor(
            &self.math,
            &style,
            palette,
            window,
            cx,
        );
        editor.update(cx, |ed, cx| {
            let _ = ed.set_source(&initial_body, cx);
        });
        let sub = cx.subscribe_in(
            &editor,
            window,
            |pane, _, ev: &markdown_editor::BlockEditorEvent, window, cx| match ev {
                markdown_editor::BlockEditorEvent::SubmitRequested => {
                    pane.commit_sticky_card_edit(true, window, cx);
                }
                markdown_editor::BlockEditorEvent::Changed { .. } => cx.notify(),
                _ => {}
            },
        );
        let topic_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::cards::TOPIC_INPUT_PLACEHOLDER.get())
        });
        let topic_sub = cx.subscribe_in(&topic_input, window, |pane, input, ev: &InputEvent, window, cx| {
            let commit_input = |pane: &mut Self, input: &Entity<InputState>, val: &str, window: &mut Window, cx: &mut Context<Self>| {
                let added = pane
                    .sticky_card_editor
                    .as_mut()
                    .is_some_and(|session| crate::cards::push_topics_from_input(&mut session.topics, val));
                if added {
                    input.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                    let keep_focus = input.clone();
                    window.defer(cx, move |window, cx| {
                        keep_focus.update(cx, |s, cx| s.focus(window, cx));
                    });
                }
                cx.notify();
            };
            match ev {
                InputEvent::Change => {
                    let val = input.read(cx).value();
                    let has_sep = val.contains([',', '，', ';', '；'])
                        || (val.ends_with(' ') && !val.trim().is_empty());
                    if has_sep {
                        commit_input(pane, input, &val, window, cx);
                    } else {
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let val = input.read(cx).value();
                    if !val.trim().is_empty() {
                        commit_input(pane, input, &val, window, cx);
                    }
                }
                _ => {}
            }
        });
        self.sticky_card_editor = Some(StickyCardEditSession {
            element_id,
            rel_path,
            color,
            timestamp,
            topics,
            editor: editor.clone(),
            topic_input,
            _sub: sub,
            _topic_sub: topic_sub,
        });
        window.defer(cx, move |window, cx| {
            editor.update(cx, |ed, cx| ed.focus(window, cx));
        });
        cx.notify();
    }

    pub(super) fn set_sticky_card_edit_color(
        &mut self,
        color: crate::cards::CardColor,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.sticky_card_editor.as_mut() else {
            return;
        };
        session.color = color;
        let palette = active_palette();
        let style = crate::cards::sticky::StickyCardStyle::resolve(
            color,
            palette,
            self.card_use_handwritten,
            &self.markdown_font,
            crate::cards::sticky::StickySurfaceMode::CanvasNode,
        );
        crate::cards::sticky::sync_tweet_card_editor_style(&session.editor, &style, palette, cx);
        cx.notify();
    }

    pub(super) fn remove_sticky_card_edit_topic(&mut self, topic: &str, cx: &mut Context<Self>) {
        let Some(session) = self.sticky_card_editor.as_mut() else {
            return;
        };
        session.topics.retain(|t| !t.eq_ignore_ascii_case(topic));
        cx.notify();
    }

    pub(super) fn commit_sticky_card_edit(
        &mut self,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut session) = self.sticky_card_editor.take() else {
            return;
        };
        if save {
            let pending = session.topic_input.read(cx).value();
            crate::cards::push_topics_from_input(&mut session.topics, &pending);
            let body = session.editor.read(cx).model().source();
            cx.emit(CanvasEvent::SaveCardNote {
                rel_path: session.rel_path,
                body,
                color: session.color,
                topics: session.topics,
            });
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(super) fn delete_selection(&mut self, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            return;
        }
        self.history.record(&self.scene);
        self.scene.remove_selection(&self.selection.drain(..).collect());
        self.render_cache.retain_scene(&self.scene);
        self.emit_change(cx);
        cx.notify();
    }

    pub(super) fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection = self
            .scene
            .elements()
            .iter()
            .filter(|e| e.container_id().is_none())
            .map(|e| e.id)
            .collect();
        cx.notify();
    }

    pub(super) fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            return;
        }
        let copied: Vec<_> = collect_export_elements(&self.scene, &self.selection)
            .into_iter().cloned().collect();
        if !copied.is_empty() {
            self.clipboard_elements = copied;
            #[cfg(windows)]
            {
                self.clipboard_sequence = folio_canvas::platform::clipboard_sequence();
            }
            #[cfg(not(windows))]
            {
                self.clipboard_text_snapshot = cx.read_from_clipboard().and_then(|i| i.text());
            }
            cx.notify();
        }
    }

    pub(super) fn duplicate_selection(&mut self, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            return;
        }
        self.copy_selection(cx);
        self.paste_copied_elements(cx);
    }

    fn paste_copied_elements(&mut self, cx: &mut Context<Self>) {
        if self.clipboard_elements.is_empty() {
            return;
        }
        self.history.record(&self.scene);
        self.selection = self.scene.paste(&self.clipboard_elements, 24.0, 24.0);
        self.emit_change(cx);
        cx.notify();
    }

    pub(super) fn undo(&mut self, cx: &mut Context<Self>) {
        if self.history.undo(&mut self.scene) {
            self.render_cache.retain_scene(&self.scene);
            self.selection.retain(|id| self.scene.get(*id).is_some());
            self.emit_change(cx);
            cx.notify();
        }
    }

    pub(super) fn redo(&mut self, cx: &mut Context<Self>) {
        if self.history.redo(&mut self.scene) {
            self.render_cache.retain_scene(&self.scene);
            self.selection.retain(|id| self.scene.get(*id).is_some());
            self.emit_change(cx);
            cx.notify();
        }
    }

    pub(super) fn move_selection_to_front(&mut self, cx: &mut Context<Self>) {
        self.history.record(&self.scene);
        self.scene.move_to_front(&self.selection);
        self.emit_change(cx);
        cx.notify();
    }

    pub(super) fn send_selection_to_back(&mut self, cx: &mut Context<Self>) {
        self.history.record(&self.scene);
        self.scene.send_to_back(&self.selection);
        self.emit_change(cx);
        cx.notify();
    }

    pub(super) fn bring_selection_forward(&mut self, cx: &mut Context<Self>) {
        self.history.record(&self.scene);
        self.scene.bring_forward(&self.selection);
        self.emit_change(cx);
        cx.notify();
    }

    pub(super) fn send_selection_backward(&mut self, cx: &mut Context<Self>) {
        self.history.record(&self.scene);
        self.scene.send_backward(&self.selection);
        self.emit_change(cx);
        cx.notify();
    }

    pub(super) fn fit_view(&mut self, cx: &mut Context<Self>) {
        let vp = self.viewport_bounds.get();
        if let Some(bounds) = self.scene.content_bounds() {
            self.camera.zoom_to_fit(bounds, vp.size);
        } else {
            self.camera = Camera::default();
        }
        cx.notify();
    }

    pub(super) fn reset_zoom_100(&mut self, cx: &mut Context<Self>) {
        let vp = self.viewport_bounds.get();
        self.camera.reset_zoom_100(vp.size);
        cx.notify();
    }

    pub(super) fn zoom_step(&mut self, factor: f64, cx: &mut Context<Self>) {
        let vp = self.viewport_bounds.get();
        self.camera.zoom_at(factor, vp.center(), vp.origin);
        cx.notify();
    }

    pub(super) fn can_open_hover_preview(&self) -> bool {
        self.drag.is_idle()
            && self.tool == ActiveTool::Select
            && self.editing.is_none()
            && self.note_card_editor.is_none()
            && self.link_dialog.is_none()
            && self.context_menu.is_none()
            && !self.more_menu_open
            && !self.dragging_opacity
    }

    pub(super) fn emit_change(&mut self, cx: &mut Context<Self>) {
        if self.parse_error.is_some() {
            return;
        }
        self.published = CanvasDraft::new(SceneFile::new(&self.scene, self.camera,
            self.show_grid, self.canvas_background));
        cx.emit(CanvasEvent::Change(self.published.clone()));
    }

    fn render_context_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (pos, world) = self.context_menu?;
        let palette = active_palette();
        let has_sel = !self.selection.is_empty();
        let hover_bg = gpui_kit::rgb(palette.hover);
        let text_col = gpui_kit::rgb(palette.text);
        let danger_col = gpui_kit::rgb(0xe03131);

        let item = |id: &'static str, label: &'static str, danger: bool| {
            div()
                .id(id)
                .px(SPACING.inset)
                .py(SPACING.inline_tight)
                .rounded(RADIUS.chip)
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(if danger { danger_col } else { text_col })
                .hover(move |s| s.bg(hover_bg))
                .child(label)
        };

        let menu = div()
            .id("canvas-context-menu")
            .absolute()
            .left(pos.x)
            .top(pos.y)
            .min_w(px(156.))
            .p(SPACING.inline_tight)
            .rounded(RADIUS.card)
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.modal_shadow())
            .flex()
            .flex_col()
            .gap(px(2.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .when(has_sel, |m| {
                let single_id = (self.selection.len() == 1).then(|| self.selection[0]);
                m.child(
                    item("ctx-dup", i18n_canvas::ACTION_DUPLICATE.get(), false).on_click(
                        cx.listener(|pane, _, _, cx| {
                            pane.context_menu = None;
                            pane.duplicate_selection(cx);
                        }),
                    ),
                )
                .when_some(single_id, |m, eid| {
                    m.child(
                        item("ctx-link", i18n_canvas::CTX_LINK.get(), false).on_click(
                            cx.listener(move |pane, _, window, cx| {
                                pane.context_menu = None;
                                pane.open_attach_link_dialog(eid, window, cx);
                            }),
                        ),
                    )
                })
                .child(
                    item("ctx-front", i18n_canvas::LAYER_FRONT.get(), false).on_click(
                        cx.listener(|pane, _, _, cx| {
                            pane.context_menu = None;
                            pane.move_selection_to_front(cx);
                        }),
                    ),
                )
                .child(
                    item("ctx-back", i18n_canvas::LAYER_BACK.get(), false).on_click(
                        cx.listener(|pane, _, _, cx| {
                            pane.context_menu = None;
                            pane.send_selection_to_back(cx);
                        }),
                    ),
                )
                .child(
                    item("ctx-del", i18n_canvas::ACTION_DELETE.get(), true).on_click(
                        cx.listener(|pane, _, _, cx| {
                            pane.context_menu = None;
                            pane.delete_selection(cx);
                        }),
                    ),
                )
                .child(div().w_full().h(px(1.)).my(px(2.)).bg(palette.divider()))
            })
            .child(
                item("ctx-note", i18n_canvas::CTX_NOTE.get(), false).on_click(cx.listener(
                    move |pane, _, _, cx| {
                        pane.context_menu = None;
                        cx.emit(CanvasEvent::RequestNotePicker {
                            world_pos: (world.x as f32, world.y as f32),
                        });
                        cx.notify();
                    },
                )),
            )
            .child(
                item("ctx-new-card", i18n_canvas::CTX_NEW_CARD.get(), false).on_click(
                    cx.listener(move |pane, _, _, cx| {
                        pane.context_menu = None;
                        cx.emit(CanvasEvent::RequestNewCard {
                            world_pos: (world.x as f32, world.y as f32),
                        });
                        cx.notify();
                    }),
                ),
            )
            .child(
                item("ctx-link-card", i18n_canvas::CTX_LINK_CARD.get(), false).on_click(
                    cx.listener(move |pane, _, window, cx| {
                        pane.open_create_link_card_dialog(world, window, cx);
                    }),
                ),
            )
            .child(
                item("ctx-img", i18n_canvas::CTX_IMAGE.get(), false).on_click(cx.listener(
                    |pane, _, window, cx| {
                        pane.context_menu = None;
                        pane.insert_image_dialog(window, cx);
                    },
                )),
            )
            .child(
                item("ctx-fit", i18n_canvas::CTX_FIT.get(), false).on_click(cx.listener(
                    |pane, _, _, cx| {
                        pane.context_menu = None;
                        pane.fit_view(cx);
                    },
                )),
            );

        Some(menu.into_any_element())
    }
}

impl Render for CanvasPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(error) = &self.parse_error {
            return div()
                .size_full()
                .p(SPACING.inset)
                .text_color(gpui_kit::rgb(0xe03131))
                .child(error.clone())
                .into_any_element();
        }
        // Measure freshly-loaded texts that lacked initial dimensions.
        if !self.pending_measure.is_empty() {
            let pending = std::mem::take(&mut self.pending_measure);
            let font_cfg = self.canvas_font_config();
            for id in pending {
                let info = self.scene.get(id).and_then(|el| match &el.kind {
                    ElementKind::Text {
                        text,
                        font_size,
                        font_family,
                        wrap_width,
                        min_height,
                        container_id,
                        text_align,
                        ..
                    } => Some((
                        text.clone(),
                        *font_size,
                        font_family.clone(),
                        *wrap_width,
                        *min_height,
                        *container_id,
                        *text_align,
                    )),
                    _ => None,
                });
                if let Some((text, font_size, font_family, wrap_width, min_height, cid, align)) =
                    info
                {
                    let (mut w, h) = measure_text(
                        &text,
                        font_size,
                        wrap_width,
                        min_height,
                        &font_family,
                        &font_cfg,
                        window,
                    );
                    if cid.is_none()
                        && let Some(ww) = wrap_width
                    {
                        w = ww.max(w);
                    }
                    let cb = cid.and_then(|c| self.scene.get(c)).map(|c| c.bounds);
                    if let Some(el) = self.scene.get_mut(id) {
                        el.bounds.w = w.max(8.0);
                        el.bounds.h = h.max(8.0);
                        if let Some(cb) = cb {
                            place_label(&mut el.bounds, cb, align);
                        }
                    }
                }
            }
        }

        let palette = active_palette();
        let this = cx.entity();
        let focus = self.focus_handle.clone();
        let is_editing = self.editing.is_some();
        let cursor = self.cursor_style();
        let viewport_now = self.viewport_bounds.get();

        // Fulfill deferred initial fit or backlink node focus once viewport has real size.
        if f32::from(viewport_now.size.width) > 10.0 && f32::from(viewport_now.size.height) > 10.0 {
            if let Some(fid) = self.pending_focus_id.take()
                && let Some(el) = self.scene.get(fid)
            {
                self.camera.focus_bounds(el.bounds, viewport_now.size);
                self.needs_initial_fit = false;
            } else if self.needs_initial_fit {
                self.needs_initial_fit = false;
                if let Some(bounds) = self.scene.content_bounds() {
                    self.camera.zoom_to_fit(bounds, viewport_now.size);
                }
            }
        }

        let bounds_cell = self.viewport_bounds.clone();
        let paint_this = this.clone();
        let paint_focus = focus.clone();

        let board_canvas = canvas(
            move |bounds, window, cx| {
                bounds_cell.set(bounds);
                let mut paint = paint_this.update(cx, |pane, cx| pane.build_paint(bounds, window, cx));
                for item in &mut paint.items {
                    if let BoardItem::Layer(layer) = item {
                        layer.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                    }
                }
                paint
            },
            move |_bounds, paint: BoardPaint, window, cx| {
                window.paint_quad(paint.background);
                for row in paint.grid {
                    window.paint_path(row.path, row.color);
                }
                for item in paint.items {
                    match item {
                        BoardItem::Paths(paths) => {
                            for rp in paths {
                                window.paint_path(rp.path, rp.color);
                            }
                        }
                        BoardItem::Text(text) => paint_text_item(&text, window, cx),
                        BoardItem::Layer(mut layer) => layer.paint(window, cx),
                    }
                }
                if let Some(trail) = paint.eraser_trail {
                    window.paint_path(trail.path, trail.color);
                }
                if let Some(dot) = paint.eraser_dot {
                    window.paint_quad(dot);
                }
                if let Some(ed) = &paint.editing {
                    if let Some(q) = &ed.frame_quad {
                        window.paint_quad(q.clone());
                    }
                    for q in &ed.selection_quads {
                        window.paint_quad(q.clone());
                    }
                    paint_text_item(&ed.item, window, cx);
                    for q in &ed.marked_quads {
                        window.paint_quad(q.clone());
                    }
                    if let Some(q) = &ed.caret_quad {
                        window.paint_quad(q.clone());
                    }
                }
                if let Some(halo) = paint.snap_halo {
                    window.paint_quad(halo);
                }
                if let Some(sel) = paint.selection_outline {
                    window.paint_quad(sel);
                }
                for h in paint.handles {
                    window.paint_quad(h);
                }
                if let Some(m) = paint.marquee {
                    window.paint_quad(m);
                }
                if is_editing {
                    window.handle_input(
                        &paint_focus,
                        gpui::ElementInputHandler::new(_bounds, this.clone()),
                        cx,
                    );
                }
            },
        )
        .size_full();

        let top_tools = self.render_top_tool_capsule(cx);
        let style_panel = self.render_style_panel(cx);
        let zoom_capsule = self.render_zoom_capsule(cx);
        let context_menu = self.render_context_menu(cx);
        let excerpt_preview = self.render_excerpt_preview_popover(window, cx);
        let link_dialog = self.render_link_dialog(cx);

        div()
            .id("folio-canvas-root")
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(palette.island_canvas())
            .cursor(cursor)
            .key_context(if self.has_active_overlay_editor() {
                "FolioCanvasEditing"
            } else {
                "FolioCanvas"
            })
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|pane, _: &CanvasUndo, _, cx| {
                if pane.has_active_overlay_editor() {
                    cx.propagate();
                    return;
                }
                pane.undo(cx);
            }))
            .on_action(cx.listener(|pane, _: &CanvasRedo, _, cx| {
                if pane.has_active_overlay_editor() {
                    cx.propagate();
                    return;
                }
                pane.redo(cx);
            }))
            .on_action(cx.listener(|pane, _: &CanvasDelete, _, cx| {
                if pane.has_active_overlay_editor() {
                    cx.propagate();
                    return;
                }
                pane.delete_selection(cx);
            }))
            .on_action(cx.listener(|pane, _: &CanvasSelectAll, _, cx| {
                if pane.has_active_overlay_editor() {
                    cx.propagate();
                    return;
                }
                pane.select_all(cx);
            }))
            .on_action(cx.listener(|pane, _: &CanvasCopy, _, cx| {
                if pane.has_active_overlay_editor() {
                    cx.propagate();
                    return;
                }
                pane.copy_selection(cx);
            }))
            .on_action(cx.listener(|pane, _: &CanvasPaste, window, cx| {
                if pane.has_active_overlay_editor() {
                    cx.propagate();
                    return;
                }
                pane.paste_clipboard(window, cx);
            }))
            .on_action(cx.listener(|pane, _: &CanvasDuplicate, _, cx| {
                if pane.has_active_overlay_editor() {
                    cx.propagate();
                    return;
                }
                pane.duplicate_selection(cx);
            }))
            .on_action(cx.listener(|pane, _: &CanvasEditLink, window, cx| {
                if pane.has_active_overlay_editor() {
                    cx.propagate();
                    return;
                }
                if pane.selection.len() == 1 {
                    let eid = pane.selection[0];
                    pane.open_attach_link_dialog(eid, window, cx);
                }
            }))
            .on_action(cx.listener(|pane, _: &CanvasFitView, _, cx| {
                pane.fit_view(cx);
            }))
            .on_action(cx.listener(|pane, _: &CanvasZoomIn, _, cx| {
                pane.zoom_step(1.15, cx);
            }))
            .on_action(cx.listener(|pane, _: &CanvasZoomOut, _, cx| {
                pane.zoom_step(1.0 / 1.15, cx);
            }))
            .on_action(cx.listener(|pane, _: &CanvasEscape, window, cx| {
                if pane.link_dialog.is_some() {
                    pane.close_link_dialog(window, cx);
                } else if matches!(pane.drag, DragState::Erasing { .. }) {
                    // Abort eraser preview without deleting pending items.
                    pane.drag = DragState::Idle;
                    refresh_cursor(window, pane.cursor_style());
                    cx.notify();
                } else if pane.sticky_card_editor.is_some() {
                    pane.commit_sticky_card_edit(false, window, cx);
                } else if pane.note_card_editor.is_some() {
                    pane.commit_note_card_edit(true, window, cx);
                } else if pane.editing.is_some() {
                    pane.commit_text_edit(window, cx);
                } else if pane.more_menu_open {
                    pane.close_more_menu(cx);
                } else if pane.context_menu.is_some() {
                    pane.context_menu = None;
                    cx.notify();
                } else if pane.excerpt_preview.is_some() {
                    pane.dismiss_excerpt_preview(cx);
                } else if !pane.selection.is_empty() {
                    pane.selection.clear();
                    cx.notify();
                } else if pane.tool != ActiveTool::Select {
                    pane.set_tool(ActiveTool::Select, window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_key_down(cx.listener(|pane, event: &gpui::KeyDownEvent, window, cx| {
                pane.handle_key_down(event, window, cx);
            }))
            .on_key_up(cx.listener(|pane, event: &gpui::KeyUpEvent, window, cx| {
                pane.handle_key_up(event, window, cx);
            }))
            .on_scroll(cx.listener(|pane, event: &gpui::ScrollEvent, _, cx| {
                pane.handle_scroll(event, cx);
            }))
            .drag_over::<CanvasExcerptDrag>(move |style, _, _, _| {
                style.border_2().border_color(gpui_kit::rgb(palette.accent))
            })
            .on_drop(cx.listener(|pane, drag: &CanvasExcerptDrag, window, cx| {
                let vp = pane.viewport_bounds.get();
                let wp = pane.camera.screen_to_world(window.mouse_position(), vp.origin);
                cx.emit(CanvasEvent::DropExcerpt {
                    drag: drag.clone(),
                    world_pos: (wp.x as f32, wp.y as f32),
                });
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|pane, event, window, cx| {
                    pane.handle_mouse_down(MouseButton::Left, event, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|pane, event, window, cx| {
                    pane.handle_mouse_down(MouseButton::Middle, event, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|pane, event, window, cx| {
                    pane.handle_mouse_down(MouseButton::Right, event, window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|pane, event, window, cx| {
                pane.handle_mouse_move(event, window, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|pane, event, window, cx| {
                    pane.handle_mouse_up(MouseButton::Left, event, window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|pane, event, window, cx| {
                    pane.handle_mouse_up(MouseButton::Middle, event, window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|pane, event, window, cx| {
                    pane.handle_mouse_up(MouseButton::Right, event, window, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|pane, event, window, cx| {
                    pane.handle_mouse_up(MouseButton::Left, event, window, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Middle,
                cx.listener(|pane, event, window, cx| {
                    pane.handle_mouse_up(MouseButton::Middle, event, window, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(|pane, event, window, cx| {
                    pane.handle_mouse_up(MouseButton::Right, event, window, cx);
                }),
            )
            // Scene content follows file order, including interactive cards.
            .child(board_canvas)
            // Layer 3: Top-center floating tool capsule
            .child(top_tools)
            // Layer 4: Left contextual style panel
            .when_some(style_panel, |root, panel| root.child(panel))
            // Layer 5: Bottom-right standard viewport zoom capsule
            .child(zoom_capsule)
            // Layer 6: Context menu, hover preview & link dialog
            .when_some(context_menu, |root, menu| root.child(menu))
            .when_some(excerpt_preview, |root, pop| root.child(pop))
            .when_some(link_dialog, |root, dlg| root.child(dlg))
            .child({
                let pane_weak = cx.entity().downgrade();
                crate::ui::on_instant_hover_press(move |_, cx| {
                    if let Some(pane) = pane_weak.upgrade() {
                        pane.update(cx, |pane, cx| pane.flush_pending_excerpt_preview(cx));
                    }
                })
            })
            .into_any_element()
    }
}

fn unique_image_destination(target_dir: &Path, source: &Path) -> PathBuf {
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("image");
    let ext = source.extension().and_then(|s| s.to_str()).unwrap_or("png");
    let first = target_dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    for n in 2..10_000 {
        let candidate = target_dir.join(format!("{stem}-{n}.{ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    target_dir.join(format!("{stem}-{}.{ext}", uuid::Uuid::new_v4()))
}
