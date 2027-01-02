//! Markdown panes share one GPUI block editor for live editing and keep the
//! source editor only for the explicit source-mode toggle.
use super::{
    extensions::{CALLOUTS, markdown_extensions, preview_markdown_extensions},
    pdf,
};
use crate::theme::color as rgb;
use crate::math::{MathDisplaySize, MathPreview, MathReady, MathRenderer, formula_id};
use std::{sync::Arc, time::Duration};
use crate::mermaid::{MermaidEvent, MermaidRenderer};
use crate::markdown::embeds::bookmark::{BookmarkEvent, BookmarkRenderer};
use crate::markdown::embeds::tweet::{TweetEvent, TweetRenderer};
use crate::annotations::{self, AnnotationItem, HIGHLIGHT_COLORS};
use crate::files::{ProjectFile, line_byte_range, nonspace_char_count};
use crate::model::AppSettings;
use comrak::{Arena, Options, nodes::NodeValue, parse_document};
use crate::ui::{FolioContextMenuExt, RADIUS, SPACING};
use gpui_kit::{
    assets::IconName,
    base::{HandleEdge, StyledExt, resize_handle, text::MarkdownExtensions},
    component::input::{
        BufferPoint, Editor, EditorState, Input, InputEvent, InputState, Position,
        RangeDecoration, RangeDecorationCollection, RangeDecorationStyle, RopeExt,
        TextareaState,
    },
    prelude::FluentBuilder,
    *,
};
use markdown_editor::{
    BlockEditor, BlockEditorEvent, BlockEditorModel, BlockEditorState, BlockId, BlockKind,
    BlockPosition, BlockSelection, BlockTurnTarget, CalloutStyle, CapturedRange,
    EditorCommand, MarkChange, MarkKind,
};
use crate::rag::SearchHit;
use std::{cell::RefCell, cmp::Reverse, collections::BTreeSet, ops::Range, path::PathBuf, rc::Rc};


mod annotation_ui;
mod block_handle;
mod embeds;
mod emoji;
pub(crate) mod link_popover;
use link_popover::LinkHost;
mod navigation;
mod outline;
mod search;
mod slash;
#[cfg(test)]
mod tests;
mod toolbar;
mod view;

#[cfg(test)]
use block_handle::left_block_handle_layout;
#[cfg(test)]
use navigation::match_heading_index;
use slash::{ProjectFiles, QuickInsertMenu, SlashCommand, WikiLinkCandidate};
use toolbar::{hsla_for_color_name, hsla_to_hex};

const PREVIEW_BYTES: usize = 8 * 1024;

pub enum MarkdownEvent {
    RenameTitle {
        title: String,
        focus_editor: bool,
    },
    Change(SharedString),
    ChangeSnapshot(markdown_editor::SourceSnapshot),
    FootnoteEditFailed,
    PickTags,
    DeleteAnnotation(u64),
    SetAnnotationPinned { id: u64, pinned: bool },
    Focus,
    Zoom(u8),
    OpenLink(String),
    AskAi(String),
    Question(crate::ai::Question, Point<Pixels>),
    SendToCanvas {
        quote: String,
        occurrence: usize,
        heading_path: Vec<String>,
        line_hint: Option<usize>,
    },
    OpenCanvasBacklink(crate::canvas::CanvasBacklink),
    FilesChanged,
    UpdateTextColorPresets(Vec<String>),
    OpenMermaidLightbox {
        tree: Arc<usvg::Tree>,
        image: Arc<RenderImage>,
    },
    OpenImageLightbox {
        doc_dir: PathBuf,
        uri: String,
    },
    TablePasteMismatch,
    OpenTableLightbox {
        markdown: SharedString,
    },
    RunCodeBlock(SharedString),
    SaveCardNote {
        rel_path: String,
        body: String,
        color: crate::cards::CardColor,
        topics: Vec<String>,
    },
    CreateCardEmbed {
        initial_text: String,
    },
}

enum PendingVisualJump {
    Heading(String),
    Annotation(u64),
    KbHit(SearchHit),
    Quote {
        quote: String,
        occurrence: usize,
        fallback_heading: Option<String>,
    },
}

enum PendingSourceJump {
    Heading(usize),
    KbHit(SearchHit),
}

actions!(
    folio_markdown,
    [
        ToggleSource,
        Bold,
        Italic,
        Underline,
        Strikethrough,
        InlineCode,
        Highlight,
        LinkAction,
        HeadingAction,
        BulletList,
        TaskList,
        InsertImage,
        InsertTable,
        FindInDocument,
        ReplaceInDocument
    ]
);


struct OutlineHeading {
    range: Range<usize>,
    line: usize,
    level: u8,
    title: String,
    display_title: String,
}

#[derive(Clone)]
struct OutlineResizeDrag;

impl Render for OutlineResizeDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone)]
struct AnnotationsDrawerResizeDrag;

impl Render for AnnotationsDrawerResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone, Copy)]
struct BlockMenuAnchor {
    block: BlockId,
    /// Keep the buttons under the pointer when changing list depth reflows the row.
    indent_y: Option<Pixels>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BlockMenuSubmenu {
    None,
    Turn,
    Color,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum RecentBlockColor {
    Text(Option<String>),
    Background(Option<String>),
}

struct FormulaEditorSession {
    editor: Entity<EditorState>,
    display: bool,
    last_good: Rc<RefCell<Option<Arc<crate::math::layout::MathLayout>>>>,
    _observe: Subscription,
}

impl Clone for FormulaEditorSession {
    fn clone(&self) -> Self {
        unreachable!("use borrow on formula_editor")
    }
}

struct SourceEditorState {
    editor: Entity<EditorState>,
    heading_highlight: RangeDecorationCollection,
    question_highlight: RangeDecorationCollection,
    _subscription: Subscription,
    _question_observe: Subscription,
    _bracket_highlight: [Subscription; 2],
}

enum PaneText {
    Shared(SharedString),
    Snapshot(markdown_editor::SourceSnapshot),
}

impl PaneText {
    fn as_str(&self) -> &str {
        match self {
            Self::Shared(text) => text.as_str(),
            Self::Snapshot(snapshot) => snapshot.text().as_str(),
        }
    }

    fn to_shared(&self) -> SharedString {
        match self {
            Self::Shared(text) => text.clone(),
            Self::Snapshot(snapshot) => snapshot.text().clone(),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Shared(text) => text.len(),
            Self::Snapshot(snapshot) => snapshot.len_bytes(),
        }
    }

    fn eq_str(&self, other: &str) -> bool {
        match self {
            Self::Shared(text) => text.as_str() == other,
            Self::Snapshot(snapshot) => snapshot.eq_str(other),
        }
    }

    fn eq_snapshot(&self, other: &markdown_editor::SourceSnapshot) -> bool {
        match self {
            Self::Shared(text) => other.eq_str(text.as_str()),
            Self::Snapshot(snapshot) => snapshot.eq_snapshot(other),
        }
    }
}

pub struct MarkdownPane {
    export: Rc<RefCell<Option<(pdf::ExportRequest, crate::math::MathExport)>>>,
    export_width: Pixels,
    text: PaneText,
    /// Source positions for visual navigation, computed only when needed.
    source_outline: Option<Vec<OutlineHeading>>,
    /// Last observed visual content and structure revisions.
    last_visual_revision: (u64, u64),
    /// Whitespace-free characters of `text`, kept current for the corner badge.
    char_count: usize,
    path: PathBuf,
    project_root: Option<PathBuf>,
    project_files: ProjectFiles,
    card_resolver: Arc<std::sync::RwLock<Option<crate::cards::CardContentResolver>>>,
    card_embed_only: bool,
    editing_card_embed: Option<CardEmbedEditSession>,
    tag_color_lookup: Arc<std::sync::RwLock<Option<crate::markdown::frontmatter::TagColorLookup>>>,
    property_schemas: Arc<std::sync::RwLock<Option<crate::markdown::frontmatter::PropertySchemaBridge>>>,
    wiki_menu_cache: RefCell<Option<(bool, bool, String, std::time::Instant, Vec<WikiLinkCandidate>)>>,
    wiki_heading_cache: RefCell<Option<(PathBuf, std::time::SystemTime, u64, Vec<OutlineHeading>)>>,
    title_input: Entity<InputState>,
    headings: Vec<OutlineHeading>,
    outline_tree: Vec<outline::OutlineNode>,
    outline_parents: BTreeSet<usize>,
    source_state: Option<SourceEditorState>,
    // Each view keeps its editing state until the other view changes the buffer.
    source_needs_sync: bool,
    visual_needs_sync: bool,
    pending_source_jump: Option<PendingSourceJump>,
    source_heading_highlight_timer: Task<()>,
    source_outline_task: Task<()>,
    visual_editor: Entity<BlockEditorState>,
    extensions: MarkdownExtensions,
    preview_extensions: MarkdownExtensions,
    // The preview is never the saved document; editing resumes after the full model arrives.
    loading: Option<Task<()>>,
    /// Trailing debounce timer for peer split-pane snapshot reloads during continuous typing.
    peer_sync_task: Task<()>,
    source: bool,
    outline: bool,
    outline_width: f32,
    outline_drag: Option<(f32, f32)>,
    outline_initialized: bool,
    outline_user_toggled: bool,
    outline_anim_gen: u64,
    outline_closing: bool,
    outline_closing_task: Task<()>,
    outline_scroll: ScrollHandle,
    outline_collapsed: BTreeSet<usize>,
    outline_peek_open: bool,
    outline_peek_trigger_hovered: bool,
    outline_peek_bridge_hovered: bool,
    outline_peek_panel_hovered: bool,
    outline_peek_timer: Task<()>,
    outline_peek_presence: RefCell<crate::ui::MotionPresence>,
    active_heading: Option<usize>,
    heading_click_lock_until: Option<std::time::Instant>,
    pane_outer_width: Rc<std::cell::Cell<f32>>,
    last_scroll_y: Rc<std::cell::Cell<Pixels>>,
    reading: bool,
    visible: bool,
    backdrop_visible: bool,
    zen_mode: bool,
    focus: FocusHandle,
    scroll: ScrollHandle,
    settings: AppSettings,
    math: Entity<MathRenderer>,
    mermaid: Entity<MermaidRenderer>,
    bookmark: Entity<BookmarkRenderer>,
    bookmark_create: Option<BookmarkCreateSession>,
    bookmark_input: Entity<InputState>,
    tweet: Entity<TweetRenderer>,
    tweet_create: Option<TweetCreateSession>,
    tweet_input: Entity<InputState>,
    slash_menu_hovered: bool,
    formula_editor: Option<FormulaEditorSession>,
    pending_image: Option<(PathBuf, PathBuf)>,
    image_error: Option<String>,
    // Slash menu state
    slash_index: usize,
    slash_scroll: ScrollHandle,
    dismissed_slash_prefix: Option<String>,
    // Floating selection toolbar sub-popovers, rest-debounce & keyboard navigation
    toolbar_ready: bool,
    toolbar_generation: u64,
    toolbar_rest_task: Task<()>,
    toolbar_keep_open: bool,
    toolbar_nav_index: Option<usize>,
    toolbar_color_nav: Option<(usize, usize)>,
    shift_held: bool,
    show_color_picker: bool,
    active_highlight_color: String,
    color_preset_editing: bool,
    color_hex_editing: Option<Option<usize>>,
    color_hex_input: Entity<InputState>,
    color_hex_error: Option<String>,
    link_edit: Option<link_popover::LinkEditSession>,
    link_input: Entity<InputState>,
    link_text_input: Entity<InputState>,
    footnote_edit: Option<link_popover::FootnoteEditSession>,
    footnote_identifier_input: Entity<InputState>,
    footnote_body_input: Entity<TextareaState>,
    links: link_popover::LinkPopover,
    pending_visual_jump: Option<PendingVisualJump>,
    // Inline search state
    search: search::SearchState,
    search_input: Entity<InputState>,
    replace_input: Entity<InputState>,
    // Left gutter block handle & menu
    mouse_pos: Option<Point<Pixels>>,
    pointer_velocity: crate::ui::PointerVelocityTracker,
    hovered_block_id: Option<BlockId>,
    block_menu_for: Option<BlockMenuAnchor>,
    block_menu_submenu: BlockMenuSubmenu,
    block_menu_last_submenu: BlockMenuSubmenu,
    block_menu_hovered_trigger: BlockMenuSubmenu,
    block_menu_submenu_hovered: bool,
    block_menu_submenu_clock: crate::ui::HoverIntentClock,
    block_menu_submenu_presence: RefCell<crate::ui::MotionPresence>,
    block_menu_submenu_bounds: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    block_menu_safe_triangle: Option<crate::ui::SafeTriangle>,
    recent_block_color: Option<RecentBlockColor>,
    // Annotations (Chrome-style highlights & comments)
    annotations: Vec<AnnotationItem>,
    canvas_backlinks: Vec<crate::canvas::CanvasBacklink>,
    canvas_highlight_ends: Option<(u64, u64, bool, Vec<(BlockPosition, usize)>)>,
    questions: Rc<Vec<crate::ai::Question>>,
    question_ranges: Option<(u64, u64, bool, Vec<(usize, BlockSelection)>)>,
    annotation_order: RefCell<Option<(u64, u64, bool, Vec<(usize, Option<BlockId>)>)>>,
    active_annotation_id: Option<u64>,
    editing_popover_annotation: bool,
    active_highlight_span: Option<(BlockId, Range<usize>, String, usize)>,
    selected_annotation_id: Option<u64>,
    editing_drawer_annotation_id: Option<u64>,
    annotation_list_focus: FocusHandle,
    annotation_list_scroll: ScrollHandle,
    show_annotations_drawer: bool,
    annotations_drawer_width: f32,
    annotations_drawer_drag: Option<(f32, f32)>,
    note_input: Entity<TextareaState>,
    drawer_note_input: Entity<TextareaState>,
    zoom_hud: crate::ui::ZoomHud,
    translate: crate::translate::TranslatePopover,
    _visual_subscription: Subscription,
    _math_subscription: Subscription,
    _mermaid_subscription: Subscription,
    _bookmark_subscription: Subscription,
    _tweet_subscription: Subscription,
    _keystroke_subscription: Subscription,
}

#[derive(Clone, Debug)]
struct BookmarkCreateSession {
    anchor_bounds: Bounds<Pixels>,
    error: Option<SharedString>,
}

#[derive(Clone, Debug)]
struct TweetCreateSession {
    anchor_bounds: Bounds<Pixels>,
    error: Option<SharedString>,
}

struct CardEmbedEditSession {
    block_id: BlockId,
    rel_path: String,
    color: crate::cards::CardColor,
    timestamp: i64,
    topics: Vec<String>,
    editor: Entity<BlockEditorState>,
    topic_input: Entity<InputState>,
    _sub: Subscription,
    _topic_sub: Subscription,
}

impl EventEmitter<MarkdownEvent> for MarkdownPane {}

impl MarkdownPane {
    pub fn path(&self) -> &std::path::Path { &self.path }

    pub(crate) fn set_questions(&mut self, questions: Rc<Vec<crate::ai::Question>>, cx: &mut Context<Self>) {
        self.questions = questions;
        self.question_ranges = None;
        self.sync_source_question_highlights(cx);
        cx.notify();
    }

    pub(super) fn source_question_ranges(&self) -> Vec<(usize, Range<usize>)> {
        let text = self.text.as_str();
        self.questions
            .iter()
            .enumerate()
            .filter_map(|(index, q)| {
                let occurrence = match &q.source {
                    crate::ai::QuestionSource::Source { path, occurrence, .. }
                    | crate::ai::QuestionSource::Markdown { path, occurrence }
                        if path == &self.path =>
                    {
                        *occurrence
                    }
                    _ => return None,
                };
                let range = crate::ai::find_source_question_range(text, &q.text, occurrence)?;
                Some((index, range))
            })
            .collect()
    }

    fn sync_source_question_highlights(&self, cx: &mut App) {
        let Some(source) = &self.source_state else {
            return;
        };
        let color = crate::ai::question_highlight_color();
        let decorations = self
            .source_question_ranges()
            .into_iter()
            .map(|(_, range)| {
                RangeDecoration::new(range)
                    .with_style(RangeDecorationStyle::Fill)
                    .with_color(color)
            })
            .collect();
        source.question_highlight.set(decorations, cx);
    }

    /// Release transient projection and autocomplete caches when a tab is hidden.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if visible {
            self.visible = true;
            return;
        }
        if !self.visible || self.export.borrow().is_some() {
            return;
        }
        self.visible = false;
        self.dismiss_link_hover(cx);
        self.visual_editor.update(cx, |editor, _| editor.clear_projection_cache());
        self.wiki_menu_cache.get_mut().take();
        self.wiki_heading_cache.get_mut().take();
        self.annotation_order.get_mut().take();
    }

    /// Rename the document identity without replacing its editor or undo history.
    pub fn set_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.path = path;
        self.wiki_menu_cache.get_mut().take();
        let doc_dir = self
            .path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .to_path_buf();
        let image_cache = crate::image::MarkdownImageCache::default();
        self.visual_editor.update(cx, |editor, cx| {
            editor.invalidate_captures();
            editor.set_image_source(
                move |uri| {
                    crate::image::resolve_markdown_image_source_cached(&doc_dir, uri, &image_cache)
                },
                cx,
            );
        });
        let title = self.path.file_stem().unwrap().to_string_lossy().into_owned();
        self.title_input.update(cx, |input, cx| input.set_value(title, window, cx));
        for annotation in &mut self.annotations {
            annotation.file = self.path.file_name().unwrap().to_string_lossy().into_owned();
        }
        cx.notify();
    }
    /// The workspace hosts this capture independently of the selected tab.
    pub fn export_element(&self) -> Option<AnyElement> {
        self.export.borrow().as_ref()?;
        if self.loading.is_some() {
            return None;
        }
        let request = self.export.clone();
        let editor = self.visual_editor.clone();
        let math = self.math.clone();
        let layout_math = math.clone();
        let width = self.export_width;
        let limited = self.settings.line_width_limited;
        let mermaid = self.mermaid.clone();
        let bookmark = self.bookmark.clone();
        let tweet = self.tweet.clone();
        Some(
            div()
                .id("markdown-pdf-export")
                .absolute()
                .top_0()
                .left_0()
                .text_size(px(self.settings.markdown_font_size as f32))
                .when_some(self.settings.markdown_line_height.ratio(), |el, ratio| {
                    el.line_height(relative(ratio))
                })
                .font_family(crate::ui::sans_font(&self.settings.markdown_font))
                .child(
                    canvas(
                        move |_, window, cx| {
                            let math_revision = layout_math.read(cx).revision();
                            let padding = gpui::rems(1.5).to_pixels(window.rem_size());
                            let content_width = width - padding * 2.;
                            let content_width = if limited {
                                content_width.min(px(crate::markdown::LIMITED_LINE_WIDTH))
                            } else {
                                content_width
                            };
                            let outer_width = content_width + padding * 2.;
                            let content =
                                BlockEditor::document(&editor, content_width, window, cx);
                            let background: Hsla = gpui_kit::rgb(crate::theme::palette().surface).into();
                            let mut element =
                                div().w(outer_width).p(padding)
                                    .bg(background)
                                    .child(content).into_any_element();
                            let size = element.layout_as_root(
                                size(AvailableSpace::Definite(outer_width), AvailableSpace::MinContent),
                                window,
                                cx,
                            );
                            let bounds = Bounds::new(Point::default(), size);
                            window.with_document_mask(bounds, |window| {
                                element.prepaint_at(Point::default(), window, cx);
                            });
                            // Keep the page background tied to these paint operations;
                            // the worker thread cannot read the UI thread's theme palette.
                            (element, size, background, math_revision)
                        },
                        move |_, (mut element, size, background, math_revision), window, cx| {
                            let bounds = Bounds::new(Point::default(), size);
                            let ops = window.with_document_mask(bounds, |window| {
                                window.capture_vectors(|window| element.paint(window, cx))
                            });
                            let cancelled = request
                                .borrow()
                                .as_ref()
                                .expect("one export")
                                .0
                                .cancelled
                                .load(std::sync::atomic::Ordering::Relaxed);
                            if !cancelled
                                && (!math.read(cx).is_idle_at(math_revision)
                                    || !mermaid.read(cx).is_idle()
                                    || !bookmark.read(cx).is_idle()
                                    || !tweet.read(cx).is_idle()
                                    || ops.iter().any(|op| matches!(op, VectorPaint::PendingImage)))
                            {
                                return;
                            }
                            let faces = if cancelled {
                                Ok(Default::default())
                            } else {
                                pdf::fonts(&ops, cx)
                            };
                            let (request, math_export) =
                                request.borrow_mut().take().expect("one export request");
                            drop(math_export);
                            std::thread::spawn(move || {
                                pdf::publish(request, ops, size, background, faces)
                            });
                        },
                    )
                    .size(px(0.)),
                )
                .into_any_element(),
        )
    }

    pub fn export_pdf(
        &mut self,
        request: pdf::ExportRequest,
        cx: &mut Context<Self>,
    ) {
        if self.source {
            self.load_visual(false, cx);
        }
        *self.export.borrow_mut() = Some((request, self.math.read(cx).begin_export()));
        self.export_width = self.scroll.bounds().size.width;
        cx.notify();
    }

    pub fn new(
        text: String,
        path: PathBuf,
        settings: AppSettings,
        math: Entity<MathRenderer>,
        reading: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::markdown::UNTITLED_PAGE_PLACEHOLDER.get())
                .default_value(
                    path.file_stem()
                        .expect("Markdown filename")
                        .to_string_lossy()
                        .into_owned(),
                )
        });
        cx.subscribe_in(&title_input, window, |pane: &mut Self, input, event: &InputEvent, _, cx| {
            match event {
                InputEvent::PressEnter { .. } => {
                    cx.emit(MarkdownEvent::RenameTitle {
                        title: input.read(cx).value().trim().to_owned(),
                        focus_editor: true,
                    });
                }
                InputEvent::Blur => {
                    let title = input.read(cx).value().trim().to_owned();
                    let current = pane
                        .path
                        .file_stem()
                        .map(|stem| stem.to_string_lossy())
                        .unwrap_or_default();
                    if title != current.as_ref() {
                        cx.emit(MarkdownEvent::RenameTitle {
                            title,
                            focus_editor: false,
                        });
                    }
                }
                _ => {}
            }
        }).detach();
        let scroll = ScrollHandle::new();
        let mermaid = cx.new(|cx| MermaidRenderer::new(reading, cx));
        let bookmark = cx.new(|_| BookmarkRenderer::new());
        let bookmark_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::markdown::BOOKMARK_INPUT_PLACEHOLDER.get())
        });
        cx.subscribe_in(&bookmark_input, window, |pane: &mut Self, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                pane.apply_bookmark_create(window, cx);
            }
        }).detach();
        let tweet = cx.new(|_| TweetRenderer::new());
        let tweet_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::markdown::TWEET_INPUT_PLACEHOLDER.get())
        });
        cx.subscribe_in(&tweet_input, window, |pane: &mut Self, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                pane.apply_tweet_create(window, cx);
            }
        }).detach();
        let extensions = markdown_extensions(&math, MathDisplaySize::Markdown, cx);
        let preview_extensions =
            preview_markdown_extensions(&math, MathDisplaySize::MarkdownPreview, cx);
        let callout_styles: Vec<_> = CALLOUTS
            .iter()
            .map(|&(name, title, color)| CalloutStyle {
                name: name.into(),
                title: title.into(),
                color: gpui_kit::rgb(color).into(),
            })
            .collect();
        let initial_doc_dir = path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .to_path_buf();
        let initial_image_cache = crate::image::MarkdownImageCache::default();
        let tag_color_lookup: Arc<
            std::sync::RwLock<Option<crate::markdown::frontmatter::TagColorLookup>>,
        > = Arc::new(std::sync::RwLock::new(None));
        let card_resolver: Arc<
            std::sync::RwLock<Option<crate::cards::CardContentResolver>>,
        > = Arc::new(std::sync::RwLock::new(None));
        let property_schemas: Arc<
            std::sync::RwLock<Option<crate::markdown::frontmatter::PropertySchemaBridge>>,
        > = Arc::new(std::sync::RwLock::new(None));
        let tag_pane = cx.weak_entity();
        let card_pane = cx.weak_entity();
        let pick_tags: crate::markdown::frontmatter::TagPicker = Arc::new(move |_, cx| {
            let _ = tag_pane.update(cx, |_, cx| cx.emit(MarkdownEvent::PickTags));
        });
        let visual_editor = cx.new(|cx| {
            let mut editor = BlockEditorState::new(window, cx)
                .with_content_folding()
                .with_clipboard_policy(markdown_editor::ClipboardPolicy::Host)
                .with_image_source(move |uri| {
                    crate::image::resolve_markdown_image_source_cached(
                        &initial_doc_dir,
                        uri,
                        &initial_image_cache,
                    )
                });
            editor
                .set_markdown_extensions(extensions.clone(), cx)
                .expect("current Markdown parses with the configured GPUI extensions");
            editor.set_callout_styles(callout_styles, cx);
            editor.set_editor_style(
                markdown_editor::BlockEditorStyle::default()
                    .with_caret(gpui_kit::rgb(crate::theme::palette().accent).into()),
                cx,
            );
            editor.set_scroll_handle(scroll.clone());
            let body_size = px(settings.markdown_font_size as f32);
            let rem_size = window.rem_size();
            editor.set_code_styles(
                crate::ui::inline_code_style(&settings, body_size),
                crate::ui::block_code_style(&settings, body_size),
                cx,
            );
            editor.set_typography_styles(
                crate::ui::markdown_paragraph_gap(body_size, rem_size),
                move |level| crate::ui::markdown_heading_style(body_size, level),
                cx,
            );
            let renderer = mermaid.downgrade();
            editor.set_code_block_preview("mermaid".into(), move |id, revision, code, interactive, window, cx| {
                renderer.update(cx, |renderer, cx| renderer.element(id, revision, code, interactive, window, cx))
                    .expect("Mermaid renderer lives with its Markdown pane")
            }, cx);
            let bookmark_renderer = bookmark.clone();
            let editor_for_bookmark = cx.weak_entity();
            editor.add_chromeless_code_preview(
                "bookmark",
                "Bookmark",
                move |id, _revision, code, interactive, window, cx| {
                    let editor_entity = editor_for_bookmark
                        .upgrade()
                        .expect("editor lives with pane");
                    BookmarkRenderer::render_block(
                        &bookmark_renderer,
                        &editor_entity,
                        window.text_style().font_size.to_pixels(window.rem_size()),
                        id,
                        code,
                        interactive,
                        cx,
                    )
                },
                cx,
            );
            let tweet_renderer = tweet.clone();
            let editor_for_tweet = cx.weak_entity();
            editor.add_chromeless_code_preview(
                "tweet",
                "X Post",
                move |id, _revision, code, interactive, window, cx| {
                    let editor_entity = editor_for_tweet
                        .upgrade()
                        .expect("editor lives with pane");
                    TweetRenderer::render_block(
                        &tweet_renderer,
                        &editor_entity,
                        window.text_style().font_size.to_pixels(window.rem_size()),
                        id,
                        code,
                        interactive,
                        cx,
                    )
                },
                cx,
            );
            let editor_weak = cx.weak_entity();
            let editor_font = settings.editor_font.clone();
            let tag_colors = tag_color_lookup.clone();
            let prop_schemas = property_schemas.clone();
            editor.set_frontmatter_preview(
                move |id, _revision, code, _interactive, window, cx| {
                    let yaml = code.code();
                    let lookup = tag_colors
                        .read()
                        .expect("tag color lookup lock")
                        .clone();
                    let bridge = prop_schemas
                        .read()
                        .expect("property schema bridge lock")
                        .clone();
                    crate::markdown::frontmatter::render_preview(
                        id,
                        yaml,
                        editor_weak.clone(),
                        &editor_font,
                        lookup,
                        pick_tags.clone(),
                        bridge,
                        window,
                        cx,
                    )
                },
                cx,
            );
            let card_math = math.clone();
            editor.set_standalone_image_embed(
                |image| {
                    let raw = image.url.as_ref().split(['#', '?']).next().unwrap_or("");
                    let decoded = crate::files::percent_decode(raw);
                    crate::files::is_card_markdown_path(&decoded)
                },
                move |block_id, image, interactive, _window, cx| {
                    let url_str = image.url.to_string();
                    let fallback = image
                        .alt
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(url_str.as_str())
                        .to_owned();
                    let (editing_session, card_doc, resolved_rel, use_handwritten, markdown_font) =
                        card_pane
                            .upgrade()
                            .map(|pane| {
                                let p = pane.read(cx);
                                let editing = interactive
                                    .then(|| {
                                        p.editing_card_embed
                                            .as_ref()
                                            .filter(|s| s.block_id == block_id)
                                            .map(|s| {
                                                (
                                                    s.editor.clone(),
                                                    s.color,
                                                    s.timestamp,
                                                    s.topics.clone(),
                                                    s.topic_input.clone(),
                                                )
                                            })
                                    })
                                    .flatten();
                                let current_rel = p.current_rel_path().unwrap_or_default();
                                let resolved = crate::markdown::links::resolve_local_markdown_target(
                                    &current_rel,
                                    &url_str,
                                );
                                let card = resolved
                                    .as_deref()
                                    .and_then(|rel| p.resolve_card_doc(rel, cx));
                                (
                                    editing,
                                    card,
                                    resolved,
                                    p.settings.card_use_handwritten_font,
                                    p.settings.markdown_font.clone(),
                                )
                            })
                            .unwrap_or_else(|| (None, None, None, true, String::new()));
                    let palette = crate::theme::palette();
                    if let Some((
                        edit_editor,
                        edit_color,
                        edit_ts,
                        edit_topics,
                        edit_topic_input,
                    )) = editing_session
                    {
                        let color_pane = card_pane.clone();
                        let remove_topic_pane = card_pane.clone();
                        let save_pane = card_pane.clone();
                        let cancel_pane = card_pane.clone();
                        return crate::cards::sticky::render_sticky_inline_editor(
                            ("md-card-embed-edit", block_id.as_u64() as usize),
                            &edit_editor,
                            edit_color,
                            edit_ts,
                            &edit_topics,
                            &edit_topic_input,
                            palette,
                            use_handwritten,
                            &markdown_font,
                            crate::cards::sticky::StickySurfaceMode::MarkdownEmbed,
                            move |next_color, _window, cx| {
                                let _ = color_pane.update(cx, |pane, cx| {
                                    pane.set_card_embed_edit_color(next_color, cx);
                                });
                            },
                            move |topic, _window, cx| {
                                let _ = remove_topic_pane.update(cx, |pane, cx| {
                                    pane.remove_card_embed_edit_topic(&topic, cx);
                                });
                            },
                            move |window, cx| {
                                let _ = save_pane.update(cx, |pane, cx| {
                                    pane.commit_card_embed_edit(true, window, cx);
                                });
                            },
                            move |window, cx| {
                                let _ = cancel_pane.update(cx, |pane, cx| {
                                    pane.commit_card_embed_edit(false, window, cx);
                                });
                            },
                            cx,
                        );
                    }
                    let extensions = crate::cards::sticky::card_math_extensions(&card_math, cx);
                    let open_pane = card_pane.clone();
                    let open_url = url_str.clone();
                    let link_pane = card_pane.clone();
                    let on_start_edit: Option<Box<dyn Fn(&mut Window, &mut App) + 'static>> =
                        match (interactive, resolved_rel, card_doc.clone()) {
                            (true, Some(rel), Some(doc)) => {
                                let edit_pane = card_pane.clone();
                                Some(Box::new(move |window: &mut Window, cx: &mut App| {
                                    let rel = rel.clone();
                                    let doc = doc.clone();
                                    let _ = edit_pane.update(cx, |pane, cx| {
                                        pane.begin_card_embed_edit(block_id, rel, doc, window, cx);
                                    });
                                }))
                            }
                            _ => None,
                        };
                    crate::cards::sticky::render_markdown_embed_card(
                        ("md-card-embed", block_id.as_u64() as usize),
                        card_doc.as_ref(),
                        &fallback,
                        palette,
                        use_handwritten,
                        &markdown_font,
                        extensions,
                        interactive,
                        on_start_edit,
                        move |_, cx| {
                            let _ = open_pane.update(cx, |_, cx| {
                                cx.emit(MarkdownEvent::OpenLink(open_url.clone()));
                            });
                        },
                        move |href, _, cx| {
                            let href = href.to_owned();
                            let _ = link_pane.update(cx, |_, cx| {
                                cx.emit(MarkdownEvent::OpenLink(href));
                            });
                        },
                        cx,
                    )
                },
                cx,
            );
            editor.set_scrollbar_theme(crate::ui::scrollbar_theme());
            editor
        });
        let weak_pane = cx.weak_entity();
        visual_editor.update(cx, |editor, _| {
            editor.set_slash_key_handler(move |editor, key, window, cx| {
                if !matches!(key, "up" | "down" | "enter" | "tab" | "shift-enter") {
                    return false;
                }
                // Completion belongs to prose; code and IME composition keep
                // their own Enter/Tab semantics instead of accepting an emoji.
                if editor.is_readonly() || editor.is_composing()
                    || editor.block_kind_at_caret() == Some(BlockKind::CodeBlock)
                    || editor.selection_window_bounds().is_some()
                {
                    return false;
                }
                let Some(prefix) = editor.caret_prefix() else {
                    return false;
                };
                let Some(pane) = weak_pane.upgrade() else {
                    return false;
                };
                let (slash_index, menu) = {
                    let p = pane.read(cx);
                    if p.source || p.dismissed_slash_prefix.as_deref() == Some(prefix) {
                        return false;
                    }
                    (p.slash_index, p.quick_insert_menu(prefix, cx))
                };
                let Some(menu) = menu else {
                    return false;
                };
                let count = menu.len();
                match key {
                    "up" => {
                        if count == 0 {
                            return false;
                        }
                        pane.update(cx, |pane, cx| {
                            pane.slash_index = (pane.slash_index + count - 1) % count;
                            pane.scroll_slash_item_into_view(pane.slash_index);
                            cx.notify();
                        });
                        true
                    }
                    "down" => {
                        if count == 0 {
                            return false;
                        }
                        pane.update(cx, |pane, cx| {
                            pane.slash_index = (pane.slash_index + 1) % count;
                            pane.scroll_slash_item_into_view(pane.slash_index);
                            cx.notify();
                        });
                        true
                    }
                    "enter" | "tab" | "shift-enter" => {
                        let weak_for_defer = weak_pane.clone();
                        match menu {
                            QuickInsertMenu::Slash { token_len, items, .. } => {
                                if key == "shift-enter" || items.is_empty() {
                                    return false;
                                }
                                let chosen = slash_index.min(items.len() - 1);
                                let cmd_id = items[chosen].id;
                                window.defer(cx, move |window, cx| {
                                    if let Some(pane) = weak_for_defer.upgrade() {
                                        pane.update(cx, |pane, cx| {
                                            pane.execute_slash_command(cmd_id, token_len, window, cx);
                                        });
                                    }
                                });
                            }
                            QuickInsertMenu::WikiLink {
                                token_len,
                                query,
                                embed,
                                cards_only,
                                items,
                            } => {
                                if items.is_empty() {
                                    if !cards_only || key == "shift-enter" {
                                        return false;
                                    }
                                    window.defer(cx, move |_, cx| {
                                        if let Some(pane) = weak_for_defer.upgrade() {
                                            pane.update(cx, |pane, cx| {
                                                pane.card_embed_only = false;
                                                pane.visual_editor.update(cx, |editor, cx| {
                                                    if let Ok(mut range) = editor.capture_suffix(token_len) {
                                                        let _ = editor.replace_captured(&mut range, "", cx);
                                                    }
                                                });
                                                cx.emit(MarkdownEvent::CreateCardEmbed {
                                                    initial_text: query.trim().to_owned(),
                                                });
                                            });
                                        }
                                    });
                                    return true;
                                }
                                let chosen = slash_index.min(items.len() - 1);
                                let Ok(range) = editor.capture_suffix(token_len) else {
                                    return false;
                                };
                                let candidate = items[chosen].clone();
                                let effective_embed = if key == "shift-enter" {
                                    candidate.is_embeddable() && !embed
                                } else {
                                    candidate.is_embeddable() && embed
                                };
                                window.defer(cx, move |window, cx| {
                                    if let Some(pane) = weak_for_defer.upgrade() {
                                        pane.update(cx, |pane, cx| {
                                            pane.execute_wikilink_insert(
                                                &candidate,
                                                range,
                                                effective_embed,
                                                window,
                                                cx,
                                            );
                                        });
                                    }
                                });
                            }
                        }
                        true
                    }
                    _ => false,
                }
            });
        });
        let link_input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::markdown::LINK_INPUT_PLACEHOLDER.get()));
        cx.subscribe_in(
            &link_input,
            window,
            |pane: &mut Self, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && pane.link_edit.is_some() {
                    pane.apply_link_edit(window, cx);
                }
            },
        )
        .detach();
        let link_text_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::markdown::LINK_TEXT_PLACEHOLDER.get())
        });
        cx.subscribe_in(
            &link_text_input,
            window,
            |pane: &mut Self, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && pane.link_edit.is_some() {
                    pane.apply_link_edit(window, cx);
                }
            },
        )
        .detach();
        let footnote_identifier_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("脚注标识")
        });
        let footnote_body_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 12)
                .placeholder("脚注内容")
        });
        let color_hex_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(crate::i18n::markdown::COLOR_HEX_PLACEHOLDER.get())
        });
        cx.subscribe_in(
            &color_hex_input,
            window,
            |pane: &mut Self, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change => {
                    if pane.color_hex_error.take().is_some() {
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    if pane.color_hex_editing.is_some() {
                        pane.commit_color_preset_input(cx);
                    }
                }
                _ => {}
            },
        )
        .detach();
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::markdown::SEARCH_DOC_PLACEHOLDER.get()));
        cx.subscribe_in(
            &search_input,
            window,
            |pane: &mut Self, state, event: &InputEvent, _, cx| match event {
                InputEvent::Change => {
                    let q = state.read(cx).value().to_string();
                    pane.run_search(&q, 0, cx);
                    cx.notify();
                }
                InputEvent::PressEnter { shift, .. } => {
                    let q = state.read(cx).value().to_string();
                    let delta = if *shift { -1 } else { 1 };
                    pane.step_search(&q, delta, cx);
                    cx.notify();
                }
                _ => {}
            },
        )
        .detach();
        let replace_input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::markdown::REPLACE_WITH_PLACEHOLDER.get()));
        cx.subscribe_in(
            &replace_input,
            window,
            |pane: &mut Self, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    pane.replace_current(window, cx);
                }
            },
        )
        .detach();
        let note_input = cx.new(|cx| {
            // The popover supplies a fixed viewport. Let the textarea scroll
            // within it instead of increasing its minimum height with the text.
            TextareaState::new(window, cx)
                .submit_on_enter(true)
                .placeholder(crate::i18n::markdown::ANNOTATION_PLACEHOLDER.get())
        });
        cx.subscribe_in(
            &note_input,
            window,
            |pane: &mut Self, state, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    if let Some(id) = pane.active_annotation_id {
                        let comment = state.read(cx).value().trim().to_string();
                        if let Some(item) = pane.annotations.iter_mut().find(|a| a.id == id) {
                            item.comment = comment;
                        }
                        let _ = annotations::save_annotations(&pane.path, &pane.annotations);
                        pane.active_annotation_id = None;
                        cx.notify();
                    }
                }
            },
        )
        .detach();
        let drawer_note_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .submit_on_enter(true)
                .placeholder(crate::i18n::markdown::ANNOTATION_PLACEHOLDER.get())
        });
        cx.subscribe_in(
            &drawer_note_input,
            window,
            |pane: &mut Self, state, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    if let Some(id) = pane.editing_drawer_annotation_id {
                        let comment = state.read(cx).value().trim().to_string();
                        if let Some(item) = pane.annotations.iter_mut().find(|a| a.id == id) {
                            item.comment = comment;
                        }
                        let _ = annotations::save_annotations(&pane.path, &pane.annotations);
                        pane.editing_drawer_annotation_id = None;
                        cx.notify();
                    }
                }
            },
        )
        .detach();
        let visual_subscription = cx.subscribe_in(
            &visual_editor,
            window,
            |pane, editor, event: &BlockEditorEvent, window, cx| match event {
                BlockEditorEvent::Changed { .. } => {
                    let ed = editor.read(cx);
                    let (previous_revision, previous_structure) = pane.last_visual_revision;
                    let structure = ed.structure_revision();
                    let structure_changed = structure != previous_structure;
                    let headings_changed = structure_changed
                        || ed.edited_block_kinds_since(previous_revision).is_none_or(|mut kinds| {
                            kinds.any(|kind| matches!(kind, BlockKind::Heading { .. }))
                        });
                    pane.last_visual_revision = (ed.revision(), structure);
                    pane.source_needs_sync = true;
                    let snapshot = ed.source_snapshot();
                    pane.text = PaneText::Snapshot(snapshot.clone());
                    pane.source_outline = None;
                    pane.char_count = snapshot.nonspace_chars();
                    if structure_changed {
                        pane.retain_mermaid_blocks(cx);
                    }
                    if headings_changed {
                        pane.sync_outline_from_visual(cx);
                    }
                    pane.slash_index = 0;
                    pane.slash_scroll.set_offset(point(px(0.), px(0.)));
                    if let Some(dismissed) = &pane.dismissed_slash_prefix
                        && editor.read(cx).caret_prefix() != Some(dismissed.as_str())
                    {
                        pane.dismissed_slash_prefix = None;
                    }
                    if pane.card_embed_only {
                        let still_embed = editor
                            .read(cx)
                            .caret_prefix()
                            .and_then(crate::markdown::links::extract_wikilink_trigger)
                            .is_some_and(|t| t.embed);
                        if !still_embed {
                            pane.card_embed_only = false;
                        }
                    }
                    cx.emit(MarkdownEvent::ChangeSnapshot(snapshot));
                    cx.notify();
                }
                BlockEditorEvent::SelectionChanged => {
                    pane.close_color_picker();
                    // Indenting also emits SelectionChanged. Keep the pinned menu
                    // while its list item exists, including during undo.
                    pane.block_menu_for = pane.block_menu_for.filter(|menu| {
                        menu.indent_y.is_some()
                            && editor.read(cx).model().document().block(menu.block)
                                .is_some_and(|block| matches!(block.kind(), BlockKind::ListItem { .. }))
                    });
                    pane.block_menu_submenu = BlockMenuSubmenu::None;
                    let (has_selection, dragging, by_pointer) = {
                        let ed = editor.read(cx);
                        (
                            ed.selection_window_bounds().is_some(),
                            ed.is_pointer_dragging(),
                            ed.selection_from_pointer(),
                        )
                    };
                    if pane.toolbar_keep_open {
                        pane.toolbar_keep_open = false;
                        if !has_selection {
                            pane.toolbar_ready = false;
                            pane.toolbar_rest_task = Task::ready(());
                            pane.clear_toolbar_nav();
                        }
                    } else {
                        pane.clear_toolbar_nav();
                        if !has_selection || dragging {
                            pane.toolbar_ready = false;
                            pane.toolbar_rest_task = Task::ready(());
                        } else if by_pointer {
                            pane.toolbar_ready = false;
                            pane.schedule_toolbar_reveal(Duration::from_millis(45), cx);
                        } else {
                            // Keyboard selection adjustment: always hide immediately while Shift is
                            // held or selection changes, then glide in cleanly after resting.
                            pane.toolbar_ready = false;
                            pane.toolbar_rest_task = Task::ready(());
                            if !pane.shift_held {
                                pane.schedule_toolbar_reveal(Duration::from_millis(160), cx);
                            }
                        }
                    }
                    if !has_selection {
                        pane.link_edit = None;
                        // If caret landed on an existing <mark> highlight, open either its saved
                        // annotation popover or a lightweight highlight card (matching PDF).
                        if let Some((block, range, quote, occurrence)) =
                            editor.read(cx).highlight_at_caret()
                        {
                            let model = editor.read(cx).model();
                            if let Some(existing) = pane.annotations.iter()
                                .find(|a| a.quote == quote && a.occurrence == occurrence)
                                .or_else(|| pane.annotations.iter().find(|a| {
                                    a.quote.contains('\n')
                                        && model.saved_quote_contains_caret(&a.quote, a.occurrence)
                                })).cloned()
                            {
                                pane.active_highlight_span = None;
                                if pane.active_annotation_id != Some(existing.id) {
                                    pane.active_annotation_id = Some(existing.id);
                                    pane.editing_popover_annotation = existing.comment.trim().is_empty();
                                    let note_input = pane.note_input.clone();
                                    let comment = existing.comment;
                                    window.defer(cx, move |window, cx| {
                                        note_input.update(cx, |input, cx| {
                                            input.set_value(comment, window, cx);
                                        });
                                    });
                                }
                            } else {
                                pane.active_annotation_id = None;
                                pane.active_highlight_span = Some((block, range, quote, occurrence));
                            }
                        } else {
                            pane.active_annotation_id = None;
                            pane.active_highlight_span = None;
                        }
                    } else {
                        pane.active_highlight_span = None;
                    }
                    cx.notify();
                }
                BlockEditorEvent::BlockDragEnded => cx.notify(),
                BlockEditorEvent::EditFootnoteRequested { identifier, anchor_bounds } => {
                    pane.open_footnote_edit(identifier.to_string(), *anchor_bounds, window, cx);
                }
                BlockEditorEvent::EditLinkRequested { url } => {
                    let is_footnote = url.as_ref().is_some_and(|url| {
                        url.starts_with("#folio-footnote:")
                            || url.starts_with("#folio-footnote-ref:")
                    });
                    if !is_footnote {
                        pane.open_link_edit_from_editor(url.clone(), window, cx);
                    }
                }
                BlockEditorEvent::LinkClicked { url } => {
                    pane.dismiss_link_hover(cx);
                    pane.handle_link_click(url.as_ref(), window, cx);
                }
                BlockEditorEvent::LinkHovered { url } => {
                    let instant = crate::ui::is_instant_hover_modifier(window.modifiers());
                    pane.handle_link_hovered(url.clone(), instant, cx);
                }
                BlockEditorEvent::ImageActivated { url, .. } => {
                    pane.dismiss_link_hover(cx);
                    let doc_dir = pane
                        .path
                        .parent()
                        .unwrap_or_else(|| std::path::Path::new("."))
                        .to_path_buf();
                    cx.emit(MarkdownEvent::OpenImageLightbox {
                        doc_dir,
                        uri: url.to_string(),
                    });
                }
                BlockEditorEvent::TablePasteMismatch => cx.emit(MarkdownEvent::TablePasteMismatch),
                BlockEditorEvent::TablePreviewRequested { markdown } => {
                    pane.dismiss_link_hover(cx);
                    cx.emit(MarkdownEvent::OpenTableLightbox {
                        markdown: markdown.clone(),
                    });
                }
                BlockEditorEvent::CodeBlockRunRequested { code, .. } => {
                    pane.dismiss_link_hover(cx);
                    cx.emit(MarkdownEvent::RunCodeBlock(code.clone()));
                }
                BlockEditorEvent::PasteRequested { request, item } => {
                    let text_fallback = item.text().map(|s| s.to_string());
                    match crate::image::clipboard::extract_images_from_clipboard(item) {
                        Ok(sources) if sources.is_empty() => {
                            editor.update(cx, |editor, cx| {
                                editor.apply_paste(request, text_fallback.as_deref(), cx);
                            });
                        }
                        Ok(_) => {
                            let consumed = editor.update(cx, |editor, cx| {
                                editor.apply_paste(request, None, cx)
                            });
                            if consumed {
                                pane.paste_clipboard_images_visual(item, cx);
                            }
                        }
                        Err(err) => {
                            editor.update(cx, |editor, cx| {
                                editor.apply_paste(request, None, cx);
                            });
                            pane.image_error = Some(err);
                            cx.notify();
                        }
                    }
                }
                BlockEditorEvent::Focus => cx.emit(MarkdownEvent::Focus),
                _ => {}
            },
        );
        let math_subscription =
            cx.subscribe_in(&math, window, |pane, _, event: &MathReady, window, cx| {
                match event {
                    MathReady::Ready => {
                        pane.visual_editor.update(cx, |_, cx| cx.notify());
                        if pane.export.borrow().is_some() {
                            cx.notify();
                        }
                    }
                    MathReady::Edit { id, latex, display } => {
                        let selected = pane.visual_editor.update(cx, |editor, cx| {
                            editor.select_custom_node(|node| formula_id(node) == Some(*id), cx)
                        });
                        if selected {
                            pane.toolbar_ready = false;
                            pane.toolbar_rest_task = Task::ready(());
                            pane.clear_toolbar_nav();
                            pane.close_color_picker();
                            pane.link_edit = None;
                            pane.dismiss_link_hover(cx);
                            let editor = cx.new(|cx| {
                                EditorState::new(window, cx)
                                    .line_number(false)
                                    .soft_wrap(true)
                                    .default_value(latex.clone())
                            });
                            let initial_good = pane.math.read(cx).cached_layout(latex, *display);
                            let observe = cx.observe(&editor, |_, _, cx| cx.notify());
                            let editor_focus = editor.clone();
                            window.defer(cx, move |window, cx| {
                                editor_focus.update(cx, |editor, cx| editor.focus(window, cx));
                            });
                            pane.formula_editor = Some(FormulaEditorSession {
                                editor,
                                display: *display,
                                last_good: Rc::new(RefCell::new(initial_good)),
                                _observe: observe,
                            });
                        }
                    }
                }
                cx.notify();
            });
        let mermaid_subscription = cx.subscribe(&mermaid, |pane, _, event: &MermaidEvent, cx| {
            match event {
                MermaidEvent::Ready => {
                    pane.visual_editor.update(cx, |_, cx| cx.notify());
                    cx.notify();
                }
                MermaidEvent::OpenLightbox { tree, image } => {
                    cx.emit(MarkdownEvent::OpenMermaidLightbox {
                        tree: Arc::clone(tree),
                        image: Arc::clone(image),
                    });
                }
            }
        });
        let bookmark_subscription = cx.subscribe(&bookmark, |pane, _, event: &BookmarkEvent, cx| {
            match event {
                BookmarkEvent::Updated => {
                    pane.visual_editor.update(cx, |_, cx| cx.notify());
                    cx.notify();
                }
                BookmarkEvent::WriteBack { block, url, body } => {
                    let block = *block;
                    let url = url.clone();
                    let body = body.clone();
                    pane.visual_editor.update(cx, |editor, cx| {
                        let is_bookmark = editor
                            .model()
                            .document()
                            .block(block)
                            .is_some_and(|b| {
                                b.code_language()
                                    .is_some_and(|l| l.eq_ignore_ascii_case("bookmark"))
                                    && b.text().is_some_and(|code| {
                                        crate::markdown::embeds::bookmark::normalize_bookmark_url(code)
                                            .is_some_and(|current| current == url)
                                    })
                            });
                        if is_bookmark {
                            editor.replace_plain_block_text(block, body, cx);
                        }
                    });
                    cx.notify();
                }
            }
        });
        let tweet_subscription = cx.subscribe(&tweet, |pane, _, event: &TweetEvent, cx| {
            match event {
                TweetEvent::Updated => {
                    pane.visual_editor.update(cx, |_, cx| cx.notify());
                    cx.notify();
                }
                TweetEvent::WriteBack { block, url, body } => {
                    let block = *block;
                    let url = url.clone();
                    let body = body.clone();
                    pane.visual_editor.update(cx, |editor, cx| {
                        let is_tweet = editor
                            .model()
                            .document()
                            .block(block)
                            .is_some_and(|b| {
                                b.code_language()
                                    .is_some_and(|l| l.eq_ignore_ascii_case("tweet"))
                                    && b.text().is_some_and(|code| {
                                        crate::markdown::embeds::tweet::parse_tweet_url(code)
                                            .is_some_and(|(current, _, _)| current == url)
                                    })
                            });
                        if is_tweet {
                            editor.replace_plain_block_text(block, body, cx);
                        }
                    });
                    cx.notify();
                }
            }
        });
        let weak_pane = cx.entity().downgrade();
        let pane_window = window.window_handle();
        let keystroke_subscription = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != pane_window {
                return;
            }
            let _ = weak_pane.update(cx, |pane, cx| {
                if pane.handle_toolbar_keystroke(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            });
        });
        let annotations = annotations::load_annotations(&path);
        let char_count = nonspace_char_count(&text);
        let mut pane = Self {
            export: Rc::new(RefCell::new(None)),
            export_width: px(0.),
            text: PaneText::Shared(text.into()),
            source_outline: None,
            last_visual_revision: (0, 0),
            char_count,
            path,
            project_root: None,
            project_files: Box::new(|_| &[]),
            card_resolver,
            card_embed_only: false,
            editing_card_embed: None,
            tag_color_lookup,
            property_schemas,
            wiki_menu_cache: RefCell::new(None),
            wiki_heading_cache: RefCell::new(None),
            title_input,
            headings: Vec::new(),
            outline_tree: Vec::new(),
            outline_parents: BTreeSet::new(),
            source_state: None,
            source_needs_sync: true,
            visual_needs_sync: false,
            pending_source_jump: None,
            source_heading_highlight_timer: Task::ready(()),
            source_outline_task: Task::ready(()),
            visual_editor,
            extensions,
            preview_extensions,
            loading: None,
            peer_sync_task: Task::ready(()),
            source: false,
            outline: false,
            outline_width: outline::PANEL_WIDTH,
            outline_drag: None,
            outline_initialized: false,
            outline_user_toggled: false,
            outline_anim_gen: 0,
            outline_closing: false,
            outline_closing_task: Task::ready(()),
            outline_scroll: ScrollHandle::new(),
            outline_collapsed: std::collections::BTreeSet::new(),
            outline_peek_open: false,
            outline_peek_trigger_hovered: false,
            outline_peek_bridge_hovered: false,
            outline_peek_panel_hovered: false,
            outline_peek_timer: Task::ready(()),
            outline_peek_presence: RefCell::new(crate::ui::MotionPresence::default()),
            active_heading: None,
            heading_click_lock_until: None,
            pane_outer_width: Rc::new(std::cell::Cell::new(0.0)),
            last_scroll_y: Rc::new(std::cell::Cell::new(px(0.))),
            reading,
            visible: true,
            backdrop_visible: false,
            zen_mode: false,
            focus: cx.focus_handle(),
            scroll,
            settings,
            math,
            formula_editor: None,
            pending_image: None,
            image_error: None,
            mermaid,
            bookmark,
            bookmark_create: None,
            bookmark_input,
            tweet,
            tweet_create: None,
            tweet_input,
            slash_menu_hovered: false,
            slash_index: 0,
            slash_scroll: ScrollHandle::new(),
            dismissed_slash_prefix: None,
            toolbar_ready: false,
            toolbar_generation: 0,
            toolbar_rest_task: Task::ready(()),
            toolbar_keep_open: false,
            toolbar_nav_index: None,
            toolbar_color_nav: None,
            shift_held: false,
            show_color_picker: false,
            active_highlight_color: "yellow".to_owned(),
            color_preset_editing: false,
            color_hex_editing: None,
            color_hex_input,
            color_hex_error: None,
            link_edit: None,
            link_input,
            link_text_input,
            footnote_edit: None,
            footnote_identifier_input,
            footnote_body_input,
            links: Default::default(),
            pending_visual_jump: None,
            search: search::SearchState::default(),
            search_input,
            replace_input,
            mouse_pos: None,
            pointer_velocity: crate::ui::PointerVelocityTracker::new(),
            hovered_block_id: None,
            block_menu_for: None,
            block_menu_submenu: BlockMenuSubmenu::None,
            block_menu_last_submenu: BlockMenuSubmenu::None,
            block_menu_hovered_trigger: BlockMenuSubmenu::None,
            block_menu_submenu_hovered: false,
            block_menu_submenu_clock: crate::ui::HoverIntentClock::new(),
            block_menu_submenu_presence: RefCell::new(crate::ui::MotionPresence::default()),
            block_menu_submenu_bounds: Rc::new(std::cell::Cell::new(None)),
            block_menu_safe_triangle: None,
            recent_block_color: None,
            annotations,
            annotation_order: RefCell::default(),
            active_annotation_id: None,
            canvas_backlinks: Vec::new(),
            canvas_highlight_ends: None,
            questions: Rc::default(),
            question_ranges: None,
            editing_popover_annotation: false,
            active_highlight_span: None,
            selected_annotation_id: None,
            editing_drawer_annotation_id: None,
            annotation_list_focus: cx.focus_handle(),
            annotation_list_scroll: ScrollHandle::new(),
            show_annotations_drawer: false,
            annotations_drawer_width: 300.0,
            annotations_drawer_drag: None,
            note_input,
            drawer_note_input,
            zoom_hud: crate::ui::ZoomHud::default(),
            translate: crate::translate::TranslatePopover::default(),
            _visual_subscription: visual_subscription,
            _math_subscription: math_subscription,
            _mermaid_subscription: mermaid_subscription,
            _bookmark_subscription: bookmark_subscription,
            _tweet_subscription: tweet_subscription,
            _keystroke_subscription: keystroke_subscription,
        };
        pane.load_visual(false, cx);
        pane
    }

    fn load_visual(&mut self, preserve_viewport: bool, cx: &mut Context<Self>) {
        self.loading = None;
        self.visual_needs_sync = false;
        if !preserve_viewport {
            self.bookmark.update(cx, |r, _| r.reset_document_hydration());
            self.tweet.update(cx, |r, _| r.reset_document_hydration());
        }
        let text_str = self.text.as_str();
        let long = text_str.len() > PREVIEW_BYTES;
        self.visual_editor.update(cx, |editor, cx| editor.set_readonly(long, cx));
        // A short preview is useful on first open. Reinstalling it during
        // a refresh would clamp a deep scroll offset to the preview height.
        if !long || !preserve_viewport {
            let preview_end = if long {
                let end = text_str.floor_char_boundary(PREVIEW_BYTES);
                text_str[..end].rfind('\n').unwrap_or(end)
            } else {
                text_str.len()
            };
            self.visual_editor.update(cx, |editor, cx| {
                editor
                    .set_source(&text_str[..preview_end], cx)
                    .expect("Markdown preview parses with the configured GPUI extensions");
            });
            self.retain_mermaid_blocks(cx);
        }
        if !long {
            if !self.source {
                self.sync_outline_from_visual(cx);
            }
            self.apply_pending_visual_jump(cx);
            return;
        }
        if !preserve_viewport && !self.source {
            self.set_outline_headings(Vec::new());
        }
        let text = self.text.to_shared();
        let extensions = self.extensions.clone();
        let prepared = cx.background_executor().spawn(async move {
            BlockEditorModel::from_markdown(&text, extensions)
                .expect("full Markdown parses with the configured GPUI extensions")
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let model = prepared.await;
            let _ = this.update(cx, |pane, cx| {
                pane.visual_editor.update(cx, |editor, cx| {
                    editor.set_model(model, cx);
                    editor.set_readonly(false, cx);
                });
                pane.retain_mermaid_blocks(cx);
                if !pane.source {
                    pane.sync_outline_from_visual(cx);
                    pane.reconcile_outline_state(cx);
                }
                pane.loading = None;
                pane.apply_pending_visual_jump(cx);
                cx.notify();
            });
        }));
    }

    fn retain_mermaid_blocks(&mut self, cx: &mut Context<Self>) {
        if !self.mermaid.read(cx).has_tracked_blocks() {
            return;
        }
        let ids: Vec<_> = self.visual_editor.read(cx).model().document().leaves()
            .filter(|block| block.code_language().is_some_and(|language| language.eq_ignore_ascii_case("mermaid")))
            .map(|block| block.id())
            .collect();
        self.mermaid.update(cx, |renderer, _| renderer.retain_blocks(ids));
    }

    pub fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = None;
        self.outline_peek_timer = Task::ready(());
        if let Some(source) = self.source_state.take() {
            source.editor.update(cx, |editor, _| editor.cancel_background_wrap());
        }
        self.mermaid.update(cx, |renderer, cx| renderer.release(window, cx));
    }

    pub fn is_source(&self) -> bool {
        self.source
    }

    pub fn source_text(&self) -> String {
        self.text.as_str().to_owned()
    }

    pub(crate) fn ask_ai_question_from_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.source {
            let Some(source_editor) = self.source_state.as_ref().map(|s| s.editor.clone()) else {
                return false;
            };
            let (text, range, anchor) = {
                let editor = source_editor.read(cx);
                let range = editor.selected_range();
                let anchor = editor
                    .range_to_bounds(&(range.start..range.start))
                    .or_else(|| editor.range_to_bounds(&(range.end..range.end)))
                    .map(|b| b.origin)
                    .unwrap_or_else(|| window.mouse_position());
                (editor.value().to_string(), range, anchor)
            };
            let Some(question) =
                crate::ai::source_question_from_selection(&text, range.clone(), self.path.clone())
            else {
                return false;
            };
            source_editor.update(cx, |editor, cx| {
                let end = editor.text().offset_to_position(range.end);
                editor.set_cursor_position(end, window, cx);
            });
            cx.emit(MarkdownEvent::Question(question, anchor));
            cx.notify();
            return true;
        }
        let editor = self.visual_editor.read(cx);
        let Some((text, occurrence)) = editor
            .selected_quote_and_occurrence()
            .or_else(|| editor.selected_plain_text().map(|s| (s, 0)))
            .filter(|(text, _)| !text.trim().is_empty())
        else {
            return false;
        };
        let anchor = editor
            .selection_window_bounds()
            .map(|b| b.origin)
            .unwrap_or_else(|| window.mouse_position());
        let question = crate::ai::Question::new(
            text,
            crate::ai::QuestionSource::Markdown {
                path: self.path.clone(),
                occurrence,
            },
        );
        if let BlockSelection::Text { head, .. } = *editor.model().selection() {
            self.visual_editor.update(cx, |editor, cx| {
                let _ = editor.set_selection(BlockSelection::caret(head), cx);
            });
        }
        self.toolbar_ready = false;
        cx.emit(MarkdownEvent::Question(question, anchor));
        cx.notify();
        true
    }

    pub(crate) fn locate_source_question(
        &mut self,
        text: &str,
        occurrence: usize,
        start_line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.source {
            if let Some(range) =
                crate::ai::find_source_question_range(self.text.as_str(), text, occurrence)
            {
                self.reveal_source_hit(range, window, cx);
                return;
            }
            self.jump_to_search_hit(start_line, None, Some(text), window, cx);
        } else {
            self.jump_to_canvas_quote(text, occurrence, None, start_line, window, cx);
        }
    }

    pub fn annotation_count(&self) -> usize {
        self.annotations.len()
    }

    pub fn toggle_annotations_drawer(&mut self, cx: &mut Context<Self>) {
        self.show_annotations_drawer = !self.show_annotations_drawer;
        cx.notify();
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    pub fn set_backdrop_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.backdrop_visible = visible;
        cx.notify();
    }

    pub fn set_zen_mode(&mut self, zen: bool, cx: &mut Context<Self>) {
        if self.zen_mode != zen {
            self.zen_mode = zen;
            cx.notify();
        }
    }

    pub fn is_search_open(&self) -> bool {
        self.search.is_open()
    }

    pub fn with_project_files(mut self, root: Option<PathBuf>, files: ProjectFiles) -> Self {
        self.project_root = root;
        self.project_files = files;
        self
    }

    pub fn with_card_resolver(self, resolver: crate::cards::CardContentResolver) -> Self {
        *self.card_resolver.write().expect("card resolver lock") = Some(resolver);
        self
    }

    pub(super) fn resolve_card_doc(
        &self,
        rel_path: &str,
        cx: &App,
    ) -> Option<crate::cards::CardDocument> {
        let resolver = self
            .card_resolver
            .read()
            .expect("card resolver lock")
            .clone()?;
        resolver(rel_path, cx)
    }

    /// Refresh embedded `.card.md` sticky note blocks when any card note changes.
    pub fn notify_card_embeds_changed(&mut self, cx: &mut Context<Self>) {
        self.wiki_menu_cache.get_mut().take();
        self.visual_editor.update(cx, |editor, cx| {
            editor.clear_projection_cache();
            cx.notify();
        });
        cx.notify();
    }

    pub(super) fn begin_card_embed_edit(
        &mut self,
        block_id: BlockId,
        rel_path: String,
        doc: crate::cards::CardDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reading || self.source {
            return;
        }
        let palette = crate::theme::palette();
        let style = crate::cards::sticky::StickyCardStyle::resolve(
            doc.color,
            palette,
            self.settings.card_use_handwritten_font,
            &self.settings.markdown_font,
            crate::cards::sticky::StickySurfaceMode::MarkdownEmbed,
        );
        let editor = crate::cards::sticky::new_tweet_card_editor(
            &self.math,
            &style,
            palette,
            window,
            cx,
        );
        editor.update(cx, |ed, cx| {
            let _ = ed.set_source(&doc.body, cx);
        });
        let sub = cx.subscribe_in(&editor, window, |pane, _, ev: &BlockEditorEvent, window, cx| {
            match ev {
                BlockEditorEvent::SubmitRequested => pane.commit_card_embed_edit(true, window, cx),
                BlockEditorEvent::Changed { .. } => cx.notify(),
                _ => {}
            }
        });
        let topic_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::cards::TOPIC_INPUT_PLACEHOLDER.get())
        });
        let topic_sub = cx.subscribe_in(&topic_input, window, |pane, input, ev: &InputEvent, window, cx| {
            let commit_input = |pane: &mut Self, input: &Entity<InputState>, val: &str, window: &mut Window, cx: &mut Context<Self>| {
                let added = pane
                    .editing_card_embed
                    .as_mut()
                    .is_some_and(|session| crate::cards::push_topics_from_input(&mut session.topics, val));
                if added {
                    input.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                    pane.visual_editor.update(cx, |ed, cx| {
                        ed.clear_projection_cache();
                        cx.notify();
                    });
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
        self.editing_card_embed = Some(CardEmbedEditSession {
            block_id,
            rel_path,
            color: doc.color,
            timestamp: doc.sort_timestamp,
            topics: doc.topics,
            editor: editor.clone(),
            topic_input,
            _sub: sub,
            _topic_sub: topic_sub,
        });
        self.visual_editor.update(cx, |ed, cx| {
            let _ = ed.set_selection(BlockSelection::caret(BlockPosition::new(block_id, 0)), cx);
            ed.clear_projection_cache();
            cx.notify();
        });
        window.defer(cx, move |window, cx| {
            editor.update(cx, |ed, cx| ed.focus(window, cx));
        });
        cx.notify();
    }

    fn set_card_embed_edit_color(
        &mut self,
        color: crate::cards::CardColor,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.editing_card_embed.as_mut() else {
            return;
        };
        session.color = color;
        let palette = crate::theme::palette();
        let style = crate::cards::sticky::StickyCardStyle::resolve(
            color,
            palette,
            self.settings.card_use_handwritten_font,
            &self.settings.markdown_font,
            crate::cards::sticky::StickySurfaceMode::MarkdownEmbed,
        );
        crate::cards::sticky::sync_tweet_card_editor_style(&session.editor, &style, palette, cx);
        self.visual_editor.update(cx, |ed, cx| {
            ed.clear_projection_cache();
            cx.notify();
        });
        cx.notify();
    }

    fn remove_card_embed_edit_topic(&mut self, topic: &str, cx: &mut Context<Self>) {
        let Some(session) = self.editing_card_embed.as_mut() else {
            return;
        };
        session.topics.retain(|t| !t.eq_ignore_ascii_case(topic));
        self.visual_editor.update(cx, |ed, cx| {
            ed.clear_projection_cache();
            cx.notify();
        });
        cx.notify();
    }

    fn commit_card_embed_edit(
        &mut self,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut session) = self.editing_card_embed.take() else {
            return;
        };
        if save {
            let pending = session.topic_input.read(cx).value();
            crate::cards::push_topics_from_input(&mut session.topics, &pending);
            let body = session.editor.read(cx).model().source();
            cx.emit(MarkdownEvent::SaveCardNote {
                rel_path: session.rel_path,
                body,
                color: session.color,
                topics: session.topics,
            });
        }
        self.visual_editor.update(cx, |ed, cx| {
            ed.clear_projection_cache();
            ed.focus(window, cx);
            cx.notify();
        });
        cx.notify();
    }

    /// Insert a freshly created `.card.md` embed at the caret and immediately enter in-place editing.
    ///
    /// Receives the pre-resolved `CardDocument` from `Workspace` so we never re-entrantly
    /// read `Workspace` while it is already being updated.
    pub fn insert_and_edit_card_embed(
        &mut self,
        card: crate::cards::CardDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.source || self.reading {
            return;
        }
        self.card_embed_only = false;
        let current_rel = self.current_rel_path().unwrap_or_default();
        let url = crate::markdown::links::format_relative_link_url(&current_rel, &card.rel_path, None);
        let alt = crate::cards::card_preview_title(
            &card.body,
            crate::i18n::cards::EMBED_BADGE.get(),
        );
        let markdown = format!("![{alt}]({url})");

        let mut inserted_block: Option<BlockId> = None;
        self.visual_editor.update(cx, |editor, cx| {
            let before_ids: std::collections::HashSet<BlockId> = editor
                .model()
                .document()
                .leaves()
                .map(|b| b.id())
                .collect();
            editor.replace_selected_markdown(&markdown, cx);
            inserted_block = editor
                .model()
                .document()
                .leaves()
                .find(|b| !before_ids.contains(&b.id()) && b.kind() == BlockKind::Image)
                .or_else(|| {
                    editor
                        .model()
                        .document()
                        .leaves()
                        .filter(|b| b.kind() == BlockKind::Image)
                        .last()
                })
                .map(|b| b.id());
        });

        if let Some(block_id) = inserted_block {
            let rel_path = card.rel_path.clone();
            self.begin_card_embed_edit(block_id, rel_path, card, window, cx);
        } else {
            self.visual_editor.update(cx, |ed, cx| ed.focus(window, cx));
        }
        cx.notify();
    }

    pub fn with_tag_colors(
        self,
        lookup: crate::markdown::frontmatter::TagColorLookup,
    ) -> Self {
        *self
            .tag_color_lookup
            .write()
            .expect("tag color lookup lock") = Some(lookup);
        self
    }

    pub fn with_property_schemas(
        self,
        bridge: crate::markdown::frontmatter::PropertySchemaBridge,
    ) -> Self {
        *self
            .property_schemas
            .write()
            .expect("property schema bridge lock") = Some(bridge);
        self
    }

    fn current_rel_path(&self) -> Option<String> {
        let root = self.project_root.as_ref()?;
        if let Ok(rel) = self.path.strip_prefix(root) {
            return Some(rel.to_string_lossy().replace('\\', "/"));
        }
        let canon_root = dunce::canonicalize(root).ok()?;
        let canon_path = dunce::canonicalize(&self.path).ok()?;
        canon_path
            .strip_prefix(&canon_root)
            .ok()
            .map(|rel| rel.to_string_lossy().replace('\\', "/"))
    }

    pub fn apply_settings(
        &mut self,
        settings: &AppSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.show_line_numbers != settings.show_line_numbers
            && let Some(source) = &self.source_state
        {
            source.editor.update(cx, |editor, cx| {
                editor.set_line_number(settings.show_line_numbers, window, cx);
            });
        }
        let body_size = px(settings.markdown_font_size as f32);
        let previous_size = px(self.settings.markdown_font_size as f32);
        let inline = crate::ui::inline_code_style(settings, body_size);
        let block = crate::ui::block_code_style(settings, body_size);
        if inline != crate::ui::inline_code_style(&self.settings, previous_size)
            || block != crate::ui::block_code_style(&self.settings, previous_size)
        {
            self.visual_editor.update(cx, |editor, cx| {
                editor.set_code_styles(inline, block, cx);
            });
        }
        if body_size != previous_size {
            let rem_size = window.rem_size();
            self.visual_editor.update(cx, |editor, cx| {
                editor.set_typography_styles(
                    crate::ui::markdown_paragraph_gap(body_size, rem_size),
                    move |level| crate::ui::markdown_heading_style(body_size, level),
                    cx,
                );
            });
        }
        let caret_color: Hsla = gpui_kit::rgb(crate::theme::palette().accent).into();
        if self.visual_editor.read(cx).editor_style().caret() != caret_color {
            self.visual_editor.update(cx, |editor, cx| {
                editor.set_editor_style(
                    editor.editor_style().clone().with_caret(caret_color),
                    cx,
                );
            });
        }
        let card_style_changed = self.settings.handwritten_font != settings.handwritten_font
            || self.settings.card_use_handwritten_font != settings.card_use_handwritten_font
            || self.settings.markdown_font != settings.markdown_font
            || self.settings.theme.palette != settings.theme.palette;
        self.settings.clone_from(settings);
        if card_style_changed {
            self.visual_editor.update(cx, |editor, cx| {
                editor.clear_projection_cache();
                cx.notify();
            });
        }
        cx.notify();
    }

    pub fn sync(
        &mut self,
        text: &str,
        removed_annotation: Option<&AnnotationItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.text.eq_str(text) {
            return;
        }
        self.peer_sync_task = Task::ready(());
        // A fully loaded visual model can absorb this mark edit in place. A
        // preview or a model stale from source edits needs the saved snapshot.
        let applied_in_place = removed_annotation.is_some_and(|item| {
            self.loading.is_none()
                && !self.visual_needs_sync
                && self.visual_editor.update(cx, |editor, cx| {
                    editor.sync_cleared_highlight(&item.quote, item.occurrence, text, cx)
                })
        });
        self.text = PaneText::Shared(text.to_owned().into());
        self.source_outline = None;
        self.char_count = nonspace_char_count(text);
        self.source_needs_sync = true;
        self.pending_source_jump = None;
        if applied_in_place && !self.source {
            self.sync_outline_from_visual(cx);
        } else if !applied_in_place {
            self.load_visual(true, cx);
        }
        if self.source {
            self.parse_outline();
            self.load_source(true, window, cx);
        }
        cx.notify();
    }

    /// Coalesced peer split-pane sync from a Rope-backed visual snapshot.
    /// Keeps `text` and `char_count` current in O(1) on every keystroke while
    /// debouncing the expensive full re-parse/source reload so typing in the
    /// active pane never stalls on split-screen updates.
    pub fn sync_snapshot(
        &mut self,
        snapshot: markdown_editor::SourceSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.text.eq_snapshot(&snapshot) {
            return;
        }
        self.char_count = snapshot.nonspace_chars();
        self.text = PaneText::Snapshot(snapshot);
        self.source_outline = None;
        self.source_needs_sync = true;
        self.pending_source_jump = None;
        let window_handle = window.window_handle();
        self.peer_sync_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(120))
                .await;
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |pane, cx| {
                    pane.load_visual(true, cx);
                    if pane.source {
                        pane.parse_outline();
                        pane.load_source(true, window, cx);
                    }
                    cx.notify();
                });
            });
        });
    }

    pub fn refresh_locale(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.title_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::markdown::UNTITLED_PAGE_PLACEHOLDER.get(), window, cx);
        });
        self.link_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::markdown::LINK_INPUT_PLACEHOLDER.get(), window, cx);
        });
        self.link_text_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::markdown::LINK_TEXT_PLACEHOLDER.get(), window, cx);
        });
        self.color_hex_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::markdown::COLOR_HEX_PLACEHOLDER.get(), window, cx);
        });
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::markdown::SEARCH_DOC_PLACEHOLDER.get(), window, cx);
        });
        self.replace_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::markdown::REPLACE_WITH_PLACEHOLDER.get(), window, cx);
        });
        self.note_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::markdown::ANNOTATION_PLACEHOLDER.get(), window, cx);
        });
        self.drawer_note_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::markdown::ANNOTATION_PLACEHOLDER.get(), window, cx);
        });
    }

    pub fn sync_annotations(&mut self, items: &[AnnotationItem], cx: &mut Context<Self>) {
        // Close inputs whose record changed so stale text cannot overwrite a tool edit.
        let unchanged = |id: &u64| items.iter().find(|item| item.id == *id)
            .is_some_and(|item| self.annotations.iter().any(|old| old == item));
        self.active_annotation_id = self.active_annotation_id.filter(unchanged);
        self.editing_drawer_annotation_id = self.editing_drawer_annotation_id.filter(unchanged);
        self.selected_annotation_id = self.selected_annotation_id.filter(|id| items.iter().any(|item| item.id == *id));
        self.annotations = items.to_vec();
        self.annotation_order.get_mut().take();
        cx.notify();
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.source {
            let source_editor = self.ensure_source_editor(window, cx);
            window.defer(cx, move |window, cx| {
                source_editor.update(cx, |editor, cx| editor.focus(window, cx));
            });
        } else {
            self.defer_focus_visual(window, cx);
        }
        cx.emit(MarkdownEvent::Focus);
    }

    fn defer_focus_visual(&self, window: &mut Window, cx: &mut Context<Self>) {
        let visual_editor = self.visual_editor.clone();
        window.defer(cx, move |window, cx| {
            visual_editor.update(cx, |editor, cx| editor.focus(window, cx));
        });
    }

    pub(super) fn show_empty_templates(&self) -> bool {
        !self.source && self.loading.is_none() && self.char_count == 0
    }

    pub(super) fn apply_empty_template(
        &mut self,
        template_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let markdown = match template_id {
            "todo" => crate::i18n::markdown::todo_template_markdown(),
            _ => return,
        };
        let synced = self.visual_editor.update(cx, |editor, cx| {
            editor.set_readonly(false, cx);
            editor.set_source(&markdown, cx)?;
            Ok::<markdown_editor::SourceSnapshot, SharedString>(editor.source_snapshot())
        });
        if let Ok(snapshot) = synced {
            self.char_count = snapshot.nonspace_chars();
            self.text = PaneText::Snapshot(snapshot.clone());
            self.source_outline = None;
            self.source_needs_sync = true;
            self.retain_mermaid_blocks(cx);
            self.sync_outline_from_visual(cx);
            cx.emit(MarkdownEvent::ChangeSnapshot(snapshot));
            self.defer_focus_visual(window, cx);
            cx.notify();
        }
    }

    fn ensure_source_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<EditorState> {
        if let Some(source) = &self.source_state {
            return source.editor.clone();
        }
        let show_line_numbers = self.settings.show_line_numbers;
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("markdown")
                .searchable(false)
                .line_number(show_line_numbers)
                .soft_wrap(true)
                .background_wrap_for_large_values(PREVIEW_BYTES)
                .context_menu(false)
        });
        let heading_highlight = editor.update(cx, |editor, cx| {
            editor.create_range_decorations_collection(Vec::new(), cx)
        });
        let question_highlight = editor.update(cx, |editor, cx| {
            editor.create_range_decorations_collection(Vec::new(), cx)
        });
        let bracket_highlight = crate::ui::attach_editor_bracket_highlight(&editor, window, cx);
        let question_observe = cx.observe(&editor, |pane: &mut Self, _, cx| {
            if pane.source && !pane.questions.is_empty() {
                cx.notify();
            }
        });
        let subscription = cx.subscribe_in(
            &editor,
            window,
            |pane: &mut Self, state, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) && pane.source {
                    // A source edit supersedes any model currently being prepared.
                    pane.loading = None;
                    pane.mermaid.update(cx, |renderer, _| renderer.retain_blocks([]));
                    let next_text: SharedString = state.read(cx).value().to_string().into();
                    pane.char_count = nonspace_char_count(next_text.as_str());
                    pane.text = PaneText::Shared(next_text.clone());
                    pane.visual_needs_sync = true;
                    pane.annotation_order.get_mut().take();
                    pane.schedule_source_outline_parse(cx);
                    if !pane.questions.is_empty() {
                        pane.sync_source_question_highlights(cx);
                    }
                    if pane.search.is_open() {
                        pane.sync_source_search_metrics(cx);
                    }
                    cx.emit(MarkdownEvent::Change(next_text));
                    cx.notify();
                } else if matches!(event, InputEvent::Focus) {
                    cx.emit(MarkdownEvent::Focus);
                }
            },
        );
        self.source_state = Some(SourceEditorState {
            editor: editor.clone(),
            heading_highlight,
            question_highlight,
            _subscription: subscription,
            _question_observe: question_observe,
            _bracket_highlight: bracket_highlight,
        });
        self.source_needs_sync = true;
        self.sync_source_question_highlights(cx);
        editor
    }

    fn schedule_source_outline_parse(&mut self, cx: &mut Context<Self>) {
        self.source_outline_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.source {
                    pane.parse_outline();
                    cx.notify();
                }
            });
        });
    }

    fn load_source(&mut self, preserve_viewport: bool, window: &mut Window, cx: &mut Context<Self>) {
        let source_editor = self.ensure_source_editor(window, cx);
        let text_len = self.text.len();
        let text_string = self.text.as_str().to_owned();
        source_editor.update(cx, |editor, cx| {
            if text_len > PREVIEW_BYTES {
                editor.set_value_wrapped_in_background(text_string, preserve_viewport, window, cx);
            } else {
                let offset = editor.scroll_offset();
                editor.set_value(text_string, window, cx);
                if preserve_viewport {
                    editor.set_scroll_offset(offset, cx);
                }
            }
        });
        self.source_needs_sync = false;
        self.sync_source_question_highlights(cx);
        cx.notify();
    }

    pub fn toggle_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.source = !self.source;
        if self.source {
            self.dismiss_link_hover(cx);
            self.link_edit = None;
            self.parse_outline();
            let source_editor = self.ensure_source_editor(window, cx);
            if self.source_needs_sync {
                self.load_source(false, window, cx);
            }
            if self.search.is_open() {
                self.sync_active_search_to_source(cx);
            }
            source_editor.update(cx, |editor, cx| editor.focus(window, cx));
        } else {
            // Keep the editor once opened: the rope, undo history, selection and
            // viewport are source-mode state and cannot be restored from Markdown text.
            if let Some(source) = &self.source_state {
                source.editor.update(cx, |editor, cx| {
                    editor.cancel_background_wrap();
                    editor.close_search(cx);
                });
            }
            self.pending_source_jump = None;
            if self.visual_needs_sync {
                self.load_visual(false, cx);
            } else if self.loading.is_none() {
                self.sync_outline_from_visual(cx);
            }
            if self.search.is_open() {
                let query = self.search_input.read(cx).value().to_string();
                self.run_search(&query, 0, cx);
            }
            self.defer_focus_visual(window, cx);
        }
        cx.emit(MarkdownEvent::Focus);
        cx.notify();
    }

    fn run_command(&mut self, command: EditorCommand, cx: &mut Context<Self>) {
        self.visual_editor.update(cx, |editor, cx| {
            let _ = editor.run(command, cx);
        });
    }
}
