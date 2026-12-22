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
use crate::bookmark::{BookmarkEvent, BookmarkRenderer};
use crate::tweet::{TweetEvent, TweetRenderer};
use crate::annotations::{self, AnnotationItem, HIGHLIGHT_COLORS};
use crate::files::{ProjectFile, line_byte_range, nonspace_char_count};
use crate::model::AppSettings;
use comrak::{Arena, Options, nodes::NodeValue, parse_document};
use crate::ui::{FolioContextMenuExt, RADIUS, SPACING};
use gpui_kit::{
    assets::IconName,
    base::{HandleEdge, StyledExt, resize_handle, text::MarkdownExtensions},
    component::{
        Sizable,
        input::{
            BufferPoint, Editor, EditorState, Input, InputEvent, InputState, Position,
            RangeDecoration, RangeDecorationCollection, RangeDecorationStyle, RopeExt,
            TextareaState,
        },
        tooltip::Tooltip,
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

mod emoji;
mod link_popover;
mod outline;
mod search;
mod view;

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
    OpenTableLightbox {
        markdown: SharedString,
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

#[derive(Clone, Copy)]
struct SlashCommand {
    id: &'static str,
    title: &'static str,
    hint: &'static str,
    keywords: &'static [&'static str],
    icon: IconName,
}

const SLASH_COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        id: "text",
        title: "正文段落",
        hint: "T",
        keywords: &["text", "p", "paragraph", "zw", "zhengwen", "正文"],
        icon: IconName::Type,
    },
    SlashCommand {
        id: "h1",
        title: "一级标题",
        hint: "#",
        keywords: &["h1", "heading1", "title", "bt1", "一级标题", "标题"],
        icon: IconName::Heading1,
    },
    SlashCommand {
        id: "h2",
        title: "二级标题",
        hint: "##",
        keywords: &["h2", "heading2", "bt2", "二级标题", "标题"],
        icon: IconName::Heading2,
    },
    SlashCommand {
        id: "h3",
        title: "三级标题",
        hint: "###",
        keywords: &["h3", "heading3", "bt3", "三级标题", "标题"],
        icon: IconName::Heading3,
    },
    SlashCommand {
        id: "h4",
        title: "四级标题",
        hint: "####",
        keywords: &["h4", "heading4", "bt4", "四级标题", "标题"],
        icon: IconName::Heading4,
    },
    SlashCommand {
        id: "bullet",
        title: "无序列表",
        hint: "-",
        keywords: &["ul", "list", "bullet", "lb", "无序列表", "列表"],
        icon: IconName::List,
    },
    SlashCommand {
        id: "ordered",
        title: "有序列表",
        hint: "1.",
        keywords: &["ol", "ordered", "number", "yxlb", "有序列表"],
        icon: IconName::ListOrdered,
    },
    SlashCommand {
        id: "todo",
        title: "任务待办",
        hint: "[]",
        keywords: &["todo", "task", "check", "rw", "任务", "待办"],
        icon: IconName::ListTodo,
    },
    SlashCommand {
        id: "quote",
        title: "引用块",
        hint: ">",
        keywords: &["quote", "blockquote", "yy", "引用"],
        icon: IconName::TextQuote,
    },
    SlashCommand {
        id: "details",
        title: "可折叠区域",
        hint: "<details>",
        keywords: &["details", "fold", "collapse", "zhedie", "折叠", "可折叠区域"],
        icon: IconName::TextQuote,
    },
    SlashCommand {
        id: "code",
        title: "代码块",
        hint: "```",
        keywords: &["code", "codeblock", "dm", "代码"],
        icon: IconName::CodeXml,
    },
    SlashCommand {
        id: "table",
        title: "表格 (3×3)",
        hint: "▦",
        keywords: &["table", "grid", "bg", "表格"],
        icon: IconName::Table2,
    },
    SlashCommand {
        id: "math",
        title: "数学公式块",
        hint: "$$",
        keywords: &["math", "latex", "formula", "gs", "公式", "数学"],
        icon: IconName::Sigma,
    },
    SlashCommand {
        id: "divider",
        title: "分割线",
        hint: "---",
        keywords: &["hr", "divider", "line", "fgx", "分割线"],
        icon: IconName::Minus,
    },
    SlashCommand {
        id: "columns2",
        title: "两栏布局",
        hint: "2栏",
        keywords: &["col", "cols", "column", "columns", "2col", "two", "fl", "fenlan", "两栏", "分栏", "多栏", "混排"],
        icon: IconName::Columns2,
    },
    SlashCommand {
        id: "columns3",
        title: "三栏布局",
        hint: "3栏",
        keywords: &["col", "cols", "column", "columns", "3col", "three", "sanlan", "三栏", "分栏", "多栏", "混排"],
        icon: IconName::Columns2,
    },
    SlashCommand {
        id: "link",
        title: "链接",
        hint: "[]()",
        keywords: &["link", "url", "href", "lj", "lianjie", "链接", "超链接"],
        icon: IconName::Link,
    },
    SlashCommand {
        id: "image",
        title: "插入本地图片",
        hint: "IMG",
        keywords: &["img", "image", "pic", "tp", "图片"],
        icon: IconName::Image,
    },
    SlashCommand {
        id: "bookmark",
        title: "网页书签",
        hint: "URL",
        keywords: &["bookmark", "web", "link", "card", "sq", "shuqian", "网页", "书签"],
        icon: IconName::Bookmark,
    },
    SlashCommand {
        id: "tweet",
        title: "X 推文",
        hint: "X",
        keywords: &["x", "tweet", "twitter", "post", "embed", "推文", "推特"],
        icon: IconName::Globe,
    },
    SlashCommand {
        id: "emoji",
        title: "表情符号",
        hint: ":",
        keywords: &["emoji", "emote", "smile", "bq", "表情", "符号"],
        icon: IconName::Sparkles,
    },
];

fn extract_slash_query(prefix: &str) -> Option<(usize, String)> {
    let slash_pos = prefix.rfind('/')?;
    if slash_pos > 0 {
        let prev = prefix[..slash_pos].chars().next_back()?;
        if !prev.is_whitespace() {
            return None;
        }
    }
    let query = &prefix[slash_pos + 1..];
    if query.len() > 24 || query.chars().any(char::is_whitespace) {
        return None;
    }
    Some((query.len() + 1, query.to_lowercase()))
}

fn slash_command_title(cmd: &SlashCommand) -> String {
    if let Some(name) = cmd.id.strip_prefix("emoji:") {
        return match crate::i18n::locale() {
            crate::i18n::Locale::ZhCn => cmd.title.to_owned(),
            crate::i18n::Locale::En => name.replace('_', " "),
        };
    }
    match cmd.id {
        "text" => crate::i18n::markdown::SLASH_TEXT.get().to_owned(),
        "h1" => crate::i18n::markdown::SLASH_H1.get().to_owned(),
        "h2" => crate::i18n::markdown::SLASH_H2.get().to_owned(),
        "h3" => crate::i18n::markdown::SLASH_H3.get().to_owned(),
        "h4" => crate::i18n::markdown::SLASH_H4.get().to_owned(),
        "bullet" => crate::i18n::markdown::SLASH_BULLET.get().to_owned(),
        "ordered" => crate::i18n::markdown::SLASH_ORDERED.get().to_owned(),
        "todo" => crate::i18n::markdown::SLASH_TODO.get().to_owned(),
        "quote" => crate::i18n::markdown::SLASH_QUOTE.get().to_owned(),
        "details" => crate::i18n::markdown::SLASH_DETAILS.get().to_owned(),
        "code" => crate::i18n::markdown::SLASH_CODE.get().to_owned(),
        "table" => crate::i18n::markdown::SLASH_TABLE.get().to_owned(),
        "math" => crate::i18n::markdown::SLASH_MATH.get().to_owned(),
        "divider" => crate::i18n::markdown::SLASH_DIVIDER.get().to_owned(),
        "columns2" => crate::i18n::markdown::SLASH_COLUMNS_2.get().to_owned(),
        "columns3" => crate::i18n::markdown::SLASH_COLUMNS_3.get().to_owned(),
        "link" => crate::i18n::markdown::SLASH_LINK.get().to_owned(),
        "image" => crate::i18n::markdown::SLASH_IMAGE.get().to_owned(),
        "bookmark" => crate::i18n::markdown::SLASH_BOOKMARK.get().to_owned(),
        "tweet" => crate::i18n::markdown::SLASH_TWEET.get().to_owned(),
        "emoji" => crate::i18n::markdown::SLASH_EMOJI.get().to_owned(),
        _ => cmd.title.to_owned(),
    }
}

const MAX_SLASH_RECENT: usize = 4;
static SLASH_RECENT: std::sync::OnceLock<std::sync::Mutex<Vec<String>>> = std::sync::OnceLock::new();

fn is_media_slash_command(id: &str) -> bool {
    matches!(id, "image" | "bookmark" | "tweet")
}

fn slash_recent_path() -> Option<PathBuf> {
    Some(crate::storage::data_directory().ok()?.join("slash-recent.json"))
}

fn slash_recent_ids() -> Vec<String> {
    let lock = SLASH_RECENT.get_or_init(|| {
        let loaded = slash_recent_path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|id| SLASH_COMMANDS.iter().any(|c| c.id == id))
            .take(MAX_SLASH_RECENT)
            .collect();
        std::sync::Mutex::new(loaded)
    });
    lock.lock().expect("slash recent lock").clone()
}

fn record_slash_recent(cmd_id: &str) {
    if cmd_id.starts_with("emoji:") || !SLASH_COMMANDS.iter().any(|c| c.id == cmd_id) {
        return;
    }
    let _ = slash_recent_ids();
    if let Some(lock) = SLASH_RECENT.get() {
        let mut guard = lock.lock().expect("slash recent lock");
        guard.retain(|id| id != cmd_id);
        guard.insert(0, cmd_id.to_owned());
        guard.truncate(MAX_SLASH_RECENT);
        if let Some(path) = slash_recent_path()
            && let Ok(bytes) = serde_json::to_vec(&*guard)
        {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, bytes);
        }
    }
}

fn filter_slash_commands(query: &str) -> (Vec<&'static SlashCommand>, usize, usize) {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        let recent_ids = slash_recent_ids();
        let mut out: Vec<&'static SlashCommand> = Vec::new();
        for id in &recent_ids {
            if let Some(cmd) = SLASH_COMMANDS.iter().find(|c| c.id == id) {
                out.push(cmd);
            }
        }
        let recent_count = out.len();
        let mut basic_count = 0;
        for cmd in SLASH_COMMANDS.iter().filter(|c| !is_media_slash_command(c.id)) {
            out.push(cmd);
            basic_count += 1;
        }
        for cmd in SLASH_COMMANDS.iter().filter(|c| is_media_slash_command(c.id)) {
            out.push(cmd);
        }
        return (out, recent_count, basic_count);
    }
    let filtered = SLASH_COMMANDS
        .iter()
        .filter(|cmd| {
            cmd.title.to_lowercase().contains(&q)
                || slash_command_title(cmd).to_lowercase().contains(&q)
                || cmd.id.contains(&q)
                || cmd.keywords.iter().any(|k| k.contains(&q))
        })
        .collect();
    (filtered, 0, 0)
}

/// Both menus share token replacement, keyboard navigation and caret anchoring.
/// The leading colon is kept in the display query to distinguish emoji search.
fn quick_insert_items(prefix: &str) -> Option<(usize, String, Vec<&'static SlashCommand>, usize, usize)> {
    if let Some((len, query)) = emoji::query(prefix) {
        let items = emoji::ITEMS.iter().filter(|item| {
            query.is_empty() || item.title.contains(&query)
                || item.keywords.iter().any(|word| word.contains(&query))
        }).collect();
        return Some((len, format!(":{query}"), items, 0, 0));
    }
    let (len, query) = extract_slash_query(prefix)?;
    let (items, recent_count, basic_count) = filter_slash_commands(&query);
    Some((len, query, items, recent_count, basic_count))
}

#[derive(Clone, Debug)]
struct WikiLinkCandidate {
    title: String,
    subtitle: String,
    target_rel: String,
    anchor: Option<String>,
    icon: IconName,
}

type ProjectFiles = Box<dyn for<'a> Fn(&'a App) -> &'a [ProjectFile]>;

enum QuickInsertMenu {
    Slash {
        token_len: usize,
        query: String,
        items: Vec<&'static SlashCommand>,
        recent_count: usize,
        basic_count: usize,
    },
    WikiLink {
        token_len: usize,
        query: String,
        items: Vec<WikiLinkCandidate>,
    },
}

impl QuickInsertMenu {
    fn len(&self) -> usize {
        match self {
            Self::Slash { items, .. } => items.len(),
            Self::WikiLink { items, .. } => items.len(),
        }
    }

}

fn wikilink_file_icon(rel_path: &str) -> IconName {
    match std::path::Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("md") => IconName::FileText,
        Some("canvas") => IconName::ListTree,
        Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "svg") => IconName::Image,
        _ => IconName::FileCode,
    }
}

fn hsla_for_color_name(name: &str) -> Hsla {
    rgb(crate::annotations::highlight_mark_rgb(name)).into()
}

fn hsla_to_hex(color: Hsla) -> String {
    let rgba = gpui::Rgba::from(color);
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        byte(rgba.r),
        byte(rgba.g),
        byte(rgba.b)
    )
}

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

struct FormulaEditorSession {
    editor: Entity<EditorState>,
    display: bool,
    last_good: Rc<RefCell<Option<Arc<crate::math_layout::MathLayout>>>>,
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
    _subscription: Subscription,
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
    tag_color_lookup: Arc<std::sync::RwLock<Option<crate::markdown::frontmatter::TagColorLookup>>>,
    property_schemas: Arc<std::sync::RwLock<Option<crate::markdown::frontmatter::PropertySchemaBridge>>>,
    wiki_menu_cache: RefCell<Option<(String, std::time::Instant, Vec<WikiLinkCandidate>)>>,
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
    active_heading: Option<usize>,
    heading_click_lock_until: Option<std::time::Instant>,
    pane_outer_width: Rc<std::cell::Cell<f32>>,
    last_scroll_y: Rc<std::cell::Cell<Pixels>>,
    reading: bool,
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
    link_hover: Option<link_popover::LinkHoverState>,
    link_hover_gen: u64,
    link_hover_dismiss_task: Task<()>,
    link_hover_copied_task: Task<()>,
    link_preview_scroll: ScrollHandle,
    link_preview_cache: RefCell<Option<link_popover::LinkPreviewCache>>,
    pending_visual_jump: Option<PendingVisualJump>,
    // Inline search state
    search: search::SearchState,
    search_input: Entity<InputState>,
    replace_input: Entity<InputState>,
    // Left gutter block handle & menu
    mouse_pos: Option<Point<Pixels>>,
    hovered_block_id: Option<BlockId>,
    block_menu_for: Option<BlockMenuAnchor>,
    block_menu_turn_open: bool,
    // Annotations (Chrome-style highlights & comments)
    annotations: Vec<AnnotationItem>,
    canvas_backlinks: Vec<crate::canvas::CanvasBacklink>,
    canvas_highlight_ends: Option<(u64, u64, Vec<(BlockPosition, usize)>)>,
    annotation_order: RefCell<Option<(u64, Vec<usize>)>>,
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

impl EventEmitter<MarkdownEvent> for MarkdownPane {}

impl MarkdownPane {
    pub fn path(&self) -> &std::path::Path { &self.path }

    /// Release transient projection and autocomplete caches when a tab is hidden.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if !visible && self.export.borrow().is_none() {
            self.dismiss_link_hover(cx);
            self.visual_editor.update(cx, |editor, _| editor.clear_projection_cache());
            self.wiki_menu_cache.get_mut().take();
            self.wiki_heading_cache.get_mut().take();
            self.annotation_order.get_mut().take();
        }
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
        let property_schemas: Arc<
            std::sync::RwLock<Option<crate::markdown::frontmatter::PropertySchemaBridge>>,
        > = Arc::new(std::sync::RwLock::new(None));
        let tag_pane = cx.weak_entity();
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
            editor.set_scrollbar_theme(crate::ui::scrollbar_theme());
            editor
        });
        let weak_pane = cx.weak_entity();
        visual_editor.update(cx, |editor, _| {
            editor.set_slash_key_handler(move |editor, key, window, cx| {
                if !matches!(key, "up" | "down" | "enter" | "tab") {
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
                        pane.update(cx, |pane, cx| {
                            pane.slash_index = (pane.slash_index + count - 1) % count;
                            pane.scroll_slash_item_into_view(pane.slash_index);
                            cx.notify();
                        });
                        true
                    }
                    "down" => {
                        pane.update(cx, |pane, cx| {
                            pane.slash_index = (pane.slash_index + 1) % count;
                            pane.scroll_slash_item_into_view(pane.slash_index);
                            cx.notify();
                        });
                        true
                    }
                    "enter" | "tab" => {
                        let chosen = slash_index.min(count - 1);
                        let weak_for_defer = weak_pane.clone();
                        match menu {
                            QuickInsertMenu::Slash { token_len, items, .. } => {
                                let cmd_id = items[chosen].id;
                                window.defer(cx, move |window, cx| {
                                    if let Some(pane) = weak_for_defer.upgrade() {
                                        pane.update(cx, |pane, cx| {
                                            pane.execute_slash_command(cmd_id, token_len, window, cx);
                                        });
                                    }
                                });
                            }
                            QuickInsertMenu::WikiLink { token_len, items, .. } => {
                                let Ok(range) = editor.capture_suffix(token_len) else {
                                    return false;
                                };
                                let candidate = items[chosen].clone();
                                window.defer(cx, move |window, cx| {
                                    if let Some(pane) = weak_for_defer.upgrade() {
                                        pane.update(cx, |pane, cx| {
                                            pane.execute_wikilink_insert(&candidate, range, window, cx);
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
            |pane: &mut Self, _, event: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    pane.replace_current(cx);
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
                    pane.block_menu_turn_open = false;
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
                            if let Some(existing) =
                                pane.annotations.iter().find(|a| {
                                    a.quote == quote && a.occurrence == occurrence
                                }).cloned()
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
                    pane.handle_link_hovered(url.clone(), cx);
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
                BlockEditorEvent::TablePreviewRequested { markdown } => {
                    pane.dismiss_link_hover(cx);
                    cx.emit(MarkdownEvent::OpenTableLightbox {
                        markdown: markdown.clone(),
                    });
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
                                        crate::bookmark::normalize_bookmark_url(code)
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
                                        crate::tweet::parse_tweet_url(code)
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
            active_heading: None,
            heading_click_lock_until: None,
            pane_outer_width: Rc::new(std::cell::Cell::new(0.0)),
            last_scroll_y: Rc::new(std::cell::Cell::new(px(0.))),
            reading,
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
            link_hover: None,
            link_hover_gen: 0,
            link_hover_dismiss_task: Task::ready(()),
            link_hover_copied_task: Task::ready(()),
            link_preview_scroll: ScrollHandle::new(),
            link_preview_cache: RefCell::new(None),
            pending_visual_jump: None,
            search: search::SearchState::default(),
            search_input,
            replace_input,
            mouse_pos: None,
            hovered_block_id: None,
            block_menu_for: None,
            block_menu_turn_open: false,
            annotations,
            annotation_order: RefCell::default(),
            active_annotation_id: None,
            canvas_backlinks: Vec::new(),
            canvas_highlight_ends: None,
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
        let ids: Vec<_> = self.visual_editor.read(cx).model().document().leaves()
            .filter(|block| block.code_language().is_some_and(|language| language.eq_ignore_ascii_case("mermaid")))
            .map(|block| block.id())
            .collect();
        self.mermaid.update(cx, |renderer, _| renderer.retain_blocks(ids));
    }

    fn set_outline_headings(&mut self, headings: Vec<OutlineHeading>) {
        // Window and split-pane resizing redraws the outline without changing its headings.
        self.outline_tree = outline::build_tree(&headings);
        self.outline_parents = outline::parent_indices(&self.outline_tree);
        self.headings = headings;
        self.wiki_menu_cache.get_mut().take();
    }

    fn parse_outline(&mut self) {
        let headings = self.source_outline.take().unwrap_or_else(|| Self::outline_headings(self.text.as_str()));
        self.set_outline_headings(headings);
        self.clamp_outline_state();
    }

    /// Build outline headings directly from the visual editor's cached heading
    /// blocks without serializing Markdown or running `comrak::parse_document`.
    fn sync_outline_from_visual(&mut self, cx: &App) {
        let editor = self.visual_editor.read(cx);
        self.last_visual_revision = (editor.revision(), editor.structure_revision());
        let summaries = editor.heading_summaries();
        let headings = summaries
            .into_iter()
            .map(|(level, title)| {
                let display_title = outline::clean_outline_title(&title);
                OutlineHeading {
                    range: 0..0,
                    line: 0,
                    level,
                    title,
                    display_title,
                }
            })
            .collect();
        self.set_outline_headings(headings);
        self.clamp_outline_state();
    }

    fn clamp_outline_state(&mut self) {
        let len = self.headings.len();
        self.outline_collapsed.retain(|&ix| ix < len);
        if self.active_heading.is_some_and(|ix| ix >= len) {
            self.active_heading = (len > 0).then_some(0);
        } else if self.active_heading.is_none() && len > 0 {
            self.active_heading = Some(0);
        }
    }

    fn ensure_source_outline(&mut self) {
        if !self.source && self.source_outline.is_none() {
            self.source_outline = Some(Self::outline_headings(self.text.as_str()));
        }
    }

    fn reconcile_outline_state(&mut self, cx: &App) {
        let len = self.headings.len();
        self.outline_collapsed.retain(|&ix| ix < len);
        let trigger = self.outline_trigger_offset();
        self.active_heading = self
            .visual_editor
            .read(cx)
            .active_heading_index(trigger)
            .or((len > 0).then_some(0));
        let width = self.pane_outer_width.get();
        if !self.source
            && !self.outline_user_toggled
            && !self.headings.is_empty()
            && width >= outline::AUTO_OPEN_WIDTH
        {
            self.outline = true;
            self.outline_closing = false;
        }
    }

    fn outline_headings(text: &str) -> Vec<OutlineHeading> {
        let body = markdown_editor::split_frontmatter(text).map_or(text, |header| header.body);
        let byte_offset = text.len() - body.len();
        let line_offset = text[..byte_offset].bytes().filter(|&b| b == b'\n').count();
        let arena = Arena::new();
        let root = parse_document(&arena, body, &Options::default());
        let lines: Vec<_> = std::iter::once(0)
            .chain(body.match_indices('\n').map(|(offset, _)| offset + 1))
            .collect();
        root.descendants()
            .filter_map(|node| {
                let data = node.data.borrow();
                let NodeValue::Heading(heading) = &data.value else {
                    return None;
                };
                let position = data.sourcepos;
                let start = byte_offset
                    + lines
                        .get(position.start.line.saturating_sub(1))
                        .copied()
                        .unwrap_or(0)
                    + position.start.column.saturating_sub(1);
                let end = (byte_offset
                    + lines
                        .get(position.end.line.saturating_sub(1))
                        .copied()
                        .unwrap_or(0)
                    + position.end.column)
                    .min(text.len());
                let title: String = node
                    .descendants()
                    .filter_map(|child| match &child.data.borrow().value {
                        NodeValue::Text(text) => Some(text.to_string()),
                        NodeValue::Code(code) => Some(code.literal.clone()),
                        NodeValue::SoftBreak => Some(" ".to_owned()),
                        _ => None,
                    })
                    .collect();
                let display_title = outline::clean_outline_title(&title);
                Some(OutlineHeading {
                    range: start..end,
                    line: line_offset + position.start.line.saturating_sub(1),
                    level: heading.level,
                    title,
                    display_title,
                })
            })
            .collect()
    }

    pub fn is_outline_open(&self) -> bool {
        self.outline && !self.outline_closing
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

    pub fn selected_text_for_ai(&self, cx: &App) -> String {
        if self.source {
            self.source_state
                .as_ref()
                .map(|s| s.editor.read(cx).selected_text().to_string())
                .unwrap_or_default()
        } else {
            self.visual_editor
                .read(cx)
                .selected_plain_text()
                .unwrap_or_default()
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
        self.search.is_open() && !self.source
    }

    pub fn outline_docked_width(&self) -> f32 {
        if self.is_outline_open() && !self.is_outline_overlay() {
            self.docked_outline_panel_width()
        } else {
            0.0
        }
    }

    pub(super) fn outline_panel_width(&self) -> f32 {
        self.outline_width
            .clamp(outline::MIN_WIDTH, outline::MAX_WIDTH)
    }

    pub(super) fn floating_outline_panel_width(&self) -> f32 {
        let width = self.outline_panel_width();
        let pane_w = self.pane_outer_width.get();
        if pane_w > 0.0 {
            width.min((pane_w - 24.0).max(outline::MIN_WIDTH))
        } else {
            width
        }
    }

    fn docked_outline_panel_width(&self) -> f32 {
        self.outline_panel_width()
    }

    fn is_outline_rendered(&self) -> bool {
        self.outline || self.outline_closing
    }

    fn is_outline_overlay(&self) -> bool {
        let w = self.pane_outer_width.get();
        !self.source && w > 0.0 && w < outline::OVERLAY_WIDTH
    }

    pub(super) fn can_peek_outline(&self) -> bool {
        !self.is_outline_rendered()
    }

    pub(super) fn is_outline_peek_hovered(&self) -> bool {
        self.outline_peek_trigger_hovered
            || self.outline_peek_bridge_hovered
            || self.outline_peek_panel_hovered
    }

    pub fn dismiss_outline_peek(&mut self, cx: &mut Context<Self>) {
        let was_open = self.outline_peek_open;
        self.outline_peek_open = false;
        self.outline_peek_trigger_hovered = false;
        self.outline_peek_bridge_hovered = false;
        self.outline_peek_panel_hovered = false;
        self.outline_peek_timer = Task::ready(());
        if was_open {
            cx.notify();
        }
    }

    pub fn on_outline_peek_trigger_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.outline_peek_trigger_hovered = hovered;
        if hovered {
            if !self.can_peek_outline() {
                return;
            }
            if self.outline_peek_open {
                self.outline_peek_timer = Task::ready(());
                return;
            }
            self.outline_peek_timer = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(outline::PEEK_OPEN_DELAY_MS))
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    if pane.outline_peek_trigger_hovered && pane.can_peek_outline() {
                        pane.outline_peek_open = true;
                        pane.sync_active_heading(cx);
                        cx.notify();
                    }
                });
            });
        } else if self.outline_peek_open {
            if !self.is_outline_peek_hovered() {
                self.schedule_outline_peek_close(cx);
            }
        } else {
            self.outline_peek_timer = Task::ready(());
        }
    }

    pub(super) fn on_outline_peek_bridge_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.outline_peek_bridge_hovered = hovered;
        if hovered {
            self.outline_peek_timer = Task::ready(());
        } else if self.outline_peek_open && !self.is_outline_peek_hovered() {
            self.schedule_outline_peek_close(cx);
        }
    }

    pub(super) fn on_outline_peek_panel_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.outline_peek_panel_hovered = hovered;
        if hovered {
            self.outline_peek_timer = Task::ready(());
        } else if self.outline_peek_open && !self.is_outline_peek_hovered() {
            self.schedule_outline_peek_close(cx);
        }
    }

    pub(super) fn schedule_outline_peek_close(&mut self, cx: &mut Context<Self>) {
        self.outline_peek_timer = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(outline::PEEK_CLOSE_DELAY_MS))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if !pane.outline_peek_open || pane.is_outline_peek_hovered() || pane.outline_drag.is_some() {
                    return;
                }
                pane.outline_peek_open = false;
                cx.notify();
            });
        });
    }

    pub fn toggle_outline(&mut self, cx: &mut Context<Self>) {
        self.outline_user_toggled = true;
        self.outline_initialized = true;
        self.dismiss_outline_peek(cx);
        if self.is_outline_open() {
            self.close_outline(cx);
        } else {
            self.outline = true;
            self.outline_closing = false;
            self.outline_closing_task = Task::ready(());
            self.outline_anim_gen = self.outline_anim_gen.wrapping_add(1);
            self.sync_active_heading(cx);
            cx.notify();
        }
    }

    fn close_outline(&mut self, cx: &mut Context<Self>) {
        if !self.outline || self.outline_closing {
            return;
        }
        self.outline_closing = true;
        self.outline_anim_gen = self.outline_anim_gen.wrapping_add(1);
        self.outline_closing_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(outline::ANIMATION_MS + 10))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.outline_closing {
                    pane.outline = false;
                    pane.outline_closing = false;
                    cx.notify();
                }
            });
        });
        cx.notify();
    }

    fn handle_pane_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.source || width <= 0.0 {
            return;
        }
        let prev = self.pane_outer_width.replace(width);
        let mut changed = false;

        if !self.outline_initialized {
            self.outline_initialized = true;
            if !self.outline_user_toggled
                && !self.headings.is_empty()
                && width >= outline::AUTO_OPEN_WIDTH
            {
                self.outline = true;
                self.outline_closing = false;
                changed = true;
            }
        } else {
            let was_overlay = prev > 0.0 && prev < outline::OVERLAY_WIDTH;
            let is_overlay = width < outline::OVERLAY_WIDTH;
            if was_overlay != is_overlay {
                changed = true;
            }
            if !self.outline_user_toggled {
                if is_overlay && self.is_outline_open() {
                    self.outline = false;
                    self.outline_closing = false;
                    changed = true;
                } else if !self.is_outline_open()
                    && !self.headings.is_empty()
                    && width >= outline::AUTO_OPEN_WIDTH
                    && prev < outline::AUTO_OPEN_WIDTH
                {
                    self.outline = true;
                    self.outline_closing = false;
                    self.outline_anim_gen = self.outline_anim_gen.wrapping_add(1);
                    changed = true;
                }
            }
        }

        if changed {
            cx.notify();
        }
    }

    pub(super) fn outline_trigger_offset_for(viewport_height: Pixels) -> Pixels {
        if viewport_height > px(0.) {
            viewport_height * 0.25 + px(12.)
        } else {
            px(96.)
        }
    }

    fn outline_trigger_offset(&self) -> Pixels {
        Self::outline_trigger_offset_for(self.scroll.bounds().size.height)
    }

    fn sync_active_heading(&mut self, cx: &mut Context<Self>) {
        if self.source || self.headings.is_empty() {
            return;
        }
        let editor = self.visual_editor.read(cx);
        if editor.is_navigating()
            || self
                .heading_click_lock_until
                .is_some_and(|until| std::time::Instant::now() < until)
        {
            return;
        }
        let next = editor.active_heading_index(self.outline_trigger_offset());
        if next != self.active_heading {
            self.active_heading = next;
            cx.notify();
        }
    }

    fn on_outline_heading_click(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_heading = Some(index);
        self.heading_click_lock_until =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(480));
        self.navigate_heading(index, window, cx);
        if self.is_outline_overlay() {
            self.close_outline(cx);
        }
    }

    fn handle_link_click(&mut self, raw: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = raw.trim();
        if url.is_empty() {
            return;
        }
        if url.starts_with("#folio-footnote:") || url.starts_with("#folio-footnote-ref:") {
            return;
        }
        if let Some(fragment) = url.strip_prefix('#') {
            self.navigate_to_anchor(fragment, window, cx);
            return;
        }
        cx.emit(MarkdownEvent::OpenLink(url.to_owned()));
    }

    pub fn navigate_to_anchor(&mut self, anchor: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            self.pending_visual_jump = Some(PendingVisualJump::Heading(anchor.to_owned()));
            return;
        }
        self.reveal_anchor(anchor, Some(window), cx);
    }

    pub(crate) fn jump_to_kb_hit(&mut self, hit: &SearchHit, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_source_outline();
        if self.source {
            if self
                .source_state
                .as_ref()
                .is_some_and(|s| s.editor.read(cx).is_loading_wrapped_value())
            {
                self.pending_source_jump = Some(PendingSourceJump::KbHit(hit.clone()));
                return;
            }
            self.pending_source_jump = None;
            if let Some(range) = hit.source_keyword(self.text.as_str()) {
                self.reveal_source_hit(range, window, cx);
                return;
            }
        } else {
            if self.loading.is_some() && hit.keyword.is_some() && hit.line_start.is_some() {
                // The first-paint model can omit the hit and is replaced after the full parse.
                self.pending_visual_jump = Some(PendingVisualJump::KbHit(hit.clone()));
                return;
            }
            if self.select_kb_keyword(hit, cx) {
                return;
            }
        }

        let heading = crate::rag::pipeline::clean_heading_text(
            hit.heading.rsplit(" > ").next().unwrap(),
        );
        let snippet = (hit.keyword.is_none() || hit.line_start.is_none()).then_some(hit.snippet.as_str());
        self.jump_to_search_hit(hit.line_start, Some(&heading), snippet, window, cx);
    }

    fn select_kb_keyword(&mut self, hit: &SearchHit, cx: &mut Context<Self>) -> bool {
        let text_str = self.text.as_str();
        let Some(range) = hit.source_keyword(text_str) else {
            return false;
        };
        let source_headings = self.source_outline.as_ref().expect("visual search has source positions");
        let section = source_headings.partition_point(|heading| heading.range.start <= range.start);
        let start_heading = section.checked_sub(1);
        // Raw HTML can hide a header from the source parser while the visual
        // model imports it inside a fold. Use whole-document context in that case.
        let aligned = source_headings.len() == self.headings.len()
            && [start_heading, Some(section)].into_iter().flatten().all(|index| {
                source_headings.get(index).is_none_or(|source| {
                    let visual = &self.headings[index];
                    source.level == visual.level && source.display_title == visual.display_title
                })
            });
        let start_heading = start_heading.filter(|_| aligned);
        let start = start_heading.map_or(0, |index| source_headings[index].range.start);
        let keyword = text_str[range.clone()].to_ascii_lowercase();
        let occurrence = text_str[start..range.start]
            .to_ascii_lowercase()
            .matches(&keyword)
            .count();
        self.visual_editor.update(cx, |editor, cx| {
            let start_block = start_heading.and_then(|index| editor.heading_block_at(index));
            let end_block = aligned.then(|| editor.heading_block_at(section)).flatten();
            // A snippet can include text from several leaves. Compare the context on each
            // side of the token and use its section-local ordinal when contexts tie.
            let selection = editor.model().document().leaves()
                .skip_while(|block| start_block.is_some_and(|start| block.id() != start))
                .take_while(|block| end_block != Some(block.id()))
                .filter_map(|block| Some((block.id(), block.text()?)))
                .flat_map(|(block, text)| {
                    hit.keyword_occurrences(text)
                        .into_iter()
                        .map(move |(range, score)| (block, range, score))
                })
                .enumerate()
                .max_by_key(|(index, (_, _, score))| (*score, Reverse(index.abs_diff(occurrence))))
                .map(|(_, (block, range, _))| BlockSelection::Text {
                    anchor: BlockPosition::new(block, range.start),
                    head: BlockPosition::new(block, range.end),
                });
            selection.is_some_and(|selection| editor.navigate_to_selection(selection, cx).is_ok())
        })
    }

    fn reveal_source_hit(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = &self.source_state else {
            return;
        };
        source.editor.update(cx, |editor, cx| {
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
        source.heading_highlight.set(
            vec![RangeDecoration::new(range)
                .with_style(RangeDecorationStyle::Fill)
                .with_color(gpui_kit::base::Theme::global(cx).tokens.colors.selection)],
            cx,
        );
        self.source_heading_highlight_timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(1400)).await;
            let _ = this.update(cx, |pane, cx| {
                if let Some(source) = &pane.source_state {
                    source.heading_highlight.clear(cx);
                }
            });
        });
        cx.notify();
    }

    pub fn jump_to_search_hit(
        &mut self,
        line_1based: Option<usize>,
        heading_title: Option<&str>,
        snippet_phrase: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.source {
            if let Some(line_num) = line_1based
                && self
                    .source_state
                    .as_ref()
                    .is_some_and(|s| !s.editor.read(cx).is_loading_wrapped_value())
            {
                if let Some(range) = line_byte_range(self.text.as_str(), line_num.saturating_sub(1)) {
                    self.reveal_source_hit(range, window, cx);
                }
                return;
            }
            if let Some(heading) = heading_title
                && let Some(idx) = self.find_heading_index(heading)
            {
                self.navigate_heading(idx, window, cx);
            }
            return;
        }

        if self.loading.is_none()
            && let Some(phrase) = snippet_phrase
                .map(|s| s.trim_matches('…').trim())
                .filter(|s| !s.is_empty())
        {
            let probe: String = phrase.chars().take(24).collect();
            let matched = self.visual_editor.update(cx, |editor, cx| {
                if editor.select_quote_occurrence(&probe, 0, cx) {
                    editor.focus(window, cx);
                    true
                } else {
                    false
                }
            });
            if matched {
                cx.notify();
                return;
            }
        }
        if let Some(heading) = heading_title {
            self.navigate_to_anchor(heading, window, cx);
        }
    }

    fn reveal_anchor(&mut self, anchor: &str, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(index) = self.find_heading_index(anchor) else {
            return;
        };
        if let Some(window) = window {
            self.navigate_heading(index, window, cx);
        } else {
            self.select_visual_heading(index, None, cx);
            cx.notify();
        }
    }

    fn reveal_annotation(&mut self, id: u64, cx: &mut Context<Self>) {
        // The preview is replaced by the full model, including its selection.
        if self.loading.is_some() {
            self.pending_visual_jump = Some(PendingVisualJump::Annotation(id));
        } else if let Some(item) = self.annotations.iter().find(|item| item.id == id) {
            self.visual_editor.update(cx, |editor, cx| {
                editor.select_quote_occurrence(&item.quote, item.occurrence, cx);
            });
        }
    }

    fn apply_pending_visual_jump(&mut self, cx: &mut Context<Self>) {
        match self.pending_visual_jump.take() {
            Some(PendingVisualJump::Heading(anchor)) => self.reveal_anchor(&anchor, None, cx),
            Some(PendingVisualJump::Annotation(id)) => self.reveal_annotation(id, cx),
            Some(PendingVisualJump::KbHit(hit)) => {
                if !self.select_kb_keyword(&hit, cx) {
                    let heading = crate::rag::pipeline::clean_heading_text(
                        hit.heading.rsplit(" > ").next().unwrap(),
                    );
                    self.reveal_anchor(&heading, None, cx);
                }
            }
            Some(PendingVisualJump::Quote {
                quote,
                occurrence,
                fallback_heading,
            }) => {
                let matched = self
                    .visual_editor
                    .update(cx, |editor, cx| editor.select_quote_occurrence(&quote, occurrence, cx));
                if !matched && let Some(heading) = fallback_heading {
                    self.reveal_anchor(&heading, None, cx);
                }
            }
            None => {}
        }
    }

    pub fn set_canvas_backlinks(
        &mut self,
        mut links: Vec<crate::canvas::CanvasBacklink>,
        cx: &mut Context<Self>,
    ) {
        links.retain(|link| link.anchor_ref.starts_with("md_quote_at:"));
        if self.canvas_backlinks == links {
            return;
        }
        self.canvas_backlinks = links;
        self.canvas_highlight_ends = None;
        cx.notify();
    }

    pub fn jump_to_canvas_quote(
        &mut self,
        quote: &str,
        occurrence: usize,
        fallback_heading: Option<&str>,
        line_hint: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.source {
            self.jump_to_search_hit(line_hint, fallback_heading, Some(quote), window, cx);
            return true;
        }
        if self.loading.is_some() {
            self.pending_visual_jump = Some(PendingVisualJump::Quote {
                quote: quote.to_owned(),
                occurrence,
                fallback_heading: fallback_heading.map(str::to_owned),
            });
            return true;
        }
        let matched = self.visual_editor.update(cx, |editor, cx| {
            if editor.select_quote_occurrence(quote, occurrence, cx) {
                editor.focus(window, cx);
                true
            } else {
                false
            }
        });
        if matched {
            cx.notify();
            return true;
        }
        if let Some(heading) = fallback_heading {
            self.navigate_to_anchor(heading, window, cx);
        }
        false
    }

    fn active_heading_context(&mut self) -> (Vec<String>, Option<usize>) {
        self.ensure_source_outline();
        let Some(active_ix) = self.active_heading.filter(|ix| *ix < self.headings.len()) else {
            return (Vec::new(), None);
        };
        let active = &self.headings[active_ix];
        let line_hint = if let Some(source) = &self.source_outline {
            source.get(active_ix)
                .filter(|heading| source.len() == self.headings.len()
                    && heading.level == active.level && heading.display_title == active.display_title)
                .map(|heading| heading.line + 1)
        } else {
            Some(active.line + 1)
        };
        let mut chain = Vec::new();
        let mut current_level = self.headings[active_ix].level;
        chain.push(self.headings[active_ix].display_title.clone());
        for heading in self.headings[..active_ix].iter().rev() {
            if heading.level < current_level {
                chain.push(heading.display_title.clone());
                current_level = heading.level;
            }
        }
        chain.reverse();
        (chain, line_hint)
    }

    fn find_heading_index(&self, anchor: &str) -> Option<usize> {
        match_heading_index(&self.headings, anchor)
    }

    fn navigate_heading(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.source {
            let Some(source) = &self.source_state else {
                return;
            };
            if source.editor.read(cx).is_loading_wrapped_value() {
                self.pending_source_jump = Some(PendingSourceJump::Heading(index));
                return;
            }
            let Some(heading) = self.headings.get(index) else {
                return;
            };
            let range = heading.range.clone();
            let line = heading.line;
            source.editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(line as u32, 0), window, cx);
                if let Some(line_height) = editor.line_height() {
                    // Display rows account for wrapping before the target line.
                    let row = editor.display_map().buffer_line_to_display_row(line);
                    let mut offset = editor.scroll_offset();
                    offset.y = editor.input_bounds().size.height * 0.25 - line_height * row;
                    editor.set_scroll_offset(offset, cx);
                }
            });
            source.heading_highlight.set(vec![RangeDecoration::new(range)
                .with_style(RangeDecorationStyle::Fill)
                .with_color(gpui_kit::base::Theme::global(cx).tokens.colors.selection)], cx);
            self.source_heading_highlight_timer = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1200))
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    if let Some(source) = &pane.source_state {
                        source.heading_highlight.clear(cx);
                    }
                });
            });
        } else {
            self.select_visual_heading(index, Some(window), cx);
        }
        cx.notify();
    }

    fn select_visual_heading(
        &mut self,
        index: usize,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(block) = self.visual_editor.read(cx).heading_block_at(index) else {
            return;
        };
        let visual_editor = self.visual_editor.clone();
        if let Some(window) = window {
            window.defer(cx, move |window, cx| {
                visual_editor.update(cx, |editor, cx| {
                    if editor.navigate_to_heading(block, cx).is_ok() {
                        editor.focus(window, cx);
                    }
                });
            });
        } else {
            visual_editor.update(cx, |editor, cx| {
                let _ = editor.navigate_to_heading(block, cx);
            });
        }
    }

    pub fn with_project_files(mut self, root: Option<PathBuf>, files: ProjectFiles) -> Self {
        self.project_root = root;
        self.project_files = files;
        self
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

    fn wikilink_candidates(&self, query: &str, cx: &App) -> Vec<WikiLinkCandidate> {
        let current_rel = self.current_rel_path().unwrap_or_default();
        if let Some((file_part, heading_part)) = query.split_once('#') {
            let file_q = file_part.trim();
            let heading_q = heading_part.trim().to_lowercase();
            if file_q.is_empty() {
                return self
                    .headings
                    .iter()
                    .filter(|h| {
                        !h.title.trim().is_empty() && (heading_q.is_empty()
                            || h.display_title.to_lowercase().contains(&heading_q)
                            || h.title.to_lowercase().contains(&heading_q))
                    })
                    .take(20)
                    .map(|h| WikiLinkCandidate {
                        title: h.display_title.clone(),
                        subtitle: format!(
                            "{} · H{}",
                            crate::i18n::markdown::WIKILINK_CURRENT_DOC_BADGE.get(),
                            h.level
                        ),
                        target_rel: current_rel.clone(),
                        anchor: Some(h.title.clone()),
                        icon: IconName::Heading,
                    })
                    .collect();
            }

            let Some(root) = self.project_root.as_ref() else {
                return Vec::new();
            };
            let file_q_lower = file_q.to_lowercase();
            let best_md = (self.project_files)(cx)
                .iter()
                .map(|file| &file.path)
                .filter(|p| crate::files::is_markdown(p))
                .filter_map(|rel| {
                    let stem = std::path::Path::new(rel)
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    let rel_lower = rel.to_lowercase();
                    let score = if stem == file_q_lower || rel_lower == file_q_lower {
                        0u8
                    } else if stem.starts_with(&file_q_lower) {
                        1
                    } else if stem.contains(&file_q_lower) {
                        2
                    } else if rel_lower.contains(&file_q_lower) {
                        3
                    } else {
                        return None;
                    };
                    Some((score, rel))
                })
                .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.len().cmp(&b.1.len())));

            let Some((_, target_rel)) = best_md else {
                return Vec::new();
            };
            let full = root.join(target_rel);
            let stem = std::path::Path::new(target_rel)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| target_rel.clone());
            let Ok(meta) = std::fs::metadata(&full) else {
                return Vec::new();
            };
            let Ok(modified) = meta.modified() else {
                return Vec::new();
            };
            let mut cache = self.wiki_heading_cache.borrow_mut();
            if cache.as_ref().is_none_or(|(path, time, size, _)| {
                *path != full || *time != modified || *size != meta.len()
            }) {
                let Ok(bytes) = std::fs::read(&full) else {
                    return Vec::new();
                };
                // Use the same titles that the destination editor can navigate to.
                let headings = Self::outline_headings(&String::from_utf8_lossy(&bytes));
                *cache = Some((full, modified, meta.len(), headings));
            }
            return cache.as_ref().unwrap().3.iter()
                .filter(|h| !h.title.trim().is_empty() && (heading_q.is_empty()
                    || h.display_title.to_lowercase().contains(&heading_q)
                    || h.title.to_lowercase().contains(&heading_q)))
                .take(20)
                .map(|h| WikiLinkCandidate {
                    title: h.display_title.clone(),
                    subtitle: format!("{stem} · H{}", h.level),
                    target_rel: target_rel.clone(),
                    anchor: Some(h.title.clone()),
                    icon: IconName::Heading,
                })
                .collect();
        }

        if self.project_root.is_none() {
            return Vec::new();
        }
        let q = query.trim().to_lowercase();
        let mut scored: Vec<_> = (self.project_files)(cx)
            .iter()
            .map(|file| file.path.as_str())
            .filter(|rel| {
                #[cfg(windows)]
                {
                    !rel.eq_ignore_ascii_case(&current_rel)
                }
                #[cfg(not(windows))]
                {
                    *rel != current_rel
                }
            })
            .filter_map(|rel| {
                let is_md = crate::files::is_markdown(rel);
                let path = std::path::Path::new(rel);
                let file_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(rel);
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(file_name);
                let stem_lower = stem.to_lowercase();
                let name_lower = file_name.to_lowercase();
                let rel_lower = rel.to_lowercase();

                let match_rank = if q.is_empty() {
                    0u8
                } else if stem_lower == q || name_lower == q {
                    0
                } else if stem_lower.starts_with(&q) || name_lower.starts_with(&q) {
                    1
                } else if stem_lower.contains(&q) || name_lower.contains(&q) {
                    2
                } else if rel_lower.contains(&q) {
                    3
                } else {
                    return None;
                };
                Some((match_rank, !is_md, rel_lower, rel, if is_md { stem } else { file_name }))
            })
            .collect();

        scored.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        scored.into_iter().take(20).map(|(_, _, _, rel, title)| {
                let path = std::path::Path::new(rel);
                let parent = path
                    .parent()
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                let subtitle = if parent.is_empty() {
                    path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|e| format!(".{e}"))
                        .unwrap_or_default()
                } else {
                    parent
                };
                WikiLinkCandidate {
                    title: title.to_owned(),
                    subtitle,
                    target_rel: rel.to_owned(),
                    anchor: None,
                    icon: wikilink_file_icon(rel),
                }
            })
            .collect()
    }

    fn quick_insert_menu(&self, prefix: &str, cx: &App) -> Option<QuickInsertMenu> {
        if let Some((token_len, query)) = crate::markdown::links::extract_wikilink_query(prefix) {
            // Rendering and keyboard navigation reuse the same ranking for a query.
            // Expiration lets an open menu pick up changes to other files.
            let mut cache = self.wiki_menu_cache.borrow_mut();
            if cache.as_ref().is_none_or(|(cached_query, time, _)| {
                *cached_query != query || time.elapsed() >= std::time::Duration::from_secs(2)
            }) {
                *cache = Some((
                    query.clone(),
                    std::time::Instant::now(),
                    self.wikilink_candidates(&query, cx),
                ));
            }
            let items = &cache.as_ref().unwrap().2;
            if !items.is_empty() {
                return Some(QuickInsertMenu::WikiLink {
                    token_len,
                    query,
                    items: items.clone(),
                });
            }
            return None;
        }
        let (token_len, query, items, recent_count, basic_count) = quick_insert_items(prefix)?;
        if items.is_empty() {
            return None;
        }
        Some(QuickInsertMenu::Slash {
            token_len,
            query,
            items,
            recent_count,
            basic_count,
        })
    }

    fn active_quick_insert_menu(&self, cx: &App) -> Option<QuickInsertMenu> {
        if self.source {
            return None;
        }
        let editor = self.visual_editor.read(cx);
        if editor.is_readonly()
            || editor.is_composing()
            || editor.block_kind_at_caret() == Some(BlockKind::CodeBlock)
            || editor.selection_window_bounds().is_some()
        {
            return None;
        }
        let prefix = editor.caret_prefix()?;
        if self.dismissed_slash_prefix.as_deref() == Some(prefix) {
            return None;
        }
        self.quick_insert_menu(prefix, cx)
    }

    fn execute_wikilink_insert(
        &mut self,
        candidate: &WikiLinkCandidate,
        mut range: CapturedRange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.source {
            return;
        }
        let current_rel = self.current_rel_path().unwrap_or_default();
        let is_same_file = {
            #[cfg(windows)]
            {
                current_rel.eq_ignore_ascii_case(&candidate.target_rel)
            }
            #[cfg(not(windows))]
            {
                current_rel == candidate.target_rel
            }
        };
        let url = if is_same_file
            && let Some(fragment) = candidate.anchor.as_deref()
                .and_then(crate::markdown::links::format_heading_fragment)
        {
            fragment
        } else {
            crate::markdown::links::format_relative_link_url(
                &current_rel,
                &candidate.target_rel,
                candidate.anchor.as_deref(),
            )
        };
        self.visual_editor.update(cx, |editor, cx| {
            if editor.replace_captured_with_link(&mut range, &candidate.title, &url, cx).is_ok() {
                editor.focus(window, cx);
            }
        });
        cx.notify();
    }

    fn scroll_slash_item_into_view(&self, index: usize) {
        let item_h = 38.0;
        let viewport_h = 320.0;
        let top_y = index as f32 * item_h;
        let bottom_y = top_y + item_h;
        let current_scroll = f32::from(-self.slash_scroll.offset().y).max(0.0);

        if top_y < current_scroll {
            let target = top_y.max(0.0);
            self.slash_scroll.set_offset(point(px(0.), px(-target)));
        } else if bottom_y > current_scroll + viewport_h {
            let target = bottom_y - viewport_h + 4.0;
            self.slash_scroll.set_offset(point(px(0.), px(-target)));
        }
    }

    fn execute_slash_command(
        &mut self,
        cmd_id: &str,
        token_len: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let replacement = if cmd_id == "emoji" {
            Some(":")
        } else {
            emoji::ITEMS.iter().find(|item| item.id == cmd_id).map(|item| item.hint)
        };
        if let Some(replacement) = replacement {
            // Replace the search token in one edit: Undo restores it, and UTF-8
            // byte lengths stay aligned even for Chinese queries and joined emoji.
            self.visual_editor.update(cx, |editor, cx| {
                if let Ok(mut range) = editor.capture_suffix(token_len) {
                    let _ = editor.replace_captured(&mut range, replacement, cx);
                }
                editor.focus(window, cx);
            });
            cx.notify();
            return;
        }
        let fallback_bounds = (cmd_id == "link")
            .then(|| self.visual_editor.read(cx).caret_window_bounds())
            .flatten();
        self.visual_editor.update(cx, |editor, cx| {
            if let Ok(mut range) = editor.capture_suffix(token_len) {
                let _ = editor.replace_captured(&mut range, "", cx);
            }
        });
        record_slash_recent(cmd_id);
        match cmd_id {
            "text" => self.run_command(EditorCommand::TurnInto(BlockTurnTarget::Paragraph), cx),
            "h1" => self.run_command(
                EditorCommand::TurnInto(BlockTurnTarget::Heading { level: 1 }),
                cx,
            ),
            "h2" => self.run_command(
                EditorCommand::TurnInto(BlockTurnTarget::Heading { level: 2 }),
                cx,
            ),
            "h3" => self.run_command(
                EditorCommand::TurnInto(BlockTurnTarget::Heading { level: 3 }),
                cx,
            ),
            "h4" => self.run_command(
                EditorCommand::TurnInto(BlockTurnTarget::Heading { level: 4 }),
                cx,
            ),
            "bullet" => self.run_command(EditorCommand::TurnInto(BlockTurnTarget::BulletList), cx),
            "ordered" => self.run_command(EditorCommand::TurnInto(BlockTurnTarget::OrderedList), cx),
            "todo" => self.run_command(EditorCommand::TurnInto(BlockTurnTarget::TaskList), cx),
            "quote" => self.run_command(EditorCommand::TurnInto(BlockTurnTarget::Blockquote), cx),
            "code" => self.run_command(EditorCommand::TurnInto(BlockTurnTarget::CodeBlock), cx),
            "table" => self.run_command(EditorCommand::InsertTable { rows: 3, cols: 3 }, cx),
            "divider" => self.run_command(
                EditorCommand::InsertBlock(BlockKind::HorizontalRule),
                cx,
            ),
            "columns2" => {
                self.visual_editor.update(cx, |editor, cx| {
                    editor.insert_columns(2, cx);
                    editor.focus(window, cx);
                });
            }
            "columns3" => {
                self.visual_editor.update(cx, |editor, cx| {
                    editor.insert_columns(3, cx);
                    editor.focus(window, cx);
                });
            }
            "details" => {
                self.visual_editor.update(cx, |editor, cx| {
                    editor.replace_selected_markdown(crate::i18n::markdown::DETAILS_TEMPLATE.get(), cx);
                    editor.focus(window, cx);
                });
            }
            "math" => {
                self.visual_editor.update(cx, |editor, cx| {
                    editor.replace_selected_markdown("$$\n\\int_a^b f(x)\\,dx\n$$", cx);
                    editor.focus(window, cx);
                });
            }
            "link" => {
                // Defer opening until after replace_captured's SelectionChanged flushes,
                // otherwise SelectionChanged sees !has_selection and clears link_edit.
                let weak_pane = cx.weak_entity();
                window.defer(cx, move |window, cx| {
                    if let Some(pane) = weak_pane.upgrade() {
                        pane.update(cx, |pane, cx| {
                            pane.open_link_edit_at_caret(fallback_bounds, window, cx);
                        });
                    }
                });
                return;
            }
            "image" => self.insert_image(window, cx),
            "bookmark" => {
                self.open_bookmark_popover(window, cx);
                return;
            }
            "tweet" => {
                self.open_tweet_popover(window, cx);
                return;
            }
            _ => {}
        }
        let visual_editor = self.visual_editor.clone();
        window.defer(cx, move |window, cx| {
            visual_editor.update(cx, |editor, cx| editor.focus(window, cx));
        });
        cx.notify();
    }

    fn open_bookmark_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let anchor_bounds = self
            .visual_editor
            .read(cx)
            .caret_window_bounds()
            .or_else(|| self.visual_editor.read(cx).selection_window_bounds())
            .unwrap_or_else(|| Bounds::new(point(px(240.), px(160.)), size(px(1.), px(22.))));
        self.link_edit = None;
        self.footnote_edit = None;
        self.dismiss_link_hover(cx);
        self.bookmark_create = Some(BookmarkCreateSession {
            anchor_bounds,
            error: None,
        });
        let input = self.bookmark_input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |state, cx| {
                state.set_value(String::new(), window, cx);
                state.focus(window, cx);
            });
        });
        cx.notify();
    }

    fn apply_bookmark_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bookmark_create.is_none() {
            return;
        }
        let raw = self.bookmark_input.read(cx).value().trim().to_owned();
        let Some(normalized) = crate::bookmark::normalize_bookmark_url(&raw) else {
            if let Some(session) = self.bookmark_create.as_mut() {
                session.error = Some(crate::i18n::markdown::BOOKMARK_INVALID_URL.get().into());
            }
            cx.notify();
            return;
        };
        self.bookmark_create = None;
        let fence = crate::bookmark::bookmark_fence(&normalized);
        let mut inserted_block: Option<BlockId> = None;
        self.visual_editor.update(cx, |editor, cx| {
            let before_ids: std::collections::HashSet<BlockId> = editor
                .model()
                .document()
                .leaves()
                .filter(|b| b.code_language().is_some_and(|l| l.eq_ignore_ascii_case("bookmark")))
                .map(|b| b.id())
                .collect();
            editor.replace_selected_markdown(&fence, cx);
            inserted_block = editor
                .model()
                .document()
                .leaves()
                .find(|b| {
                    b.code_language().is_some_and(|l| l.eq_ignore_ascii_case("bookmark"))
                        && !before_ids.contains(&b.id())
                })
                .map(|b| b.id());
            editor.focus(window, cx);
        });
        if let Some(block) = inserted_block {
            self.bookmark.update(cx, |renderer, cx| {
                renderer.fetch_and_writeback(block, normalized, cx);
            });
        }
        let visual_editor = self.visual_editor.clone();
        window.defer(cx, move |window, cx| {
            visual_editor.update(cx, |editor, cx| editor.focus(window, cx));
        });
        cx.notify();
    }

    fn open_tweet_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let anchor_bounds = self
            .visual_editor
            .read(cx)
            .caret_window_bounds()
            .or_else(|| self.visual_editor.read(cx).selection_window_bounds())
            .unwrap_or_else(|| Bounds::new(point(px(240.), px(160.)), size(px(1.), px(22.))));
        self.link_edit = None;
        self.footnote_edit = None;
        self.bookmark_create = None;
        self.dismiss_link_hover(cx);
        self.tweet_create = Some(TweetCreateSession {
            anchor_bounds,
            error: None,
        });
        let input = self.tweet_input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |state, cx| {
                state.set_value(String::new(), window, cx);
                state.focus(window, cx);
            });
        });
        cx.notify();
    }

    fn apply_tweet_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tweet_create.is_none() {
            return;
        }
        let raw = self.tweet_input.read(cx).value().trim().to_owned();
        let Some((canonical, _, _)) = crate::tweet::parse_tweet_url(&raw) else {
            if let Some(session) = self.tweet_create.as_mut() {
                session.error = Some(crate::i18n::markdown::TWEET_INVALID_URL.get().into());
            }
            cx.notify();
            return;
        };
        self.tweet_create = None;
        let fence = crate::tweet::tweet_fence(&canonical);
        let mut inserted_block: Option<BlockId> = None;
        self.visual_editor.update(cx, |editor, cx| {
            let before_ids: std::collections::HashSet<BlockId> = editor
                .model()
                .document()
                .leaves()
                .filter(|b| b.code_language().is_some_and(|l| l.eq_ignore_ascii_case("tweet")))
                .map(|b| b.id())
                .collect();
            editor.replace_selected_markdown(&fence, cx);
            inserted_block = editor
                .model()
                .document()
                .leaves()
                .find(|b| {
                    b.code_language().is_some_and(|l| l.eq_ignore_ascii_case("tweet"))
                        && !before_ids.contains(&b.id())
                })
                .map(|b| b.id());
            editor.focus(window, cx);
        });
        if let Some(block) = inserted_block {
            self.tweet.update(cx, |renderer, cx| {
                renderer.fetch_and_writeback(block, canonical, cx);
            });
        }
        let visual_editor = self.visual_editor.clone();
        window.defer(cx, move |window, cx| {
            visual_editor.update(cx, |editor, cx| editor.focus(window, cx));
        });
        cx.notify();
    }

    pub(super) fn render_tweet_create_popover(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.tweet_create.as_ref()?;
        let palette = crate::theme::palette();
        let width = px(320.);
        let height = if session.error.is_some() { px(142.) } else { px(124.) };
        let rel_left = (session.anchor_bounds.left() - pane_origin.x)
            .clamp(
                SPACING.inset,
                (pane_size.width - width - SPACING.inset).max(SPACING.inset),
            );
        let below_top = session.anchor_bounds.bottom() - pane_origin.y + SPACING.inline;
        let above_top = (session.anchor_bounds.top() - pane_origin.y - height - SPACING.inline)
            .max(SPACING.inset);
        let rel_top = if below_top + height + SPACING.inset <= pane_size.height {
            below_top
        } else {
            above_top
        };

        Some(
            div()
                .id("md-tweet-create-popover")
                .absolute()
                .left(rel_left)
                .top(rel_top)
                .w(width)
                .p(SPACING.inset)
                .rounded(RADIUS.card)
                .bg(rgb(palette.surface))
                .border_1()
                .border_color(palette.card_border())
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(SPACING.inline)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(|pane, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        pane.tweet_create = None;
                        pane.defer_focus_visual(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(crate::ui::TextField::new(&self.tweet_input).compact())
                .when_some(session.error.clone(), |el, err| {
                    el.child(div().text_size(px(11.5)).text_color(rgb(0xd93025)).child(err))
                })
                .child(
                    div()
                        .id("md-tweet-create-submit")
                        .w_full()
                        .h(px(30.))
                        .rounded(RADIUS.chip)
                        .bg(rgb(palette.accent))
                        .hover(|s| s.bg(palette.accent_hover()))
                        .active(|s| s.bg(palette.accent_active()))
                        .text_color(rgb(0xffffff))
                        .text_size(px(12.5))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.apply_tweet_create(window, cx);
                        }))
                        .child(crate::i18n::markdown::TWEET_CREATE_BUTTON.get()),
                )
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(rgb(palette.muted))
                        .child(crate::i18n::markdown::TWEET_HELPER_TEXT.get()),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_bookmark_create_popover(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.bookmark_create.as_ref()?;
        let palette = crate::theme::palette();
        let width = px(320.);
        let height = if session.error.is_some() { px(142.) } else { px(124.) };
        let rel_left = (session.anchor_bounds.left() - pane_origin.x)
            .clamp(
                SPACING.inset,
                (pane_size.width - width - SPACING.inset).max(SPACING.inset),
            );
        let below_top = session.anchor_bounds.bottom() - pane_origin.y + SPACING.inline;
        let above_top = (session.anchor_bounds.top() - pane_origin.y - height - SPACING.inline)
            .max(SPACING.inset);
        let rel_top = if below_top + height + SPACING.inset <= pane_size.height {
            below_top
        } else {
            above_top
        };

        Some(
            div()
                .id("md-bookmark-create-popover")
                .absolute()
                .left(rel_left)
                .top(rel_top)
                .w(width)
                .p(SPACING.inset)
                .rounded(RADIUS.card)
                .bg(rgb(palette.surface))
                .border_1()
                .border_color(palette.card_border())
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(SPACING.inline)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(|pane, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        pane.bookmark_create = None;
                        pane.defer_focus_visual(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(crate::ui::TextField::new(&self.bookmark_input).compact())
                .when_some(session.error.clone(), |el, err| {
                    el.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(0xd93025))
                            .child(err),
                    )
                })
                .child(
                    div()
                        .id("md-bookmark-create-submit")
                        .w_full()
                        .h(px(30.))
                        .rounded(RADIUS.chip)
                        .bg(rgb(palette.accent))
                        .hover(|s| s.bg(palette.accent_hover()))
                        .active(|s| s.bg(palette.accent_active()))
                        .text_color(rgb(0xffffff))
                        .text_size(px(12.5))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.apply_bookmark_create(window, cx);
                        }))
                        .child(crate::i18n::markdown::BOOKMARK_CREATE_BUTTON.get()),
                )
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(rgb(palette.muted))
                        .child(crate::i18n::markdown::BOOKMARK_HELPER_TEXT.get()),
                )
                .into_any_element(),
        )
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
        self.settings.clone_from(settings);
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
                .line_number(show_line_numbers)
                .soft_wrap(true)
                .background_wrap_for_large_values(PREVIEW_BYTES)
                .searchable(true)
                .context_menu(false)
        });
        let heading_highlight = editor.update(cx, |editor, cx| {
            editor.create_range_decorations_collection(Vec::new(), cx)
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
                    pane.parse_outline();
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
            _subscription: subscription,
        });
        self.source_needs_sync = true;
        editor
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
            source_editor.update(cx, |editor, cx| editor.focus(window, cx));
        } else {
            // Keep the editor once opened: the rope, undo history, selection and
            // viewport are source-mode state and cannot be restored from Markdown text.
            if let Some(source) = &self.source_state {
                source.editor.update(cx, |editor, _| editor.cancel_background_wrap());
            }
            self.pending_source_jump = None;
            if self.visual_needs_sync {
                self.load_visual(false, cx);
            } else if self.loading.is_none() {
                self.sync_outline_from_visual(cx);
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

    fn close_color_picker(&mut self) {
        self.show_color_picker = false;
        self.color_preset_editing = false;
        self.color_hex_editing = None;
        self.color_hex_error = None;
    }

    fn apply_text_color(&mut self, hex: &str, cx: &mut Context<Self>) {
        let Some(rgb_val) = crate::model::parse_rgb_hex(hex) else {
            return;
        };
        let hsla: Hsla = gpui_kit::rgb(rgb_val).into();
        self.visual_editor.update(cx, |editor, cx| {
            let _ = editor.run(
                EditorCommand::ApplyMark(MarkChange::new().with_color(hsla)),
                cx,
            );
        });
        self.close_color_picker();
        cx.notify();
    }

    fn clear_text_color(&mut self, cx: &mut Context<Self>) {
        self.visual_editor.update(cx, |editor, cx| {
            let _ = editor.run(
                EditorCommand::ApplyMark(MarkChange::new().clear(MarkKind::Color)),
                cx,
            );
        });
        self.close_color_picker();
        cx.notify();
    }

    fn save_text_color_presets(&mut self, presets: Vec<String>, cx: &mut Context<Self>) {
        let sanitized = crate::model::sanitize_text_color_presets(presets);
        self.settings.text_color_presets = sanitized.clone();
        cx.emit(MarkdownEvent::UpdateTextColorPresets(sanitized));
        cx.notify();
    }

    fn open_color_hex_editor(
        &mut self,
        target: Option<usize>,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.color_hex_editing = Some(target);
        self.color_hex_error = None;
        let color_hex_input = self.color_hex_input.clone();
        window.defer(cx, move |window, cx| {
            color_hex_input.update(cx, |input, cx| {
                input.set_value(initial, window, cx);
                input.focus(window, cx);
            });
        });
        cx.notify();
    }

    fn commit_color_preset_input(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.color_hex_editing else {
            return;
        };
        let raw = self.color_hex_input.read(cx).value().to_string();
        let Some(normalized) = crate::model::normalize_hex_color(&raw) else {
            self.color_hex_error = Some(crate::i18n::markdown::COLOR_HEX_INVALID.get().to_owned());
            cx.notify();
            return;
        };
        let mut presets = self.settings.text_color_presets.clone();
        match target {
            Some(ix) if ix < presets.len() => {
                presets[ix] = normalized;
            }
            _ => {
                if !presets.contains(&normalized)
                    && presets.len() < crate::model::MAX_TEXT_COLOR_PRESETS
                {
                    presets.push(normalized);
                }
            }
        }
        self.color_hex_editing = None;
        self.color_hex_error = None;
        self.save_text_color_presets(presets, cx);
    }

    fn delete_color_preset(&mut self, index: usize, cx: &mut Context<Self>) {
        let mut presets = self.settings.text_color_presets.clone();
        if index < presets.len() {
            presets.remove(index);
            self.color_hex_editing = None;
            self.color_hex_error = None;
            self.save_text_color_presets(presets, cx);
        }
    }

    fn reset_color_presets(&mut self, cx: &mut Context<Self>) {
        self.color_hex_editing = None;
        self.color_hex_error = None;
        self.save_text_color_presets(crate::model::default_text_color_presets(), cx);
    }

    fn apply_highlight_color(&mut self, color_name: &str, cx: &mut Context<Self>) {
        self.active_highlight_color = color_name.to_owned();
        let hsla = hsla_for_color_name(color_name);
        self.visual_editor.update(cx, |editor, cx| {
            let _ = editor.run(
                EditorCommand::ApplyMark(MarkChange::new().with_highlight(hsla)),
                cx,
            );
        });
        self.close_color_picker();
        cx.notify();
    }

    pub(super) fn set_annotation_color(
        &mut self,
        id: u64,
        color_name: &str,
        cx: &mut Context<Self>,
    ) {
        let Some((quote, occurrence)) = self.annotations.iter_mut().find(|a| a.id == id).map(|a| {
            a.color = color_name.to_owned();
            (a.quote.clone(), a.occurrence)
        }) else {
            return;
        };
        let _ = annotations::save_annotations(&self.path, &self.annotations);
        self.active_highlight_color = color_name.to_owned();
        let hsla = hsla_for_color_name(color_name);
        self.visual_editor.update(cx, |editor, cx| {
            if editor.select_quote_occurrence(&quote, occurrence, cx) {
                let _ = editor.run(
                    EditorCommand::ApplyMark(MarkChange::new().with_highlight(hsla)),
                    cx,
                );
            }
        });
        self.close_color_picker();
        cx.notify();
    }

    fn clear_highlight(&mut self, cx: &mut Context<Self>) {
        self.visual_editor.update(cx, |editor, cx| {
            // A caret inside a highlight targets the whole marked span; an
            // explicit selection continues to target only the selected text.
            if let Some((block, range)) = editor.highlight_span_at_caret() {
                editor.set_selection(BlockSelection::Text {
                    anchor: BlockPosition::new(block, range.start),
                    head: BlockPosition::new(block, range.end),
                }, cx).expect("highlight range belongs to the current document");
            }
            let _ = editor.run(
                EditorCommand::ApplyMark(MarkChange::new().clear(MarkKind::Highlight)),
                cx,
            );
        });
        self.close_color_picker();
        cx.notify();
    }

    fn create_or_focus_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((quote, occurrence)) = self
            .visual_editor
            .read(cx)
            .selected_quote_and_occurrence()
        else {
            return;
        };
        let color = self.active_highlight_color.clone();
        let hsla = hsla_for_color_name(&color);
        self.visual_editor.update(cx, |editor, cx| {
            let _ = editor.run(
                EditorCommand::ApplyMark(MarkChange::new().with_highlight(hsla)),
                cx,
            );
        });
        let id = if let Some(existing) = self
            .annotations
            .iter()
            .find(|a| a.quote == quote && a.occurrence == occurrence)
        {
            existing.id
        } else {
            let next_id = self
                .annotations
                .iter()
                .map(|a| a.id)
                .max()
                .unwrap_or(0)
                + 1;
            self.annotations.push(AnnotationItem {
                id: next_id,
                file: String::new(),
                page: 0,
                quote,
                occurrence,
                color,
                comment: String::new(),
                is_note: true,
                pinned: false,
                region: None,
                rects: Vec::new(),
            });
            self.annotation_order.get_mut().take();
            let _ = annotations::save_annotations(&self.path, &self.annotations);
            next_id
        };
        let comment = self
            .annotations
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.comment.clone())
            .unwrap_or_default();
        self.active_annotation_id = Some(id);
        self.editing_popover_annotation = true;
        let note_input = self.note_input.clone();
        window.defer(cx, move |window, cx| {
            note_input.update(cx, |input, cx| {
                input.set_value(comment, window, cx);
                input.focus(window, cx);
            });
        });
        cx.notify();
    }

    fn insert_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_title(crate::i18n::markdown::DIALOG_INSERT_IMAGE.get())
            .add_filter(crate::i18n::markdown::IMAGE_FILTER_LABEL.get(), &["png", "jpg", "jpeg", "webp", "gif", "svg"]);
        let directory = self
            .path
            .parent()
            .expect("Markdown file has parent")
            .to_path_buf();
        let pane = cx.entity();
        cx.spawn_in(window, async move |_, cx| {
            let Some(handle) = picker.pick_file().await else {
                return;
            };
            let source = handle.path().to_path_buf();
            let filename = source
                .file_name()
                .expect("selected image has name")
                .to_owned();
            let destination = directory.join(&filename);
            let _ = pane.update_in(cx, |pane, _, cx| {
                if source != destination && destination.exists() {
                    pane.pending_image = Some((source, destination));
                    cx.notify();
                    return;
                }
                if source != destination
                    && let Err(error) = std::fs::copy(source, &destination)
                {
                    pane.image_error = Some(error.to_string());
                    cx.notify();
                    return;
                }
                pane.insert_image_reference(&filename.to_string_lossy(), cx);
            });
        })
        .detach();
    }

    fn insert_image_reference(&mut self, filename: &str, cx: &mut Context<Self>) {
        let insertion = crate::i18n::markdown::image_markdown_insertion(filename);
        self.insert_visual_markdown(&insertion, cx);
    }

    fn drop_image_files(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        use crate::image::clipboard::{copy_image_to_dir, is_supported_image_path};
        use gpui_kit::base::text::editor_host::ImageNode;

        let at = window.mouse_position();
        let gap = self.visual_editor.update(cx, |editor, cx| {
            editor.set_external_block_drag_over(false, cx);
            editor.block_insertion_gap_at(at)
        });
        let Some(gap) = gap else {
            return;
        };

        let mut sources = paths.paths().iter().filter(|path| is_supported_image_path(path)).peekable();
        if sources.peek().is_none() {
            return;
        }
        let directory = crate::image::markdown_paste_image_dir(&self.path);
        if let Err(error) = std::fs::create_dir_all(&directory) {
            self.image_error = Some(format!("{}: {error}", directory.display()));
            cx.notify();
            return;
        }

        let mut images = Vec::new();
        let mut copied_targets = Vec::new();
        let import = sources.try_for_each(|source| -> Result<(), String> {
            let target = if source.parent() == Some(directory.as_path()) {
                source.clone()
            } else {
                let target = copy_image_to_dir(source, &directory)?;
                copied_targets.push(target.clone());
                target
            };
            let mut image = ImageNode::default();
            image.url = crate::image::markdown_relative_image_ref(&self.path, &target).into();
            image.alt = Some(crate::i18n::markdown::IMAGE_ALT.get().into());
            images.push(image);
            Ok(())
        });

        if import.is_ok() && !images.is_empty() {
            match self.visual_editor.update(cx, |editor, cx| editor.drop_image_blocks(gap, at, images, cx)) {
                Ok(()) => self.focus(window, cx),
                Err(error) => self.image_error = Some(format!("{error:?}")),
            }
        }
        if import.is_ok() && !copied_targets.is_empty() {
            cx.emit(MarkdownEvent::FilesChanged);
        }
        if let Err(error) = import {
            let cleanup_error = copied_targets.into_iter().find_map(|target| {
                std::fs::remove_file(&target)
                    .err()
                    .map(|cleanup| format!("Failed to clean up {}: {cleanup}", target.display()))
            });
            self.image_error = Some(cleanup_error.unwrap_or(error));
        }
        cx.notify();
    }

    fn drop_external_text(
        &mut self,
        text: &gpui::ExternalText,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = window.mouse_position();
        match self
            .visual_editor
            .update(cx, |editor, cx| editor.drop_external_text(at, text.text(), cx))
        {
            Ok(true) => {
                self.focus(window, cx);
                cx.notify();
            }
            Ok(false) => {}
            Err(error) => {
                self.image_error = Some(format!("{error:?}"));
                cx.notify();
            }
        }
    }

    fn insert_visual_markdown(&mut self, markdown: &str, cx: &mut Context<Self>) {
        self.visual_editor.update(cx, |editor, cx| {
            let Ok(mut range) = editor.capture_selection() else {
                return;
            };
            let revision = editor.revision();
            // Import the reference as an image node where the selection accepts Markdown.
            editor.replace_selected_markdown(markdown, cx);
            if editor.revision() == revision {
                // Code and table cells keep the existing text insertion behavior.
                let _ = editor.replace_captured(&mut range, markdown, cx);
            }
        });
    }

    fn save_clipboard_images_markdown(
        &mut self,
        item: &ClipboardItem,
        cx: &mut Context<Self>,
    ) -> Result<Option<String>, String> {
        let dir = crate::image::markdown_paste_image_dir(&self.path);
        let saved = crate::image::save_clipboard_images_to_dir(item, &dir)?;
        if saved.is_empty() {
            return Ok(None);
        }
        let markdown = saved
            .iter()
            .map(|saved_path| {
                let rel = crate::image::markdown_relative_image_ref(&self.path, saved_path);
                crate::i18n::markdown::image_markdown_insertion(&rel)
            })
            .collect::<Vec<_>>()
            .join("\n");
        cx.emit(MarkdownEvent::FilesChanged);
        Ok(Some(markdown))
    }

    fn paste_clipboard_images_visual(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) {
        match self.save_clipboard_images_markdown(item, cx) {
            Ok(Some(markdown)) => self.insert_visual_markdown(&markdown, cx),
            Ok(None) => {}
            Err(err) => {
                self.image_error = Some(err);
                cx.notify();
            }
        }
    }

    pub(crate) fn handle_source_paste(
        &mut self,
        item: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match crate::image::clipboard::extract_images_from_clipboard(item) {
            Ok(sources) if sources.is_empty() => false,
            Ok(_) => match self.save_clipboard_images_markdown(item, cx) {
                Ok(Some(markdown)) => {
                    if let Some(source) = &self.source_state {
                        source.editor.update(cx, |editor, cx| {
                            editor.insert(&markdown, window, cx);
                        });
                    }
                    true
                }
                Ok(None) => false,
                Err(err) => {
                    self.image_error = Some(err);
                    cx.notify();
                    true
                }
            },
            Err(err) => {
                self.image_error = Some(err);
                cx.notify();
                true
            }
        }
    }

    fn confirm_image_import(&mut self, cx: &mut Context<Self>) {
        let (source, destination) = self.pending_image.take().expect("prompt has image paths");
        if let Err(error) = std::fs::copy(source, &destination) {
            self.image_error = Some(error.to_string());
        } else {
            let filename = destination
                .file_name()
                .expect("import destination has filename")
                .to_string_lossy();
            self.insert_image_reference(&filename, cx);
        }
        cx.notify();
    }

    pub(super) fn apply_formula_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.formula_editor.take() else {
            return;
        };
        let latex = session.editor.read(cx).value().to_string();
        let source = if session.display {
            format!("$$\n{latex}\n$$")
        } else {
            format!("${latex}$")
        };
        self.visual_editor.update(cx, |editor, cx| {
            editor.replace_selected_markdown(&source, cx);
        });
        self.defer_focus_visual(window, cx);
        cx.notify();
    }

    pub(super) fn cancel_formula_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.formula_editor.take().is_some() {
            self.defer_focus_visual(window, cx);
            cx.notify();
        }
    }

    const TOOLBAR_ITEM_COUNT: usize = 13;

    fn clear_toolbar_nav(&mut self) {
        self.toolbar_nav_index = None;
        self.toolbar_color_nav = None;
    }

    fn schedule_toolbar_reveal(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let editor_ref = self.visual_editor.clone();
        self.toolbar_rest_task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |pane, cx| {
                if pane.source || pane.formula_editor.is_some() || pane.shift_held {
                    return;
                }
                let ed = editor_ref.read(cx);
                if ed.selection_window_bounds().is_some() && !ed.is_pointer_dragging() {
                    pane.toolbar_ready = true;
                    pane.toolbar_generation = pane.toolbar_generation.wrapping_add(1);
                    cx.notify();
                }
            });
        });
    }

    pub(super) fn on_modifiers_changed(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        let was_shift = self.shift_held;
        self.shift_held = modifiers.shift;
        if was_shift && !self.shift_held {
            let ed = self.visual_editor.read(cx);
            if !self.source
                && self.formula_editor.is_none()
                && !self.toolbar_ready
                && ed.selection_window_bounds().is_some()
                && !ed.is_pointer_dragging()
            {
                self.schedule_toolbar_reveal(Duration::from_millis(160), cx);
            }
        }
    }

    fn handle_toolbar_keystroke(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.source
            || self.formula_editor.is_some()
            || !self.visual_editor.read(cx).focus_handle(cx).is_focused(window)
        {
            return false;
        }
        self.shift_held = keystroke.modifiers.shift;
        if self.link_edit.is_some() || self.color_hex_editing.is_some() || self.search.is_open() {
            return false;
        }
        let key = keystroke.key.as_str();
        let mods = keystroke.modifiers;

        // Alt+Up lifts keyboard focus into the floating selection toolbar without dropping selection.
        if key == "up" && mods.alt && !mods.shift && !mods.control && !mods.platform {
            if self.visual_editor.read(cx).selection_window_bounds().is_some() {
                if !self.toolbar_ready {
                    self.toolbar_ready = true;
                    self.toolbar_generation = self.toolbar_generation.wrapping_add(1);
                    self.toolbar_rest_task = Task::ready(());
                }
                if self.toolbar_nav_index.is_none() {
                    self.toolbar_nav_index = Some(0);
                }
                self.toolbar_color_nav = None;
                cx.notify();
                return true;
            }
            return false;
        }

        let Some(ix) = self.toolbar_nav_index else {
            return false;
        };
        if self.visual_editor.read(cx).selection_window_bounds().is_none() {
            self.clear_toolbar_nav();
            return false;
        }

        // Sub-navigation inside the color / highlight swatch grid.
        if self.show_color_picker
            && let Some((row, col)) = self.toolbar_color_nav
        {
            let text_len = self.settings.text_color_presets.len();
            let hl_len = HIGHLIGHT_COLORS.len();
            let row_len = if row == 0 { text_len } else { hl_len };
            match key {
                "left" => {
                    if row_len > 0 {
                        self.toolbar_color_nav = Some((row, (col + row_len - 1) % row_len));
                        cx.notify();
                    }
                    return true;
                }
                "right" => {
                    if row_len > 0 {
                        self.toolbar_color_nav = Some((row, (col + 1) % row_len));
                        cx.notify();
                    }
                    return true;
                }
                "tab" => {
                    if row_len > 0 {
                        let next = if mods.shift {
                            (col + row_len - 1) % row_len
                        } else {
                            (col + 1) % row_len
                        };
                        self.toolbar_color_nav = Some((row, next));
                        cx.notify();
                    }
                    return true;
                }
                "up" => {
                    if row == 1 && text_len > 0 {
                        self.toolbar_color_nav = Some((0, col.min(text_len - 1)));
                    } else {
                        self.toolbar_color_nav = None;
                    }
                    cx.notify();
                    return true;
                }
                "down" => {
                    if row == 0 && hl_len > 0 {
                        self.toolbar_color_nav = Some((1, col.min(hl_len - 1)));
                        cx.notify();
                    }
                    return true;
                }
                "enter" | "space" => {
                    self.toolbar_keep_open = true;
                    if row == 0 {
                        if let Some(hex) = self.settings.text_color_presets.get(col).cloned() {
                            self.apply_text_color(&hex, cx);
                        }
                    } else if let Some((name, _, _)) = HIGHLIGHT_COLORS.get(col) {
                        self.apply_highlight_color(name, cx);
                    }
                    self.close_color_picker();
                    self.toolbar_color_nav = None;
                    cx.notify();
                    return true;
                }
                "escape" => {
                    self.close_color_picker();
                    self.toolbar_color_nav = None;
                    cx.notify();
                    return true;
                }
                _ => {
                    self.close_color_picker();
                    self.clear_toolbar_nav();
                    cx.notify();
                    return false;
                }
            }
        }

        match key {
            "left" => {
                let next = (ix + Self::TOOLBAR_ITEM_COUNT - 1) % Self::TOOLBAR_ITEM_COUNT;
                self.toolbar_nav_index = Some(next);
                if next != 5 {
                    self.close_color_picker();
                }
                cx.notify();
                true
            }
            "right" => {
                let next = (ix + 1) % Self::TOOLBAR_ITEM_COUNT;
                self.toolbar_nav_index = Some(next);
                if next != 5 {
                    self.close_color_picker();
                }
                cx.notify();
                true
            }
            "tab" => {
                let next = if mods.shift {
                    (ix + Self::TOOLBAR_ITEM_COUNT - 1) % Self::TOOLBAR_ITEM_COUNT
                } else {
                    (ix + 1) % Self::TOOLBAR_ITEM_COUNT
                };
                self.toolbar_nav_index = Some(next);
                if next != 5 {
                    self.close_color_picker();
                }
                cx.notify();
                true
            }
            "home" => {
                self.toolbar_nav_index = Some(0);
                self.close_color_picker();
                cx.notify();
                true
            }
            "end" => {
                self.toolbar_nav_index = Some(Self::TOOLBAR_ITEM_COUNT - 1);
                self.close_color_picker();
                cx.notify();
                true
            }
            "up" => true,
            "down" => {
                if ix == 5 {
                    self.show_color_picker = true;
                    let first_row = if self.settings.text_color_presets.is_empty() { 1 } else { 0 };
                    self.toolbar_color_nav = Some((first_row, 0));
                } else {
                    self.close_color_picker();
                    self.clear_toolbar_nav();
                }
                cx.notify();
                true
            }
            "enter" | "space" => {
                self.activate_toolbar_item(ix, window, cx);
                true
            }
            "escape" => {
                if self.show_color_picker {
                    self.close_color_picker();
                } else {
                    self.clear_toolbar_nav();
                }
                cx.notify();
                true
            }
            _ => {
                self.close_color_picker();
                self.clear_toolbar_nav();
                cx.notify();
                false
            }
        }
    }

    fn activate_toolbar_item(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        match index {
            0 => {
                self.toolbar_keep_open = true;
                self.run_command(EditorCommand::ToggleMark(MarkKind::Bold), cx);
            }
            1 => {
                self.toolbar_keep_open = true;
                self.run_command(EditorCommand::ToggleMark(MarkKind::Strikethrough), cx);
            }
            2 => {
                self.toolbar_keep_open = true;
                self.run_command(EditorCommand::ToggleMark(MarkKind::Italic), cx);
            }
            3 => {
                self.toolbar_keep_open = true;
                self.run_command(EditorCommand::ToggleMark(MarkKind::Underline), cx);
            }
            4 => {
                self.toolbar_keep_open = true;
                self.run_command(EditorCommand::ToggleMark(MarkKind::Code), cx);
            }
            5 => {
                if self.show_color_picker {
                    self.close_color_picker();
                    self.toolbar_color_nav = None;
                } else {
                    self.show_color_picker = true;
                    let first_row = if self.settings.text_color_presets.is_empty() { 1 } else { 0 };
                    self.toolbar_color_nav = Some((first_row, 0));
                }
                cx.notify();
            }
            6 => {
                self.clear_toolbar_nav();
                if self.link_edit.is_some() {
                    self.close_link_edit(true, window, cx);
                } else {
                    let current = self.visual_editor.read(cx).link_at_caret();
                    self.open_link_edit_from_editor(current, window, cx);
                }
            }
            7 => {
                self.clear_toolbar_nav();
                if let Some(bounds) = self.visual_editor.read(cx).selection_window_bounds() {
                    self.open_new_footnote_edit(bounds, window, cx);
                }
            }
            8 => {
                self.clear_toolbar_nav();
                self.open_search(window, cx);
            }
            9 => {
                self.clear_toolbar_nav();
                self.create_or_focus_annotation(window, cx);
            }
            10 => {
                self.clear_toolbar_nav();
                if let Some(text) = self.visual_editor.read(cx).selected_plain_text() {
                    let pane_bounds = self.scroll.bounds();
                    let anchor = self
                        .visual_editor
                        .read(cx)
                        .selection_window_bounds()
                        .map(|b| {
                            let toolbar_w = px(420.);
                            let rel_x = (b.center().x - pane_bounds.origin.x - toolbar_w / 2.)
                                .max(px(12.))
                                .min((pane_bounds.size.width - toolbar_w - px(12.)).max(px(12.)));
                            let raw_y = b.origin.y - pane_bounds.origin.y - px(48.);
                            let rel_y = if raw_y >= px(8.) {
                                raw_y
                            } else {
                                b.bottom() - pane_bounds.origin.y + px(8.)
                            };
                            point(rel_x, rel_y + px(44.))
                        });
                    crate::translate::TranslatePopover::open_and_translate(
                        self,
                        text,
                        anchor,
                        cx,
                        |this| &mut this.translate,
                    );
                }
            }
            11 => {
                self.clear_toolbar_nav();
                if let Some(text) = self.visual_editor.read(cx).selected_plain_text()
                    && !text.trim().is_empty()
                {
                    cx.emit(MarkdownEvent::AskAi(text));
                }
            }
            12 => {
                self.clear_toolbar_nav();
                let visual = self.visual_editor.read(cx);
                let quote_pair = visual.selected_quote_and_occurrence().or_else(|| {
                    visual
                        .selected_plain_text()
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| (s, 0))
                });
                if let Some((quote, occurrence)) = quote_pair {
                    let (heading_path, line_hint) = self.active_heading_context();
                    cx.emit(MarkdownEvent::SendToCanvas {
                        quote,
                        occurrence,
                        heading_path,
                        line_hint,
                    });
                }
            }
            _ => {}
        }
    }

    fn render_floating_selection_toolbar(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.source || !self.toolbar_ready || self.formula_editor.is_some() {
            return None;
        }
        let editor = self.visual_editor.read(cx);
        if editor.is_pointer_dragging() {
            return None;
        }
        let sel_bounds = editor.selection_window_bounds()?;
        let marks = editor.model().active_marks();
        let palette = crate::theme::palette();

        let toolbar_w = px(420.);
        let rel_x = (sel_bounds.center().x - pane_origin.x - toolbar_w / 2.)
            .max(px(12.))
            .min((pane_size.width - toolbar_w - px(12.)).max(px(12.)));
        let raw_y = sel_bounds.origin.y - pane_origin.y - px(48.);
        let placed_above = raw_y >= px(8.);
        let rel_y = if placed_above {
            raw_y
        } else {
            sel_bounds.bottom() - pane_origin.y + px(8.)
        };

        let accent_bg = palette.accent_alpha(0.16);
        let accent_hover = palette.accent_alpha(0.24);
        let accent_active = palette.accent_alpha(0.32);
        let accent_fg = gpui_kit::rgb(palette.accent);
        let text_fg = gpui_kit::rgb(palette.text);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let pressed_bg = gpui_kit::rgb(palette.pressed);
        let nav_focus = if self.toolbar_color_nav.is_none() {
            self.toolbar_nav_index
        } else {
            None
        };

        let tool_btn = move |id: &'static str,
                             btn_idx: usize,
                             active: bool,
                             content: AnyElement,
                             on_click: Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>| {
            let focused = nav_focus == Some(btn_idx);
            div()
                .id(id)
                .w(px(28.))
                .h(px(28.))
                .rounded(RADIUS.chip)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(active, |s| {
                    s.bg(accent_bg)
                        .text_color(accent_fg)
                        .hover(move |h| h.bg(accent_hover))
                        .active(move |a| a.bg(accent_active))
                })
                .when(!active, |s| {
                    s.text_color(text_fg)
                        .hover(move |h| h.bg(hover_bg))
                        .active(move |a| a.bg(pressed_bg))
                })
                .when(focused, |s| {
                    s.bg(accent_bg)
                        .text_color(accent_fg)
                        .border_1()
                        .border_color(accent_fg)
                })
                .child(content)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(on_click)
        };

        let divider_color = palette.divider();
        let sep = move || {
            div()
                .w(px(1.))
                .h(px(16.))
                .mx(SPACING.inline_tight)
                .bg(divider_color)
        };

        let active_hl_rgb = HIGHLIGHT_COLORS
            .iter()
            .find(|(name, _, _)| *name == self.active_highlight_color)
            .map(|(_, _, hex)| *hex)
            .unwrap_or(0xfacc15);

        let pill = div()
            .id("md-floating-toolbar")
            .h(px(38.))
            .px(SPACING.inset_compact)
            .rounded_full()
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.popover_shadow())
            .flex()
            .items_center()
            .gap(SPACING.inline_tight)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // 1. B / S / I / U / <>
            .child(tool_btn(
                "ft-bold",
                0,
                marks.has(MarkKind::Bold),
                crate::ui::icon(IconName::Bold).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.toolbar_keep_open = true;
                    pane.run_command(EditorCommand::ToggleMark(MarkKind::Bold), cx);
                    pane.defer_focus_visual(window, cx);
                })),
            ))
            .child(tool_btn(
                "ft-strike",
                1,
                marks.has(MarkKind::Strikethrough),
                crate::ui::icon(IconName::Strikethrough).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.toolbar_keep_open = true;
                    pane.run_command(EditorCommand::ToggleMark(MarkKind::Strikethrough), cx);
                    pane.defer_focus_visual(window, cx);
                })),
            ))
            .child(tool_btn(
                "ft-italic",
                2,
                marks.has(MarkKind::Italic),
                crate::ui::icon(IconName::Italic).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.toolbar_keep_open = true;
                    pane.run_command(EditorCommand::ToggleMark(MarkKind::Italic), cx);
                    pane.defer_focus_visual(window, cx);
                })),
            ))
            .child(tool_btn(
                "ft-underline",
                3,
                marks.has(MarkKind::Underline),
                crate::ui::icon(IconName::Underline).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.toolbar_keep_open = true;
                    pane.run_command(EditorCommand::ToggleMark(MarkKind::Underline), cx);
                    pane.defer_focus_visual(window, cx);
                })),
            ))
            .child(tool_btn(
                "ft-code",
                4,
                marks.has(MarkKind::Code),
                crate::ui::icon(IconName::Code).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.toolbar_keep_open = true;
                    pane.run_command(EditorCommand::ToggleMark(MarkKind::Code), cx);
                    pane.defer_focus_visual(window, cx);
                })),
            ))
            .child(sep())
            // 2. 'A' Text Color & Highlight Picker
            .child(
                div()
                    .id("ft-highlight-a")
                    .w(px(28.))
                    .h(px(26.))
                    .rounded(RADIUS.chip)
                    .bg(if self.show_color_picker || marks.color().is_some() || marks.highlight().is_some() || nav_focus == Some(5) {
                        accent_bg
                    } else {
                        hover_bg
                    })
                    .when(nav_focus == Some(5), |s| {
                        s.border_1().border_color(accent_fg)
                    })
                    .hover(move |s| s.bg(accent_hover))
                    .active(move |s| s.bg(accent_active))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(marks.color().unwrap_or_else(|| accent_fg.into()))
                            .child("A"),
                    )
                    .child(
                        div()
                            .w(px(14.))
                            .h(px(3.))
                            .rounded_full()
                            .bg(marks.highlight().unwrap_or_else(|| rgb(active_hl_rgb).into())),
                    )
                    .on_click(cx.listener(|pane, _, _, cx| {
                        if pane.show_color_picker {
                            pane.close_color_picker();
                        } else {
                            pane.show_color_picker = true;
                        }
                        cx.notify();
                    })),
            )
            .child(sep())
            // 5. Link
            .child(tool_btn(
                "ft-link",
                6,
                marks.has(MarkKind::Link) || self.link_edit.is_some(),
                crate::ui::icon(IconName::Link).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.clear_toolbar_nav();
                    if pane.link_edit.is_some() {
                        pane.close_link_edit(true, window, cx);
                    } else {
                        let current = pane.visual_editor.read(cx).link_at_caret();
                        pane.open_link_edit_from_editor(current, window, cx);
                    }
                })),
            ))
            .child(sep())
            // 6. Footnote selected text
            .child(tool_btn(
                "ft-footnote",
                7,
                self.footnote_edit.is_some(),
                crate::ui::icon(IconName::TextQuote).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.clear_toolbar_nav();
                    if let Some(bounds) = pane.visual_editor.read(cx).selection_window_bounds() {
                        pane.open_new_footnote_edit(bounds, window, cx);
                    }
                })),
            ))
            .child(sep())
            // 7. Search selected text
            .child(tool_btn(
                "ft-search",
                8,
                self.search.is_open(),
                crate::ui::icon(IconName::Search).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.clear_toolbar_nav();
                    pane.open_search(window, cx);
                })),
            ))
            // 7. Add Comment / Annotation (💬+)
            .child(tool_btn(
                "ft-comment",
                9,
                self.active_annotation_id.is_some(),
                crate::ui::icon(IconName::MessageSquarePlus).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.clear_toolbar_nav();
                    pane.create_or_focus_annotation(window, cx);
                })),
            ))
            // 9. Translate selection
            .child(tool_btn(
                "ft-translate",
                10,
                self.translate.is_open(),
                crate::ui::icon(IconName::Languages).into_any_element(),
                Box::new(cx.listener(move |pane, _, window, cx| {
                    pane.clear_toolbar_nav();
                    if let Some(text) = pane.visual_editor.read(cx).selected_plain_text() {
                        let anchor = point(rel_x, rel_y + px(44.));
                        crate::translate::TranslatePopover::open_and_translate(
                            pane,
                            text,
                            Some(anchor),
                            cx,
                            |this| &mut this.translate,
                        );
                    }
                    pane.defer_focus_visual(window, cx);
                })),
            ))
            // 10. Ask AI (问 AI)
            .child(tool_btn(
                "ft-ask-ai",
                11,
                false,
                crate::ui::icon(IconName::Sparkles).into_any_element(),
                Box::new(cx.listener(move |pane, _, window, cx| {
                    pane.clear_toolbar_nav();
                    if let Some(text) = pane.visual_editor.read(cx).selected_plain_text()
                        && !text.trim().is_empty()
                    {
                        cx.emit(MarkdownEvent::AskAi(text));
                    }
                    pane.defer_focus_visual(window, cx);
                })),
            ))
            // 11. Send to Canvas (添加到画布)
            .child({
                let has_highlight = marks.has(MarkKind::Highlight);
                tool_btn(
                    "ft-send-to-canvas",
                    12,
                    false,
                    crate::ui::icon(IconName::LayoutGrid).into_any_element(),
                    Box::new(cx.listener(move |pane, _, _window, cx| {
                        pane.clear_toolbar_nav();
                        let quote_pair = {
                            let visual = pane.visual_editor.read(cx);
                            visual
                                .selected_quote_and_occurrence()
                                .or_else(|| {
                                    visual
                                        .selected_plain_text()
                                        .filter(|s| !s.trim().is_empty())
                                        .map(|s| (s, 0))
                                })
                        };
                        if let Some((quote, occurrence)) = quote_pair {
                            // Bind every Markdown canvas excerpt to a real highlight so the
                            // bottom-right canvas badge appears directly on the highlight.
                            if !has_highlight {
                                let hsla = hsla_for_color_name(&pane.active_highlight_color);
                                pane.visual_editor.update(cx, |editor, cx| {
                                    let _ = editor.run(
                                        EditorCommand::ApplyMark(
                                            MarkChange::new().with_highlight(hsla),
                                        ),
                                        cx,
                                    );
                                });
                            }
                            let (heading_path, line_hint) = pane.active_heading_context();
                            cx.emit(MarkdownEvent::SendToCanvas {
                                quote,
                                occurrence,
                                heading_path,
                                line_hint,
                            });
                        }
                    })),
                )
            });

        let animated_pill = pill.with_animation(
            ("md-floating-toolbar-enter", self.toolbar_generation),
            Animation::new(Duration::from_millis(160)),
            |el, t| {
                let geometry = gpui_kit::base::animation::cubic_bezier(0.22, 1.0, 0.36, 1.0)(t);
                let opacity = (t * 160.0 / 140.0).clamp(0.0, 1.0);
                el.relative()
                    .top(px(-3.0 * (1.0 - geometry)))
                    .opacity(opacity)
            },
        );
        let mut stack = div()
            .absolute()
            .left(rel_x)
            .top(rel_y)
            .flex()
            .flex_col()
            .gap(SPACING.inline)
            .child(animated_pill);

        if self.show_color_picker {
            let current_text_hex = marks.color().map(hsla_to_hex);
            let presets = &self.settings.text_color_presets;
            let preset_count = presets.len();
            let at_limit = preset_count >= crate::model::MAX_TEXT_COLOR_PRESETS;

            let text_swatches = presets.iter().enumerate().map(|(ix, hex)| {
                let hex_owned = hex.clone();
                let rgb_val = crate::model::parse_rgb_hex(hex).unwrap_or(0x1f2328);
                let selected = current_text_hex.as_deref() == Some(hex.as_str());
                let editing_this = self.color_hex_editing == Some(Some(ix));
                let kb_focused = self.toolbar_color_nav == Some((0, ix));
                let ring = if kb_focused {
                    accent_fg
                } else if editing_this {
                    rgb(0x165dff)
                } else if selected {
                    text_fg
                } else {
                    gpui_kit::rgb(palette.surface)
                };
                div()
                    .id(SharedString::from(format!("md-text-color-swatch-{ix}")))
                    .relative()
                    .w(px(22.))
                    .h(px(22.))
                    .rounded_full()
                    .bg(gpui_kit::rgb(rgb_val))
                    .border_2()
                    .border_color(ring)
                    .cursor_pointer()
                    .when(self.color_preset_editing, |el| {
                        let delete_ix = ix;
                        el.child(
                            div()
                                .id(SharedString::from(format!("md-text-color-del-{ix}")))
                                .absolute()
                                .top(px(-4.))
                                .right(px(-4.))
                                .w(px(13.))
                                .h(px(13.))
                                .rounded_full()
                                .bg(rgb(0x1f2328))
                                .border_1()
                                .border_color(rgb(0xffffff))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .child(
                                    crate::ui::icon(IconName::Close)
                                        .w(px(8.))
                                        .h(px(8.))
                                        .text_color(rgb(0xffffff)),
                                )
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    cx.stop_propagation();
                                    pane.delete_color_preset(delete_ix, cx);
                                })),
                        )
                    })
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        if pane.color_preset_editing {
                            pane.open_color_hex_editor(Some(ix), hex_owned.clone(), window, cx);
                        } else {
                            pane.toolbar_keep_open = true;
                            pane.apply_text_color(&hex_owned, cx);
                            pane.defer_focus_visual(window, cx);
                        }
                    }))
            });

            let hl_swatches = HIGHLIGHT_COLORS.iter().enumerate().map(|(ix, (name, _, hex))| {
                let cname = (*name).to_owned();
                let selected = self.active_highlight_color == *name;
                let kb_focused = self.toolbar_color_nav == Some((1, ix));
                div()
                    .id(SharedString::from(format!("md-hl-swatch-{name}")))
                    .w(px(22.))
                    .h(px(22.))
                    .rounded_full()
                    .bg(gpui_kit::rgb(*hex))
                    .border_2()
                    .border_color(if kb_focused {
                        accent_fg
                    } else if selected {
                        text_fg
                    } else {
                        gpui_kit::rgb(palette.surface)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        pane.toolbar_keep_open = true;
                        pane.apply_highlight_color(&cname, cx);
                        pane.defer_focus_visual(window, cx);
                    }))
            });

            let preview_rgb =
                crate::model::parse_rgb_hex(self.color_hex_input.read(cx).value().as_ref());

            stack = stack.child(crate::ui::popover_enter(
                div()
                    .w(px(284.))
                    .px(SPACING.inset)
                    .py(SPACING.stack)
                    .rounded(RADIUS.card)
                    .bg(palette.elevated_surface())
                    .border_1()
                    .border_color(palette.card_border())
                    .shadow(palette.popover_shadow())
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Section 1: Text Foreground Color
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_medium()
                                            .text_color(rgb(0x57606a))
                                            .child(crate::i18n::markdown::TEXT_COLOR_LABEL.get()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0x8c959f))
                                            .child(format!(
                                                "{}/{}",
                                                preset_count,
                                                crate::model::MAX_TEXT_COLOR_PRESETS
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .when(self.color_preset_editing, |el| {
                                        el.child(
                                            div()
                                                .id("md-tc-reset")
                                                .px(SPACING.inset_compact)
                                                .py(SPACING.inline_tight)
                                                .rounded(RADIUS.chip)
                                                .text_xs()
                                                .text_color(rgb(0x57606a))
                                                .hover(|s| s.bg(rgb(0xf2f3f5)))
                                                .active(|s| s.bg(rgb(crate::ui::PRESSED_BG)))
                                                .cursor_pointer()
                                                .child(crate::i18n::markdown::COLOR_PRESET_RESET.get())
                                                .on_click(cx.listener(|pane, _, _, cx| {
                                                    pane.reset_color_presets(cx);
                                                })),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id("md-tc-edit-toggle")
                                            .px(SPACING.inset_compact)
                                            .py(SPACING.inline_tight)
                                            .rounded(RADIUS.chip)
                                            .text_xs()
                                            .text_color(if self.color_preset_editing {
                                                rgb(0x165dff)
                                            } else {
                                                rgb(0x57606a)
                                            })
                                            .hover(|s| s.bg(rgb(0xf2f3f5)))
                                            .active(|s| s.bg(rgb(crate::ui::PRESSED_BG)))
                                            .cursor_pointer()
                                            .child(if self.color_preset_editing {
                                                crate::i18n::markdown::COLOR_PRESETS_DONE.get()
                                            } else {
                                                crate::i18n::markdown::COLOR_PRESETS_EDIT.get()
                                            })
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                pane.color_preset_editing = !pane.color_preset_editing;
                                                if !pane.color_preset_editing {
                                                    pane.color_hex_editing = None;
                                                    pane.color_hex_error = None;
                                                }
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("md-tc-clear")
                                            .px(SPACING.inset_compact)
                                            .py(SPACING.inline_tight)
                                            .rounded(RADIUS.chip)
                                            .text_xs()
                                            .text_color(rgb(0x57606a))
                                            .hover(|s| s.bg(rgb(0xf2f3f5)))
                                            .active(|s| s.bg(rgb(crate::ui::PRESSED_BG)))
                                            .cursor_pointer()
                                            .child(crate::i18n::common::CLEAR.get())
                                            .on_click(cx.listener(|pane, _, window, cx| {
                                                pane.clear_text_color(cx);
                                                pane.defer_focus_visual(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(SPACING.inline)
                            .children(text_swatches)
                            .when(!at_limit, |el| {
                                el.child(
                                    div()
                                        .id("md-tc-add")
                                        .w(px(22.))
                                        .h(px(22.))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(rgb(0xd0d7de))
                                        .bg(rgb(0xf8f9fa))
                                        .hover(|s| s.bg(rgb(0xeeeeec)))
                                        .active(|s| s.bg(rgb(crate::ui::PRESSED_BG)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .child(
                                            crate::ui::icon(IconName::Plus)
                                                .w(px(12.))
                                                .h(px(12.))
                                                .text_color(rgb(0x57606a)),
                                        )
                                        .tooltip(|window, cx| {
                                            Tooltip::new(crate::i18n::markdown::COLOR_PRESET_ADD.get())
                                                .build(window, cx)
                                        })
                                        .on_click(cx.listener(|pane, _, window, cx| {
                                            pane.open_color_hex_editor(
                                                None,
                                                "#".to_owned(),
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                            }),
                    )
                    .when(self.color_hex_editing.is_some(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .pt(SPACING.inline_tight)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline)
                                        .child(
                                            div()
                                                .w(px(18.))
                                                .h(px(18.))
                                                .rounded_full()
                                                .bg(gpui_kit::rgb(preview_rgb.unwrap_or(0xf2f3f5)))
                                                .border_1()
                                                .border_color(if preview_rgb.is_some() {
                                                    rgb(0xd0d7de)
                                                } else {
                                                    rgb(0xdc2626)
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(crate::ui::TextField::new(&self.color_hex_input).compact()),
                                        )
                                        .child(
                                            div()
                                                .id("md-tc-hex-save")
                                                .w(px(24.))
                                                .h(px(24.))
                                                .rounded(RADIUS.chip)
                                                .bg(rgb(0x165dff))
                                                .hover(|s| s.bg(rgb(0x0e4ad9)))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .child(
                                                    crate::ui::icon(IconName::Check)
                                                        .w(px(13.))
                                                        .h(px(13.))
                                                        .text_color(rgb(0xffffff)),
                                                )
                                                .on_click(cx.listener(|pane, _, _, cx| {
                                                    pane.commit_color_preset_input(cx);
                                                })),
                                        )
                                        .child(
                                            div()
                                                .id("md-tc-hex-cancel")
                                                .w(px(24.))
                                                .h(px(24.))
                                                .rounded(RADIUS.chip)
                                                .hover(|s| s.bg(rgb(0xf2f3f5)))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .child(
                                                    crate::ui::icon(IconName::Close)
                                                        .w(px(13.))
                                                        .h(px(13.))
                                                        .text_color(rgb(0x57606a)),
                                                )
                                                .on_click(cx.listener(|pane, _, _, cx| {
                                                    pane.color_hex_editing = None;
                                                    pane.color_hex_error = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .when_some(self.color_hex_error.clone(), |col, err| {
                                    col.child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0xdc2626))
                                            .child(err),
                                    )
                                }),
                        )
                    })
                    .child(div().h(px(1.)).bg(gpui_kit::rgb(crate::theme::palette().divider)))
                    // Section 2: Highlight Background
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(rgb(0x57606a))
                                    .child(crate::i18n::markdown::HIGHLIGHTER_LABEL.get()),
                            )
                            .child(
                                div()
                                    .id("md-hl-clear")
                                    .px(SPACING.inset_compact)
                                    .py(SPACING.inline_tight)
                                    .rounded(RADIUS.chip)
                                    .text_xs()
                                    .text_color(rgb(0x57606a))
                                    .hover(|s| s.bg(rgb(0xf2f3f5)))
                                    .active(|s| s.bg(rgb(crate::ui::PRESSED_BG)))
                                    .cursor_pointer()
                                    .child(crate::i18n::common::CLEAR.get())
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        pane.clear_highlight(cx);
                                        pane.defer_focus_visual(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .children(hl_swatches),
                    ),
                "md-color-picker-pop",
                crate::ui::PopoverDirection::Down,
            ));
        }

        Some(deferred(stack).into_any_element())
    }

    fn render_slash_menu(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.active_quick_insert_menu(cx)?;
        let caret = self.visual_editor.read(cx).caret_window_bounds()?;
        let item_count = menu.len();
        let active_ix = self.slash_index.min(item_count.saturating_sub(1));
        let palette = crate::theme::palette();
        let text_fg = gpui_kit::rgb(palette.text);
        let muted_fg = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let pressed_bg = gpui_kit::rgb(palette.pressed);
        let selection_bg = gpui_kit::rgb(palette.selection);
        let divider_bg = palette.divider();

        let is_wikilink = matches!(menu, QuickInsertMenu::WikiLink { .. });
        let menu_w = if is_wikilink { px(336.) } else { px(288.) };
        let rel_x = (caret.origin.x - pane_origin.x)
            .max(SPACING.inset_surface)
            .min(
                (pane_size.width - menu_w - SPACING.inset_surface)
                    .max(SPACING.inset_surface),
            );
        let below_y = caret.bottom() - pane_origin.y + SPACING.stack_tight;

        let (header_label, rows): (Option<String>, Vec<AnyElement>) = match menu {
            QuickInsertMenu::Slash {
                token_len,
                query,
                items,
                recent_count,
                basic_count,
            } => {
                let is_grouped = query.is_empty();
                let header = if let Some(q) = query.strip_prefix(':') {
                    (!q.is_empty()).then(|| crate::i18n::markdown::emoji_header_query(q))
                } else if query.is_empty() {
                    None
                } else {
                    Some(crate::i18n::markdown::slash_header_query(&query))
                };
                let mut rows: Vec<AnyElement> = Vec::with_capacity(items.len() + 6);
                let section_label = move |label: &'static str| -> AnyElement {
                    div()
                        .px(SPACING.inset)
                        .pt(SPACING.inline_tight)
                        .pb(SPACING.inline_tight)
                        .text_size(px(11.))
                        .text_color(muted_fg)
                        .child(label)
                        .into_any_element()
                };
                let section_divider = move || -> AnyElement {
                    div()
                        .my(SPACING.inline_tight)
                        .mx(SPACING.inline)
                        .h(px(1.))
                        .bg(divider_bg)
                        .into_any_element()
                };
                for (ix, cmd) in items.into_iter().enumerate() {
                    if is_grouped {
                        if recent_count > 0 && ix == 0 {
                            rows.push(section_label(crate::i18n::markdown::SLASH_SECTION_RECENT.get()));
                        }
                        if ix == recent_count {
                            if recent_count > 0 {
                                rows.push(section_divider());
                            }
                            rows.push(section_label(crate::i18n::markdown::SLASH_SECTION_BASIC.get()));
                        }
                        if ix == recent_count + basic_count {
                            rows.push(section_divider());
                            rows.push(section_label(crate::i18n::markdown::SLASH_SECTION_MEDIA.get()));
                        }
                    }
                    let cmd_id = cmd.id;
                    let selected = ix == active_ix;
                    rows.push(
                        div()
                            .id(SharedString::from(format!("slash-item-{ix}-{cmd_id}")))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(SPACING.inset)
                            .h(px(36.))
                            .rounded(RADIUS.control)
                            .cursor_pointer()
                            .when(selected, |s| {
                                s.bg(selection_bg).active(move |a| a.bg(pressed_bg))
                            })
                            .when(!selected, |s| {
                                s.hover(move |h| h.bg(hover_bg))
                                    .active(move |a| a.bg(pressed_bg))
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        div()
                                            .w(px(20.))
                                            .h(px(20.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(if selected { text_fg } else { muted_fg })
                                            .child(if cmd.id.starts_with("emoji:") {
                                                div()
                                                    .font_family("Segoe UI Emoji")
                                                    .text_size(px(16.))
                                                    .child(cmd.hint)
                                                    .into_any_element()
                                            } else if cmd.id == "emoji" {
                                                svg()
                                                    .path("icons/folio-smile.svg")
                                                    .w(px(15.))
                                                    .h(px(15.))
                                                    .text_color(if selected { text_fg } else { muted_fg })
                                                    .into_any_element()
                                            } else if cmd.id == "tweet" {
                                                svg()
                                                    .path("icons/folio-x.svg")
                                                    .w(px(14.))
                                                    .h(px(14.))
                                                    .text_color(if selected { text_fg } else { muted_fg })
                                                    .into_any_element()
                                            } else {
                                                crate::ui::icon(cmd.icon)
                                                    .w(px(15.))
                                                    .h(px(15.))
                                                    .into_any_element()
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .text_color(text_fg)
                                            .child(slash_command_title(cmd)),
                                    ),
                            )
                            .when_some(cmd.id.strip_prefix("emoji:"), |row, shortcode| {
                                row.child(
                                    div()
                                        .text_size(px(11.))
                                        .font_family("Consolas")
                                        .min_w(px(24.))
                                        .px(SPACING.inset_compact)
                                        .py(SPACING.inline_tight)
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(if selected { pressed_bg } else { hover_bg })
                                        .text_color(if selected { text_fg } else { muted_fg })
                                        .child(shortcode),
                                )
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.execute_slash_command(cmd_id, token_len, window, cx);
                            }))
                            .into_any_element(),
                    );
                }
                (header, rows)
            }
            QuickInsertMenu::WikiLink {
                token_len,
                query,
                items,
            } => {
                let range = self.visual_editor.read(cx).capture_suffix(token_len).ok()?;
                let header = (!query.is_empty())
                    .then(|| crate::i18n::markdown::wikilink_header_query(&query));
                let rows = items
                    .into_iter()
                    .enumerate()
                    .map(|(ix, item)| {
                        let selected = ix == active_ix;
                        let candidate = item.clone();
                        let range = range.clone();
                        div()
                            .id(("wikilink-item", ix))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .px(SPACING.inset)
                            .h(px(36.))
                            .rounded(RADIUS.control)
                            .cursor_pointer()
                            .when(selected, |s| {
                                s.bg(selection_bg).active(move |a| a.bg(pressed_bg))
                            })
                            .when(!selected, |s| {
                                s.hover(move |h| h.bg(hover_bg))
                                    .active(move |a| a.bg(pressed_bg))
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .w(px(18.))
                                            .h(px(18.))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(if selected { text_fg } else { muted_fg })
                                            .child(
                                                crate::ui::icon(item.icon)
                                                    .w(px(14.))
                                                    .h(px(14.)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_size(px(13.))
                                            .text_color(text_fg)
                                            .child(item.title),
                                    ),
                            )
                            .when(!item.subtitle.is_empty(), |row| {
                                row.child(
                                    div()
                                        .max_w(px(128.))
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(px(11.))
                                        .px(SPACING.inset_compact)
                                        .py(SPACING.inline_tight)
                                        .rounded(RADIUS.chip)
                                        .bg(if selected { pressed_bg } else { hover_bg })
                                        .text_color(if selected { text_fg } else { muted_fg })
                                        .child(item.subtitle),
                                )
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.execute_wikilink_insert(&candidate, range.clone(), window, cx);
                            }))
                            .into_any_element()
                    })
                    .collect();
                (header, rows)
            }
        };

        let header_h = if header_label.is_none() { 12. } else { 42. };
        let menu_h = px((item_count.min(8) as f32) * 38. + header_h);
        let rel_y = if below_y + menu_h > pane_size.height && caret.origin.y - pane_origin.y > menu_h
        {
            caret.origin.y - pane_origin.y - menu_h - SPACING.stack_tight
        } else {
            below_y
        };

        let slash_card = crate::ui::popover_card("md-slash-menu")
            .w(menu_w)
            // 4px popover padding keeps inner menu rows concentric: 12 - 4 = 8.
            .p(SPACING.inline_tight)
            .rounded(RADIUS.card)
            .flex()
            .flex_col()
            .gap(SPACING.inline_tight)
            .on_hover(cx.listener(|pane, hovered: &bool, _, _| {
                pane.slash_menu_hovered = *hovered;
            }))
            .when_some(header_label, |el, label| {
                el.child(
                    div()
                        .px(SPACING.inset)
                        .pt(SPACING.inline_tight)
                        .pb(SPACING.inline)
                        .border_b_1()
                        .border_color(divider_bg)
                        .text_size(px(11.))
                        .text_color(muted_fg)
                        .child(label),
                )
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(
                        div()
                            .id("slash-menu-items")
                            .max_h(px(320.))
                            .pr(SPACING.stack_tight)
                            .overflow_y_scroll()
                            .track_scroll(&self.slash_scroll)
                            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| {
                                cx.stop_propagation();
                            }))
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .children(rows),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(crate::ui::scrollbar_vertical_popover(&self.slash_scroll)),
                    ),
            );

        Some(
            deferred(
                div()
                    .absolute()
                    .left(rel_x)
                    .top(rel_y)
                    .child(crate::ui::popover_enter(
                        slash_card,
                        "md-slash-menu-pop",
                        crate::ui::PopoverDirection::Down,
                    )),
            )
            .into_any_element(),
        )
    }

    fn render_left_block_handle(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let submenu_scroll = window
            .use_keyed_state(("md-block-turn-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let editor = self.visual_editor.read(cx);
        if self.source || editor.is_block_dragging() || editor.is_column_resizing() {
            return Vec::new();
        }
        let locked_block = self.block_menu_for.map(|menu| menu.block);
        let Some(target) = editor.block_handle_at_or_active(self.mouse_pos, locked_block) else {
            return Vec::new();
        };
        let Some(content) = editor.content_window_bounds() else {
            return Vec::new();
        };
        let target_id = target.block;
        let current_turn = target.turn_kind;
        let is_footnote = target.is_footnote;

        let badge_el: AnyElement = match current_turn {
            Some(BlockTurnTarget::TaskList) => crate::ui::icon(IconName::ListTodo)
                .w(px(12.))
                .h(px(12.))
                .into_any_element(),
            Some(BlockTurnTarget::OrderedList) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("1.")
                .into_any_element(),
            Some(BlockTurnTarget::BulletList) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("•")
                .into_any_element(),
            Some(BlockTurnTarget::Heading { level: 1 }) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("H1")
                .into_any_element(),
            Some(BlockTurnTarget::Heading { level: 2 }) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("H2")
                .into_any_element(),
            Some(BlockTurnTarget::Heading { level: 3 }) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("H3")
                .into_any_element(),
            Some(BlockTurnTarget::Heading { level: 4 }) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("H4")
                .into_any_element(),
            Some(BlockTurnTarget::Heading { .. }) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("H")
                .into_any_element(),
            Some(BlockTurnTarget::Blockquote) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("❝")
                .into_any_element(),
            Some(BlockTurnTarget::CodeBlock) => div()
                .font_family("Georgia")
                .font_semibold()
                .text_xs()
                .child("<>")
                .into_any_element(),
            _ => {
                let text = match target.kind {
                    BlockKind::Table => "▦",
                    BlockKind::Custom => "∑",
                    _ => "T",
                };
                div()
                    .font_family("Georgia")
                    .font_semibold()
                    .text_xs()
                    .child(text)
                    .into_any_element()
            }
        };

        // Column 0 / top-level blocks anchor in the left page gutter; inner columns (col > 0)
        // place a compact six-dot handle directly inside the inter-column gutter.
        let inner_col_handle = target
            .column_bounds
            .filter(|col_b| target.in_column && (col_b.left() - content.left()).abs() >= px(8.));
        let anchor_left = match inner_col_handle {
            Some(col_b) => col_b.left() - pane_origin.x,
            None => content.left() - pane_origin.x,
        };
        let block_top = target.first_line_bounds.top() - pane_origin.y;
        let (rel_x, rel_y, show_badge) = left_block_handle_layout(
            anchor_left,
            block_top,
            target.kind == BlockKind::Table,
            inner_col_handle.is_some(),
        );
        if rel_y < px(-12.) || rel_y > pane_size.height - px(12.) {
            return Vec::new();
        }

        let open_menu = self.block_menu_for.filter(|menu| menu.block == target_id);
        let palette = crate::theme::palette();
        let text_fg = gpui_kit::rgb(palette.text);
        let muted_fg = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let pressed_bg = gpui_kit::rgb(palette.pressed);
        let selection_bg = gpui_kit::rgb(palette.selection);
        let accent_fg = gpui_kit::rgb(palette.accent);
        let handle_hover_bg = palette.accent_alpha(0.12);
        let handle_active_bg = palette.accent_alpha(0.20);
        let danger_fg = gpui_kit::rgb(palette.danger);
        let danger_hover_bg = palette.danger_surface();

        let handle = div()
            .id("md-block-gutter-handle")
            .absolute()
            .left(rel_x)
            .top(rel_y)
            .h(px(24.))
            .px(SPACING.inline_tight)
            .rounded(RADIUS.chip)
            .flex()
            .items_center()
            .gap(SPACING.inline_tight)
            .cursor(if is_footnote {
                CursorStyle::PointingHand
            } else {
                folio_ui::REORDER_HOVER_CURSOR
            })
            .text_color(accent_fg)
            .when(open_menu.is_some(), move |s| s.bg(handle_hover_bg))
            .hover(move |s| s.bg(handle_hover_bg))
            .active(move |s| s.bg(handle_active_bg))
            .when(show_badge, |handle| {
                handle.child(div().w(px(16.)).flex().justify_center().child(badge_el))
            })
            .when(!is_footnote, |handle| {
                handle.child(crate::ui::icon(IconName::GripVertical))
            })
            .on_mouse_down(MouseButton::Left, cx.listener(move |pane, event: &MouseDownEvent, _, cx| {
                // Only arm the drag here. A press below the drag threshold is still a menu click.
                if !is_footnote {
                    pane.visual_editor.update(cx, |editor, _| {
                        editor.arm_block_target_drag(target_id, event.position);
                    });
                }
                cx.stop_propagation();
            }))
            .on_click(cx.listener(move |pane, _, _, cx| {
                if pane.visual_editor.read(cx).is_block_dragging() {
                    return;
                }
                if pane.block_menu_for.is_some_and(|menu| menu.block == target_id) {
                    pane.block_menu_for = None;
                    pane.block_menu_turn_open = false;
                } else {
                    pane.block_menu_for = Some(BlockMenuAnchor { block: target_id, indent_y: None });
                    pane.block_menu_turn_open = false;
                }
                cx.notify();
            }));

        if let Some(menu) = open_menu {
            let can_turn = current_turn.is_some();
            let is_list_item = matches!(target.kind, BlockKind::ListItem { .. });
            let can_indent = is_list_item && editor.can_indent_list_item(target_id);
            let owning_columns = editor.columns_of_block(target_id).map(|(cols, _)| cols);
            let turn_open = can_turn && self.block_menu_turn_open;
            let button_size = px(30.);
            let card_padding = SPACING.inline_tight;
            let row_gap = SPACING.inline_tight;
            let primary_w = button_size + card_padding * 2. + px(2.);
            let submenu_w = px(228.);
            let gap_w = SPACING.inline;
            let extra_buttons = u8::from(can_turn)
                + 2 * u8::from(is_list_item)
                + 2 * u8::from(owning_columns.is_some());
            let primary_h = primary_w + (button_size + row_gap) * f32::from(extra_buttons);
            let below_y = rel_y + px(26.);
            let primary_y = menu.indent_y.map_or_else(
                || {
                    if below_y + primary_h <= pane_size.height - SPACING.inline {
                        below_y
                    } else {
                        (rel_y - primary_h - SPACING.inline_tight).max(SPACING.inline)
                    }
                },
                |y| {
                    y.min(
                        (pane_size.height - primary_h - SPACING.inline)
                            .max(SPACING.inline),
                    )
                },
            );
            let menu_x = rel_x.min(
                (pane_size.width - primary_w - SPACING.inset).max(SPACING.inline),
            );

            let mut primary_card = crate::ui::popover_card("md-block-action-menu")
                .w(primary_w)
                .p(card_padding)
                .flex()
                .flex_col()
                .gap(row_gap);

            if can_turn {
                primary_card = primary_card
                    .child(
                        div()
                            .id("block-menu-turn-into")
                            .aria_label(crate::i18n::markdown::BLOCK_ACTION_TURN_INTO.get())
                            .tooltip(|window, cx| {
                                crate::ui::tooltip(crate::i18n::markdown::BLOCK_ACTION_TURN_INTO.get(), window, cx)
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(button_size)
                            .rounded(RADIUS.control)
                            .cursor_pointer()
                            .when(turn_open, move |s| s.bg(selection_bg))
                            .hover(move |s| s.bg(hover_bg))
                            .active(move |s| s.bg(pressed_bg))
                            .child(
                                crate::ui::icon(IconName::RefreshCw)
                                    .w(px(15.))
                                    .h(px(15.))
                                    .text_color(if turn_open { text_fg } else { muted_fg }),
                            )
                            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                                if *hovered && !pane.block_menu_turn_open {
                                    pane.block_menu_turn_open = true;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(|pane, _, _, cx| {
                                pane.block_menu_turn_open = !pane.block_menu_turn_open;
                                cx.notify();
                            })),
                    );
            }

            if is_list_item {
                primary_card = primary_card.children(
                    [
                        (
                            "block-menu-indent",
                            crate::i18n::markdown::BLOCK_ACTION_INDENT.get(),
                            IconName::ListIndentIncrease,
                            false,
                            can_indent,
                        ),
                        (
                            "block-menu-outdent",
                            crate::i18n::markdown::BLOCK_ACTION_OUTDENT.get(),
                            IconName::ListIndentDecrease,
                            true,
                            true,
                        ),
                    ]
                    .into_iter()
                    .map(|(id, label, icon, outdent, enabled)| {
                        div()
                            .id(id)
                            .aria_label(label)
                            .tooltip(move |window, cx| crate::ui::tooltip(label, window, cx))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(button_size)
                            .rounded(RADIUS.control)
                            .child(
                                crate::ui::icon(icon)
                                    .w(px(15.))
                                    .h(px(15.))
                                    .text_color(muted_fg),
                            )
                            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                                if *hovered && pane.block_menu_turn_open {
                                    pane.block_menu_turn_open = false;
                                    cx.notify();
                                }
                            }))
                            .when(!enabled, |row| row.opacity(0.4))
                            .when(enabled, |row| {
                                row.cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .active(move |s| s.bg(pressed_bg))
                                    .on_click(cx.listener(move |pane, _, window, cx| {
                                        pane.block_menu_for = Some(BlockMenuAnchor {
                                            block: target_id,
                                            indent_y: Some(primary_y),
                                        });
                                        pane.block_menu_turn_open = false;
                                        pane.visual_editor.update(cx, |editor, cx| {
                                            editor.change_list_item_indent(target_id, outdent, cx);
                                        });
                                        pane.defer_focus_visual(window, cx);
                                        cx.notify();
                                    }))
                            })
                    }),
                );
            }

            if editor.is_standalone_image_block(target_id) {
                primary_card = primary_card.child(
                    div()
                        .id("block-menu-image-caption")
                        .aria_label(crate::i18n::markdown::BLOCK_ACTION_IMAGE_CAPTION.get())
                        .tooltip(|window, cx| {
                            crate::ui::tooltip(
                                crate::i18n::markdown::BLOCK_ACTION_IMAGE_CAPTION.get(),
                                window,
                                cx,
                            )
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(button_size)
                        .rounded(RADIUS.control)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .active(move |s| s.bg(pressed_bg))
                        .child(
                            crate::ui::icon(IconName::TextQuote)
                                .w(px(15.))
                                .h(px(15.))
                                .text_color(muted_fg),
                        )
                        .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                            if *hovered && pane.block_menu_turn_open {
                                pane.block_menu_turn_open = false;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            pane.block_menu_for = None;
                            pane.block_menu_turn_open = false;
                            pane.visual_editor.update(cx, |editor, cx| {
                                editor.edit_image_caption_for_block(target_id, window, cx);
                            });
                            cx.notify();
                        })),
                );
            }

            if let Some(cols_id) = owning_columns {
                primary_card = primary_card
                    .child(
                        div()
                            .id("block-menu-move-out-column")
                            .aria_label(crate::i18n::markdown::BLOCK_ACTION_MOVE_OUT_OF_COLUMN.get())
                            .tooltip(|window, cx| {
                                crate::ui::tooltip(
                                    crate::i18n::markdown::BLOCK_ACTION_MOVE_OUT_OF_COLUMN.get(),
                                    window,
                                    cx,
                                )
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(button_size)
                            .rounded(RADIUS.control)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .active(move |s| s.bg(pressed_bg))
                            .child(
                                crate::ui::icon(IconName::ListIndentDecrease)
                                    .w(px(15.))
                                    .h(px(15.))
                                    .text_color(muted_fg),
                            )
                            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                                if *hovered && pane.block_menu_turn_open {
                                    pane.block_menu_turn_open = false;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.block_menu_for = None;
                                pane.block_menu_turn_open = false;
                                pane.visual_editor.update(cx, |editor, cx| {
                                    editor.move_block_out_of_column(target_id, cx);
                                });
                                pane.defer_focus_visual(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("block-menu-unwrap-columns")
                            .aria_label(crate::i18n::markdown::BLOCK_ACTION_UNWRAP_COLUMNS.get())
                            .tooltip(|window, cx| {
                                crate::ui::tooltip(
                                    crate::i18n::markdown::BLOCK_ACTION_UNWRAP_COLUMNS.get(),
                                    window,
                                    cx,
                                )
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(button_size)
                            .rounded(RADIUS.control)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .active(move |s| s.bg(pressed_bg))
                            .child(
                                crate::ui::icon(IconName::Columns2)
                                    .w(px(15.))
                                    .h(px(15.))
                                    .text_color(muted_fg),
                            )
                            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                                if *hovered && pane.block_menu_turn_open {
                                    pane.block_menu_turn_open = false;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.block_menu_for = None;
                                pane.block_menu_turn_open = false;
                                pane.visual_editor.update(cx, |editor, cx| {
                                    editor.unwrap_columns(cols_id, cx);
                                });
                                pane.defer_focus_visual(window, cx);
                                cx.notify();
                            })),
                    );
            }

            primary_card = primary_card.child(
                div()
                    .id("block-menu-delete")
                    .aria_label(crate::i18n::markdown::BLOCK_ACTION_DELETE.get())
                    .tooltip(|window, cx| {
                        crate::ui::tooltip(crate::i18n::markdown::BLOCK_ACTION_DELETE.get(), window, cx)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(button_size)
                    .rounded(RADIUS.control)
                    .cursor_pointer()
                    .hover(move |s| s.bg(danger_hover_bg))
                    .active(move |s| s.bg(danger_hover_bg))
                    .child(
                        crate::ui::icon(IconName::Trash)
                            .w(px(15.))
                            .h(px(15.))
                            .text_color(danger_fg),
                    )
                    .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                        if *hovered && pane.block_menu_turn_open {
                            pane.block_menu_turn_open = false;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        pane.block_menu_for = None;
                        pane.block_menu_turn_open = false;
                        pane.visual_editor.update(cx, |editor, cx| {
                            editor.delete_block_target(target_id, cx);
                        });
                        pane.defer_focus_visual(window, cx);
                        cx.notify();
                    })),
            );

            let turn_submenu = turn_open.then(|| {
                let turn_items: &[(&str, BlockTurnTarget, IconName, &str)] = &[
                    (
                        crate::i18n::markdown::BLOCK_TEXT.get(),
                        BlockTurnTarget::Paragraph,
                        IconName::Type,
                        "T",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_H1.get(),
                        BlockTurnTarget::Heading { level: 1 },
                        IconName::Heading1,
                        "#",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_H2.get(),
                        BlockTurnTarget::Heading { level: 2 },
                        IconName::Heading2,
                        "##",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_H3.get(),
                        BlockTurnTarget::Heading { level: 3 },
                        IconName::Heading3,
                        "###",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_H4.get(),
                        BlockTurnTarget::Heading { level: 4 },
                        IconName::Heading4,
                        "####",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_BULLET.get(),
                        BlockTurnTarget::BulletList,
                        IconName::List,
                        "-",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_ORDERED.get(),
                        BlockTurnTarget::OrderedList,
                        IconName::ListOrdered,
                        "1.",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_TODO.get(),
                        BlockTurnTarget::TaskList,
                        IconName::ListTodo,
                        "[]",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_QUOTE.get(),
                        BlockTurnTarget::Blockquote,
                        IconName::TextQuote,
                        ">",
                    ),
                    (
                        crate::i18n::markdown::BLOCK_CODE.get(),
                        BlockTurnTarget::CodeBlock,
                        IconName::CodeXml,
                        "```",
                    ),
                ];

                let rows = turn_items.iter().enumerate().map(|(ix, (label, to, ic, hint))| {
                    let is_current = current_turn == Some(*to);
                    let target_kind = *to;
                    div()
                        .id(("block-turn-item", ix))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(SPACING.inset)
                        .h(px(34.))
                        .rounded(RADIUS.control)
                        .cursor_pointer()
                        .when(is_current, move |s| {
                            s.bg(selection_bg).active(move |a| a.bg(pressed_bg))
                        })
                        .when(!is_current, move |s| {
                            s.hover(move |h| h.bg(hover_bg))
                                .active(move |a| a.bg(pressed_bg))
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    div()
                                        .w(px(20.))
                                        .h(px(20.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(if is_current { text_fg } else { muted_fg })
                                        .child(crate::ui::icon(*ic).w(px(15.)).h(px(15.))),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(text_fg)
                                        .child(*label),
                                ),
                        )
                        .child(if is_current {
                            crate::ui::icon(IconName::Check)
                                .w(px(14.))
                                .h(px(14.))
                                .text_color(accent_fg)
                                .into_any_element()
                        } else {
                            div()
                                .text_size(px(11.))
                                .font_family("Consolas")
                                .min_w(px(24.))
                                    .px(SPACING.inset_compact)
                                    .py(SPACING.inline_tight)
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(hover_bg)
                                .text_color(muted_fg)
                                .child(*hint)
                                .into_any_element()
                        })
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            pane.block_menu_for = None;
                            pane.block_menu_turn_open = false;
                            pane.visual_editor.update(cx, |editor, cx| {
                                editor.turn_block_into(target_id, target_kind, cx);
                            });
                            pane.defer_focus_visual(window, cx);
                            cx.notify();
                        }))
                });

                let sub_max_h = (pane_size.height - px(48.)).clamp(px(160.), px(384.));
                crate::ui::popover_card("md-block-turn-submenu")
                    .w(submenu_w)
                    // 4px popover padding keeps inner menu rows concentric: 12 - 4 = 8.
                    .p(SPACING.inline_tight)
                    .rounded(RADIUS.card)
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .relative()
                            .child(
                                div()
                                    .id("md-block-turn-submenu-items")
                                    .max_h(sub_max_h)
                                    .overflow_y_scroll()
                                    .track_scroll(&submenu_scroll)
                                    .on_scroll(|_, _, cx| cx.stop_propagation())
                                    .pr(px(10.))
                                    .flex()
                                    .flex_col()
                                    .gap(SPACING.inline_tight)
                                    .children(rows),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .child(crate::ui::scrollbar_vertical_popover(&submenu_scroll)),
                            ),
                    )
            });

            let mut out = vec![
                handle.into_any_element(),
                deferred(
                    div()
                        .absolute()
                        .left(menu_x)
                        .top(primary_y)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .child(crate::ui::popover_enter(
                            primary_card,
                            ("md-block-menu-pop", target_id.as_u64() as usize),
                            crate::ui::PopoverDirection::Down,
                        )),
                )
                .into_any_element(),
            ];

            if let Some(sub) = turn_submenu {
                let sub_h = (pane_size.height - px(32.)).clamp(px(176.), px(398.));
                let sub_y = primary_y.min(
                    (pane_size.height - sub_h - SPACING.inline).max(SPACING.inline),
                );
                let fits_right =
                    menu_x + primary_w + gap_w + submenu_w
                        <= pane_size.width - SPACING.inline;
                let (sub_left, sub_el) = if fits_right {
                    (
                        menu_x + primary_w,
                        div().pl(gap_w).child(crate::ui::submenu_enter(
                            sub,
                            ("md-block-turn-pop", target_id.as_u64() as usize),
                            crate::ui::PopoverDirection::Right,
                        )),
                    )
                } else {
                    (
                        (menu_x - gap_w - submenu_w).max(SPACING.inline),
                        div().pr(gap_w).child(crate::ui::submenu_enter(
                            sub,
                            ("md-block-turn-pop", target_id.as_u64() as usize),
                            crate::ui::PopoverDirection::Left,
                        )),
                    )
                };
                out.push(
                    deferred(
                        div()
                            .absolute()
                            .left(sub_left)
                            .top(sub_y)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_scroll(|_, _, cx| cx.stop_propagation())
                            .child(sub_el),
                    )
                    .into_any_element(),
                );
            }

            return out;
        }

        vec![handle.into_any_element()]
    }

    fn render_active_annotation_popover(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = crate::theme::palette();
        let quote_font_size = 12.0;
        let comment_font_size = 12.5;
        let popover_w = 308.0;

        let anchor = self
            .visual_editor
            .read(cx)
            .selection_window_bounds()
            .or_else(|| self.visual_editor.read(cx).caret_window_bounds())?;

        let rel_x = (anchor.origin.x - pane_origin.x)
            .max(SPACING.inset_surface)
            .min(
                (pane_size.width - px(popover_w + f32::from(SPACING.inset_surface)))
                    .max(SPACING.inset_surface),
            );
        let rel_y = (anchor.bottom() - pane_origin.y + SPACING.inline)
            .min(pane_size.height - px(140.));

        if let Some(id) = self.active_annotation_id {
            let item = self.annotations.iter().find(|a| a.id == id)?.clone();
            let quote_for_canvas = item.quote.clone();
            let occ_for_canvas = item.occurrence;

            let swatches = HIGHLIGHT_COLORS.iter().map(|(name, _, hex)| {
                let cname = (*name).to_owned();
                let selected = item.color == *name;
                div()
                    .id(SharedString::from(format!("ann-color-{name}")))
                    .w(px(16.))
                    .h(px(16.))
                    .rounded_full()
                    .bg(gpui_kit::rgb(*hex))
                    .border_2()
                    .border_color(if selected {
                        gpui_kit::rgb(palette.text)
                    } else {
                        palette.elevated_surface()
                    })
                    .hover(move |s| s.border_color(gpui_kit::rgb(palette.text)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |pane, _, _, cx| {
                        pane.set_annotation_color(id, &cname, cx);
                    }))
            });

            let is_editing_popover =
                self.editing_popover_annotation || item.comment.trim().is_empty();
            let mut card = crate::ui::popover_card("md-annotation-popover")
                .w(px(popover_w))
                .p(SPACING.inset)
                .flex()
                .flex_col()
                .gap(SPACING.inline)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .children(swatches),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .child(
                                    crate::ui::control_sized(
                                        "md-ann-canvas",
                                        IconName::LayoutGrid,
                                        24.,
                                        13.5,
                                    )
                                    .tooltip(|window, cx| {
                                        crate::ui::tooltip("发送到画布", window, cx)
                                    })
                                    .on_click(cx.listener(move |pane, _, _, cx| {
                                        let (heading_path, line_hint) =
                                            pane.active_heading_context();
                                        pane.active_annotation_id = None;
                                        pane.editing_popover_annotation = false;
                                        cx.emit(MarkdownEvent::SendToCanvas {
                                            quote: quote_for_canvas.clone(),
                                            occurrence: occ_for_canvas,
                                            heading_path,
                                            line_hint,
                                        });
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    crate::ui::control_sized_with_hover(
                                        "delete-md-annotation",
                                        IconName::Trash,
                                        24.,
                                        13.5,
                                        move |s| {
                                            s.bg(palette.danger_surface())
                                                .text_color(gpui_kit::rgb(palette.danger))
                                        },
                                    )
                                    .tooltip(|window, cx| {
                                        crate::ui::tooltip(
                                            crate::i18n::media::PDF_CLEAR_HIGHLIGHT.get(),
                                            window,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(MarkdownEvent::DeleteAnnotation(id));
                                    })),
                                )
                                .child(
                                    crate::ui::control_sized(
                                        "close-md-annotation",
                                        IconName::Close,
                                        24.,
                                        13.5,
                                    )
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.active_annotation_id = None;
                                        pane.editing_popover_annotation = false;
                                        cx.notify();
                                    })),
                                ),
                        ),
                )
                .child(
                    div()
                        .text_size(px(quote_font_size))
                        .text_color(gpui_kit::rgb(palette.muted))
                        .truncate()
                        .child(format!("“{}”", item.quote)),
                );

            if is_editing_popover {
                card = card
                    .child(
                        crate::ui::TextAreaField::new(&self.note_input)
                            .h(px(76.))
                            .text_size(px(comment_font_size)),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .child(
                                crate::ui::button_primary(
                                    "save-md-annotation",
                                    crate::i18n::markdown::SAVE_ANNOTATION.get(),
                                )
                                .font_family(crate::ui::sans_font(&self.settings.interface_font))
                                .text_size(px(12.))
                                .min_h(px(26.))
                                .px(SPACING.inset)
                                .py(SPACING.inline_tight)
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    let comment =
                                        pane.note_input.read(cx).value().trim().to_string();
                                    if let Some(a) =
                                        pane.annotations.iter_mut().find(|a| a.id == id)
                                    {
                                        a.comment = comment;
                                    }
                                    let _ = annotations::save_annotations(
                                        &pane.path,
                                        &pane.annotations,
                                    );
                                    pane.active_annotation_id = None;
                                    pane.editing_popover_annotation = false;
                                    cx.notify();
                                })),
                            ),
                    );
            } else {
                let comment_for_edit = item.comment.clone();
                let comment_for_btn = item.comment.clone();
                let pop_scroll = window
                    .use_keyed_state(
                        (
                            SharedString::from(format!("md-pop-scroll-{id}")),
                            6usize,
                        ),
                        cx,
                        |_, _| ScrollHandle::new(),
                    )
                    .read(cx)
                    .clone();
                card = card
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .child(
                                div()
                                    .id(("md-pop-md-wrap", id as usize))
                                    .w_full()
                                    .max_h(px(220.))
                                    .overflow_y_scroll()
                                    .track_scroll(&pop_scroll)
                                    .pr(px(10.))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |pane, event: &ClickEvent, window, cx| {
                                        if event.click_count() >= 2 {
                                            pane.editing_popover_annotation = true;
                                            let note_input = pane.note_input.clone();
                                            let comment_cl = comment_for_edit.clone();
                                            window.defer(cx, move |window, cx| {
                                                note_input.update(cx, |input, cx| {
                                                    input.set_value(comment_cl, window, cx);
                                                    input.focus(window, cx);
                                                });
                                            });
                                            cx.notify();
                                        }
                                    }))
                                    .child(annotations::ui::render_markdown_comment(
                                        ("md-pop-md", id as usize),
                                        &item.comment,
                                        self.preview_extensions.clone(),
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .child(crate::ui::scrollbar_vertical_popover(&pop_scroll)),
                            ),
                    )
                    .child(
                        div()
                            .pt(SPACING.stack_tight)
                            .border_t_1()
                            .border_color(palette.divider())
                            .flex()
                            .items_center()
                            .justify_end()
                            .child(
                                crate::ui::button("edit-md-annotation", "")
                                    .gap(SPACING.inline_tight)
                                    .font_family(crate::ui::sans_font(
                                        &self.settings.interface_font,
                                    ))
                                    .text_size(px(12.))
                                    .min_h(px(26.))
                                    .px(SPACING.inset_compact)
                                    .py(SPACING.inline_tight)
                                    .child(crate::ui::icon(IconName::PencilLine).size(px(13.)))
                                    .child(crate::i18n::common::EDIT.get())
                                    .on_click(cx.listener(move |pane, _, window, cx| {
                                        pane.editing_popover_annotation = true;
                                        let note_input = pane.note_input.clone();
                                        let comment_cl = comment_for_btn.clone();
                                        window.defer(cx, move |window, cx| {
                                            note_input.update(cx, |input, cx| {
                                                input.set_value(comment_cl, window, cx);
                                                input.focus(window, cx);
                                            });
                                        });
                                        cx.notify();
                                    })),
                            ),
                    );
            }

            return Some(
                deferred(
                    div()
                        .absolute()
                        .left(rel_x)
                        .top(rel_y)
                        .child(crate::ui::popover_enter(
                            card,
                            ("md-ann-pop", id as usize),
                            crate::ui::PopoverDirection::Down,
                        )),
                )
                .into_any_element(),
            );
        }

        // Pure <mark> highlight without a saved note: lightweight card matching PDF.
        let (block, range, quote, occurrence) = self.active_highlight_span.clone()?;
        let active_mark_hex = self
            .visual_editor
            .read(cx)
            .model()
            .active_marks()
            .highlight()
            .map(hsla_to_hex);
        let swatches = HIGHLIGHT_COLORS.iter().map(|(name, mark_hex, hex)| {
            let cname = (*name).to_owned();
            let selected = active_mark_hex
                .as_deref()
                .is_some_and(|h| h.eq_ignore_ascii_case(mark_hex));
            let range_cl = range.clone();
            div()
                .id(SharedString::from(format!("md-hl-pop-color-{name}")))
                .w(px(16.))
                .h(px(16.))
                .rounded_full()
                .bg(gpui_kit::rgb(*hex))
                .border_2()
                .border_color(if selected {
                    gpui_kit::rgb(palette.text)
                } else {
                    palette.elevated_surface()
                })
                .hover(move |s| s.border_color(gpui_kit::rgb(palette.text)))
                .cursor_pointer()
                .on_click(cx.listener(move |pane, _, _, cx| {
                    pane.visual_editor.update(cx, |editor, cx| {
                        let _ = editor.set_selection(
                            BlockSelection::Text {
                                anchor: BlockPosition::new(block, range_cl.start),
                                head: BlockPosition::new(block, range_cl.end),
                            },
                            cx,
                        );
                    });
                    pane.apply_highlight_color(&cname, cx);
                    pane.visual_editor.update(cx, |editor, cx| {
                        let _ = editor.set_selection(
                            BlockSelection::Text {
                                anchor: BlockPosition::new(block, range_cl.start),
                                head: BlockPosition::new(block, range_cl.start),
                            },
                            cx,
                        );
                    });
                }))
        });

        let quote_for_canvas = quote.clone();
        let range_for_note = range.clone();
        let card = crate::ui::popover_card("md-highlight-popover")
            .w(px(popover_w))
            .p(SPACING.inset)
            .flex()
            .flex_col()
            .gap(SPACING.inline)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .children(swatches),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .child(
                                crate::ui::control_sized(
                                    "md-hl-canvas",
                                    IconName::LayoutGrid,
                                    24.,
                                    13.5,
                                )
                                .tooltip(|window, cx| {
                                    crate::ui::tooltip("发送到画布（支持直接拖入画布）", window, cx)
                                })
                                .on_drag(
                                    crate::canvas::CanvasExcerptDrag {
                                        source_full_path: self.path.clone(),
                                        anchor: crate::canvas::KnowledgeAnchor::MarkdownQuote {
                                            path: self.path.to_string_lossy().into_owned(),
                                            quote: quote_for_canvas.clone(),
                                            occurrence,
                                            heading_path: Vec::new(),
                                            line_hint: None,
                                        },
                                        preview: quote_for_canvas.clone(),
                                    },
                                    |drag, _, _, cx| {
                                        cx.new(|_| crate::canvas::CanvasExcerptDragView::new(drag))
                                    },
                                )
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    let (heading_path, line_hint) = pane.active_heading_context();
                                    pane.active_highlight_span = None;
                                    cx.emit(MarkdownEvent::SendToCanvas {
                                        quote: quote_for_canvas.clone(),
                                        occurrence,
                                        heading_path,
                                        line_hint,
                                    });
                                    cx.notify();
                                })),
                            )
                            .child(
                                crate::ui::control_sized_with_hover(
                                    "md-hl-clear",
                                    IconName::Trash,
                                    24.,
                                    13.5,
                                    move |s| {
                                        s.bg(palette.danger_surface())
                                            .text_color(gpui_kit::rgb(palette.danger))
                                    },
                                )
                                .tooltip(|window, cx| {
                                    crate::ui::tooltip(
                                        crate::i18n::media::PDF_CLEAR_HIGHLIGHT.get(),
                                        window,
                                        cx,
                                    )
                                })
                                .on_click(cx.listener(|pane, _, _, cx| {
                                    pane.active_highlight_span = None;
                                    pane.clear_highlight(cx);
                                })),
                            )
                            .child(
                                crate::ui::control_sized("md-hl-close", IconName::Close, 24., 13.5)
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.active_highlight_span = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(px(quote_font_size))
                    .text_color(gpui_kit::rgb(palette.muted))
                    .truncate()
                    .child(format!("“{quote}”")),
            )
            .child(
                div()
                    .pt(SPACING.stack_tight)
                    .border_t_1()
                    .border_color(palette.divider())
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        crate::ui::button("md-hl-add-note", "")
                            .gap(SPACING.inline_tight)
                            .text_size(px(12.))
                            .min_h(px(26.))
                            .px(SPACING.inset_compact)
                            .py(SPACING.inline_tight)
                            .child(crate::ui::icon(IconName::MessageSquarePlus).size(px(13.)))
                            .child(crate::i18n::media::PDF_ADD_NOTE.get())
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.active_highlight_span = None;
                                pane.visual_editor.update(cx, |editor, cx| {
                                    let _ = editor.set_selection(
                                        BlockSelection::Text {
                                            anchor: BlockPosition::new(block, range_for_note.start),
                                            head: BlockPosition::new(block, range_for_note.end),
                                        },
                                        cx,
                                    );
                                });
                                pane.create_or_focus_annotation(window, cx);
                            })),
                    ),
            );

        Some(
            deferred(
                div()
                    .absolute()
                    .left(rel_x)
                    .top(rel_y)
                    .child(crate::ui::popover_enter(
                        card,
                        "md-hl-pop",
                        crate::ui::PopoverDirection::Down,
                    )),
            )
            .into_any_element(),
        )
    }
}

fn match_heading_index(headings: &[OutlineHeading], anchor: &str) -> Option<usize> {
    let decoded = crate::files::percent_decode(anchor);
    let target = decoded.trim();
    if target.is_empty() {
        return None;
    }
    if let Some(index) = headings
        .iter()
        .position(|heading| heading.title.trim().eq_ignore_ascii_case(target))
    {
        return Some(index);
    }
    let target_slug = heading_slug(target);
    if !target_slug.is_empty()
        && let Some(index) = headings
            .iter()
            .position(|heading| heading_slug(&heading.title) == target_slug)
    {
        return Some(index);
    }
    let collapsed = collapse_hyphens(&target_slug);
    if !collapsed.is_empty() {
        return headings
            .iter()
            .position(|heading| collapse_hyphens(&heading_slug(&heading.title)) == collapsed);
    }
    None
}

fn heading_slug(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .filter_map(|ch| {
            if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                Some(ch)
            } else if ch.is_whitespace() {
                Some('-')
            } else {
                None
            }
        })
        .collect()
}

fn collapse_hyphens(slug: &str) -> String {
    let mut out = String::with_capacity(slug.len());
    let mut prev_hyphen = true;
    for ch in slug.chars() {
        if ch == '-' {
            if !prev_hyphen {
                out.push('-');
                prev_hyphen = true;
            }
        } else {
            out.push(ch);
            prev_hyphen = false;
        }
    }
    if out.ends_with('-') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{OutlineHeading, match_heading_index};

    #[test]
    fn html_table_cell_edit_round_trips_markup_and_undo() {
        use super::{BlockEditorModel, BlockPosition, BlockSelection, MarkdownExtensions};
        use markdown_editor::{BlockKind, EditOrigin};

        let original = concat!(
            "<div class=\"wide\"><table data-kind=\"sample\"><thead><tr><th>Title</th></tr></thead>",
            "<tbody id=\"body\"><tr><td align=\"right\">**alpha** <span title=\"keep\">tag</span> beta</td></tr></tbody>",
            "<tfoot><tr><td>End</td></tr></tfoot></table></div>"
        );
        let mut editor = BlockEditorModel::from_markdown(original, MarkdownExtensions::default()).unwrap();
        assert_eq!(editor.source(), original);
        let cell = editor.document().leaves()
            .filter(|leaf| leaf.kind() == BlockKind::TableCell).nth(1).unwrap().id();
        editor.set_selection(BlockSelection::caret(BlockPosition::new(cell, 0))).unwrap();
        editor.insert_text("新增 ", EditOrigin::Typing).unwrap();

        let saved = editor.source();
        assert!(saved.contains(r#"<td align="right">新增 **alpha** <span title="keep">tag</span> beta</td>"#), "{saved}");
        assert!(saved.contains(r#"<div class="wide"><table data-kind="sample">"#), "{saved}");
        assert!(saved.contains(r#"<tbody id="body">"#), "{saved}");
        assert!(saved.contains("<tfoot><tr><td>End</td></tr></tfoot>"), "{saved}");
        let reopened = BlockEditorModel::from_markdown(&saved, MarkdownExtensions::default()).unwrap();
        assert_eq!(reopened.source(), saved);
        assert!(editor.undo());
        assert_eq!(editor.source(), original);
    }

    #[test]
    fn input_keeps_reference_links_and_footnotes_in_the_edited_paragraph() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "正文 [^note] 和 [安装][ref]，__强调__ [1]\r\n\r\n[^note]: 脚注\r\n\r\n[ref]: https://example.org '说明'";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().next().unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, "正文 1 和 安装，".len()))).unwrap();
        model.insert_text("新", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), raw.replace("，", "，新"));
        assert!(model.undo());
        assert_eq!(model.source(), raw);
    }

    #[test]
    fn shortening_a_collapsed_reference_keeps_its_original_key_on_reopen() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection};
        let raw = "见 [安装说明][]。\n\n[安装说明]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().next().unwrap().id();
        let pos = "见 安装".len();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, pos))).unwrap();
        model.delete(false).unwrap();
        assert_eq!(model.source(), "见 [安说明][安装说明]。\n\n[安装说明]: https://example.org");
        let mut reopened = BlockEditorModel::from_markdown(&model.source(), Default::default()).unwrap();
        let id = reopened.document().leaves().next().unwrap().id();
        reopened.set_selection(BlockSelection::caret(BlockPosition::new(id, pos))).unwrap();
        assert_eq!(reopened.active_marks().link_url().map(|url| url.as_str()), Some("https://example.org"));
    }

    #[test]
    fn editing_reference_label_preserves_definition_binding() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "__说明__ [安装][ref]\n\n[ref]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().next().unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, "说明 安".len()))).unwrap();
        model.insert_text("新", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), "__说明__ [安新装][ref]\n\n[ref]: https://example.org");
    }

    #[test]
    fn editing_after_entities_and_duplicate_text_preserves_source_coordinates() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "重复 &amp; __重复__ [1]\r\n\r\n> [!Tip]- 示例\r\n> [2]\r\n";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().next().unwrap().id();
        let pos = "重复 & 重".len();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, pos))).unwrap();
        model.insert_text("新", EditOrigin::Typing).unwrap();
        model.insert_text("的", EditOrigin::Typing).unwrap();
        let saved = "重复 &amp; __重新的复__ [1]\r\n\r\n> [!Tip]- 示例\r\n> [2]\r\n";
        assert_eq!(model.source(), saved);
        assert_eq!(model.source_snapshot().nonspace_chars(), crate::files::nonspace_char_count(saved));
        assert!(model.undo());
        assert_eq!(model.source(), raw);
        assert_eq!(model.source_snapshot().nonspace_chars(), crate::files::nonspace_char_count(raw));
        assert!(model.redo());
        assert_eq!(model.source(), saved);
    }

    #[test]
    fn editing_after_math_keeps_callout_and_surrounding_syntax() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "\\[x^2\\]\n\n> [!Tip]- 标题\n> 原文 [1] 和 __强调__\n\n[abc]";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().find(|b| b.text() == Some("原文 [1] 和 强调")).unwrap().id();
        model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(id, 0),
            head: BlockPosition::new(id, "原".len()),
        }).unwrap();
        model.insert_text("新", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), raw.replace("原文", "新文"));
    }

    #[test]
    fn splitting_and_moving_a_paragraph_preserves_raw_emphasis_and_crlf() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditorCommand};
        let raw = "前文__后文__ [1]\r\n\r\n末段";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().next().unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, "前文".len()))).unwrap();
        model.split_block().unwrap();
        assert_eq!(model.source(), "前文\r\n\r\n__后文__ [1]\r\n\r\n末段");
        assert!(model.run(EditorCommand::MoveBlocks { down: true }).unwrap());
        assert_eq!(model.source(), "前文\r\n\r\n末段\r\n\r\n__后文__ [1]");
        assert!(model.undo());
        assert!(model.undo());
        assert_eq!(model.source(), raw);
    }

    #[test]
    fn editing_after_an_image_keeps_the_original_destination_and_title() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "![图](<a b.png> '标题') __原文__ [1]";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let leaf = model.document().leaves().next().unwrap();
        let pos = leaf.text().unwrap().find('文').unwrap();
        model.set_selection(BlockSelection::caret(BlockPosition::new(leaf.id(), pos))).unwrap();
        model.insert_text("始", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), raw.replace("原文", "原始文"));
    }

    #[test]
    fn formatting_across_paragraphs_preserves_syntax_outside_the_selection() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditorCommand, MarkKind};
        let raw = "__保留__ A\r\n\r\nB &amp; [1]";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let first = model.document().leaves().next().unwrap().id();
        let last = model.document().leaves().last().unwrap().id();
        model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(first, "保留 ".len()),
            head: BlockPosition::new(last, 1),
        }).unwrap();
        assert!(model.run(EditorCommand::ToggleMark(MarkKind::Italic)).unwrap());
        assert_eq!(model.source(), "__保留__ *A*\r\n\r\n*B* &amp; [1]");
    }

    #[test]
    fn deletion_across_styles_keeps_balanced_markers_and_literal_brackets() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection};
        let raw = "[1] abc **def** 及 __保留__";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().next().unwrap().id();
        model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(id, "[1] ab".len()),
            head: BlockPosition::new(id, "[1] abc de".len()),
        }).unwrap();
        model.delete(false).unwrap();
        assert_eq!(model.source(), "[1] ab**f** 及 __保留__");
        assert!(model.undo());
        assert_eq!(model.source(), raw);
    }

    #[test]
    fn html_cell_input_preserves_other_tags_and_attribute_spelling() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "<table class='original'><tr><td title='a > b'>左</td><td data-x='1'>右</td></tr></table>";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().last().unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, 0))).unwrap();
        model.insert_text("新", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), raw.replace("右", "新右"));
    }

    #[test]
    fn editing_a_cell_preserves_neighboring_whitespace_and_alignment() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "| 左侧 | 右侧 |\n| :---- | -----: |\n| [1]  |   123  |";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().last().unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, 1))).unwrap();
        model.insert_text("0", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), raw.replace("123", "1023"));
    }

    #[test]
    fn list_structure_and_subsequent_typing_keep_original_inline_syntax() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin, EditorCommand};
        let raw = "* __第一项__ [安装][ref]\n* 第二项\n* 第三项\n\n[ref]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().nth(1).unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, "第二项".len()))).unwrap();
        model.run(EditorCommand::Indent).unwrap();
        assert_eq!(model.source(), raw.replace("* 第二", "  * 第二"));
        model.run(EditorCommand::Outdent).unwrap();
        assert_eq!(model.source(), raw);
        model.run(EditorCommand::MoveBlocks { down: true }).unwrap();
        assert_eq!(model.source(), raw.replace("第二项\n* 第三项", "第三项\n* 第二项"));
        model.split_block().unwrap();
        assert_eq!(model.source(), raw.replace("第二项\n* 第三项", "第三项\n* 第二项\n* "));
        model.insert_text("新", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), raw.replace("第二项\n* 第三项", "第三项\n* 第二项\n* 新"));
    }

    #[test]
    fn splitting_formatted_text_keeps_both_halves_linked_after_reopening() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection};
        let raw = "* __示例__\n* [安装说明][]\n\n[安装说明]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let first = model.document().leaves().next().unwrap().id();
        let second = model.document().leaves().nth(1).unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(first, "示".len()))).unwrap();
        model.split_block().unwrap();
        model.set_selection(BlockSelection::caret(BlockPosition::new(second, "安装".len()))).unwrap();
        model.split_block().unwrap();
        assert_eq!(model.source(), "* __示__\n* __例__\n* [安装][安装说明]\n* [说明][安装说明]\n\n[安装说明]: https://example.org");
        let mut reopened = BlockEditorModel::from_markdown(&model.source(), Default::default()).unwrap();
        let mut leaves = reopened.document().leaves();
        let first = leaves.next().unwrap().id();
        let second = leaves.next().unwrap().id();
        let left = leaves.next().unwrap().id();
        let right = leaves.next().unwrap().id();
        drop(leaves);
        reopened.set_selection(BlockSelection::caret(BlockPosition::new(first, "示".len()))).unwrap();
        assert!(reopened.active_marks().has(markdown_editor::MarkKind::Bold));
        reopened.set_selection(BlockSelection::caret(BlockPosition::new(second, "例".len()))).unwrap();
        assert!(reopened.active_marks().has(markdown_editor::MarkKind::Bold));
        reopened.set_selection(BlockSelection::caret(BlockPosition::new(left, "安".len()))).unwrap();
        assert_eq!(reopened.active_marks().link_url().map(|url| url.as_str()), Some("https://example.org"));
        reopened.set_selection(BlockSelection::caret(BlockPosition::new(right, "说".len()))).unwrap();
        assert_eq!(reopened.active_marks().link_url().map(|url| url.as_str()), Some("https://example.org"));
    }

    #[test]
    fn joining_paragraphs_and_wrapping_a_quote_keep_reference_syntax() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditorCommand};
        let raw = "前文\n\n__强调__ [链接][ref]\n\n[ref]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().nth(1).unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, 0))).unwrap();
        model.delete(false).unwrap();
        let joined = "前文**强调** [链接][ref]\n\n[ref]: https://example.org";
        assert_eq!(model.source(), joined);
        model.run(EditorCommand::ToggleBlockquote).unwrap();
        assert_eq!(model.source(), format!("> {joined}"));
        model.run(EditorCommand::ToggleBlockquote).unwrap();
        assert_eq!(model.source(), joined);
        let mut reopened = BlockEditorModel::from_markdown(&model.source(), Default::default()).unwrap();
        let id = reopened.document().leaves().next().unwrap().id();
        reopened.set_selection(BlockSelection::caret(BlockPosition::new(id, "前文强".len()))).unwrap();
        assert!(reopened.active_marks().has(markdown_editor::MarkKind::Bold));
    }

    #[test]
    fn dragging_a_task_between_lists_and_continuing_it_preserves_both_bodies() {
        use markdown_editor::{BlockDropTarget, BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "* 保留\n* [X] __任务__ [安装][ref]\n\n分隔\n\n- __目标__\n\n[ref]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let leaf = model.document().leaves().nth(1).unwrap();
        let id = leaf.id();
        let item = leaf.parent().unwrap().id();
        let list = model.document().root().children().nth(2).unwrap().id();
        model.move_list_item_to(item, BlockDropTarget::ListGap { list, index: 1 }).unwrap();
        let moved = "* 保留\n\n分隔\n\n- __目标__\n- [X] __任务__ [安装][ref]\n\n[ref]: https://example.org";
        assert_eq!(model.source(), moved);
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, "任务 安装".len()))).unwrap();
        model.split_block().unwrap();
        model.insert_text("继续", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), moved.replace("\n\n[ref]:", "\n- [ ] 继续\n\n[ref]:"));
    }

    #[test]
    fn nested_task_check_and_backspace_lift_preserve_sibling_references() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditorCommand};
        let raw = "* __前文__\r\n  * [ ] [安装][ref]\r\n* 后文\r\n\r\n[ref]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().nth(1).unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, 0))).unwrap();
        model.run(EditorCommand::SetTaskChecked(true)).unwrap();
        assert_eq!(model.source(), raw.replace("[ ]", "[x]"));
        model.delete(false).unwrap();
        assert_eq!(model.source(), raw.replace("  * [ ]", "* [x]"));
        model.delete(false).unwrap();
        assert_eq!(model.source(), "* __前文__\r\n\r\n[安装][ref]\r\n\r\n* 后文\r\n\r\n[ref]: https://example.org");
    }

    #[test]
    fn alert_enter_keeps_fold_header_and_body_spelling() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "> [!Tip]- 标题\n> __强调__ [1] 正文";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().nth(1).unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, "强调 [1] 正文".len()))).unwrap();
        model.split_block().unwrap();
        assert_eq!(model.source(), format!("{raw}\n>\n>"));
        model.insert_text("后续", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), format!("{raw}\n>\n> 后续"));
    }

    #[test]
    fn checking_a_task_retains_the_original_list_and_neighbors() {
        use markdown_editor::{BlockEditorModel, EditorCommand};
        let raw = "* [ ] 原文 [1]\n* __保留__";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        assert!(model.run(EditorCommand::SetTaskChecked(true)).unwrap());
        assert_eq!(model.source(), "* [x] 原文 [1]\n* __保留__");
    }

    #[test]
    fn scripts_round_trip_through_the_editor_model() {
        use super::{BlockEditorModel, MarkdownExtensions};
        use gpui_kit::base::text::editor_host::{BlockNode, TextScript, parse_markdown};
        use std::sync::Arc;

        let source = "mc<sup>2</sup> and H<sub>2</sub>O";
        let editor = BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap();
        assert_eq!(editor.source(), source);

        let nodes = parse_markdown(source, Arc::new(MarkdownExtensions::default())).unwrap();
        let BlockNode::Paragraph(paragraph) = &nodes[0] else {
            panic!("expected one paragraph");
        };
        let scripts = paragraph
            .children()
            .iter()
            .flat_map(|node| node.mark_runs())
            .filter_map(|(_, mark)| mark.script)
            .collect::<Vec<_>>();
        assert_eq!(scripts, [TextScript::Super, TextScript::Sub]);
    }

    #[test]
    fn footnotes_project_numbers_bodies_and_distinct_return_targets() {
        use super::{BlockEditorModel, MarkdownExtensions};
        use markdown_editor::BlockSelection;

        let source = "正文 [^long] 后有 [^short]，再次引用 [^long]。\n\n[^short]: short\n\n[^long]: first\n\n    second";
        let editor = BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap();
        assert_eq!(editor.source(), source);

        let body = editor.document().leaves().next().unwrap();
        assert_eq!(body.text(), Some("正文 1 后有 2，再次引用 1。"));

        let long_definition = editor.footnote_selection("long", None).unwrap();
        let BlockSelection::Text { anchor, .. } = long_definition else {
            panic!("expected a text caret");
        };
        assert_eq!(editor.document().block(anchor.block).unwrap().text(), Some("first"));

        let first_return = editor.footnote_selection("long", Some(0)).unwrap();
        let second_return = editor.footnote_selection("long", Some(1)).unwrap();
        let BlockSelection::Text { anchor: first, .. } = first_return else {
            panic!("expected a text caret");
        };
        let BlockSelection::Text { anchor: second, .. } = second_return else {
            panic!("expected a text caret");
        };
        assert_eq!(first.block, body.id());
        assert_eq!(second.block, body.id());
        assert_ne!(first.offset, second.offset);
    }

    #[test]
    fn editing_a_footnote_body_only_rewrites_that_definition() {
        use super::{BlockEditorModel, BlockPosition, BlockSelection, MarkdownExtensions};
        use markdown_editor::EditOrigin;

        let source = "正文 [^n]\n\n[^n]: first\n\n    second";
        let mut editor = BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap();
        let body = editor
            .document()
            .leaves()
            .find(|leaf| leaf.text() == Some("first"))
            .unwrap()
            .id();
        editor
            .set_selection(BlockSelection::caret(BlockPosition::new(body, 0)))
            .unwrap();
        editor.insert_text("edited ", EditOrigin::Typing).unwrap();

        assert_eq!(
            editor.source(),
            "正文 [^n]\n\n[^n]: edited first\n\n    second"
        );
        assert!(editor.undo());
        assert_eq!(editor.source(), source);
        assert!(editor.redo());
        assert_eq!(
            editor.source(),
            "正文 [^n]\n\n[^n]: edited first\n\n    second"
        );
    }

    #[test]
    fn renaming_a_footnote_leaves_code_and_original_line_endings_intact() {
        let source = "正文 [^old] 与 `[^old]`\r\n\r\n[^old]: __文字__\r\n\r\n~~~\r\n[^old]\r\n~~~\r\n";
        let mut model = markdown_editor::BlockEditorModel::from_markdown(source, Default::default()).unwrap();
        assert!(model.edit_footnote("old", "n", "__文字__").unwrap());
        assert_eq!(model.source(), "正文 [^n] 与 `[^old]`\r\n\r\n[^n]: __文字__\r\n\r\n~~~\r\n[^old]\r\n~~~\r\n");
        assert_eq!(model.footnote_body_markdown("n").as_deref(), Some("__文字__"));
        assert!(model.undo());
        assert_eq!(model.source(), source);
    }

    #[test]
    fn editing_a_footnote_identifier_updates_all_references_and_keeps_multiline_body() {
        let source = "正文 [^old]，再次引用 [^old]。\n\n[^old]: 第一段\n\n    第二段";
        let mut model = markdown_editor::BlockEditorModel::from_markdown(source, Default::default()).unwrap();
        model.edit_footnote("old", "new title", "新的第一段\n\n新的第二段").unwrap();

        assert_eq!(
            model.source(),
            "正文 [^new title]，再次引用 [^new title]。\n\n[^new title]: 新的第一段\n    \n    新的第二段"
        );
        assert!(model.undo());
        assert_eq!(model.source(), source);
    }

    #[test]
    fn html_table_removing_first_row_keeps_the_surviving_merged_cell() {
        use super::{BlockEditorModel, BlockPosition, BlockSelection, EditorCommand, MarkdownExtensions};
        use markdown_editor::TableEdit;

        let original = concat!(
            "<table><tbody id=\"body\"><tr><th rowspan=\"2\" data-key=\"total\">合计</th><td>Delete me</td></tr>",
            "<tr id=\"survives\"><td>Remain</td></tr></tbody></table>"
        );
        let mut editor = BlockEditorModel::from_markdown(original, MarkdownExtensions::default()).unwrap();
        let total = editor.document().leaves().next().unwrap().id();
        editor.set_selection(BlockSelection::caret(BlockPosition::new(total, 0))).unwrap();
        assert!(editor.run(EditorCommand::EditTable(TableEdit::RemoveRow)).unwrap());

        let saved = editor.source();
        assert_eq!(saved, r#"<table><tbody id="body"><tr id="survives"><th data-key="total">合计</th><td>Remain</td></tr></tbody></table>"#);
        assert_eq!(editor.document().leaves().next().unwrap().id(), total);
        assert!(editor.undo());
        assert_eq!(editor.source(), original);
        assert!(editor.redo());
        assert_eq!(editor.source(), saved);
    }

    #[test]
    fn html_table_inserting_a_column_extends_cells_that_cross_it() {
        use super::{BlockEditorModel, BlockPosition, BlockSelection, EditorCommand, MarkdownExtensions};
        use markdown_editor::TableEdit;

        let original = "<table><tr><th colspan=\"2\">Heading</th></tr><tr><td>Left</td><td>Right</td></tr></table>";
        let mut editor = BlockEditorModel::from_markdown(original, MarkdownExtensions::default()).unwrap();
        let left = editor.document().leaves().nth(1).unwrap().id();
        editor.set_selection(BlockSelection::caret(BlockPosition::new(left, 0))).unwrap();
        assert!(editor.run(EditorCommand::EditTable(TableEdit::AddColumnRight)).unwrap());

        let saved = editor.source();
        assert_eq!(saved, r#"<table><tr><th colspan="3">Heading</th></tr><tr><td>Left</td><td></td><td>Right</td></tr></table>"#);
        assert!(editor.undo());
        assert_eq!(editor.source(), original);
    }

    #[test]
    fn heading_anchor_matches_exact_slug_and_percent_encoded() {
        let headings = vec![
            OutlineHeading {
                range: 0..10,
                line: 0,
                level: 1,
                title: "1. 背景介绍".to_owned(),
                display_title: "1. 背景介绍".to_owned(),
            },
            OutlineHeading {
                range: 12..30,
                line: 2,
                level: 2,
                title: "Quick Start Guide".to_owned(),
                display_title: "Quick Start Guide".to_owned(),
            },
        ];
        assert_eq!(match_heading_index(&headings, "1.%20背景介绍"), Some(0));
        assert_eq!(match_heading_index(&headings, "1-背景介绍"), Some(0));
        assert_eq!(match_heading_index(&headings, "quick-start-guide"), Some(1));
        assert_eq!(match_heading_index(&headings, "Quick Start Guide"), Some(1));
        assert_eq!(match_heading_index(&headings, "missing"), None);
    }

    #[test]
    fn reopens_a_saved_resized_image_as_editable_content() {
        use super::{BlockEditorModel, MarkdownExtensions};
        use markdown_editor::BlockKind;

        let saved = r#"# 递推式

<img src="images/复杂度表达式/图.png" alt="Image" width="802px" height="486.52518px" />

下一段"#;
        let model = BlockEditorModel::from_markdown(saved, MarkdownExtensions::default()).unwrap();
        let document = model.document();
        let mut leaves = document.leaves();
        leaves.next().unwrap();
        let image = leaves.next().unwrap();
        assert_eq!(image.kind(), BlockKind::Paragraph);
        assert_eq!(image.text(), Some("\u{FFFC}"));
        assert_eq!(leaves.next().unwrap().text(), Some("下一段"));
        assert_eq!(model.source(), saved);
    }

    #[test]
    fn text_color_round_trips_and_toggles_in_editor_model() {
        use super::{
            BlockEditorModel, BlockPosition, BlockSelection, EditorCommand, MarkChange, MarkKind,
            MarkdownExtensions, hsla_to_hex,
        };
        let src = r##"a <span style="color: #dc2626">red</span> b"##;
        let model = BlockEditorModel::from_markdown(src, MarkdownExtensions::default()).unwrap();
        assert_eq!(model.source(), src);

        let named = BlockEditorModel::from_markdown(
            r##"<span style="color: red">x</span>"##,
            MarkdownExtensions::default(),
        )
        .unwrap();
        assert_eq!(named.source(), r##"<span style="color: red">x</span>"##);

        let mut editable =
            BlockEditorModel::from_markdown("hello world", MarkdownExtensions::default()).unwrap();
        let leaf = editable.document().leaves().next().unwrap().id();
        editable
            .set_selection(BlockSelection::Text {
                anchor: BlockPosition::new(leaf, 0),
                head: BlockPosition::new(leaf, 5),
            })
            .unwrap();
        let blue: gpui_kit::Hsla = gpui_kit::rgb(0x2563eb).into();
        editable
            .run(EditorCommand::ApplyMark(MarkChange::new().with_color(blue)))
            .unwrap();
        assert_eq!(
            editable.source(),
            r##"<span style="color: #2563eb">hello</span> world"##
        );
        assert_eq!(editable.active_marks().color().map(hsla_to_hex).as_deref(), Some("#2563eb"));

        editable
            .run(EditorCommand::ApplyMark(MarkChange::new().clear(MarkKind::Color)))
            .unwrap();
        assert_eq!(editable.source(), "hello world");
        assert!(!editable.active_marks().has(MarkKind::Color));
    }

    #[test]
    fn table_block_handle_clears_first_row_and_row_grip() {
        use gpui_kit::px;
        // Wide gutter: full handle sits strictly left of the row-grip hitbox [anchor - 12, anchor - 2].
        let (x, y, badge) = super::left_block_handle_layout(px(80.), px(100.), true, false);
        assert!(badge);
        assert_eq!(y, px(101.));
        assert!(x + px(42.) <= px(80.) - px(14.));

        // Medium gutter: compact grip-only handle still clears row-grip hitbox.
        let (x, y, badge) = super::left_block_handle_layout(px(44.), px(100.), true, false);
        assert!(!badge);
        assert_eq!(y, px(101.));
        assert!(x + px(24.) <= px(44.) - px(14.));

        // Narrow gutter (standard 24px padding): handle moves above the table top-left corner
        // so it never overlaps the row grip or the first row cells.
        let (x, y, badge) = super::left_block_handle_layout(px(24.), px(100.), true, false);
        assert!(badge);
        assert_eq!(x, px(22.));
        assert!(y + px(24.) <= px(100.));
    }
}

/// Place the left block gutter handle without overlapping table row-grip hitboxes or the first row.
fn left_block_handle_layout(
    anchor_left: Pixels,
    block_top: Pixels,
    is_table: bool,
    is_inner_col: bool,
) -> (Pixels, Pixels, bool) {
    let right_clearance = if is_table { px(14.) } else { px(4.) };
    let safe_right = anchor_left - right_clearance;
    let inline_top = block_top + px(1.);
    if !is_inner_col && safe_right >= px(46.) {
        (safe_right - px(42.), inline_top, true)
    } else if safe_right >= px(28.) {
        (safe_right - px(24.), inline_top, false)
    } else if is_table {
        (
            (anchor_left - px(2.)).max(px(4.)),
            (block_top - px(24.)).max(px(2.)),
            !is_inner_col,
        )
    } else {
        (px(4.), inline_top, false)
    }
}

