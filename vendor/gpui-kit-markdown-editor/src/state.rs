//! `BlockEditorState`: the entity around [`BlockEditorModel`] (design §6).

use super::input_rule::RuleKind;
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{borrow::Cow, cell::RefCell, collections::HashMap, ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, AppContext, Bounds, ClipboardItem, Context, Entity, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, Hsla, KeyBinding, Pixels, Point, SharedString, Subscription, UTF16Selection,
    Window, actions, point, px, size,
};

use super::{
    code_preview::Registration,
    command::{
        BlockDropTarget, BlockTurnTarget, CommandError, EditorCommand, block_turn_target_in_doc,
    },
    editor::BlockEditorModel,
    footnote::{BACKREF_URL_PREFIX, REFERENCE_URL_PREFIX},
    frame::FrameLayout,
    id::BlockId,
    inline::{ATOM_LEN, InlineAtom, InlineText},
    kind::{BlockKind, BlockKindData},
    marks::MarkKind,
    position::BlockPosition,
    projection::{ProjectionCache, Snapshot},
    selection::{BlockSelection, ResolvedSelection},
    style::BlockEditorStyle,
    transaction::EditOrigin,
};
use crate::support::BlinkCursor;
use gpui_kit::base::text::{
    MarkdownExtensions,
    editor_host::{CodeBlock, ImageNode, RenderContext, TextMark},
};

pub(crate) const CONTEXT: &str = "BlockEditor";
/// Side of the whole-table corner handle, in px.
#[cfg(test)]
pub(crate) const TABLE_HANDLE_SIZE: f32 = 14.;
/// How far the handle sits up and left of the table frame's corner; the
/// rest overlaps the corner cell's padding, which has no text.
#[cfg(test)]
pub(crate) const TABLE_HANDLE_OUTSET: f32 = 8.;

actions!(
    block_editor,
    [
        Backspace,
        Delete,
        Enter,
        StructuralEnter,
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        MoveHome,
        MoveEnd,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectHome,
        SelectEnd,
        MoveDocStart,
        MoveDocEnd,
        SelectDocStart,
        SelectDocEnd,
        SelectAll,
        MoveWordLeft,
        MoveWordRight,
        SelectWordLeft,
        SelectWordRight,
        Undo,
        Redo,
        ToggleBold,
        ToggleItalic,
        ToggleUnderline,
        ToggleStrikethrough,
        ToggleHighlight,
        EditLink,
        EditImageCaption,
        SoftBreak,
        ExitBlock,
        ToggleCode,
        NormalText,
        TableInsertColumnLeft,
        TableInsertColumnRight,
        TableInsertRowAbove,
        TableInsertRowBelow,
        TableDeleteLine,
        CloseTableMenu,
        Indent,
        Outdent,
        Copy,
        Cut,
        Paste,
        PastePlain,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteToLineStart,
        DeleteToLineEnd,
        MoveParagraphStart,
        MoveParagraphEnd,
        SelectParagraphStart,
        SelectParagraphEnd,
        ToggleToolbar,
        ExitCodeBlockSource,
        ExpandSelection,
        ShrinkSelection,
    ]
);

pub(crate) fn init(cx: &mut App) {
    let ctx = Some(CONTEXT);
    // Keep native Cmd/Option vs Ctrl bindings static for both Kit versions.
    macro_rules! platform_key {
        ($mac_modifier:literal, $key:literal) => {
            if cfg!(target_os = "macos") {
                concat!($mac_modifier, "-", $key)
            } else {
                concat!("ctrl-", $key)
            }
        };
    }
    cx.bind_keys(vec![
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("enter", Enter, ctx),
        KeyBinding::new("left", MoveLeft, ctx),
        KeyBinding::new("right", MoveRight, ctx),
        KeyBinding::new("up", MoveUp, ctx),
        KeyBinding::new("down", MoveDown, ctx),
        KeyBinding::new("home", MoveHome, ctx),
        KeyBinding::new("end", MoveEnd, ctx),
        KeyBinding::new(platform_key!("alt", "left"), MoveWordLeft, ctx),
        KeyBinding::new(platform_key!("alt", "right"), MoveWordRight, ctx),
        KeyBinding::new(platform_key!("alt", "shift-left"), SelectWordLeft, ctx),
        KeyBinding::new(platform_key!("alt", "shift-right"), SelectWordRight, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new("shift-up", SelectUp, ctx),
        KeyBinding::new("shift-down", SelectDown, ctx),
        KeyBinding::new("shift-home", SelectHome, ctx),
        KeyBinding::new("shift-end", SelectEnd, ctx),
        KeyBinding::new(platform_key!("cmd", "home"), MoveDocStart, ctx),
        KeyBinding::new(platform_key!("cmd", "end"), MoveDocEnd, ctx),
        KeyBinding::new(platform_key!("cmd", "shift-home"), SelectDocStart, ctx),
        KeyBinding::new(platform_key!("cmd", "shift-end"), SelectDocEnd, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-up", MoveDocStart, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-down", MoveDocEnd, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-up", SelectDocStart, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-down", SelectDocEnd, ctx),
        // D21: word deletes (Option on macOS, Ctrl elsewhere).
        KeyBinding::new(platform_key!("alt", "backspace"), DeleteWordLeft, ctx),
        KeyBinding::new(platform_key!("alt", "delete"), DeleteWordRight, ctx),
        // D21: macOS line keys and the emacs bindings of Cocoa text fields.
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-backspace", DeleteToLineStart, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-delete", DeleteToLineEnd, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-k", DeleteToLineEnd, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-a", MoveHome, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-e", MoveEnd, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-shift-a", SelectHome, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-shift-e", SelectEnd, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-d", Delete, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-h", Backspace, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-left", MoveHome, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-right", MoveEnd, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-left", SelectHome, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-right", SelectEnd, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("alt-up", MoveParagraphStart, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("alt-down", MoveParagraphEnd, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("alt-shift-up", SelectParagraphStart, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("alt-shift-down", SelectParagraphEnd, ctx),
        // Elsewhere paragraph motion is Ctrl+Up/Down (Ctrl+Alt+arrows stay
        // the table keys, Ctrl+Home/End the document edges).
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-up", MoveParagraphStart, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-down", MoveParagraphEnd, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-shift-up", SelectParagraphStart, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-shift-down", SelectParagraphEnd, ctx),
        KeyBinding::new("tab", Indent, ctx),
        KeyBinding::new("shift-tab", Outdent, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("alt-shift-up", ExpandSelection, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("alt-shift-down", ShrinkSelection, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("alt-shift-right", ExpandSelection, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("alt-shift-left", ShrinkSelection, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-shift-right", ExpandSelection, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-shift-left", ShrinkSelection, ctx),
        KeyBinding::new(platform_key!("cmd", "a"), SelectAll, ctx),
        KeyBinding::new(platform_key!("cmd", "z"), Undo, ctx),
        KeyBinding::new(platform_key!("cmd", "shift-z"), Redo, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-y", Redo, ctx),
        KeyBinding::new(platform_key!("cmd", "b"), ToggleBold, ctx),
        KeyBinding::new(platform_key!("cmd", "i"), ToggleItalic, ctx),
        KeyBinding::new(platform_key!("cmd", "e"), ToggleCode, ctx),
        KeyBinding::new(platform_key!("cmd", "k"), EditLink, ctx),
        KeyBinding::new(platform_key!("cmd", "alt-m"), EditImageCaption, ctx),
        // "Normal text": the block (or each selected block) becomes a paragraph.
        KeyBinding::new(platform_key!("cmd", "alt-0"), NormalText, ctx),
        // Tables (D20): only act with the caret or a cell selection in a
        // table; elsewhere the keystroke propagates.
        KeyBinding::new(platform_key!("cmd", "alt-left"), TableInsertColumnLeft, ctx),
        KeyBinding::new(
            platform_key!("cmd", "alt-right"),
            TableInsertColumnRight,
            ctx,
        ),
        KeyBinding::new(platform_key!("cmd", "alt-up"), TableInsertRowAbove, ctx),
        KeyBinding::new(platform_key!("cmd", "alt-down"), TableInsertRowBelow, ctx),
        KeyBinding::new(platform_key!("cmd", "alt-backspace"), TableDeleteLine, ctx),
        KeyBinding::new("escape", CloseTableMenu, Some("BlockEditor && table_menu")),
        KeyBinding::new("escape", ExitCodeBlockSource, ctx),
        KeyBinding::new(platform_key!("cmd", "enter"), ExitBlock, ctx),
        KeyBinding::new(platform_key!("cmd", "c"), Copy, ctx),
        KeyBinding::new(platform_key!("cmd", "x"), Cut, ctx),
        KeyBinding::new(platform_key!("cmd", "v"), Paste, ctx),
        KeyBinding::new(platform_key!("cmd", "shift-v"), PastePlain, ctx),
        // Composer overrides only; standalone Newline/ModifiedEnter keep
        // Shift+Enter soft breaks and the platform secondary-Enter command.
        KeyBinding::new(
            "shift-enter",
            StructuralEnter,
            Some("BlockEditor && submit == enter"),
        ),
        KeyBinding::new(
            "ctrl-enter",
            SoftBreak,
            Some("BlockEditor && submit == enter"),
        ),
    ]);
}

/// Clipboard metadata that marks a copy as the editor's own inline Markdown
/// (D17). Paste parses tagged text as inline Markdown; untagged text keeps
/// the conservative import.
pub(crate) const COPY_TAG: &str = "gpui-kit/block-editor/inline-markdown/v1";

/// Clipboard metadata for a copy of several blocks, written as Markdown
/// (headings, lists, quotes, code, tables, tasks and marks). Paste parses it
/// back into blocks.
pub(crate) const BLOCKS_COPY_TAG: &str = "gpui-kit/block-editor/blocks-markdown/v1";

/// What the clipboard item says about where it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyKind {
    /// Text from elsewhere: the conservative import.
    External,
    /// The editor's own copy inside one block: inline Markdown (D17).
    Inline,
    /// The editor's own copy of whole or partial blocks: block Markdown.
    Blocks,
}

impl CopyKind {
    fn of(item: &ClipboardItem) -> Self {
        match item.metadata() {
            Some(m) if m == COPY_TAG => Self::Inline,
            Some(m) if m == BLOCKS_COPY_TAG => Self::Blocks,
            _ => Self::External,
        }
    }

    fn tag(self) -> Option<&'static str> {
        match self {
            Self::External => None,
            Self::Inline => Some(COPY_TAG),
            Self::Blocks => Some(BLOCKS_COPY_TAG),
        }
    }
}

/// Viewport-local metadata for an actionable left-gutter block handle
/// (either a single `ListItem` or a non-list top-level block).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlockHandleTarget {
    pub block: BlockId,
    pub turn_kind: Option<BlockTurnTarget>,
    pub kind: BlockKind,
    pub is_footnote: bool,
    /// True when this block sits inside a multi-column `Column` container.
    pub in_column: bool,
    /// Measured bounds of the owning `Column` when `in_column` is true.
    pub column_bounds: Option<Bounds<Pixels>>,
    /// Full laid-out bounds of this target's own leaves (for hover & marquee hit-testing).
    pub bounds: Bounds<Pixels>,
    /// Bounds of the first visible leaf of this target (for anchoring the left gutter handle).
    pub first_line_bounds: Bounds<Pixels>,
}

/// Events emitted by [`BlockEditorState`].
#[non_exhaustive]
#[derive(Clone, Debug)]
pub enum BlockEditorEvent {
    /// Once per committed transaction, including undo and redo.
    Changed {
        revision: u64,
        origin: EditOrigin,
    },
    SelectionChanged,
    /// An active block drag ended, including releases that leave the document unchanged.
    BlockDragEnded,
    /// Cmd/Ctrl+K: the host should show its link popover (D14) for the
    /// selection or the link at the caret, then call
    /// [`BlockEditorState::set_link`]. `url` is the current link, if any.
    EditLinkRequested {
        url: Option<SharedString>,
    },
    /// Cmd/Ctrl+click on a link. The editor never opens a browser.
    LinkClicked {
        url: SharedString,
    },
    /// The link under the mouse changed (`None` when it left a link).
    LinkHovered {
        url: Option<SharedString>,
    },
    /// Double-click on an image atom. The host decides how to preview it.
    ImageActivated {
        url: SharedString,
        alt: Option<SharedString>,
        title: Option<SharedString>,
    },
    /// Click on a Markdown table's expand/preview action button.
    TablePreviewRequested {
        markdown: SharedString,
    },
    Focus,
    Blur,
    /// Enter requested submission; emitted only outside IME composition. The
    /// owner applies completion/picker and domain-send policy, in that order.
    SubmitRequested,
    /// Semantic paste interception, shared by keyboard and native actions.
    /// The owner must resolve this request with `apply_paste`; stale requests
    /// are rejected instead of pasting into a later selection/document.
    PasteRequested {
        request: PasteRequest,
        item: ClipboardItem,
    },
}

/// Geometry and content snapshot of a link span in window coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct HoveredLinkInfo {
    pub block: BlockId,
    pub range: Range<usize>,
    pub text: SharedString,
    pub url: SharedString,
    pub bounds: Bounds<Pixels>,
}

struct HeadingBlock {
    id: BlockId,
    top: BlockId,
    list_item: Option<BlockId>,
}

/// Which Enter action requests submission. Newline is the document-editor default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SubmitPolicy {
    #[default]
    Newline,
    /// Enter submits; Shift+Enter edits structurally and Ctrl+Enter inserts
    /// a cell soft break. On macOS Cmd+Enter also submits.
    Enter,
    ModifiedEnter,
}

/// Whether paste uses editor defaults or is first offered to the host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClipboardPolicy {
    #[default]
    Editor,
    Host,
}

type InputRuleFilter = Arc<dyn Fn(super::InputRule, &str) -> bool + Send + Sync>;

/// An intercepted semantic paste tied to the editor's current document and
/// selection. Resolve once; no synthetic key events or OS clipboard access is
/// needed when delivering an explicit `ClipboardItem`.
#[derive(Clone, Debug)]
pub struct PasteRequest {
    range: super::CapturedRange,
    plain: bool,
    /// Where the item came from (the editor's own tagged copies, D17).
    copy: CopyKind,
    sequence: u64,
}

/// D22: a press on a block or list-item handle. It becomes a reorder drag
/// once the pointer moves past a small threshold; until then the press is
/// an ordinary click.
#[derive(Clone, Debug)]
pub(crate) struct BlockDrag {
    pub(crate) blocks: Vec<BlockId>,
    pub(crate) start: Point<Pixels>,
    pub(crate) current: Point<Pixels>,
    /// Human-hand smoothed pointer position driving the floating card.
    pub(crate) follower: folio_ui::PointerFollower,
    /// Pointer offset from the dragged group's top-left corner when armed.
    pub(crate) grab_offset: Point<Pixels>,
    /// Measured content width of the dragged group (fallback to editor content width).
    pub(crate) width: Pixels,
    /// When the press crossed the drag threshold (drives lift-in motion).
    pub(crate) started_at: Option<std::time::Instant>,
    pub(crate) active: bool,
}

const DEFAULT_BLOCK_GRAB_OFFSET: Point<Pixels> = point(px(12.), px(12.));
const DRAG_CARD_EDGE_OUTER_SLACK: Pixels = px(40.);
const DRAG_VIEWPORT_H_SLACK: Pixels = px(24.);

/// The content origin used by both the floating preview and its drop animation.
/// Shifts sideways and lifts smoothly so the ~90% preview clears the drop gap.
pub(crate) fn block_drag_card_origin(
    pointer: Point<Pixels>,
    grab_offset: Point<Pixels>,
    lift: f32,
) -> Point<Pixels> {
    let scale = 1.0 - (1.0 - folio_ui::VERTICAL_LIFT_SCALE) * lift.clamp(0.0, 1.0);
    pointer
        - grab_offset * scale
        + point(
            px(folio_ui::VERTICAL_LIFT_SIDE_OFFSET_PX * lift),
            px(-3. * lift),
        )
}

/// Post-release glide-in and subtle landing flash for dropped or cancelled block drags.
#[derive(Clone, Debug)]
pub(crate) struct BlockDropSettle {
    pub(crate) blocks: Vec<BlockId>,
    /// Window-coordinate origin of the dragged content on release.
    pub(crate) card_origin: Point<Pixels>,
    /// True when the blocks actually moved (triggers soft landing glow).
    pub(crate) moved: bool,
    pub(crate) started_at: std::time::Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExternalTextDropTarget {
    Inline(BlockPosition),
    BlockGap(usize),
}

/// Blank-space marquee drag that transitions into block / list-item selection.
#[derive(Clone, Debug)]
pub(crate) struct MarqueeSelection {
    pub(crate) start_window: Point<Pixels>,
    pub(crate) start_scroll: Point<Pixels>,
    pub(crate) current: Point<Pixels>,
    pub(crate) active: bool,
    pub(crate) anchor_block: Option<BlockId>,
    pub(crate) from_outer_blank: bool,
}

struct ImageCaptionEdit {
    pos: BlockPosition,
    input: Entity<gpui_kit::component::input::InputState>,
    _subscription: gpui::Subscription,
}

#[derive(Clone, Debug)]
pub(crate) struct ColumnResize {
    pub(crate) columns_id: BlockId,
    pub(crate) left_col: BlockId,
    pub(crate) right_col: BlockId,
    pub(crate) start_x: Pixels,
    pub(crate) usable_width: Pixels,
    pub(crate) initial_left: u16,
    pub(crate) initial_right: u16,
    pub(crate) preview_left: u16,
    pub(crate) preview_right: u16,
}

#[derive(Clone, Debug)]
pub(crate) struct ColumnWidthAnim {
    pub(crate) columns_id: BlockId,
    pub(crate) from: Vec<(BlockId, u16)>,
    pub(crate) to: Vec<(BlockId, u16)>,
    pub(crate) started_at: std::time::Instant,
}

pub(crate) const COLUMN_WIDTH_ANIM_MS: f32 = 160.0;
pub(crate) const COLUMN_GUTTER_PX: f32 = 24.0;
pub(crate) const MIN_COLUMN_PX: f32 = 150.0;
pub(crate) const NARROW_STACK_WIDTH_PX: f32 = 500.0;

pub(crate) fn normalize_image_caption(caption: Option<&str>) -> Option<SharedString> {
    let raw = caption?;
    let single_line: String = raw
        .chars()
        .map(|ch| if matches!(ch, '\r' | '\n') { ' ' } else { ch })
        .collect();
    let trimmed = single_line.trim();
    (!trimmed.is_empty()).then(|| SharedString::from(trimmed.to_owned()))
}

/// Compute image caption font size scaled proportionally with image width,
/// clamped between a readable floor and a ceiling below body text size.
pub fn image_caption_font_size(
    image_width: Pixels,
    content_width: Pixels,
    body_font_size: Pixels,
) -> Pixels {
    let body = f32::from(body_font_size).max(10.0);
    let ref_w = f32::from(content_width).max(1.0);
    let ratio = (f32::from(image_width) / ref_w).clamp(0.0, 1.0);
    let scaled = body * (0.62 + 0.26 * ratio);
    let min_px = 10.0_f32.min(body * 0.85);
    let max_px = (body * 0.92).max(min_px);
    px(scaled.clamp(min_px, max_px))
}

/// Live image resize drag: previews in projection without mutating the document
/// until mouse-up commits one undoable edit (or Escape cancels).
#[derive(Clone, Copy)]
struct ImageResize {
    pos: BlockPosition,
    side: f32,
    both: bool,
    start_x: Pixels,
    original_size: gpui::Size<Pixels>,
    max_width: Pixels,
    preview_size: gpui::Size<Pixels>,
}

impl ImageResize {
    fn size_at(self, at: Point<Pixels>) -> gpui::Size<Pixels> {
        let mut delta = (at.x - self.start_x) * self.side;
        if self.both {
            delta *= 2.0;
        }
        let ratio = (self.original_size.height / self.original_size.width).max(0.01);
        let min_w = px(48.).min(self.original_size.width);
        let mut width = (self.original_size.width + delta).clamp(min_w, self.max_width);
        if (self.max_width - width).abs() <= px(4.) {
            width = self.max_width;
        }
        size(width, width * ratio)
    }

    fn label(self) -> String {
        let max_w = f32::from(self.max_width).max(1.0);
        let pct = ((f32::from(self.preview_size.width) / max_w) * 100.0)
            .round()
            .clamp(1.0, 100.0) as u32;
        format!("{pct}%")
    }
}

/// IME composition in progress: the marked byte range in one leaf.
#[derive(Clone, Debug)]
struct Marked {
    block: BlockId,
    range: Range<usize>,
}

/// Optional viewport scroll glide synchronized with a fold animation
/// (e.g. collapsing a tall code block from its bottom button while its header
/// is scrolled above the viewport).
#[derive(Clone, Copy, Debug)]
pub(crate) struct FoldScrollAnchor {
    pub(crate) start_y: Pixels,
    pub(crate) target_y: Pixels,
    pub(crate) start_progress: f32,
}

/// View-only disclosure motion. Each toggle starts from the sampled height fraction.
pub(crate) struct FoldMotion {
    from: f32,
    started_at: Instant,
    duration: Duration,
    pub(crate) scroll_anchor: Option<FoldScrollAnchor>,
}

impl FoldMotion {
    pub(crate) const DURATION: Duration = Duration::from_millis(160);
    pub(crate) const SCROLL_ANCHOR_DURATION: Duration = Self::DURATION;

    /// `None` means layout should use the natural open or closed height.
    pub(crate) fn progress(&self, open: bool, now: Instant) -> Option<f32> {
        let t = now.saturating_duration_since(self.started_at).as_secs_f32()
            / self.duration.as_secs_f32();
        (t < 1.0).then(|| {
            let target = if open { 1.0 } else { 0.0 };
            self.from + (target - self.from) * gpui_kit::base::animation::ease_in_out_cubic(t)
        })
    }
}

/// The text leaf survives list reparenting and top-level unwrapping. Keep its
/// old column relative to the editor so window movement does not affect the cue.
pub(crate) struct ListIndentMotion {
    pub(crate) leaf: BlockId,
    pub(crate) from: Pixels,
    pub(crate) started_at: Instant,
}

impl ListIndentMotion {
    pub(crate) const DURATION: Duration = Duration::from_millis(170);
}

struct SearchCache {
    query: String,
    case_sensitive: bool,
    whole_word: bool,
    revision: u64,
    structure_revision: u64,
    order: Vec<BlockId>,
    matches: HashMap<BlockId, Vec<(usize, usize)>>,
}

pub struct BlockEditorState {
    /// Hidden by [`ToggleToolbar`] / [`Self::set_toolbar_hidden`].
    pub(crate) toolbar_hidden: bool,
    pub(crate) model: BlockEditorModel,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) blink_cursor: Entity<BlinkCursor>,
    pub(crate) style: BlockEditorStyle,
    inline_code_style: gpui::StyleRefinement,
    block_code_style: gpui::StyleRefinement,
    paragraph_gap: Option<gpui::Rems>,
    heading_style: Option<Arc<dyn Fn(u8) -> gpui::StyleRefinement + Send + Sync + 'static>>,
    pub(crate) callout_styles: std::collections::HashMap<SharedString, super::style::CalloutStyle>,
    pub(crate) projection: ProjectionCache,
    heading_blocks: RefCell<Option<(u64, Vec<HeadingBlock>)>>,
    pub(crate) code_previews: Vec<Registration>,
    pub(crate) frontmatter_preview: Option<super::code_preview::Renderer>,
    pub(crate) code_preview_source: Option<BlockId>,
    /// Last complete frame, written by the element after prepaint.
    pub(crate) frame: Rc<RefCell<FrameLayout>>,
    pub(crate) cull: Rc<RefCell<super::cull::CullState>>,
    pub(crate) fold_open: std::collections::HashMap<BlockId, bool>,
    pub(crate) fold_motion: std::collections::HashMap<BlockId, FoldMotion>,
    pub(crate) list_indent_motion: Option<ListIndentMotion>,
    /// Natural body heights, shared with the block surface's prepaint callback.
    pub(crate) fold_body_heights: Arc<std::sync::Mutex<std::collections::HashMap<BlockId, Pixels>>>,
    /// Collapsed floor heights for blocks that retain a visible header row (e.g. tables).
    pub(crate) fold_collapsed_heights: Arc<std::sync::Mutex<std::collections::HashMap<BlockId, Pixels>>>,
    /// Set on frames where a fold animation is actively driving the viewport scroll offset.
    pub(crate) fold_scroll_anchor_active: std::cell::Cell<bool>,
    pub(crate) content_folding: bool,
    /// The accessible value (document text), cached per revision (D8).
    pub(crate) a11y_value: RefCell<Option<(u64, SharedString)>>,
    /// Per-leaf plain text cache so `accessible_value()` only re-reads edited
    /// leaves on non-structural edits (matching nsh #3983's DocText cache).
    a11y_leaves: RefCell<Option<(u64, u64, Vec<Option<String>>)>>,
    search_cache: RefCell<Option<SearchCache>>,
    /// Scroll container to keep the caret in view (see `set_scroll_handle`).
    pub(crate) scroll_handle: Option<gpui::ScrollHandle>,
    /// Host-projected palette for the sticky horizontal scrollbar.
    pub(crate) scrollbar_theme: Option<folio_ui::ScrollbarTheme>,
    /// Unified critically-damped viewport glide (discrete wheel notches + caret/jump reveals).
    pub(crate) scroll_glide: RefCell<crate::support::ViewportGlide>,
    /// Set when the host or wheel handler already advanced `scroll_glide` before
    /// layout for the current frame, preventing 1-frame lag and double-stepping.
    pub(crate) glide_stepped_this_frame: std::cell::Cell<bool>,
    /// The caret moved and should be scrolled into view after layout.
    pub(crate) reveal: std::cell::Cell<bool>,
    /// An explicit navigation target stays active until its caret has settled in the viewport.
    pub(crate) navigation_jump: std::cell::Cell<Option<BlockId>>,
    /// The range highlight and its cancellable reset task.
    pub(crate) heading_highlight: Option<(BlockId, gpui::Task<()>)>,
    /// Transient directional sweep highlight for Undo/Redo/Paste/navigation feedback.
    pub(crate) edit_pulse: Option<crate::support::EditPulse>,
    /// Two-step armed structure target waiting for confirmation Backspace/Delete.
    pub(crate) armed_delete: Option<crate::support::ArmedDelete>,
    /// Selection ladder history for ShrinkSelection to step back down ExpandSelection rungs.
    selection_ladder: Vec<BlockSelection>,
    in_ladder: bool,
    /// True when the latest selection change came from pointer interaction (shorter toolbar rest).
    pub(crate) selection_by_pointer: bool,
    marked: Option<Marked>,
    /// An IME composition opened an undo group that is not committed yet.
    composition_open: bool,
    /// Remembered x for repeated up/down.
    goal_x: Option<Pixels>,
    pub(crate) dragging: bool,
    /// A press on a block handle, and the drag to reorder it (D22).
    pub(crate) block_drag: Option<BlockDrag>,
    pub(crate) external_block_drag_over: bool,
    pub(crate) external_text_drop_target: Option<ExternalTextDropTarget>,
    /// Smooth settle glide-in / landing flash after a block drag ends.
    pub(crate) block_drop_settle: Option<BlockDropSettle>,
    /// Staggered ripple-avoidance offsets for blocks adjacent to the drop gap.
    pub(crate) block_ripple: RefCell<folio_ui::RippleField<BlockId>>,
    /// Center-expanding, smoothly gliding insertion line for block drags.
    pub(crate) block_drop_indicator: RefCell<folio_ui::DropIndicatorMotion>,
    /// Center-expanding, smoothly gliding insertion line for table line drags.
    pub(crate) table_drop_indicator: RefCell<folio_ui::DropIndicatorMotion>,
    /// A press in blank space that becomes a block marquee once dragged past threshold.
    pub(crate) marquee: Option<MarqueeSelection>,
    image_resize: Option<ImageResize>,
    pub(crate) column_resize: Option<ColumnResize>,
    pub(crate) column_width_anim: Option<ColumnWidthAnim>,
    image_caption_edit: Option<ImageCaptionEdit>,
    hovered_image: Option<BlockPosition>,
    hovered_image_grip: Option<f32>,
    pub(crate) readonly: bool,
    image_policy: super::ImagePolicy,
    image_source: Option<Arc<dyn Fn(&gpui::SharedUri) -> gpui::ImageSource + Send + Sync>>,
    submit_policy: SubmitPolicy,
    clipboard_policy: ClipboardPolicy,
    paste_sequence: u64,
    pending_paste: Option<u64>,
    input_rules: Vec<super::input_rule::InputRule>,
    input_rule_filter: Option<InputRuleFilter>,
    hovered_link: Option<SharedString>,
    hovered_link_span: Option<(BlockId, Range<usize>)>,
    /// The mouse is over a task checkbox, or a link with Cmd/Ctrl held.
    pub(crate) pointer_hand: bool,
    /// The open table grip menu (D20).
    pub(crate) table_menu: Option<super::table_ui::TableMenu>,
    /// The table grips the pointer shows (to repaint on change).
    pub(crate) table_hover: Vec<(BlockId, crate::TableLine)>,
    /// Visible dashed `+` insertion areas around/between table lines.
    pub(crate) table_add_visible: Vec<(BlockId, super::table_ui::TableAddKind)>,
    /// The dashed `+` insertion area directly under the pointer.
    pub(crate) table_add_hover: Option<(BlockId, super::table_ui::TableAddKind)>,
    /// Armed or active drag of a row/column grip to reorder lines.
    pub(crate) table_line_drag: Option<super::table_ui::TableLineDrag>,
    /// Post-release glide/glow feedback for table row/column reorder.
    pub(crate) table_line_drop_settle: Option<super::table_ui::TableLineDropSettle>,
    /// The pointer is on a table grip (grab cursor).
    pub(crate) grip_hover: bool,
    pub(crate) slash_key_handler:
        Option<Rc<dyn Fn(&mut Self, &str, &mut Window, &mut Context<Self>) -> bool>>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy, Debug)]
pub struct BlockEditorPerfStats {
    pub revision: u64,
    pub structure_revision: u64,
    pub projected_nodes: usize,
    pub rendered_units: usize,
    pub layout_leaves: usize,
}

impl EventEmitter<BlockEditorEvent> for BlockEditorState {}

impl Focusable for BlockEditorState {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BlockEditorState {
    pub fn create_footnote_from_selection(
        &mut self,
        identifier: &str,
        body: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.readonly || self.marked.is_some() {
            return false;
        }
        let revision = self.model.revision();
        let result = self.model.create_footnote_from_selection(identifier, body);
        if result.is_ok() && self.model.revision() != revision {
            self.after_edit(EditOrigin::Api, cx);
            true
        } else {
            false
        }
    }

    pub fn edit_footnote(&mut self, old: &str, new: &str, body: &str, cx: &mut Context<Self>) -> Result<bool, CommandError> {
        if self.readonly || self.marked.is_some() {
            return Ok(false);
        }
        let changed = self.model.edit_footnote(old, new, body)?;
        if changed {
            self.after_edit(EditOrigin::Api, cx);
        }
        Ok(changed)
    }

    pub fn create_footnote_at_selection(
        &mut self,
        selection: BlockSelection,
        identifier: &str,
        body: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.readonly || self.marked.is_some() {
            return false;
        }
        let revision = self.model.revision();
        let result = self
            .model
            .create_footnote_at_selection(selection, identifier, body);
        if result.is_ok() && self.model.revision() != revision {
            self.after_edit(EditOrigin::Api, cx);
            true
        } else {
            false
        }
    }

    /// Create an editor holding one empty paragraph.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let blink_cursor = cx.new(|_| BlinkCursor::new());
        // Focus and blink wiring as in `InputBaseState::new_in_mode` (§7.1).
        let subscriptions = vec![
            cx.intercept_keystrokes({
                let focus_handle = focus_handle.clone();
                let blink_cursor = blink_cursor.downgrade();
                move |_, window, cx| {
                    if focus_handle.is_focused(window) {
                        _ = blink_cursor.update(cx, |cursor, cx| cursor.pause(cx));
                    }
                }
            }),
            cx.observe(&blink_cursor, |_, _, cx| cx.notify()),
            cx.on_focus(&focus_handle, window, |this, _, cx| {
                this.blink_cursor.update(cx, |b, cx| b.start(cx));
                cx.emit(BlockEditorEvent::Focus);
            }),
            cx.on_blur(&focus_handle, window, |this, _, cx| {
                this.blink_cursor.update(cx, |b, cx| b.stop(cx));
                this.model.break_coalescing();
                this.end_composition();
                cx.emit(BlockEditorEvent::Blur);
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() && this.focus_handle.is_focused(window) {
                    this.blink_cursor.update(cx, |b, cx| b.start(cx));
                }
            }),
        ];
        let model = BlockEditorModel::from_markdown("", MarkdownExtensions::default())
            .unwrap_or_else(|_| unreachable!("empty source always parses"));
        Self {
            model,
            focus_handle,
            blink_cursor,
            style: BlockEditorStyle::default(),
            inline_code_style: gpui::StyleRefinement::default(),
            block_code_style: gpui::StyleRefinement::default(),
            paragraph_gap: None,
            heading_style: None,
            callout_styles: Default::default(),
            code_previews: Vec::new(),
            frontmatter_preview: None,
            code_preview_source: None,
            projection: ProjectionCache::default(),
            heading_blocks: RefCell::default(),
            frame: Rc::default(),
            cull: Rc::default(),
            fold_open: Default::default(),
            fold_motion: Default::default(),
            list_indent_motion: None,
            fold_body_heights: Default::default(),
            fold_collapsed_heights: Default::default(),
            fold_scroll_anchor_active: std::cell::Cell::new(false),
            content_folding: false,
            a11y_value: RefCell::default(),
            a11y_leaves: RefCell::default(),
            search_cache: RefCell::default(),
            scroll_handle: Some(gpui::ScrollHandle::new()),
            scrollbar_theme: None,
            scroll_glide: RefCell::default(),
            glide_stepped_this_frame: std::cell::Cell::new(false),
            reveal: Default::default(),
            navigation_jump: Default::default(),
            heading_highlight: None,
            edit_pulse: None,
            armed_delete: None,
            selection_ladder: Vec::new(),
            in_ladder: false,
            selection_by_pointer: false,
            marked: None,
            composition_open: false,
            goal_x: None,
            dragging: false,
            block_drag: None,
            external_block_drag_over: false,
            external_text_drop_target: None,
            block_drop_settle: None,
            block_ripple: RefCell::new(folio_ui::RippleField::new(folio_ui::RipplePreset::Card)),
            block_drop_indicator: RefCell::new(folio_ui::DropIndicatorMotion::new()),
            table_drop_indicator: RefCell::new(folio_ui::DropIndicatorMotion::new()),
            marquee: None,
            image_resize: None,
            column_resize: None,
            column_width_anim: None,
            image_caption_edit: None,
            hovered_image: None,
            hovered_image_grip: None,
            readonly: false,
            toolbar_hidden: false,
            image_policy: super::ImagePolicy::default(),
            image_source: None,
            submit_policy: SubmitPolicy::default(),
            clipboard_policy: ClipboardPolicy::default(),
            paste_sequence: 0,
            pending_paste: None,
            input_rules: super::input_rule::InputRule::markdown_defaults(),
            input_rule_filter: None,
            hovered_link: None,
            hovered_link_span: None,
            pointer_hand: false,
            table_menu: None,
            table_hover: Vec::new(),
            table_add_visible: Vec::new(),
            table_add_hover: None,
            table_line_drag: None,
            table_line_drop_settle: None,
            grip_hover: false,
            slash_key_handler: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_slash_key_handler(
        &mut self,
        handler: impl Fn(&mut Self, &str, &mut Window, &mut Context<Self>) -> bool + 'static,
    ) {
        self.slash_key_handler = Some(Rc::new(handler));
    }

    pub fn with_submit_policy(mut self, policy: SubmitPolicy) -> Self {
        self.submit_policy = policy;
        self
    }
    /// Replace the policy; notify the editor after changing it so the
    /// retained view's policy-scoped key context is refreshed.
    pub fn set_submit_policy(&mut self, policy: SubmitPolicy) {
        self.submit_policy = policy;
    }
    pub(crate) fn key_context(&self) -> &'static str {
        let cancelable = self.table_menu.is_some()
            || self.is_image_resizing()
            || self.is_column_resizing()
            || self.is_table_interacting();
        match (self.submit_policy == SubmitPolicy::Enter, cancelable) {
            (true, false) => "BlockEditor submit=enter",
            (true, true) => "BlockEditor submit=enter table_menu",
            (false, false) => CONTEXT,
            (false, true) => "BlockEditor table_menu",
        }
    }
    pub fn with_clipboard_policy(mut self, policy: ClipboardPolicy) -> Self {
        self.clipboard_policy = policy;
        self
    }
    pub fn set_clipboard_policy(&mut self, policy: ClipboardPolicy) {
        self.clipboard_policy = policy;
    }
    /// Resolve document image URIs relative to the host's document location.
    pub fn with_image_source<F>(mut self, resolver: F) -> Self
    where
        F: Fn(&gpui::SharedUri) -> gpui::ImageSource + Send + Sync + 'static,
    {
        self.image_source = Some(Arc::new(resolver));
        self
    }
    pub fn set_image_source<F>(&mut self, resolver: F, cx: &mut Context<Self>)
    where
        F: Fn(&gpui::SharedUri) -> gpui::ImageSource + Send + Sync + 'static,
    {
        self.image_source = Some(Arc::new(resolver));
        cx.notify();
    }
    /// The retained scroll owner; content-sized wrappers share this handle.
    pub fn scroll_handle(&self) -> Option<gpui::ScrollHandle> {
        self.scroll_handle.clone()
    }

    /// Builder: the Markdown input rules to run while typing (D13). The
    /// default is [`InputRule::markdown_defaults`](super::InputRule); pass an
    /// empty list to type Markdown literally.
    pub fn with_input_rules(
        mut self,
        rules: impl IntoIterator<Item = super::input_rule::InputRule>,
    ) -> Self {
        self.input_rules = rules.into_iter().collect();
        self
    }

    /// Pure policy invoked before an enabled input rule rewrites typed content.
    /// Return false when a host workflow (e.g. completion) owns the same sigil.
    /// Receives leaf-native text before the caret, never serialized offsets;
    /// must not perform I/O or re-enter the editor. Defaults to allowing rules.
    pub fn with_input_rule_filter(
        mut self,
        filter: impl Fn(super::InputRule, &str) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.input_rule_filter = Some(Arc::new(filter));
        self
    }

    /// Replace the input rules (see [`Self::with_input_rules`]).
    pub fn set_input_rules(
        &mut self,
        rules: impl IntoIterator<Item = super::input_rule::InputRule>,
    ) {
        self.input_rules = rules.into_iter().collect();
    }

    /// Check or uncheck the task item holding `block` (a list item or its
    /// text leaf); one undo step (D14). The selection is kept.
    pub fn set_task_checked(&mut self, block: BlockId, checked: bool, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let leaf = if self.model.doc.inline(block).is_some() {
            block
        } else {
            match self.model.doc.children(block).first() {
                Some(child) => *child,
                None => return,
            }
        };
        self.model.break_coalescing();
        self.edit(
            EditOrigin::Command("set_task_checked"),
            |m| m.set_item_checked(leaf, checked).map(|_| ()),
            cx,
        );
        self.model.break_coalescing();
    }

    fn rule_on(&self, kind: super::input_rule::RuleKind) -> bool {
        self.input_rules.iter().any(|rule| rule.0 == kind)
            && self.input_rule_filter.as_ref().is_none_or(|filter| {
                filter(
                    super::InputRule(kind),
                    self.model.caret_prefix().unwrap_or_default(),
                )
            })
    }
    /// Register one language-specific block preview. Re-registration replaces
    /// the previous preview and matches language tokens ASCII-case-insensitively.
    pub fn set_code_block_preview(
        &mut self,
        language: SharedString,
        renderer: impl Fn(
                BlockId,
                u64,
                &CodeBlock,
                bool,
                &mut Window,
                &mut App,
            ) -> AnyElement
            + Send
            + Sync
            + 'static,
        cx: &mut Context<Self>,
    ) {
        let lang: SharedString = language.to_ascii_lowercase().into();
        let label: SharedString = if lang.eq_ignore_ascii_case("mermaid") {
            "Mermaid".into()
        } else {
            language.into()
        };
        let reg = Registration {
            language: lang.clone(),
            label,
            show_toolbar: true,
            hide_source: false,
            renderer: Arc::new(renderer),
        };
        if let Some(existing) = self
            .code_previews
            .iter_mut()
            .find(|r| r.language.eq_ignore_ascii_case(&lang))
        {
            *existing = reg;
        } else {
            self.code_previews.push(reg);
        }
        self.reset_code_preview_selection();
        cx.notify();
    }

    pub fn add_chromeless_code_preview(
        &mut self,
        language: impl Into<String>,
        label: impl Into<SharedString>,
        renderer: impl Fn(
            BlockId,
            u64,
            &gpui_kit::base::text::editor_host::CodeBlock,
            bool,
            &mut Window,
            &mut App,
        ) -> gpui::AnyElement
        + Send
        + Sync
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let language = language.into();
        let lang: SharedString = language.to_ascii_lowercase().into();
        let reg = Registration {
            language: lang.clone(),
            label: label.into(),
            show_toolbar: false,
            hide_source: true,
            renderer: Arc::new(renderer),
        };
        if let Some(existing) = self
            .code_previews
            .iter_mut()
            .find(|r| r.language.eq_ignore_ascii_case(&lang))
        {
            *existing = reg;
        } else {
            self.code_previews.push(reg);
        }
        self.reset_code_preview_selection();
        cx.notify();
    }

    pub fn open_code_preview_source(&mut self, block: BlockId, cx: &mut Context<Self>) {
        if !self.readonly {
            self.enter_code_preview_source(block, cx);
        }
    }

    pub fn set_frontmatter_preview(
        &mut self,
        renderer: impl Fn(
                BlockId,
                u64,
                &CodeBlock,
                bool,
                &mut Window,
                &mut App,
            ) -> AnyElement
            + Send
            + Sync
            + 'static,
        cx: &mut Context<Self>,
    ) {
        self.frontmatter_preview = Some(Arc::new(renderer));
        self.reset_code_preview_selection();
        cx.notify();
    }

    pub(crate) fn frontmatter_preview_registration(&self) -> Option<super::code_preview::Renderer> {
        self.frontmatter_preview.clone()
    }

    pub fn replace_plain_block_text(
        &mut self,
        block: BlockId,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        if text.trim().is_empty()
            && matches!(
                self.model.doc.kind(block),
                Some(super::kind::BlockKindData::FrontMatter { .. })
            )
        {
            self.edit(
                EditOrigin::Command("remove_frontmatter"),
                |m| m.remove_block_cleanly(block).map(|_| ()),
                cx,
            );
            return;
        }
        self.edit(
            EditOrigin::Command("frontmatter_edit"),
            |m| m.replace_plain_block(block, &text).map(|_| ()),
            cx,
        );
    }

    pub(crate) fn code_preview_registration(&self, language: &str) -> Option<Registration> {
        self.code_previews
            .iter()
            .find(|r| language.eq_ignore_ascii_case(&r.language))
            .cloned()
    }

    pub(crate) fn code_preview_source(&self) -> Option<BlockId> {
        self.code_preview_source
    }

    fn code_preview_matches(&self, block: BlockId) -> bool {
        if matches!(
            self.model.doc.kind(block),
            Some(super::kind::BlockKindData::FrontMatter { .. })
        ) {
            return self.frontmatter_preview.is_some();
        }
        let Some(super::kind::BlockKindData::CodeBlock { lang, .. }) = self.model.doc.kind(block)
        else {
            return false;
        };
        lang.as_deref()
            .is_some_and(|lang| self.code_preview_registration(lang).is_some())
    }

    fn code_preview_hides_source(&self, block: BlockId) -> bool {
        let Some(super::kind::BlockKindData::CodeBlock { lang, .. }) = self.model.doc.kind(block)
        else {
            return false;
        };
        lang.as_deref()
            .and_then(|lang| self.code_preview_registration(lang))
            .is_some_and(|reg| reg.hide_source)
    }

    fn sanitize_code_preview_source(&mut self) {
        if self.readonly
            || self.code_preview_source.is_some_and(|block| {
                self.model.doc.get(block).is_none()
                    || !self.code_preview_matches(block)
                    || self.code_preview_hides_source(block)
            })
        {
            self.code_preview_source = None;
        }
    }

    pub(crate) fn select_code_preview(
        &mut self,
        block: BlockId,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        if self.model.doc.get(block).is_none() {
            return;
        }
        self.end_composition();
        let anchor = match self.model.selection() {
            BlockSelection::Blocks { anchor, .. } | BlockSelection::Cells { anchor, .. } => *anchor,
            BlockSelection::Text { anchor, .. } => anchor.block,
        };
        let selection = if extend
            && let (Some((anchor_parent, _)), Some((block_parent, _))) = (
                self.model.doc.index_in_parent(anchor),
                self.model.doc.index_in_parent(block),
            )
            && anchor_parent == block_parent
        {
            BlockSelection::Blocks {
                anchor,
                head: block,
            }
        } else if extend {
            let anchor = match self.model.selection() {
                BlockSelection::Text { anchor, .. } => *anchor,
                BlockSelection::Blocks { anchor, .. } | BlockSelection::Cells { anchor, .. } => {
                    self.model.doc.first_leaf_in(*anchor)
                }
            };
            let start = BlockPosition::new(block, 0);
            let head = if self.model.doc.cmp_positions(anchor, start)
                .expect("preview selection positions belong to the document").is_le()
            {
                BlockPosition::new(block, self.model.doc.leaf_len(block).expect("preview is a code leaf"))
            } else {
                start
            };
            BlockSelection::Text { anchor, head }
        } else {
            BlockSelection::Blocks {
                anchor: block,
                head: block,
            }
        };
        let _ = self.model.set_selection(selection);
        // The preview is an interactive surface, not a text-selection drag origin.
        self.dragging = false;
        self.block_drag = None;
        self.block_drop_settle = None;
        self.selection_changed(cx);
    }

    pub(crate) fn enter_code_preview_source(&mut self, block: BlockId, cx: &mut Context<Self>) {
        if self.readonly || !self.code_preview_matches(block) || self.code_preview_hides_source(block)
        {
            return;
        }
        let Some(len) = self.model.doc.leaf_len(block) else {
            return;
        };
        self.end_composition();
        let _ = self.model.set_selection(BlockSelection::caret(BlockPosition::new(block, len)));
        self.code_preview_source = Some(block);
        self.selection_changed(cx);
    }

    fn remove_if_empty_frontmatter(&mut self, block: BlockId, cx: &mut Context<Self>) -> bool {
        let is_empty_fm = matches!(
            self.model.doc.kind(block),
            Some(super::kind::BlockKindData::FrontMatter { .. })
        ) && self
            .model
            .doc
            .plain(block)
            .is_some_and(|text| text.trim().is_empty());
        if !is_empty_fm {
            return false;
        }
        self.edit(
            EditOrigin::Command("remove_frontmatter"),
            |m| m.remove_block_cleanly(block).map(|_| ()),
            cx,
        );
        true
    }

    pub(crate) fn exit_code_preview_source(&mut self, cx: &mut Context<Self>) {
        let Some(block) = self.code_preview_source.take() else {
            return;
        };
        if self.remove_if_empty_frontmatter(block, cx) {
            return;
        }
        if self.model.doc.get(block).is_some() {
            let _ = self.model.set_selection(BlockSelection::Blocks {
                anchor: block,
                head: block,
            });
        }
        self.selection_changed(cx);
    }


    /// Builder: initial Markdown.
    pub fn with_source(mut self, source: &str) -> Self {
        let _ = self.model.set_source(source);
        self.reset_code_preview_selection();
        self.fold_open.clear();
        self.fold_motion.clear();
        self.fold_body_heights.lock().expect("fold body heights").clear();
        self.fold_collapsed_heights.lock().expect("fold collapsed heights").clear();
        self.fold_scroll_anchor_active.set(false);
        self.reveal_selection_folds();
        self.projection.invalidate();
        self.search_cache.get_mut().take();
        self
    }

    /// Enable view-only folding of code blocks and table bodies.
    pub fn with_content_folding(mut self) -> Self {
        self.content_folding = true;
        self
    }

    /// Replace the Markdown extension registry before loading the host document.
    /// The application uses this seam to render its existing native math nodes.
    pub fn set_markdown_extensions(
        &mut self,
        extensions: MarkdownExtensions,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        let callout_names = std::mem::take(&mut self.model.callout_names);
        self.model = BlockEditorModel::from_markdown(&self.model.source(), extensions)?;
        self.image_resize = None;
        self.image_caption_edit = None;
        self.model.callout_names = callout_names;
        self.reset_code_preview_selection();
        self.fold_open.clear();
        self.fold_motion.clear();
        self.fold_body_heights.lock().expect("fold body heights").clear();
        self.fold_collapsed_heights.lock().expect("fold collapsed heights").clear();
        self.fold_scroll_anchor_active.set(false);
        self.reveal_selection_folds();
        self.projection.invalidate();
        self.search_cache.get_mut().take();
        cx.notify();
        Ok(())
    }

    /// Replace the content. No `Changed` event; clears history.
    pub fn set_source(&mut self, source: &str, cx: &mut Context<Self>) -> Result<(), SharedString> {
        self.model.set_source(source)?;
        // A pending reveal belongs to the old selection. The replacement
        // model puts its caret at the start and must not scroll there.
        self.reveal.set(false);
        self.navigation_jump.set(None);
        self.image_resize = None;
        self.image_caption_edit = None;
        self.reset_code_preview_selection();
        self.fold_open.clear();
        self.fold_motion.clear();
        self.fold_body_heights.lock().expect("fold body heights").clear();
        self.fold_collapsed_heights.lock().expect("fold collapsed heights").clear();
        self.fold_scroll_anchor_active.set(false);
        self.reveal_selection_folds();
        self.marked = None;
        self.composition_open = false;
        self.pending_paste = None;
        self.projection.invalidate();
        self.search_cache.get_mut().take();
        cx.notify();
        Ok(())
    }

    /// Project a saved highlight removal onto the live blocks without a caret reveal
    /// or a Changed event. A different result requires the host's full snapshot.
    pub fn sync_cleared_highlight(
        &mut self,
        quote: &str,
        occurrence: usize,
        saved_source: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let changed = self.model.clear_saved_highlight(quote, occurrence)
            .expect("a resolved quote is valid in the current model");
        if self.source_snapshot().text().as_str() != saved_source {
            return false;
        }
        if changed == Some(true) {
            // The sidecar was changed outside the editor's undo history.
            self.model.history.clear();
        }
        self.reveal.set(false);
        self.navigation_jump.set(None);
        cx.notify();
        true
    }

    /// The document as canonical Markdown.
    pub fn source(&self) -> String {
        self.model.source()
    }

    /// Install a model parsed off the UI thread without emitting `Changed`.
    /// Advance past both models so geometry and the incoming source cache expire.
    pub fn set_model(&mut self, mut model: BlockEditorModel, cx: &mut Context<Self>) {
        model.doc.revision = self.model.revision().max(model.revision()) + 1;
        model.doc.structure_revision = self.model.structure_revision().max(model.structure_revision()) + 1;
        model.doc.frame_revision = self.model.frame_revision().max(model.frame_revision()) + 1;
        model.callout_names = std::mem::take(&mut self.model.callout_names);
        self.model = model;
        self.reveal.set(false);
        self.navigation_jump.set(None);
        self.image_resize = None;
        self.image_caption_edit = None;
        self.reset_code_preview_selection();
        self.fold_open.clear();
        self.fold_motion.clear();
        self.fold_body_heights.lock().expect("fold body heights").clear();
        self.fold_collapsed_heights.lock().expect("fold collapsed heights").clear();
        self.fold_scroll_anchor_active.set(false);
        self.reveal_selection_folds();
        self.marked = None;
        self.composition_open = false;
        self.pending_paste = None;
        self.projection.invalidate();
        self.search_cache.get_mut().take();
        cx.notify();
    }
    /// Select the exact custom object chosen by the host's rendered editor.
    pub fn select_custom_node(
        &mut self,
        matches: impl Fn(&gpui_kit::base::text::MarkdownNode) -> bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.readonly {
            return false;
        }
        let selection = self.model.doc.leaves().iter().find_map(|id| {
            use super::{
                document::{AtomData, BlockContent},
                inline::InlineAtom,
            };
            match &self.model.doc.get(*id).expect("document leaf").content {
                BlockContent::Atom(AtomData::Custom(node)) if matches(node) => {
                    Some(BlockSelection::Blocks {
                        anchor: *id,
                        head: *id,
                    })
                }
                BlockContent::Inline(inline) => {
                    inline.pieces().find_map(|(range, _, atom)| match atom {
                        Some(InlineAtom::Custom(node)) if matches(node) => {
                            Some(BlockSelection::Text {
                                anchor: BlockPosition::new(*id, range.start),
                                head: BlockPosition::new(*id, range.end),
                            })
                        }
                        _ => None,
                    })
                }
                _ => None,
            }
        });
        if let Some(selection) = selection {
            self.model
                .set_selection(selection)
                .expect("custom node is in document");
            self.selection_changed(cx);
            true
        } else {
            false
        }
    }

    /// Apply a host formula edit as one undoable Markdown replacement.
    pub fn replace_selected_markdown(&mut self, source: &str, cx: &mut Context<Self>) {
        self.edit(
            EditOrigin::Api,
            |model| {
                model.history.begin_transaction();
                let result = model.paste_blocks_markdown(source);
                model.history.commit_transaction();
                result.map(|_| ())
            },
            cx,
        );
    }

    /// Shared canonical source, materialized at most once per revision.
    pub fn source_snapshot(&self) -> super::SourceSnapshot {
        self.model.source_snapshot()
    }

    pub fn capture_caret(&self) -> Result<super::CapturedRange, super::CapturedRangeError> {
        self.model.capture_caret()
    }
    pub fn capture_selection(&self) -> Result<super::CapturedRange, super::CapturedRangeError> {
        self.model.capture_selection()
    }
    pub fn capture_suffix(
        &self,
        len: usize,
    ) -> Result<super::CapturedRange, super::CapturedRangeError> {
        self.model.capture_suffix(len)
    }
    pub fn capture_leaf_range(
        &self,
        range: std::ops::Range<usize>,
    ) -> Result<super::CapturedRange, super::CapturedRangeError> {
        self.model.capture_leaf_range(range)
    }
    /// Configure presentation/resource admission without mutating the document.
    pub fn with_image_policy(mut self, policy: super::ImagePolicy) -> Self {
        self.image_policy = policy;
        self
    }
    pub fn set_image_policy(&mut self, policy: super::ImagePolicy, cx: &mut Context<Self>) {
        self.image_policy = policy;
        self.image_resize = None;
        self.image_caption_edit = None;
        self.projection.invalidate();
        cx.notify();
    }
    pub fn image_policy(&self) -> super::ImagePolicy {
        self.image_policy
    }

    pub fn caret_prefix_snapshot(&self) -> Option<SharedString> {
        self.model.caret_prefix_snapshot()
    }
    pub fn caret_prefix(&self) -> Option<&str> {
        self.model.caret_prefix()
    }
    pub fn is_capture_current(&self, range: &super::CapturedRange) -> bool {
        self.model.is_capture_current(range)
    }
    pub fn replace_captured(
        &mut self,
        range: &mut super::CapturedRange,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), super::CapturedRangeError> {
        if self.readonly || self.marked.is_some() {
            return Err(super::CapturedRangeError::Stale);
        }
        self.model.replace_captured(range, text)?;
        self.after_edit(EditOrigin::Api, cx);
        Ok(())
    }
    pub fn replace_captured_with_link(
        &mut self,
        range: &mut super::CapturedRange,
        text: &str,
        url: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), super::CapturedRangeError> {
        if self.readonly || self.marked.is_some() {
            return Err(super::CapturedRangeError::Stale);
        }
        self.model.replace_captured_with_link(range, text, url)?;
        self.after_edit(EditOrigin::Api, cx);
        Ok(())
    }

    /// Updates a specific link span's text and/or URL (or removes the link mark when `url` is `None`/empty)
    /// in one undoable transaction.
    pub fn edit_link_span(
        &mut self,
        block: BlockId,
        range: Range<usize>,
        text: Option<&str>,
        url: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.readonly || self.marked.is_some() {
            return false;
        }
        if !self.model.edit_link_span(block, range, text, url) {
            return false;
        }
        self.after_edit(EditOrigin::Api, cx);
        true
    }
    pub fn select_end(&mut self, cx: &mut Context<Self>) -> Result<(), super::SelectionError> {
        self.model.select_end()?;
        self.selection_changed(cx);
        Ok(())
    }
    /// Reveal the current caret after viewport/layout changes without moving it.
    pub fn reveal_caret(&mut self, cx: &mut Context<Self>) {
        self.reveal.set(true);
        cx.notify();
    }

    /// Move to a heading, align it within the viewport, and briefly highlight its text.
    pub fn navigate_to_heading(
        &mut self,
        block: BlockId,
        cx: &mut Context<Self>,
    ) -> Result<(), super::SelectionError> {
        self.navigate_to_selection(BlockSelection::caret(BlockPosition::new(block, 0)), cx)?;
        // Replacing the task gives repeated clicks a full highlight duration.
        self.heading_highlight = Some((block, cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1200))
                .await;
            let _ = this.update(cx, |editor, cx| {
                editor.heading_highlight = None;
                cx.notify();
            });
        })));
        Ok(())
    }

    /// Whether an explicit jump glide is currently in flight.
    pub fn is_navigating(&self) -> bool {
        self.navigation_jump.get().is_some() || self.scroll_glide.borrow().is_moving()
    }

    /// Structural revision of the underlying document (unchanged by plain text edits).
    pub fn structure_revision(&self) -> u64 {
        self.model.structure_revision()
    }

    pub fn frame_revision(&self) -> u64 {
        self.model.frame_revision()
    }

    /// Kinds of edited leaves since a revision within the current structure.
    /// `None` means the retained edit history does not cover that revision.
    pub fn edited_block_kinds_since(&self, revision: u64) -> Option<impl Iterator<Item = BlockKind> + '_> {
        let doc = &self.model.doc;
        Some(doc.edited_leaves_since(revision)?.map(|id| {
            doc.kind(id).expect("tracked edit belongs to the current structure").public()
        }))
    }

    /// Block ids of edited leaves since a revision within the current structure.
    /// `None` means the retained edit history does not cover that revision.
    pub fn edited_leaves_since(&self, revision: u64) -> Option<impl Iterator<Item = BlockId> + '_> {
        self.model.doc.edited_leaves_since(revision)
    }

    fn refresh_heading_blocks(&self) {
        let revision = self.model.structure_revision();
        if self
            .heading_blocks
            .borrow()
            .as_ref()
            .is_none_or(|(cached_revision, _)| *cached_revision != revision)
        {
            let doc = &self.model.doc;
            let blocks = doc
                .leaves()
                .iter()
                .copied()
                .filter(|&id| matches!(doc.kind(id), Some(BlockKindData::Heading { .. })))
                .map(|id| {
                    let path = doc.path(id);
                    let top = path[1];
                    let list_item = if matches!(doc.kind(top), Some(BlockKindData::List { .. })) {
                        Some(path[2])
                    } else {
                        None
                    };
                    HeadingBlock { id, top, list_item }
                })
                .collect();
            *self.heading_blocks.borrow_mut() = Some((revision, blocks));
        }
    }

    pub fn heading_block_at(&self, index: usize) -> Option<BlockId> {
        self.refresh_heading_blocks();
        self.heading_blocks
            .borrow()
            .as_ref()
            .and_then(|(_, blocks)| blocks.get(index).map(|heading| heading.id))
    }

    /// Document-order `(level, plain_text)` for every heading block, using the
    /// structure-revision-cached heading block list (O(H) instead of O(N) re-parse).
    pub fn heading_summaries(&self) -> Vec<(u8, String)> {
        self.refresh_heading_blocks();
        let headings = self.heading_blocks.borrow();
        let blocks = &headings.as_ref().expect("heading cache refreshed").1;
        let doc = &self.model.doc;
        blocks
            .iter()
            .map(|heading| {
                let id = heading.id;
                let Some(BlockKindData::Heading { level }) = doc.kind(id) else {
                    unreachable!("heading cache matches the current structure");
                };
                let inline = doc.inline(id).expect("heading has inline content");
                let mut title = String::with_capacity(inline.text().len());
                for (range, _, atom) in inline.pieces() {
                    match atom {
                        Some(super::inline::InlineAtom::Custom(node)) => title.push_str(
                            if node.as_markdown().is_empty() { node.as_text() } else { node.as_markdown() }
                        ),
                        Some(super::inline::InlineAtom::Image(image)) => {
                            title.push_str(image.alt.as_deref().unwrap_or_default());
                        }
                        None => title.push_str(&inline.text()[range]),
                    }
                }
                (*level, title)
            })
            .collect()
    }

    /// 0-based index among all heading blocks of the section currently at or above
    /// `viewport_top + trigger_offset`.
    pub fn active_heading_index(&self, trigger_offset: Pixels) -> Option<usize> {
        self.refresh_heading_blocks();
        let headings = self.heading_blocks.borrow();
        let blocks = &headings.as_ref().expect("heading cache refreshed").1;
        if blocks.is_empty() {
            return None;
        }
        let frame = self.frame.borrow();
        let cull = self.cull.borrow();
        let (Some(content), Some((visible_top, _))) = (frame.content, cull.visible) else {
            return Some(0);
        };
        let doc = &self.model.doc;
        if !cull.index.is_current(doc.frame_revision) {
            return Some(0);
        }
        let cutoff = visible_top + trigger_offset;
        let measured = frame.leaves.iter().rev().find(|leaf| {
            leaf.bounds().top() <= content.top() + cutoff
                && matches!(doc.kind(leaf.info.block), Some(BlockKindData::Heading { .. }))
        }).map(|leaf| {
            let rank = doc.order.rank(leaf.info.block);
            blocks.binary_search_by_key(&rank, |heading| doc.order.rank(heading.id))
                .expect("measured heading belongs to the current document")
        });
        // Estimate only the prefix culled before the viewport. A heading hidden
        // inside a rendered fold has no geometry and cannot pass this search.
        let end = cull.first_viewport_unit.min(cull.index.find(cutoff) + 1);
        let count = blocks.partition_point(|heading| {
            let unit = heading
                .list_item
                .and_then(|id| cull.index.unit_index(id))
                .or_else(|| cull.index.unit_index(heading.top))
                .expect("heading belongs to a cull unit");
            unit < end
        });
        let estimated = blocks[..count].iter().rposition(|heading| {
            doc.path(heading.id).into_iter().all(|id| self.is_fold_open(id))
        });
        Some(measured.max(estimated).unwrap_or(0))
    }
    /// Fence host callbacks on external owner changes without reparsing content.
    pub fn invalidate_captures(&mut self) {
        self.model.invalidate_captures();
        self.pending_paste = None;
    }
    pub fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    /// The headless model (document, selection, history).
    pub fn model(&self) -> &BlockEditorModel {
        &self.model
    }

    /// Window-space bounds of the editor column in the last completed layout.
    pub fn content_window_bounds(&self) -> Option<Bounds<Pixels>> {
        self.frame.borrow().content
    }

    /// Window-space bounds of the current caret, if the selection is a caret.
    pub fn caret_window_bounds(&self) -> Option<Bounds<Pixels>> {
        let pos = self.model.caret()?;
        self.frame.borrow().caret_bounds(pos, self.style.caret_width())
    }

    /// Whether the current selection covers only a single inline atom (e.g., inline
    /// math formula or inline image), which should not trigger text-formatting chrome.
    fn is_single_inline_atom_selected(&self) -> bool {
        let BlockSelection::Text { anchor, head } = self.model.selection else {
            return false;
        };
        if anchor.block != head.block || anchor.offset == head.offset {
            return false;
        }
        let Some(inline) = self.model.doc.inline(anchor.block) else {
            return false;
        };
        let lo = anchor.offset.min(head.offset);
        let hi = anchor.offset.max(head.offset);
        let Some(slice) = inline.text().get(lo..hi) else {
            return false;
        };
        let mut chars = slice.chars();
        chars.next() == Some(super::inline::ATOM_CHAR) && chars.next().is_none()
    }

    /// Window-space bounds of the selected text or table cells.
    /// Returns `None` during image resize, bare image/formula atom selection, or
    /// table grip interactions so the inline text formatting toolbar never pops over them.
    pub fn selection_window_bounds(&self) -> Option<Bounds<Pixels>> {
        if self.is_image_resizing()
            || self.selected_image().is_some()
            || self.is_single_inline_atom_selected()
            || self.table_menu.is_some()
            || self.is_table_interacting()
        {
            return None;
        }
        let frame = self.frame.borrow();
        match self.model.selection {
            BlockSelection::Text { anchor, head } if anchor != head => {
                let width = self.style.caret_width();
                let start = frame.caret_bounds(anchor, width)?;
                let end = frame.caret_bounds(head, width)?;
                Some(start.union(&end))
            }
            BlockSelection::Cells { anchor, head } => {
                // The opposite cell boxes span the full rectangle, including empty cells.
                let start = frame.cell_boxes.get(&anchor)?;
                let end = frame.cell_boxes.get(&head)?;
                Some(start.union(end))
            }
            _ => None,
        }
    }

    /// Window-space end-caret bounds for every `<mark>` highlight span currently
    /// laid out in the visible viewport, returning its quote, end position and bounds.
    pub fn visible_highlight_end_bounds(&self) -> Vec<(String, BlockPosition, Bounds<Pixels>)> {
        let frame = self.frame.borrow();
        let width = self.style.caret_width();
        let mut out = Vec::new();
        for leaf in &frame.leaves {
            let block = leaf.info.block;
            let Some(inline) = self.model.doc.inline(block) else {
                continue;
            };
            if !inline.pieces().any(|(_, marks, _)| marks.highlight.is_some()) {
                continue;
            }
            let pieces: Vec<_> = inline
                .pieces()
                .map(|(range, marks, _)| (range, marks.highlight.is_some()))
                .collect();
            let mut ix = 0;
            while ix < pieces.len() {
                if !pieces[ix].1 {
                    ix += 1;
                    continue;
                }
                let lo = ix;
                while ix + 1 < pieces.len() && pieces[ix + 1].1 {
                    ix += 1;
                }
                let range = pieces[lo].0.start..pieces[ix].0.end;
                let (expanded, _, _) =
                    BlockEditorModel::expand_inline_plain(&inline.slice(range.clone()));
                let quote = expanded.trim().to_string();
                let end = BlockPosition::new(block, range.end);
                if !quote.is_empty()
                    && let Some(bounds) = frame.caret_bounds(end, width)
                {
                    out.push((quote, end, bounds));
                }
                ix += 1;
            }
        }
        out
    }

    pub fn highlighted_end_bounds(&self, end: BlockPosition) -> Option<Bounds<Pixels>> {
        let bounds = self.frame.borrow().caret_bounds(end, self.style.caret_width())?;
        self.model.doc.inline(end.block)?.mark_before(end.offset)?.highlight?;
        Some(bounds)
    }

    /// Full-line rectangles for inline fluorescent highlights. Native text
    /// backgrounds use each shaped run's glyph box, which leaves a shorter
    /// bottom edge beside taller runs such as formulas. Expand every marked
    /// visual row to the leaf's line height before the editor paints it.
    pub(crate) fn highlight_rects(&self) -> Vec<(BlockId, Bounds<Pixels>, Hsla)> {
        let frame = self.frame.borrow();
        let mut out = Vec::new();
        for leaf in &frame.leaves {
            let Some(inline) = self.model.doc.inline(leaf.info.block) else {
                continue;
            };
            for (range, marks, _) in inline.pieces() {
                let Some(color) = marks.highlight else {
                    continue;
                };
                let line_height = leaf.line_height();
                let y_padding = (line_height - leaf.caret_height()) / 2.;
                for mut rect in leaf.range_rects(range) {
                    rect.origin.y -= y_padding;
                    rect.size.height = line_height;
                    out.push((leaf.info.block, rect, color));
                }
            }
        }
        let mut merged: Vec<(BlockId, Bounds<Pixels>, Hsla)> = Vec::with_capacity(out.len());
        for (block, rect, color) in out {
            let same_row = merged.iter_mut().find(|(other_block, other_rect, other_color)| {
                *other_block == block
                    && *other_color == color
                    && other_rect.top() < rect.bottom()
                    && rect.top() < other_rect.bottom()
            });
            if let Some((_, other_rect, _)) = same_row {
                let left = other_rect.left().min(rect.left());
                let top = other_rect.top().min(rect.top());
                let right = other_rect.right().max(rect.right());
                let bottom = other_rect.bottom().max(rect.bottom());
                *other_rect = Bounds::from_corners(point(left, top), point(right, bottom));
            } else {
                merged.push((block, rect, color));
            }
        }
        merged
    }
}

impl BlockEditorModel {
    /// Expand inline atoms (e.g. inline math `$i$`) into readable plain text,
    /// returning `(expanded_text, raw_starts, raw_ends)` where `raw_starts[i]`
    /// and `raw_ends[i]` map expanded byte offsets back to `inline.text()`.
    pub(crate) fn expand_inline_plain(inline: &InlineText) -> (String, Vec<usize>, Vec<usize>) {
        let raw = inline.text();
        let mut out = String::with_capacity(raw.len());
        let mut starts = Vec::with_capacity(raw.len() + 1);
        let mut ends = Vec::with_capacity(raw.len() + 1);
        ends.push(0);
        for (range, _marks, atom) in inline.pieces() {
            match atom {
                Some(InlineAtom::Custom(node)) => {
                    let s = if node.as_markdown().is_empty() {
                        node.as_text()
                    } else {
                        node.as_markdown()
                    };
                    out.push_str(s);
                    for _ in 0..s.len() {
                        starts.push(range.start);
                        ends.push(range.end);
                    }
                }
                Some(InlineAtom::Image(image)) => {
                    let s = image.alt.as_deref().unwrap_or("");
                    out.push_str(s);
                    for _ in 0..s.len() {
                        starts.push(range.start);
                        ends.push(range.end);
                    }
                }
                None => {
                    let s = &raw[range.clone()];
                    out.push_str(s);
                    for k in 0..s.len() {
                        starts.push(range.start + k);
                        ends.push(range.start + k + 1);
                    }
                }
            }
        }
        starts.push(raw.len());
        (out, starts, ends)
    }
}

impl BlockEditorState {
    /// Text of the current selection, preserving the rows and columns of selected cells.
    pub fn selected_plain_text(&self) -> Option<String> {
        match self.model.selection {
            BlockSelection::Text { anchor, head } if anchor != head => {
                if anchor.block == head.block {
                    let (lo, hi) = (anchor.offset.min(head.offset), anchor.offset.max(head.offset));
                    if let Some(inline) = self.model.doc.inline(anchor.block) {
                        let (expanded, _, _) = BlockEditorModel::expand_inline_plain(&inline.slice(lo..hi));
                        let s = expanded.trim().to_string();
                        return (!s.is_empty()).then_some(s);
                    }
                    if let Some(text) = self.model.doc.leaf_text(anchor.block) {
                        let s = text.get(lo..hi)?.trim().to_string();
                        return (!s.is_empty()).then_some(s);
                    }
                }
            }
            // Reuse the clipboard representation so consumers receive only the selected rectangle.
            BlockSelection::Cells { .. } => return self.model.cells_markdown(),
            _ => return None,
        }
        let (text, _) = self.selected_text();
        let s = text.trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    /// Returns `(quote, occurrence)` for the current text selection within the document.
    pub fn selected_quote_and_occurrence(&self) -> Option<(String, usize)> {
        let BlockSelection::Text { anchor, head } = self.model.selection else {
            return None;
        };
        if anchor == head {
            return None;
        }
        if anchor.block == head.block {
            let lo = anchor.offset.min(head.offset);
            let hi = anchor.offset.max(head.offset);
            return self.quote_and_occurrence_in_span(anchor.block, lo..hi);
        }
        let doc = &self.model.doc;
        let selected = doc.resolve_selection(&self.model.selection).ok()?;
        let quote = self.selected_plain_text()?;
        // The serialized excerpt can omit empty boundary slices and trim whitespace.
        let within_selection = |index, candidate: ResolvedSelection| {
            (doc.cmp_positions(selected.start, candidate.start).ok()?.is_le()
                && doc.cmp_positions(candidate.end, selected.end).ok()?.is_le())
                .then_some(index)
        };
        let occurrence = self.model.find_block_quote_match(&quote, within_selection)
            .or_else(|| self.model.find_quote_match(&quote, within_selection))
            // Some clipboard excerpts include unselected cells because Markdown tables
            // serialize whole. Keep the existing default ordinal for those excerpts.
            .unwrap_or(0);
        Some((quote, occurrence))
    }

    fn quote_and_occurrence_in_span(
        &self,
        block: BlockId,
        Range { start: lo, end: hi }: Range<usize>,
    ) -> Option<(String, usize)> {
        let (quote, range) = if let Some(inline) = self.model.doc.inline(block)
            && inline.text()[lo..hi].contains(super::inline::ATOM_CHAR)
        {
            let (expanded, starts, ends) = BlockEditorModel::expand_inline_plain(&inline.slice(lo..hi));
            let trimmed_start = expanded.trim_start();
            let quote = trimmed_start.trim_end();
            if quote.is_empty() {
                return None;
            }
            let start = expanded.len() - trimmed_start.len();
            let range = lo + starts[start]..lo + ends[start + quote.len()];
            (quote.to_owned(), range)
        } else {
            let text = &self.model.doc.leaf_text(block)?[lo..hi];
            let trimmed_start = text.trim_start();
            let quote = trimmed_start.trim_end();
            let start = lo + text.len() - trimmed_start.len();
            (quote.to_owned(), start..start + quote.len())
        };
        // Rank the actual selected range with the same overlapping matches as jump.
        self.model
            .find_quote_match(&quote, |index, candidate| {
                (candidate.start == BlockPosition::new(block, range.start)
                    && candidate.end == BlockPosition::new(block, range.end))
                    .then_some(index)
            })
            .map(|index| (quote, index))
    }

    /// Reveal a saved quote in the current document. A uniquely highlighted
    /// match can recover a moved annotation whose saved ordinal has drifted.
    pub fn select_quote_occurrence(
        &mut self,
        quote: &str,
        occurrence: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(BlockSelection::Text { anchor, head }) = self.model.quote_selection(quote, occurrence, true) else {
            return false;
        };
        self.navigate_to_selection(BlockSelection::Text { anchor, head }, cx)
            .expect("quote match has valid selection endpoints");
        true
    }
}

impl BlockEditorModel {
    /// Return a saved quote's document-order key using the same anchor as navigation.
    pub fn quote_order_key(&self, quote: &str, occurrence: usize) -> Option<(u32, usize)> {
        let BlockSelection::Text { anchor, .. } = self.quote_selection(quote, occurrence, true)? else {
            unreachable!("quote selection always returns a text range");
        };
        Some((self.doc.order.rank(anchor.block)?, anchor.offset))
    }

    /// Resolve a saved quote. Navigation may recover a moved highlight, while a
    /// write uses the saved ordinal so retrying cannot jump to another mark.
    pub fn quote_selection(&self, quote: &str, occurrence: usize, recover_moved: bool) -> Option<BlockSelection> {
        let mut ordinal = None;
        let mut marked = None;
        let mut ambiguous_marks = false;
        let mut consider = |index, range: ResolvedSelection| {
            // A substring can split a grapheme even when it is valid UTF-8.
            // Preserve its ordinal without trying to reveal an invalid range.
            self.doc.validate(range.start).ok()?;
            self.doc.validate(range.end).ok()?;
            if !recover_moved {
                return (index == occurrence).then_some(range);
            }
            let highlighted = self
                .text_ranges(range)
                .into_iter()
                .all(|(block, lo, hi)| {
                    lo == hi || self.doc.inline(block).is_some_and(|inline| {
                        inline.pieces()
                            .filter(|(piece, _, _)| piece.start < hi && lo < piece.end)
                            .all(|(_, marks, _)| marks.highlight.is_some())
                    })
                });
            if index == occurrence {
                ordinal = Some(range);
                if highlighted || ambiguous_marks {
                    return ordinal;
                }
            }
            if highlighted && marked != Some(range) {
                ambiguous_marks = marked.replace(range).is_some();
                if ambiguous_marks && ordinal.is_some() {
                    return ordinal;
                }
            }
            None
        };
        // Multiline saved excerpts use Markdown block boundaries. A literal
        // multiline quote (for example inside code) can still match one leaf.
        let mut saw_block_match = false;
        let found = if quote.contains('\n') {
            self.find_block_quote_match(quote, |index, range| {
                saw_block_match = true;
                consider(index, range)
            })
        } else {
            None
        };
        let found = if !saw_block_match {
            self.find_quote_match(quote, consider)
        } else {
            found
        };
        let ResolvedSelection { start: anchor, end: head } =
            found.or(marked.filter(|_| !ambiguous_marks)).or(ordinal)?;
        Some(BlockSelection::Text { anchor, head })
    }

    /// Visit overlapping matches in leaf order, mapping expanded atom text
    /// back to selectable offsets. Legacy quotes with placeholders use raw text.
    fn find_quote_match<T>(
        &self,
        quote: &str,
        mut find: impl FnMut(usize, ResolvedSelection) -> Option<T>,
    ) -> Option<T> {
        let step = quote.chars().next()?.len_utf8();
        let legacy_raw = quote.contains(super::inline::ATOM_CHAR);
        let mut index = 0;
        for &block in self.doc.leaves() {
            let expanded = self
                .doc
                .inline(block)
                .filter(|inline| !legacy_raw && inline.text().contains(super::inline::ATOM_CHAR))
                .map(Self::expand_inline_plain);
            let Some(text) = expanded
                .as_ref()
                .map(|(text, _, _)| text.as_str())
                .or_else(|| self.doc.leaf_text(block))
            else {
                continue;
            };
            let mut from = 0;
            while let Some(relative) = text[from..].find(quote) {
                let start = from + relative;
                let end = start + quote.len();
                let range = match &expanded {
                    Some((_, starts, ends)) => starts[start]..ends[end],
                    None => start..end,
                };
                if let Some(result) = find(
                    index,
                    ResolvedSelection {
                        start: BlockPosition::new(block, range.start),
                        end: BlockPosition::new(block, range.end),
                    },
                ) {
                    return Some(result);
                }
                index += 1;
                from = start + step;
            }
        }
        None
    }

    /// Match the Markdown excerpt stored by cross-block annotations. The first
    /// and last leaves may be partial; every intervening leaf must match whole.
    fn find_block_quote_match<T>(
        &self,
        quote: &str,
        mut find: impl FnMut(usize, ResolvedSelection) -> Option<T>,
    ) -> Option<T> {
        let doc = &self.doc;
        let (excerpt, _) = super::import::parse_document(quote, doc.extensions.clone()).ok()?;
        let [first, ..] = excerpt.leaves() else {
            return None;
        };
        // A body-only excerpt keeps the fold marker, so parsing gives it an
        // empty title. Match the selected body in the same kind of fold.
        let body_fold = match excerpt.index_in_parent(*first) {
            Some((parent, 0)) if excerpt.leaf_text(*first) == Some("") => {
                match excerpt.kind(parent) {
                    Some(BlockKindData::Fold { syntax, .. }) => Some(syntax),
                    _ => None,
                }
            }
            _ => None,
        };
        let leaves = &excerpt.leaves()[usize::from(body_fold.is_some())..];
        if leaves.len() < 2 {
            return None;
        }
        let parts = leaves
            .iter()
            .map(|&block| {
                let text = excerpt.leaf_text(block).unwrap_or_default();
                if text.contains(super::inline::ATOM_CHAR)
                    && let Some(inline) = excerpt.inline(block)
                {
                    Cow::Owned(Self::expand_inline_plain(inline).0)
                } else {
                    Cow::Borrowed(text)
                }
            })
            .collect::<Vec<_>>();
        let last = parts.len() - 1;
        let mut index = 0;
        for blocks in doc.leaves().windows(parts.len()) {
            let mut start = BlockPosition::new(blocks[0], 0);
            let mut end = BlockPosition::new(blocks[last], 0);
            let matches = blocks.iter().zip(&parts).enumerate().all(
                |(i, (&block, part))| {
                    let raw = doc.leaf_text(block).unwrap_or_default();
                    let expanded = doc
                        .inline(block)
                        .filter(|_| raw.contains(super::inline::ATOM_CHAR))
                        .map(Self::expand_inline_plain);
                    let text = expanded.as_ref().map_or(raw, |(text, _, _)| text.as_str());
                    let part = part.as_ref();
                    if i == 0 {
                        let Some(prefix) = text.strip_suffix(part) else {
                            return false;
                        };
                        start.offset = expanded
                            .as_ref()
                            .map_or(prefix.len(), |(_, starts, _)| starts[prefix.len()]);
                        true
                    } else if i == last {
                        if !text.starts_with(part) {
                            return false;
                        }
                        end.offset = expanded
                            .as_ref()
                            .map_or(part.len(), |(_, _, ends)| ends[part.len()]);
                        true
                    } else {
                        text == part
                    }
                },
            );
            if matches && body_fold.is_none_or(|syntax| {
                std::iter::successors(doc.parent(blocks[0]), |&block| doc.parent(block)).any(
                    |block| matches!(doc.kind(block), Some(BlockKindData::Fold { syntax: candidate, .. }) if candidate == syntax),
                )
            }) {
                if let Some(result) = find(index, ResolvedSelection { start, end }) {
                    return Some(result);
                }
                index += 1;
            }
        }
        None
    }

}

impl BlockEditorState {
    /// Case-insensitively selects and reveals the wrapped `index`-th match of `query`,
    /// returning `(1_based_index, total_matches)` or `(0, 0)` when no matches exist.
    fn scan_leaf_matches(
        text: &str,
        query: &str,
        case_sensitive: bool,
        whole_word: bool,
    ) -> Vec<(usize, usize)> {
        let is_word_char = |ch: char| ch.is_alphanumeric() || ch == '_';
        let query_chars: Vec<char> = if case_sensitive {
            Vec::new()
        } else {
            query.chars().flat_map(char::to_lowercase).collect()
        };
        let mut matches = Vec::new();
        for (start, _) in text.char_indices() {
            let matched_end = if case_sensitive {
                text[start..].starts_with(query).then_some(start + query.len())
            } else {
                let mut qi = 0usize;
                let mut end = start;
                let mut matched = true;
                for (offset, ch) in text[start..].char_indices() {
                    for lc in ch.to_lowercase() {
                        if qi < query_chars.len() && lc == query_chars[qi] {
                            qi += 1;
                        } else {
                            matched = false;
                            break;
                        }
                    }
                    end = start + offset + ch.len_utf8();
                    if !matched || qi == query_chars.len() {
                        break;
                    }
                }
                (matched && qi == query_chars.len()).then_some(end)
            };
            let Some(end) = matched_end else {
                continue;
            };
            if whole_word {
                let prev_word = text[..start].chars().next_back().is_some_and(is_word_char);
                let next_word = text[end..].chars().next().is_some_and(is_word_char);
                if prev_word || next_word {
                    continue;
                }
            }
            matches.push((start, end));
        }
        matches
    }

    fn collect_search_matches(
        &self,
        query: &str,
        case_sensitive: bool,
        whole_word: bool,
    ) -> Vec<(BlockId, usize, usize)> {
        if query.is_empty() {
            return Vec::new();
        }
        let revision = self.model.revision();
        let structure_revision = self.model.structure_revision();
        let mut cache = self.search_cache.borrow_mut();
        let reusable = cache.as_ref().is_some_and(|cached| {
            cached.query == query
                && cached.case_sensitive == case_sensitive
                && cached.whole_word == whole_word
        });
        if !reusable {
            cache.take();
        } else {
            let cached = cache.as_mut().expect("search cache exists");
            if cached.revision != revision {
                if cached.structure_revision == structure_revision
                    && let Some(changed) = self.model.doc.edited_leaves_since(cached.revision)
                {
                    let changed: Vec<_> = changed.collect();
                    for id in changed {
                        let next = self
                            .model
                            .doc
                            .leaf_text(id)
                            .map(|text| Self::scan_leaf_matches(text, query, case_sensitive, whole_word))
                            .unwrap_or_default();
                        cached.matches.insert(id, next);
                    }
                    cached.revision = revision;
                } else {
                    cache.take();
                }
            }
        }
        if cache.is_none() {
            let order: Vec<_> = self.model.document().leaves().map(|leaf| leaf.id()).collect();
            let matches = order
                .iter()
                .filter_map(|&id| {
                    self.model
                        .doc
                        .leaf_text(id)
                        .map(|text| (id, Self::scan_leaf_matches(text, query, case_sensitive, whole_word)))
                })
                .collect();
            *cache = Some(SearchCache {
                query: query.to_owned(),
                case_sensitive,
                whole_word,
                revision,
                structure_revision,
                order,
                matches,
            });
        }
        let cached = cache.as_ref().expect("search cache initialized");
        cached
            .order
            .iter()
            .flat_map(|id| {
                cached
                    .matches
                    .get(id)
                    .into_iter()
                    .flatten()
                    .map(move |&(start, end)| (*id, start, end))
            })
            .collect()
    }

    pub fn search_occurrence(
        &mut self,
        query: &str,
        index: isize,
        cx: &mut Context<Self>,
    ) -> (usize, usize) {
        self.search_occurrence_with(query, index, false, false, cx)
    }

    pub fn search_occurrence_with(
        &mut self,
        query: &str,
        index: isize,
        case_sensitive: bool,
        whole_word: bool,
        cx: &mut Context<Self>,
    ) -> (usize, usize) {
        let matches = self.collect_search_matches(query, case_sensitive, whole_word);
        let total = matches.len();
        if total == 0 {
            return (0, 0);
        }
        let chosen = index.rem_euclid(total as isize) as usize;
        let (block, start, end) = matches[chosen];
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(block, start),
            head: BlockPosition::new(block, end),
        });
        self.selection_changed(cx);
        self.reveal_caret(cx);
        (chosen + 1, total)
    }

    pub fn replace_search_occurrence(
        &mut self,
        query: &str,
        replacement: &str,
        index: isize,
        case_sensitive: bool,
        whole_word: bool,
        cx: &mut Context<Self>,
    ) -> (usize, usize) {
        if self.readonly {
            return (0, 0);
        }
        let matches = self.collect_search_matches(query, case_sensitive, whole_word);
        if matches.is_empty() {
            return (0, 0);
        }
        let chosen = index.rem_euclid(matches.len() as isize) as usize;
        let (block, start, end) = matches[chosen];
        self.edit(
            EditOrigin::Api,
            |model| {
                model.set_selection(BlockSelection::Text {
                    anchor: BlockPosition::new(block, start),
                    head: BlockPosition::new(block, end),
                })?;
                model.insert_text(replacement, EditOrigin::Api)
            },
            cx,
        );
        self.search_occurrence_with(query, chosen as isize, case_sensitive, whole_word, cx)
    }

    pub fn replace_all_search_occurrences(
        &mut self,
        query: &str,
        replacement: &str,
        case_sensitive: bool,
        whole_word: bool,
        cx: &mut Context<Self>,
    ) -> usize {
        if self.readonly {
            return 0;
        }
        let matches = self.collect_search_matches(query, case_sensitive, whole_word);
        let count = matches.len();
        if count == 0 {
            return 0;
        }
        // Reverse order keeps earlier byte offsets valid within each leaf block.
        self.edit(
            EditOrigin::Api,
            |model| {
                model.history.begin_transaction();
                let mut result: Result<(), CommandError> = Ok(());
                for (block, start, end) in matches.into_iter().rev() {
                    if let Err(err) = model
                        .set_selection(BlockSelection::Text {
                            anchor: BlockPosition::new(block, start),
                            head: BlockPosition::new(block, end),
                        })
                        .map_err(CommandError::from)
                        .and_then(|_| model.insert_text(replacement, EditOrigin::Api))
                    {
                        result = Err(err);
                        break;
                    }
                }
                model.history.commit_transaction();
                result
            },
            cx,
        );
        count
    }

    /// Target metadata for a left-gutter block handle (either a single list item
    /// or a non-list top-level block). Uses per-frame cached targets so mouse-move
    /// hit testing performs zero allocations.
    pub fn block_handle_at_or_active(
        &self,
        mouse: Option<Point<Pixels>>,
        locked: Option<BlockId>,
    ) -> Option<BlockHandleTarget> {
        use gpui::px;
        let frame = self.frame.borrow();
        self.ensure_handle_targets(&frame);
        let targets_ref = frame.handle_targets_cache.borrow();
        let targets = targets_ref.as_deref().unwrap_or(&[]);
        if let Some(locked_id) = locked {
            if let Some(found) = targets.iter().find(|t| t.block == locked_id) {
                return Some(*found);
            }
        }
        let content = frame.content;
        let hovered = mouse.and_then(|at| {
            let x_ok_target = |t: &BlockHandleTarget| {
                if let Some(col_b) = t.column_bounds {
                    let left_reach = if content.is_some_and(|c| (col_b.left() - c.left()).abs() < px(8.)) {
                        px(96.)
                    } else {
                        px(COLUMN_GUTTER_PX)
                    };
                    at.x >= col_b.left() - left_reach && at.x <= col_b.right() + px(6.)
                } else {
                    let (min_x, max_x) = match content {
                        Some(c) => (
                            c.left().min(t.bounds.left()) - px(96.),
                            c.right().max(t.bounds.right()) + px(24.),
                        ),
                        None => (t.bounds.left() - px(96.), t.bounds.right() + px(24.)),
                    };
                    at.x >= min_x && at.x <= max_x
                }
            };
            // First check exact vertical leaf containment (and column X bounds) so
            // side-by-side columns and nested list items never bleed into one another.
            for leaf in &frame.leaves {
                let b = leaf.bounds();
                if at.y >= b.top() && at.y <= b.bottom()
                    && let Some(block) =
                        super::command::actionable_block_for_leaf_in_doc(&self.model.doc, leaf.info.block)
                    && let Some(found) = targets.iter().find(|t| t.block == block)
                    && x_ok_target(found)
                {
                    return Some(*found);
                }
            }
            // In an inter-block vertical gap, pick the nearest target within 6px.
            targets
                .iter()
                .filter(|t| x_ok_target(t))
                .filter_map(|t| {
                    let dy = if at.y < t.bounds.top() {
                        t.bounds.top() - at.y
                    } else if at.y > t.bounds.bottom() {
                        at.y - t.bounds.bottom()
                    } else {
                        px(0.)
                    };
                    (dy <= px(6.)).then_some((dy, *t))
                })
                .min_by(|(a, _), (b, _)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(_, t)| t)
        });
        if mouse.is_some()
            && let Some(found) = hovered
        {
            return Some(found);
        }
        if let Some(caret) = self.model.caret() {
            let active_id =
                super::command::actionable_block_for_leaf_in_doc(&self.model.doc, caret.block)?;
            return targets.iter().find(|t| t.block == active_id).copied();
        }
        if let Some(first_selected) = self
            .model
            .selected_block_targets()
            .and_then(|ids| ids.into_iter().next())
        {
            if let Some(found) = targets.iter().find(|t| t.block == first_selected) {
                return Some(*found);
            }
            let leaf = self.model.doc.first_leaf_in(first_selected).block;
            let mapped = super::command::actionable_block_for_leaf_in_doc(&self.model.doc, leaf)?;
            return targets.iter().find(|t| t.block == mapped).copied();
        }
        None
    }

    fn ensure_handle_targets(&self, frame: &FrameLayout) {
        if frame.handle_targets_cache.borrow().is_some() {
            return;
        }
        let doc = &self.model.doc;
        let mut out: Vec<BlockHandleTarget> = Vec::with_capacity(frame.leaves.len());
        let mut index_by_block: std::collections::HashMap<BlockId, usize> =
            std::collections::HashMap::with_capacity(frame.leaves.len());
        for leaf in &frame.leaves {
            let Some(block) = super::command::actionable_block_for_leaf_in_doc(doc, leaf.info.block)
            else {
                continue;
            };
            let b = leaf.bounds();
            if let Some(&ix) = index_by_block.get(&block) {
                out[ix].bounds = out[ix].bounds.union(&b);
            } else {
                let kind = doc
                    .kind(block)
                    .map(super::kind::BlockKindData::public)
                    .unwrap_or(BlockKind::Paragraph);
                let turn_kind = block_turn_target_in_doc(doc, block);
                let is_footnote = matches!(doc.kind(block), Some(BlockKindData::Footnote { .. }));
                let col_id = self.model.columns_of_block(block).map(|(_, col)| col);
                let column_bounds = col_id.and_then(|c| frame.column_boxes.get(&c).copied());
                index_by_block.insert(block, out.len());
                out.push(BlockHandleTarget {
                    block,
                    turn_kind,
                    kind,
                    is_footnote,
                    in_column: col_id.is_some(),
                    column_bounds,
                    bounds: b,
                    first_line_bounds: b,
                });
            }
        }
        *frame.handle_targets_cache.borrow_mut() = Some(out);
    }

    /// Returns the layout width of `block`'s immediate container (its `Column`
    /// width if inside multi-column, else the editor's content width). Used by
    /// adaptive cards such as web bookmarks to collapse side covers in narrow columns.
    pub fn block_container_width(&self, block: BlockId) -> Option<Pixels> {
        let frame = self.frame.borrow();
        if let Some((cols_id, col_id)) = self.model.columns_of_block(block) {
            if let Some(col_b) = frame.column_boxes.get(&col_id) {
                return Some(col_b.size.width);
            }
            if let Some(content) = frame.content {
                let cols = self.model.doc.children(cols_id);
                let n = cols.len().max(1);
                let gutters = px(COLUMN_GUTTER_PX) * (n.saturating_sub(1) as f32);
                let usable = (content.size.width - gutters).max(px(0.));
                let ratio = self.effective_column_width(col_id) as f32
                    / super::kind::COLUMN_WIDTH_TOTAL as f32;
                return Some(usable * ratio);
            }
        }
        frame.content.map(|c| c.size.width)
    }

    pub fn columns_of_block(&self, block: BlockId) -> Option<(BlockId, BlockId)> {
        self.model.columns_of_block(block)
    }

    pub fn insert_columns(&mut self, count: usize, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        self.edit(
            EditOrigin::Command("insert_columns"),
            |m| m.insert_columns(count).map(|_| ()),
            cx,
        );
    }

    pub fn unwrap_columns(&mut self, columns_id: BlockId, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        self.edit(
            EditOrigin::Command("unwrap_columns"),
            |m| m.unwrap_columns(columns_id).map(|_| ()),
            cx,
        );
        self.reveal.set(false);
        self.scroll_glide.borrow_mut().cancel();
    }

    pub fn move_block_out_of_column(&mut self, block: BlockId, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        self.edit(
            EditOrigin::Command("move_block_out_of_column"),
            |m| m.move_block_out_of_column(block).map(|_| ()),
            cx,
        );
        self.reveal.set(false);
        self.scroll_glide.borrow_mut().cancel();
    }

    pub fn equalize_columns(&mut self, columns_id: BlockId, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let cols: Vec<BlockId> = self.model.doc.children(columns_id).to_vec();
        if cols.len() < 2 {
            return;
        }
        let from: Vec<(BlockId, u16)> = cols
            .iter()
            .map(|&c| (c, self.effective_column_width(c)))
            .collect();
        let equal = super::kind::equal_column_widths(cols.len());
        let to: Vec<(BlockId, u16)> = cols.into_iter().zip(equal).collect();
        if from == to {
            return;
        }
        self.column_width_anim = Some(ColumnWidthAnim {
            columns_id,
            from,
            to,
            started_at: std::time::Instant::now(),
        });
        self.edit(
            EditOrigin::Command("equalize_columns"),
            |m| m.equalize_columns(columns_id).map(|_| ()),
            cx,
        );
        self.reveal.set(false);
        self.scroll_glide.borrow_mut().cancel();
    }

    pub(crate) fn column_width_anim_progress(&self, reduce_motion: bool) -> Option<(BlockId, f32)> {
        let anim = self.column_width_anim.as_ref()?;
        if reduce_motion {
            return None;
        }
        let elapsed = anim.started_at.elapsed().as_secs_f32() * 1000.0;
        if elapsed >= COLUMN_WIDTH_ANIM_MS {
            return None;
        }
        let t = (elapsed / COLUMN_WIDTH_ANIM_MS).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        Some((anim.columns_id, eased))
    }

    pub(crate) fn effective_column_width(&self, col_id: BlockId) -> u16 {
        if let Some(drag) = &self.column_resize {
            if drag.left_col == col_id {
                return drag.preview_left;
            }
            if drag.right_col == col_id {
                return drag.preview_right;
            }
        }
        if let Some(anim) = &self.column_width_anim {
            let elapsed = anim.started_at.elapsed().as_secs_f32() * 1000.0;
            if elapsed < COLUMN_WIDTH_ANIM_MS {
                let t = (elapsed / COLUMN_WIDTH_ANIM_MS).clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - t).powi(3);
                if let (Some((_, a)), Some((_, b))) = (
                    anim.from.iter().find(|(id, _)| *id == col_id),
                    anim.to.iter().find(|(id, _)| *id == col_id),
                ) {
                    return ((*a as f32) + ((*b as f32) - (*a as f32)) * eased).round() as u16;
                }
            }
        }
        match self.model.doc.kind(col_id) {
            Some(BlockKindData::Column { width }) => *width,
            _ => 500,
        }
    }

    pub(crate) fn active_column_resize_label(&self) -> Option<(Point<Pixels>, SharedString)> {
        let drag = self.column_resize.as_ref()?;
        let frame = self.frame.borrow();
        let left_b = frame.column_boxes.get(&drag.left_col)?;
        let right_b = frame.column_boxes.get(&drag.right_col)?;
        let mid_x = (left_b.right() + right_b.left()) / 2.;
        let top_y = left_b.top().min(right_b.top());
        let fmt = |w: u16| -> String {
            if w % 10 == 0 {
                format!("{}%", w / 10)
            } else {
                format!("{}.{}%", w / 10, w % 10)
            }
        };
        Some((
            point(mid_x, top_y),
            format!("{} · {}", fmt(drag.preview_left), fmt(drag.preview_right)).into(),
        ))
    }

    pub fn is_column_resizing(&self) -> bool {
        self.column_resize.is_some()
    }

    pub(crate) fn start_column_resize(
        &mut self,
        columns_id: BlockId,
        left_col: BlockId,
        right_col: BlockId,
        start_x: Pixels,
        usable_width: Pixels,
        cx: &mut Context<Self>,
    ) {
        if self.readonly || usable_width <= px(0.) {
            return;
        }
        self.column_width_anim = None;
        let initial_left = self.effective_column_width(left_col);
        let initial_right = self.effective_column_width(right_col);
        self.end_composition();
        self.dragging = false;
        self.marquee = None;
        self.block_drag = None;
        self.column_resize = Some(ColumnResize {
            columns_id,
            left_col,
            right_col,
            start_x,
            usable_width,
            initial_left,
            initial_right,
            preview_left: initial_left,
            preview_right: initial_right,
        });
        cx.notify();
    }

    pub(crate) fn move_column_resize(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.column_resize.as_mut() else {
            return false;
        };
        let total = drag.initial_left + drag.initial_right;
        let usable_f = f32::from(drag.usable_width).max(1.0);
        let px_min_units = ((MIN_COLUMN_PX / usable_f) * super::kind::COLUMN_WIDTH_TOTAL as f32)
            .ceil() as u16;
        let min_units = super::kind::MIN_COLUMN_WIDTH_UNITS
            .max(px_min_units)
            .min(total / 2);
        let dx = f32::from(at.x - drag.start_x);
        let delta_units = ((dx / usable_f) * super::kind::COLUMN_WIDTH_TOTAL as f32).round() as i32;
        let next_left = (drag.initial_left as i32 + delta_units)
            .clamp(min_units as i32, (total - min_units) as i32) as u16;
        let next_right = total - next_left;
        if next_left == drag.preview_left && next_right == drag.preview_right {
            return true;
        }
        drag.preview_left = next_left;
        drag.preview_right = next_right;
        let path = self.model.doc.path(drag.columns_id);
        self.invalidate_fold_height(&path);
        cx.notify();
        true
    }

    pub(crate) fn finish_column_resize(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.column_resize.take() else {
            return;
        };
        let path = self.model.doc.path(drag.columns_id);
        self.invalidate_fold_height(&path);
        if drag.preview_left == drag.initial_left && drag.preview_right == drag.initial_right {
            cx.notify();
            return;
        }
        self.edit(
            EditOrigin::Command("resize_columns"),
            |m| {
                m.set_column_widths(
                    drag.columns_id,
                    &[
                        (drag.left_col, drag.preview_left),
                        (drag.right_col, drag.preview_right),
                    ],
                )
                .map(|_| ())
            },
            cx,
        );
        // Keep the viewport anchored where the user adjusted the columns.
        self.reveal.set(false);
        self.scroll_glide.borrow_mut().cancel();
    }

    pub(crate) fn cancel_column_resize(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.column_resize.take() else {
            return false;
        };
        let path = self.model.doc.path(drag.columns_id);
        self.invalidate_fold_height(&path);
        cx.notify();
        true
    }

    /// Viewport-local actionable block targets in document order: each visible
    /// list item or footnote is its own target, while other blocks map to their
    /// top-level block.
    pub(crate) fn handle_targets(&self) -> Vec<BlockHandleTarget> {
        let frame = self.frame.borrow();
        self.ensure_handle_targets(&frame);
        frame
            .handle_targets_cache
            .borrow()
            .clone()
            .unwrap_or_default()
    }

    /// Convert `block` (a `ListItem` or top-level block) to `to`.
    /// When `block` belongs to an active multi-block selection, converts the whole selection.
    pub fn turn_block_into(
        &mut self,
        block: BlockId,
        to: BlockTurnTarget,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        let in_block_selection = self.model.selected_block_targets().is_some_and(|slice| {
            slice.contains(&block)
                || self
                    .model
                    .doc
                    .path(block)
                    .iter()
                    .any(|ancestor| slice.contains(ancestor))
        });
        if in_block_selection {
            let _ = self.run(EditorCommand::TurnInto(to), cx);
        } else {
            self.edit(
                EditOrigin::Command("turn_into"),
                |m| m.turn_block_into(block, to).map(|_| ()),
                cx,
            );
        }
    }

    /// Whether the handle's list item has a previous sibling to nest under.
    pub fn can_indent_list_item(&self, item: BlockId) -> bool {
        self.model.can_indent_list_item(item)
    }

    /// Adjust the handle's whole list item. Tab and Shift+Tab may instead edit
    /// a code line or lift a trailing paragraph according to the caret.
    pub fn change_list_item_indent(&mut self, item: BlockId, outdent: bool, cx: &mut Context<Self>) {
        if self.readonly || !matches!(self.model.doc.kind(item), Some(BlockKindData::ListItem { .. }))
        {
            return;
        }
        self.end_composition();
        let origin = EditOrigin::Command(if outdent { "outdent" } else { "indent" });
        let revision = self.model.revision();
        let motion = self.list_indent_motion_from(self.model.doc.first_leaf_in(item).block, cx);
        self.edit(
            origin,
            |model| {
                if outdent {
                    model.outdent_list_item(item, None)
                } else {
                    model.indent_list_item(item)
                }
                .map(|_| ())
            },
            cx,
        );
        if self.model.revision() != revision {
            self.list_indent_motion = motion;
        }
    }

    /// Sample the last painted column before the structural edit.
    fn list_indent_motion_from(&self, leaf: BlockId, cx: &App) -> Option<ListIndentMotion> {
        if cx.reduce_motion() {
            return None;
        }
        let frame = self.frame.borrow();
        Some(ListIndentMotion {
            leaf,
            from: frame.leaf(leaf)?.bounds().left() - frame.content?.left(),
            started_at: cx.background_executor().now(),
        })
    }

    /// Duplicate `block` (a `ListItem` or top-level block) immediately below itself.
    pub fn duplicate_block(&mut self, block: BlockId, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        self.edit(
            EditOrigin::Command("duplicate_block"),
            |m| m.duplicate_block(block).map(|_| ()),
            cx,
        );
    }

    /// Delete `block` (a `ListItem` or top-level block), or the active block selection if it contains `block`.
    pub fn delete_block_target(&mut self, block: BlockId, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let in_block_selection = self
            .model
            .selected_block_targets()
            .is_some_and(|slice| slice.contains(&block));
        if in_block_selection {
            let _ = self.run(EditorCommand::DeleteSelection, cx);
        } else {
            self.edit(
                EditOrigin::Command("delete_block"),
                |m| m.delete_block_target(block).map(|_| ()),
                cx,
            );
        }
    }

    /// Returns `(top_block_id, representative_kind, window_bounds)` for the hovered or active top-level block.
    pub fn top_block_at_or_active(
        &self,
        mouse: Option<Point<Pixels>>,
    ) -> Option<(BlockId, BlockKind, Bounds<Pixels>)> {
        use gpui::px;
        let blocks = self.top_level_bounds();
        let hovered = mouse.and_then(|at| {
            let ix = blocks.partition_point(|(_, _, bounds)| bounds.bottom() + px(4.) < at.y);
            blocks.get(ix).filter(|(_, _, b)| {
                at.y >= b.top() - px(4.)
                    && at.y <= b.bottom() + px(4.)
                    && at.x >= b.left() - px(88.)
                    && at.x <= b.right() + px(16.)
            })
        });
        let chosen = if mouse.is_some()
            && let Some((_, id, b)) = hovered
        {
            Some((*id, *b))
        } else if let Some(caret) = self.model.caret() {
            let top = self.model.doc.path(caret.block).get(1).copied()?;
            blocks
                .iter()
                .find(|(_, id, _)| *id == top)
                .map(|(_, id, b)| (*id, *b))
        } else {
            None
        }?;
        let kind = self
            .model
            .doc
            .kind(chosen.0)
            .map(super::kind::BlockKindData::public)
            .unwrap_or(BlockKind::Paragraph);
        Some((chosen.0, kind, chosen.1))
    }

    /// Places the caret in the first leaf of `top_block` and executes `command`.
    pub fn run_on_top_block(
        &mut self,
        top_block: BlockId,
        command: EditorCommand,
        cx: &mut Context<Self>,
    ) {
        let leaf_id = self
            .model
            .document()
            .leaves()
            .find(|l| self.model.doc.path(l.id()).contains(&top_block))
            .map(|l| l.id());
        if let Some(leaf_id) = leaf_id {
            let _ = self
                .model
                .set_selection(BlockSelection::caret(BlockPosition::new(leaf_id, 0)));
            self.selection_changed(cx);
        }
        let _ = self.run(command, cx);
    }

    /// Deletes the given top-level block.
    pub fn delete_top_block(&mut self, top_block: BlockId, cx: &mut Context<Self>) {
        let _ = self.model.set_selection(BlockSelection::Blocks {
            anchor: top_block,
            head: top_block,
        });
        let _ = self.run(EditorCommand::DeleteSelection, cx);
    }

    /// Document revision; bumped by every committed transaction.
    pub fn revision(&self) -> u64 {
        self.model.revision()
    }

    pub fn perf_stats(&self) -> BlockEditorPerfStats {
        BlockEditorPerfStats {
            revision: self.model.revision(),
            structure_revision: self.model.structure_revision(),
            projected_nodes: self.projection.built(),
            rendered_units: self.cull.borrow().rendered,
            layout_leaves: self.frame.borrow().leaves.len(),
        }
    }

    /// The current selection.
    pub fn selection(&self) -> &BlockSelection {
        self.model.selection()
    }

    /// Kind of the text block holding the caret, if any.
    pub fn block_kind_at_caret(&self) -> Option<BlockKind> {
        self.model.block_kind_at_caret()
    }

    /// Override caret, selection and composition colours (`BlockEditorStyle`).
    pub fn set_editor_style(&mut self, style: BlockEditorStyle, cx: &mut Context<Self>) {
        self.style = style;
        cx.notify();
    }

    /// The editor style overrides in effect.
    pub fn editor_style(&self) -> &BlockEditorStyle {
        &self.style
    }

    /// Change one code block's language without moving the selection or editing its text.
    pub fn set_code_language(
        &mut self,
        block: BlockId,
        language: Option<String>,
        cx: &mut Context<Self>,
    ) {
        use super::kind::BlockKindData;
        let Some(BlockKindData::CodeBlock { meta, .. }) = self.model.doc.kind(block) else {
            return;
        };
        let kind = BlockKindData::CodeBlock {
            lang: language.filter(|lang| !lang.is_empty()).map(Into::into),
            meta: meta.clone(),
        };
        self.end_composition();
        self.edit(EditOrigin::Command("code_language"), |model| {
            model.transact(EditOrigin::Command("code_language"), |tx| {
                tx.set_kind(block, kind)?;
                // Metadata changes retain the selection and share normal undo/save events.
                Ok(None)
            }).map(|_| ())
        }, cx);
    }

    /// Change code presentation without editing the document or its undo history.
    pub fn set_code_styles(
        &mut self,
        inline: gpui::StyleRefinement,
        block: gpui::StyleRefinement,
        cx: &mut Context<Self>,
    ) {
        if self.inline_code_style == inline && self.block_code_style == block {
            return;
        }
        self.inline_code_style = inline;
        self.block_code_style = block;
        // Font changes can rewrap off-screen blocks; their measured heights are stale.
        *self.cull.borrow_mut() = Default::default();
        cx.notify();
    }

    /// Override paragraph spacing and heading styles for the rendered document.
    pub fn set_typography_styles<F>(
        &mut self,
        paragraph_gap: gpui::Rems,
        heading_style: F,
        cx: &mut Context<Self>,
    ) where
        F: Fn(u8) -> gpui::StyleRefinement + Send + Sync + 'static,
    {
        self.paragraph_gap = Some(paragraph_gap);
        self.heading_style = Some(Arc::new(heading_style));
        *self.cull.borrow_mut() = Default::default();
        cx.notify();
    }

    /// Register callout badge titles and colors reused by foldable `[!name]-`/`[!name]+` blocks.
    pub fn set_callout_styles(
        &mut self,
        styles: impl IntoIterator<Item = super::style::CalloutStyle>,
        cx: &mut Context<Self>,
    ) {
        self.callout_styles.clear();
        self.model.callout_names.clear();
        for mut style in styles {
            let key: SharedString = style.name.to_ascii_lowercase().into();
            style.name = key.clone();
            if !self.model.callout_names.contains(&key) {
                self.model.callout_names.push(key.clone());
            }
            self.callout_styles.insert(key, style);
        }
        *self.cull.borrow_mut() = Default::default();
        cx.notify();
    }

    /// Editing and document export must shape the same glyphs and line breaks.
    pub(crate) fn render_context(&self, cx: &App) -> RenderContext {
        let mut context = crate::style::markdown_render_context(cx).on_link_click(|_, _, _, _| {});
        if let Some(resolver) = self.image_source.clone() {
            context = context.with_image_source(move |uri| resolver(uri));
        }
        let mut inline_code_style = self.inline_code_style.clone();
        // Keep `inline_code_style.background` unset so `gpui-base` lets `<mark>`
        // highlights override the default inline-code pill fill.
        let inline_code_bg = inline_code_style
            .background
            .as_ref()
            .and_then(|fill| fill.color())
            .and_then(|bg| bg.as_solid());
        if inline_code_bg.is_some() {
            inline_code_style.background = None;
        }
        let mut style = context.style().clone();
        if let Some(bg) = inline_code_bg {
            let mut inline_code = style.inline_code();
            inline_code.background_color = Some(bg);
            style = style.with_code_background(bg).with_inline_code(inline_code);
        }
        let mut style = style
            .with_inline_code_style(inline_code_style)
            .with_code_block(self.block_code_style.clone());
        if let Some(gap) = self.paragraph_gap {
            style = style.with_paragraph_gap(gap);
        }
        if let Some(heading) = &self.heading_style {
            let heading = heading.clone();
            style = style.with_heading(move |level| heading(level));
        }
        context.with_style(style)
    }

    /// The scroll container the editor sits in (its `track_scroll` handle).
    /// With one set, the caret is scrolled into view after it moves; blocks
    /// outside the container's visible area are culled either way.
    pub fn set_scroll_handle(&mut self, handle: gpui::ScrollHandle) {
        self.scroll_handle = Some(handle);
    }

    /// Projects the host palette onto the sticky horizontal scrollbar.
    pub fn set_scrollbar_theme(&mut self, theme: folio_ui::ScrollbarTheme) {
        self.scrollbar_theme = Some(theme);
    }

    pub fn scrollbar_theme(&self) -> Option<folio_ui::ScrollbarTheme> {
        self.scrollbar_theme
    }

    /// Whether edits are blocked (navigation and selection still work).
    pub fn is_readonly(&self) -> bool {
        self.readonly
    }

    /// Block or allow edits.
    pub fn set_readonly(&mut self, readonly: bool, cx: &mut Context<Self>) {
        self.readonly = readonly;
        self.image_resize = None;
        self.image_caption_edit = None;
        self.reset_code_preview_selection();
        cx.notify();
    }

    /// Whether the optional toolbar is hidden. Only matters when the host
    /// shows one (`component::BlockEditor::toolbar` or `EditorToolbar`).
    pub fn is_toolbar_hidden(&self) -> bool {
        self.toolbar_hidden
    }

    /// Hide or show the optional toolbar.
    pub fn set_toolbar_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        if self.toolbar_hidden != hidden {
            self.toolbar_hidden = hidden;
            cx.notify();
        }
    }

    pub(crate) fn on_toggle_toolbar(
        &mut self,
        _: &ToggleToolbar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_toolbar_hidden(!self.toolbar_hidden, cx);
    }

    /// Focus the editor.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    /// Set the selection; emits `SelectionChanged`.
    pub fn set_selection(
        &mut self,
        selection: BlockSelection,
        cx: &mut Context<Self>,
    ) -> Result<(), super::SelectionError> {
        self.model.set_selection(selection)?;
        self.selection_changed(cx);
        Ok(())
    }

    /// Select a navigation hit and align its caret near the top quarter of the viewport.
    pub fn navigate_to_selection(
        &mut self,
        selection: BlockSelection,
        cx: &mut Context<Self>,
    ) -> Result<(), super::SelectionError> {
        self.set_selection(selection, cx)?;
        self.navigation_jump.set(self.model.caret().map(|pos| pos.block));
        Ok(())
    }

    /// Run a model command as one transaction.
    pub fn run(
        &mut self,
        command: EditorCommand,
        cx: &mut Context<Self>,
    ) -> Result<bool, CommandError> {
        if self.readonly {
            return Ok(false);
        }
        let name = command_name(&command);
        self.end_composition();
        let revision = self.model.revision();
        let motion = if matches!(command, EditorCommand::Indent | EditorCommand::Outdent) {
            self.model
                .caret()
                .and_then(|pos| self.list_indent_motion_from(pos.block, cx))
        } else {
            None
        };
        let changed = self.model.run(command)?;
        if self.model.revision() != revision {
            self.after_edit(EditOrigin::Command(name), cx);
            self.list_indent_motion = motion;
        } else {
            // Stored-mark toggles change no text but show in the toolbar.
            cx.notify();
        }
        Ok(changed)
    }

    fn is_caret_in_viewport(&self) -> bool {
        let Some(handle) = self.scroll_handle.as_ref() else {
            return false;
        };
        let Some(pos) = self.model.caret() else {
            return false;
        };
        self.frame
            .borrow()
            .caret_bounds(pos, self.style.caret_width())
            .is_some_and(|caret| handle.bounds().contains(&caret.center()))
    }

    /// Undo the last transaction (or IME composition) group.
    pub fn undo(&mut self, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let caret_was_visible = self.is_caret_in_viewport();
        if let Some((spans, touches_table)) = self.model.undo_with_spans() {
            self.after_edit(EditOrigin::Undo, cx);
            if caret_was_visible && touches_table && !self.is_caret_in_viewport() {
                self.reveal.set(false);
            }
            self.edit_pulse = crate::support::EditPulse::new(spans, crate::support::PulseDirection::Backward);
        }
    }

    /// Redo the last undone group.
    pub fn redo(&mut self, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let caret_was_visible = self.is_caret_in_viewport();
        if let Some((spans, touches_table)) = self.model.redo_with_spans() {
            self.after_edit(EditOrigin::Redo, cx);
            if caret_was_visible && touches_table && !self.is_caret_in_viewport() {
                self.reveal.set(false);
            }
            self.edit_pulse = crate::support::EditPulse::new(spans, crate::support::PulseDirection::Forward);
        }
    }

    /// The document as plain text for assistive technology (D8): leaves in
    /// order, one per line, inline atoms dropped. Built at most once per
    /// revision, and only asked for while accessibility is active.
    pub(crate) fn accessible_value(&self) -> SharedString {
        let revision = self.model.revision();
        if let Some((cached, value)) = &*self.a11y_value.borrow()
            && *cached == revision
        {
            return value.clone();
        }
        let doc = &self.model.doc;
        let structure = doc.structure_revision;
        let leaf_text_clean = |id: BlockId| -> Option<String> {
            doc.leaf_text(id).map(|text| {
                if text.contains(super::inline::ATOM_CHAR) {
                    text.replace(super::inline::ATOM_CHAR, "")
                } else {
                    text.to_owned()
                }
            })
        };
        let mut cache = self.a11y_leaves.borrow_mut();
        let updated_incrementally = if let Some((cached_struct, cached_rev, leaf_texts)) =
            cache.as_mut()
            && *cached_struct == structure
            && leaf_texts.len() == doc.leaves().len()
            && let Some(edited) = doc.edited_leaves_since(*cached_rev)
        {
            for id in edited {
                if let Some(rank) = doc.order.rank(id) {
                    let ix = rank as usize;
                    if ix < leaf_texts.len() {
                        leaf_texts[ix] = leaf_text_clean(id);
                    }
                }
            }
            *cached_rev = revision;
            true
        } else {
            false
        };
        if !updated_incrementally {
            let texts: Vec<Option<String>> = doc
                .leaves()
                .iter()
                .map(|&id| leaf_text_clean(id))
                .collect();
            *cache = Some((structure, revision, texts));
        }
        let (_, _, leaf_texts) = cache.as_ref().expect("a11y leaf cache populated");
        let total_len: usize = leaf_texts
            .iter()
            .filter_map(Option::as_deref)
            .map(|s| s.len() + 1)
            .sum();
        let mut joined = String::with_capacity(total_len);
        let mut first = true;
        for text in leaf_texts.iter().filter_map(Option::as_deref) {
            if !first {
                joined.push('\n');
            }
            first = false;
            joined.push_str(text);
        }
        let value: SharedString = joined.into();
        *self.a11y_value.borrow_mut() = Some((revision, value.clone()));
        value
    }

    pub(crate) fn snapshot(&mut self) -> Rc<Snapshot> {
        self.projection
            .set_placeholders(self.image_policy == super::ImagePolicy::Placeholder);
        self.projection
            .set_image_override(self.active_image_override(), &self.model.doc);
        self.projection.snapshot(&self.model.doc)
    }

    pub(crate) fn project_block(
        &mut self,
        id: BlockId,
    ) -> Option<Rc<super::projection::ProjectedBlock>> {
        self.projection.block(&self.model.doc, id)
    }

    pub(crate) fn project_list_chunk(
        &mut self,
        id: BlockId,
        range: std::ops::Range<usize>,
    ) -> Option<Rc<super::projection::ProjectedBlock>> {
        self.projection.list_chunk(&self.model.doc, id, range)
    }

    pub(crate) fn trim_projection_cache(&mut self) {
        self.projection.trim_cache(&self.model.doc);
    }

    /// Release all cached projected block subtrees (used when a document tab is hidden).
    pub fn clear_projection_cache(&mut self) {
        self.projection.clear_projected_blocks();
    }

    pub(crate) fn is_fold_open(&self, id: BlockId) -> bool {
        match self.model.doc.kind(id) {
            Some(super::kind::BlockKindData::Fold { initially_open, .. }) => {
                self.fold_open.get(&id).copied().unwrap_or(*initially_open)
            }
            Some(super::kind::BlockKindData::CodeBlock { .. } | super::kind::BlockKindData::Table { .. })
                if self.content_folding => {
                self.fold_open.get(&id).copied().unwrap_or(true)
            }
            _ => true,
        }
    }

    fn reveal_fold_ancestors(&mut self, block: BlockId) -> bool {
        let path = self.model.doc.path(block);
        let mut changed = false;
        for pair in path.windows(2) {
            let fold = pair[0];
            if matches!(self.model.doc.kind(fold), Some(super::kind::BlockKindData::Fold { .. }))
                && self.model.doc.children(fold).first() != Some(&pair[1])
                && !self.is_fold_open(fold)
            {
                self.fold_open.insert(fold, true);
                // Explicit navigation needs body geometry in the very next frame.
                self.fold_motion.remove(&fold);
                changed = true;
            }
        }
        if changed {
            self.invalidate_fold_height(&path);
        }
        changed
    }

    pub(crate) fn invalidate_fold_height(&self, path: &[BlockId]) {
        let mut cull = self.cull.borrow_mut();
        // A top-level block or long-list chunk owns all nested fold heights.
        if let Some(index) = path.iter().find_map(|id| cull.index.unit_index(*id)) {
            let unit = cull.index.unit(index).id;
            // Keep the indexed height until prepaint measures the new layout.
            // Drop the cached measurement so a shorter block can replace it.
            cull.heights.remove(&unit);
        }
    }

    pub(crate) fn toggle_fold(&mut self, fold: BlockId, cx: &mut Context<Self>) {
        let open = self.is_fold_open(fold);
        if open {
            let doc = &self.model.doc;
            let selected = doc.resolve_selection(self.model.selection()).ok();
            let body = &doc.children(fold)[1..];
            let intersects = selected.is_some_and(|range| body.iter().any(|id| {
                let start = doc.first_leaf_in(*id);
                let end = doc.last_leaf_in(*id);
                doc.cmp_positions(range.start, end).is_ok_and(|o| o.is_le())
                    && doc.cmp_positions(range.end, start).is_ok_and(|o| o.is_ge())
            }));
            if intersects {
                let title = doc.children(fold)[0];
                let pos = BlockPosition::new(title, doc.leaf_len(title).unwrap_or(0));
                self.end_composition();
                self.model.set_selection(BlockSelection::caret(pos)).expect("fold title is editable");
                self.selection_changed(cx);
                // The clicked header already provides the viewport position.
                self.reveal.set(false);
            }
        }
        if self.model.doc.children(fold).len() > 1 {
            self.start_fold_motion(fold, open, None, cx);
        } else {
            self.fold_motion.remove(&fold);
        }
        self.fold_open.insert(fold, !open);
        self.invalidate_fold_height(&self.model.doc.path(fold));
        cx.notify();
    }

    fn start_fold_motion(
        &mut self,
        block: BlockId,
        was_open: bool,
        scroll_anchor: Option<FoldScrollAnchor>,
        cx: &App,
    ) {
        if !cx.reduce_motion() {
            let now = cx.background_executor().now();
            let from = self.fold_motion.get(&block)
                .and_then(|motion| motion.progress(was_open, now))
                .unwrap_or(if was_open { 1.0 } else { 0.0 });
            let scroll_anchor = scroll_anchor.map(|mut anchor| {
                anchor.start_progress = from;
                anchor
            });
            let duration = if scroll_anchor.is_some() {
                FoldMotion::SCROLL_ANCHOR_DURATION
            } else {
                FoldMotion::DURATION
            };
            self.fold_motion.insert(
                block,
                FoldMotion {
                    from,
                    started_at: now,
                    duration,
                    scroll_anchor,
                },
            );
        } else {
            self.fold_motion.remove(&block);
        }
    }

    fn clear_fold_scroll_anchors(&mut self) {
        for motion in self.fold_motion.values_mut() {
            motion.scroll_anchor = None;
        }
        self.fold_scroll_anchor_active.set(false);
    }

    pub(crate) fn toggle_content_fold(&mut self, block: BlockId, cx: &mut Context<Self>) {
        self.toggle_content_fold_with_anchor(block, None, cx);
    }

    pub(crate) fn collapse_code_from_bottom(
        &mut self,
        block: BlockId,
        measured_top: Pixels,
        cx: &mut Context<Self>,
    ) {
        if !self.is_fold_open(block) {
            return;
        }
        let mut scroll_anchor = None;
        if let Some(scroll) = self.scroll_handle()
            && measured_top < scroll.bounds().top()
        {
            self.scroll_glide.borrow_mut().cancel();
            self.reveal.set(false);
            self.navigation_jump.set(None);
            let offset = scroll.offset();
            let delta = scroll.bounds().top() - measured_top;
            let target_y = (offset.y + delta).min(px(0.));
            if cx.reduce_motion() {
                scroll.set_offset(point(offset.x, target_y));
            } else if (target_y - offset.y).abs() > px(0.5) {
                scroll_anchor = Some(FoldScrollAnchor {
                    start_y: offset.y,
                    target_y,
                    start_progress: 1.0,
                });
            }
        }
        self.toggle_content_fold_with_anchor(block, scroll_anchor, cx);
    }

    fn toggle_content_fold_with_anchor(
        &mut self,
        block: BlockId,
        scroll_anchor: Option<FoldScrollAnchor>,
        cx: &mut Context<Self>,
    ) {
        let open = self.is_fold_open(block);
        if open && self.head_anchor().is_some_and(|(anchor, head)| {
            self.content_fold_for_leaf(anchor.block) == Some(block)
                || self.content_fold_for_leaf(head.block) == Some(block)
        })
        {
            self.end_composition();
            self.model.set_selection(BlockSelection::Blocks { anchor: block, head: block })
                .expect("a folded block can be selected as a whole");
            self.selection_changed(cx);
            // The header remains visible, so collapsing needs no caret scroll.
            self.reveal.set(false);
        }
        if open && self.table_menu.as_ref().is_some_and(|menu| menu.table == block) {
            self.table_menu = None;
        }
        let animate_kind = match self.model.doc.kind(block) {
            Some(super::kind::BlockKindData::CodeBlock { .. }) => true,
            Some(super::kind::BlockKindData::Table { .. }) => {
                if open
                    && let Some(grid) = self.frame.borrow().grids.iter().find(|g| g.table == block)
                    && let Some(&(_, row0_bottom)) = grid.rows.first()
                {
                    let removed_h = (grid.bounds.bottom() - row0_bottom).max(px(0.));
                    let natural_h = self
                        .fold_body_heights
                        .lock()
                        .expect("fold body heights")
                        .get(&block)
                        .copied();
                    let header_h = natural_h
                        .map(|natural| (natural - removed_h).max(px(1.)))
                        .unwrap_or_else(|| (row0_bottom - grid.bounds.top() + px(1.)).max(px(1.)));
                    self.fold_collapsed_heights
                        .lock()
                        .expect("fold collapsed heights")
                        .insert(block, header_h);
                }
                self.model.doc.children(block).len() > 1
            }
            _ => false,
        };
        if animate_kind {
            self.start_fold_motion(block, open, scroll_anchor, cx);
        } else {
            self.fold_motion.remove(&block);
        }
        self.fold_open.insert(block, !open);
        self.invalidate_fold_height(&self.model.doc.path(block));
        cx.notify();
    }

    /// Return the fold whose hidden content contains this caret leaf.
    fn content_fold_for_leaf(&self, leaf: BlockId) -> Option<BlockId> {
        let doc = &self.model.doc;
        match doc.kind(leaf)? {
            super::kind::BlockKindData::CodeBlock { .. } => Some(leaf),
            super::kind::BlockKindData::TableCell | super::kind::BlockKindData::HtmlTableCell(_) => {
                let (row, _) = doc.index_in_parent(leaf).expect("table cell has a row");
                let (table, row_index) = doc.index_in_parent(row).expect("table row has a table");
                (row_index > 0).then_some(table)
            }
            _ => None,
        }
    }

    fn reveal_content_fold(&mut self, leaf: BlockId) -> bool {
        let Some(block) = self.content_fold_for_leaf(leaf).filter(|id| !self.is_fold_open(*id)) else {
            return false;
        };
        self.fold_open.insert(block, true);
        self.fold_motion.remove(&block);
        self.invalidate_fold_height(&self.model.doc.path(block));
        true
    }

    fn reveal_selection_folds(&mut self) {
        let blocks: Vec<_> = self.selection_ranges().into_iter().map(|(id, _)| id)
            .chain(self.head_anchor().into_iter().flat_map(|(a, h)| [a.block, h.block]))
            .collect();
        for block in blocks {
            self.reveal_fold_ancestors(block);
        }
        // Only endpoints need visible geometry. Copying across a folded block
        // can still include its full contents without expanding it.
        if self.content_folding && let Some((anchor, head)) = self.head_anchor() {
            self.reveal_content_fold(anchor.block);
            self.reveal_content_fold(head.block);
        }
    }

    fn reveal_delete_neighbour(&mut self, forward: bool) -> bool {
        let Some(pos) = self.model.caret() else { return false; };
        let len = self.model.doc.leaf_len(pos.block).unwrap_or(0);
        if (forward && pos.offset != len) || (!forward && pos.offset != 0) {
            return false;
        }
        let leaves = self.model.doc.leaves();
        let Some(ix) = self.model.doc.order.rank(pos.block).map(|r| r as usize) else { return false; };
        let next = if forward { leaves.get(ix + 1) } else { ix.checked_sub(1).and_then(|i| leaves.get(i)) };
        next.copied().is_some_and(|id| self.reveal_fold_ancestors(id) | self.reveal_content_fold(id))
    }

    /// Blocks that are always laid out: the selection ends, the IME
    /// composition, and their ancestors.
    pub(crate) fn pinned_blocks(&self) -> Vec<BlockId> {
        let doc = &self.model.doc;
        let mut ids = match self.model.selection() {
            BlockSelection::Text { anchor, head } => vec![anchor.block, head.block],
            BlockSelection::Blocks { anchor, head } | BlockSelection::Cells { anchor, head } => {
                vec![*anchor, *head]
            }
        };
        if let Some((block, _)) = self.marked_range() {
            ids.push(block);
        }
        // Every ancestor, so a chunk of a long list holding the caret's item
        // is pinned too.
        ids.into_iter().flat_map(|id| doc.path(id)).collect()
    }

    /// Per-leaf selected byte ranges, for painting.
    pub(crate) fn selection_ranges(&self) -> Vec<(BlockId, Range<usize>)> {
        if let Some(cells) = self.model.selected_cells() {
            return cells
                .into_iter()
                .flatten()
                .map(|c| (c, 0..self.model.doc.leaf_len(c).unwrap_or(0)))
                .collect();
        }
        let Ok(range) = self.model.doc.resolve_selection(self.model.selection()) else {
            return Vec::new();
        };
        if range.is_collapsed() {
            return Vec::new();
        }
        self.model
            .text_ranges(range)
            .into_iter()
            .map(|(id, lo, hi)| (id, lo..hi))
            .collect()
    }

    pub(crate) fn marked_range(&self) -> Option<(BlockId, Range<usize>)> {
        self.marked.as_ref().map(|m| (m.block, m.range.clone()))
    }

    /// Advance any active smooth scroll glide before layout so the scroll
    /// container paints the updated offset in the current frame (0-frame lag).
    /// Returns whether the glide still has remaining animation frames.
    pub fn advance_scroll_glide(&self, animate: bool) -> bool {
        let Some(handle) = self.scroll_handle.as_ref() else {
            self.scroll_glide.borrow_mut().cancel();
            return false;
        };
        if !self.scroll_glide.borrow().is_moving() {
            return false;
        }
        let offset = handle.offset();
        let current_y = f32::from(offset.y);
        let max_y = f32::from(handle.max_offset().y).max(0.0);
        let (next_y, moving) = self.scroll_glide.borrow_mut().step(
            current_y,
            -max_y,
            0.0,
            std::time::Instant::now(),
            animate,
        );
        if (next_y - current_y).abs() > 0.05 {
            handle.set_offset(point(offset.x, px(next_y)));
        }
        self.glide_stepped_this_frame.set(true);
        moving
    }

    /// Immediately apply mouse-wheel scrolling with zero animation lag.
    /// Cancels any active navigation/follow glide so wheel input takes over
    /// instantaneously on the current frame.
    pub fn instant_wheel_scroll(&mut self, delta_y: Pixels, cx: &mut Context<Self>) -> bool {
        let Some(handle) = self.scroll_handle.clone() else {
            return false;
        };
        let max_y = f32::from(handle.max_offset().y).max(0.0);
        if max_y <= 0.5 || delta_y.abs() <= px(0.01) {
            return false;
        }
        let offset = handle.offset();
        let current_y = f32::from(offset.y);
        let next_y = (current_y + f32::from(delta_y)).clamp(-max_y, 0.0);
        self.scroll_glide.borrow_mut().cancel();
        self.clear_fold_scroll_anchors();
        self.reveal.set(false);
        self.navigation_jump.set(None);
        if (next_y - current_y).abs() <= 0.05 {
            return false;
        }
        handle.set_offset(point(offset.x, px(next_y)));
        cx.notify();
        true
    }

    /// Smoothly glide discrete mouse-wheel notches along the vertical scroll handle.
    pub fn smooth_wheel_scroll(&mut self, delta_y: Pixels, cx: &mut Context<Self>) -> bool {
        let Some(handle) = self.scroll_handle.as_ref() else {
            return false;
        };
        let max_y = f32::from(handle.max_offset().y).max(0.0);
        if max_y <= 0.5 || delta_y.abs() <= px(0.01) {
            return false;
        }
        let current_y = f32::from(handle.offset().y);
        self.clear_fold_scroll_anchors();
        self.reveal.set(false);
        self.navigation_jump.set(None);
        self.scroll_glide.borrow_mut().wheel(
            current_y,
            f32::from(delta_y),
            -max_y,
            0.0,
            std::time::Instant::now(),
        );
        // Apply the initial step immediately so Frame 1 renders the new scroll
        // offset without waiting for post-prepaint deferral.
        self.advance_scroll_glide(!cx.reduce_motion());
        cx.notify();
        true
    }

    /// Whether the pointer is currently held in a text selection drag.
    pub fn is_pointer_dragging(&self) -> bool {
        self.dragging
    }

    /// Whether the most recent selection change originated from pointer input.
    pub fn selection_from_pointer(&self) -> bool {
        self.selection_by_pointer
    }

    /// Cancel any active smooth scroll glide (e.g., when precision touchpad or scrollbar takes over).
    pub fn cancel_smooth_scroll(&mut self) {
        self.scroll_glide.borrow_mut().cancel();
        self.clear_fold_scroll_anchors();
    }

    pub(crate) fn show_caret(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.is_focused(window) && self.blink_cursor.read(cx).visible()
    }

    // ---- internal edit plumbing -------------------------------------------

    fn after_edit(&mut self, origin: EditOrigin, cx: &mut Context<Self>) {
        self.list_indent_motion = None;
        self.image_resize = None;
        self.armed_delete = None;
        self.selection_ladder.clear();
        self.navigation_jump.set(None);
        self.selection_by_pointer = false;
        if !matches!(origin, EditOrigin::Undo | EditOrigin::Redo) {
            self.edit_pulse = None;
        }
        if matches!(origin, EditOrigin::Paste)
            && let Some(pos) = self.model.caret()
            && let Some(text) = self.model.doc.leaf_text(pos.block)
        {
            let start = pos.offset.saturating_sub(1);
            let mut s = start.min(text.len());
            while s > 0 && !text.is_char_boundary(s) {
                s -= 1;
            }
            self.edit_pulse = crate::support::EditPulse::new(
                vec![(pos.block, s..pos.offset.min(text.len()))],
                crate::support::PulseDirection::Forward,
            );
        }
        self.sanitize_code_preview_source();
        if self.code_preview_source.is_some() {
            self.code_preview_source = self.selection_preview_block();
        } else {
            self.reset_code_preview_selection();
        }
        // Metadata-only changes triggered from a block's header (e.g. code
        // language picker) do not move the caret; revealing an off-screen caret
        // would jump the viewport away from the block the user just updated.
        if !matches!(origin, EditOrigin::Command("code_language")) {
            self.reveal_selection_folds();
            self.reveal.set(true);
        }
        self.goal_x = None;
        self.pause_blink(cx);
        cx.emit(BlockEditorEvent::Changed {
            revision: self.model.revision(),
            origin,
        });
        cx.emit(BlockEditorEvent::SelectionChanged);
        cx.notify();
    }

    fn selection_preview_block(&self) -> Option<BlockId> {
        let BlockSelection::Text { anchor, head } = self.model.selection() else {
            return None;
        };
        (anchor.block == head.block && self.code_preview_matches(head.block)).then_some(head.block)
    }

    fn reset_code_preview_selection(&mut self) {
        self.code_preview_source = None;
        if let Some(block) = self.selection_preview_block()
            && !matches!(
                self.model.doc.kind(block),
                Some(super::kind::BlockKindData::FrontMatter { .. })
            )
        {
            let _ = self.model.set_selection(BlockSelection::Blocks {
                anchor: block,
                head: block,
            });
        }
    }

    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        let prev_source = self.code_preview_source;
        self.selection_by_pointer = self.dragging;
        self.image_resize = None;
        self.armed_delete = None;
        if !self.in_ladder {
            self.selection_ladder.clear();
        }
        self.navigation_jump.set(None);
        self.sanitize_code_preview_source();
        if let Some(block) = self.selection_preview_block() {
            if self.readonly || self.code_preview_hides_source(block) {
                let _ = self.model.set_selection(BlockSelection::Blocks {
                    anchor: block,
                    head: block,
                });
                self.code_preview_source = None;
            } else {
                self.code_preview_source = Some(block);
            }
        } else {
            self.code_preview_source = None;
        }
        if let Some(prev) = prev_source
            && self.code_preview_source != Some(prev)
            && self.remove_if_empty_frontmatter(prev, cx)
        {
            return;
        }
        self.reveal_selection_folds();
        self.reveal.set(!self.is_marquee_active());
        self.pause_blink(cx);
        cx.emit(BlockEditorEvent::SelectionChanged);
        cx.notify();
    }

    pub(crate) fn pause_blink(&mut self, cx: &mut Context<Self>) {
        self.blink_cursor.update(cx, |b, cx| b.pause(cx));
    }

    pub(crate) fn edit_html_table_line(
        &mut self,
        block: BlockId,
        line: super::TableLine,
        edit: super::TableEdit,
        cx: &mut Context<Self>,
    ) {
        self.edit(EditOrigin::Command("html_table_edit"), |model| {
            model.edit_html_table(block, line, edit).map(|_| ())
        }, cx);
    }

    pub(crate) fn edit(
        &mut self,
        origin: EditOrigin,
        f: impl FnOnce(&mut BlockEditorModel) -> Result<(), CommandError>,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        let revision = self.model.revision();
        // Errors (e.g. typing into a code block, Phase 4) leave the document
        // untouched; the spike ignores them.
        let _ = f(&mut self.model);
        if self.model.revision() != revision {
            self.after_edit(origin, cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn end_composition(&mut self) {
        self.marked = None;
        if std::mem::take(&mut self.composition_open) {
            self.model.history.commit_transaction();
        }
    }

    /// Whether an IME undo group is open (tests: it must never leak).
    #[cfg(test)]
    pub(crate) fn composition_open(&self) -> bool {
        self.composition_open
    }

    /// A whole-block selection collapses to its start or end.
    fn collapse_blocks(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        if !matches!(
            self.model.selection(),
            BlockSelection::Blocks { .. } | BlockSelection::Cells { .. }
        ) {
            return false;
        }
        if let Ok(range) = self.model.doc.resolve_selection(self.model.selection()) {
            let mut target = if forward { range.end } else { range.start };
            if self.code_preview_hides_source(target.block) {
                let leaves = self.model.doc.leaves();
                if let Some(ix) = self.model.doc.order.rank(target.block).map(|r| r as usize) {
                    let adjacent = if forward {
                        leaves.get(ix + 1).copied()
                    } else {
                        ix.checked_sub(1).and_then(|prev| leaves.get(prev).copied())
                    };
                    if let Some(adj_block) = adjacent {
                        let offset = if forward {
                            0
                        } else {
                            self.model.doc.leaf_len(adj_block).unwrap_or(0)
                        };
                        target = BlockPosition::new(adj_block, offset);
                    } else {
                        return true;
                    }
                }
            }
            self.move_to(target, false, cx);
        }
        true
    }

    fn head_anchor(&self) -> Option<(BlockPosition, BlockPosition)> {
        match self.model.selection() {
            BlockSelection::Text { anchor, head } => Some((*anchor, *head)),
            BlockSelection::Blocks { .. } => None,
            BlockSelection::Cells { anchor, head } => {
                Some((BlockPosition::new(*anchor, 0), BlockPosition::new(*head, 0)))
            }
        }
    }

    fn move_to(&mut self, head: BlockPosition, extend: bool, cx: &mut Context<Self>) {
        let anchor = match (extend, self.head_anchor()) {
            (true, Some((anchor, _))) => anchor,
            _ => head,
        };
        self.end_composition();
        // A drag or Shift+arrow from one cell into another of the same table
        // selects cells, not text.
        let doc = &self.model.doc;
        let selection = match (
            super::table::table_of(doc, anchor.block),
            super::table::table_of(doc, head.block),
        ) {
            (Some(a), Some(b)) if a == b && anchor.block != head.block => BlockSelection::Cells {
                anchor: anchor.block,
                head: head.block,
            },
            _ => BlockSelection::Text { anchor, head },
        };
        let _ = self.model.set_selection(selection);
        self.selection_changed(cx);
    }

    /// One grapheme left/right, crossing leaf boundaries in document order.
    pub(crate) fn step_horizontal(&self, pos: BlockPosition, forward: bool) -> BlockPosition {
        let doc = &self.model.doc;
        let len = doc.leaf_len(pos.block).unwrap_or(0);
        if let Some(code) = doc.plain(pos.block) {
            let next = if forward {
                code[pos.offset..]
                    .chars()
                    .next()
                    .map(|c| pos.offset + c.len_utf8())
            } else {
                code[..pos.offset]
                    .chars()
                    .next_back()
                    .map(|c| pos.offset - c.len_utf8())
            };
            if let Some(offset) = next {
                return BlockPosition::new(pos.block, offset);
            }
        } else if let Some(inline) = doc.inline(pos.block) {
            let next = if forward {
                inline.next_grapheme(pos.offset)
            } else {
                inline.prev_grapheme(pos.offset)
            };
            if let Some(offset) = next.filter(|o| *o != pos.offset) {
                return BlockPosition::new(pos.block, offset);
            }
        } else if forward && pos.offset == 0 {
            return BlockPosition::new(pos.block, 1);
        } else if !forward && pos.offset == 1 {
            return BlockPosition::new(pos.block, 0);
        }
        let leaves = doc.leaves();
        let Some(ix) = doc.order.rank(pos.block).map(|r| r as usize) else {
            return pos;
        };
        let neighbour = if forward {
            leaves.get(ix + 1)
        } else {
            ix.checked_sub(1).and_then(|i| leaves.get(i))
        };
        match neighbour {
            Some(id) if forward => BlockPosition::new(*id, 0),
            Some(id) => BlockPosition::new(*id, doc.leaf_len(*id).unwrap_or(0)),
            None => BlockPosition::new(pos.block, if forward { len } else { 0 }),
        }
    }

    /// The next word boundary from `pos` (skip spaces, then a word); at a
    /// leaf edge, one step into the neighbouring leaf.
    fn step_word(&self, pos: BlockPosition, forward: bool) -> BlockPosition {
        let Some(text) = self.model.doc.leaf_text(pos.block) else {
            return self.step_horizontal(pos, forward);
        };
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let mut offset = pos.offset;
        if forward {
            let rest = &text[offset..];
            let mut it = rest.char_indices().peekable();
            while let Some((_, c)) = it.peek().copied()
                && !is_word(c)
            {
                it.next();
            }
            while let Some((_, c)) = it.peek().copied()
                && is_word(c)
            {
                it.next();
            }
            offset += it.peek().map(|(i, _)| *i).unwrap_or(rest.len());
        } else {
            let before = &text[..offset];
            let mut it = before.char_indices().rev().peekable();
            while let Some((_, c)) = it.peek().copied()
                && !is_word(c)
            {
                it.next();
            }
            let mut start = it.peek().map(|(i, c)| i + c.len_utf8()).unwrap_or(0);
            while let Some((i, c)) = it.peek().copied()
                && is_word(c)
            {
                start = i;
                it.next();
            }
            offset = if start < offset { start } else { 0 };
        }
        if offset == pos.offset {
            return self.step_horizontal(pos, forward);
        }
        self.model.doc.clamp(BlockPosition::new(pos.block, offset))
    }

    fn word(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        if self.collapse_blocks(forward, cx) {
            return;
        }
        let Some((_, head)) = self.head_anchor() else {
            return;
        };
        self.goal_x = None;
        let next = self.step_word(head, forward);
        self.move_to(next, extend, cx);
    }

    pub(crate) fn on_move_word_left(
        &mut self,
        _: &MoveWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.word(false, false, cx);
    }
    pub(crate) fn on_move_word_right(
        &mut self,
        _: &MoveWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.word(true, false, cx);
    }
    pub(crate) fn on_select_word_left(
        &mut self,
        _: &SelectWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.word(false, true, cx);
    }
    pub(crate) fn on_select_word_right(
        &mut self,
        _: &SelectWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.word(true, true, cx);
    }

    fn horizontal(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        if self.collapse_blocks(forward, cx) {
            return;
        }
        let Some((anchor, head)) = self.head_anchor() else {
            return;
        };
        self.goal_x = None;
        // Collapsing a range moves to its edge, like every text field.
        if !extend && anchor != head {
            let ord = self.model.doc.cmp_positions(anchor, head).ok();
            let pick_head = matches!(
                (forward, ord),
                (true, Some(std::cmp::Ordering::Less)) | (false, Some(std::cmp::Ordering::Greater))
            );
            let target = if pick_head { head } else { anchor };
            return self.move_to(target, false, cx);
        }
        if !extend
            && let Some(target) = self.column_edge_target(head, forward)
        {
            return self.move_to(target, false, cx);
        }
        let doc = &self.model.doc;
        if matches!(doc.kind(head.block), Some(super::kind::BlockKindData::HtmlTableCell(_)))
            && (if forward { doc.leaf_len(head.block) == Some(head.offset) } else { head.offset == 0 })
        {
            let table = self.model.table_of(head.block).expect("HTML cell parent table");
            let grid = super::html_table_model::Grid::new(doc, table);
            if let Some(cell) = grid.neighbour(head.block, false, forward) {
                let offset = if forward { 0 } else { doc.leaf_len(cell).expect("HTML cell length") };
                self.move_to(BlockPosition::new(cell, offset), extend, cx);
            }
            return;
        }
        let next = self.step_horizontal(head, forward);
        self.move_to(next, extend, cx);
    }

    fn vertical(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        if self.collapse_blocks(down, cx) {
            return;
        }
        let Some((_, head)) = self.head_anchor() else {
            return;
        };
        let leaves = self.model.doc.leaves();
        let Some(ix) = self.model.doc.order.rank(head.block).map(|r| r as usize) else {
            return;
        };
        // The model-adjacent caret leaf, which may be culled (no geometry).
        let adjacent = if down {
            leaves.get(ix + 1).copied()
        } else {
            ix.checked_sub(1).and_then(|i| leaves.get(i).copied())
        };
        let frame = self.frame.clone();
        let frame = frame.borrow();
        let laid_out = frame.caret_bounds(head, self.style.caret_width());
        let x = laid_out.map(|caret| *self.goal_x.get_or_insert(caret.origin.x));
        let visual = x.and_then(|x| frame.vertical(head, x, down));
        let current_table = super::table::table_of(&self.model.doc, head.block);
        if let Some(target) = self.column_vertical_target(head, down, visual, leaves, ix)
            && !extend
        {
            drop(frame);
            return self.move_to(target, false, cx);
        }
        if matches!(self.model.doc.kind(head.block), Some(super::kind::BlockKindData::HtmlTableCell(_)))
            && !visual.is_some_and(|position| position.block == head.block)
        {
            let table = current_table.expect("HTML cell parent table");
            let grid = super::html_table_model::Grid::new(&self.model.doc, table);
            if let Some(cell) = grid.neighbour(head.block, true, down) {
                let offset = frame.leaf(cell).zip(x).map_or(0, |(leaf, x)| {
                    let bounds = leaf.bounds();
                    let line = leaf.line_height() / 2.;
                    let y = if down { bounds.top() + line } else { bounds.bottom() - line };
                    leaf.offset_at(point(x, y))
                });
                drop(frame);
                self.move_to(BlockPosition::new(cell, offset), extend, cx);
                return;
            }
            // At the top or bottom edge of an HTML table: fall through to escape the table.
        }
        // When inside a table, the true model-adjacent leaf outside the table skips
        // sibling cells in the same table rather than jumping sideways to the previous/next cell.
        let outside_table = current_table.and_then(|table| {
            if down {
                leaves[ix + 1..]
                    .iter()
                    .copied()
                    .find(|&id| super::table::table_of(&self.model.doc, id) != Some(table))
            } else {
                leaves[..ix]
                    .iter()
                    .rev()
                    .copied()
                    .find(|&id| super::table::table_of(&self.model.doc, id) != Some(table))
            }
        });
        let head_is_atomic = matches!(
            self.model.doc.get(head.block).map(|e| &e.content),
            Some(super::document::BlockContent::Atom(_))
        );
        let target = match (visual, adjacent) {
            // Within the block, or into the laid-out adjacent leaf.
            (Some(t), _) if t.block == head.block => t,
            // Up/down inside the same table goes to the cell above/below.
            (Some(t), _)
                if current_table.is_some()
                    && super::table::table_of(&self.model.doc, t.block) == current_table =>
            {
                t
            }
            // Escaping past the top or bottom row of a table (Markdown or HTML).
            (vis, _) if current_table.is_some() => {
                if let Some(t) = vis
                    && outside_table.is_some_and(|o| o == t.block)
                {
                    t
                } else if let Some(o) = outside_table {
                    let offset = if down { 0 } else { self.model.doc.leaf_len(o).unwrap_or(0) };
                    BlockPosition::new(o, offset)
                } else if !extend {
                    drop(frame);
                    if down {
                        self.edit(
                            EditOrigin::Command("table_exit"),
                            |m| m.exit_table().map(|_| ()),
                            cx,
                        );
                    } else {
                        self.edit(
                            EditOrigin::Command("table_exit_above"),
                            |m| m.exit_table_above().map(|_| ()),
                            cx,
                        );
                    }
                    return;
                } else {
                    return;
                }
            }
            (Some(t), Some(next)) if t.block == next => t,
            // Into a culled (or not yet laid-out) leaf: model fallback.
            (_, Some(next)) => {
                let offset = if down { 0 } else { self.model.doc.leaf_len(next).unwrap_or(0) };
                BlockPosition::new(next, offset)
            }
            (_, None) if !extend && (head_is_atomic || self.model.doc.plain(head.block).is_some()) => {
                drop(frame);
                self.edit(
                    EditOrigin::Command("exit_block_edge"),
                    |m| m.exit_block_edge(down).map(|_| ()),
                    cx,
                );
                return;
            }
            (_, None) => {
                let doc = &self.model.doc;
                if down {
                    doc.last_caret()
                } else {
                    doc.first_caret()
                }
            }
        };
        drop(frame);
        let goal = self.goal_x;
        self.move_to(self.model.doc.clamp(target), extend, cx);
        self.goal_x = goal;
    }

    fn column_edge_target(&self, pos: BlockPosition, forward: bool) -> Option<BlockPosition> {
        let (columns, column) = self.model.columns_of_block(pos.block)?;
        let columns_children = self.model.doc.children(columns);
        let column_index = columns_children.iter().position(|id| *id == column)?;
        let at_edge = if forward {
            pos.offset == self.model.doc.leaf_len(pos.block).unwrap_or(0)
                && column_index + 1 == columns_children.len()
        } else {
            pos.offset == 0 && column_index == 0
        };
        if !at_edge {
            return None;
        }
        let leaves = self.model.doc.leaves();
        let ix = self.model.doc.order.rank(pos.block)? as usize;
        let outside = if forward {
            leaves[ix + 1..]
                .iter()
                .find(|id| self.model.columns_of_block(**id).is_none_or(|(id, _)| id != columns))
        } else {
            leaves[..ix]
                .iter()
                .rev()
                .find(|id| self.model.columns_of_block(**id).is_none_or(|(id, _)| id != columns))
        }?;
        let offset = if forward {
            0
        } else {
            self.model.doc.leaf_len(*outside).unwrap_or(0)
        };
        Some(BlockPosition::new(*outside, offset))
    }

    fn column_vertical_target(
        &self,
        pos: BlockPosition,
        down: bool,
        visual: Option<BlockPosition>,
        leaves: &[BlockId],
        ix: usize,
    ) -> Option<BlockPosition> {
        let (columns, _) = self.model.columns_of_block(pos.block)?;
        if visual.is_some_and(|target| self.model.columns_of_block(target.block).is_some_and(|(id, _)| id == columns)) {
            return None;
        }
        let outside = if down {
            leaves[ix + 1..]
                .iter()
                .copied()
                .find(|&id| self.model.columns_of_block(id).is_none_or(|(col, _)| col != columns))
        } else {
            leaves[..ix]
                .iter()
                .rev()
                .copied()
                .find(|&id| self.model.columns_of_block(id).is_none_or(|(col, _)| col != columns))
        }?;
        let offset = if down { 0 } else { self.model.doc.leaf_len(outside).unwrap_or(0) };
        Some(BlockPosition::new(outside, offset))
    }

    /// Home/End: the visual (soft-wrapped) line from the last frame, else
    /// the block edge.
    fn line_edge(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        if self.collapse_blocks(end, cx) {
            return;
        }
        let Some((_, head)) = self.head_anchor() else {
            return;
        };
        let target = self.visual_line_edge(head, end);
        self.goal_x = None;
        self.move_to(target, extend, cx);
    }

    /// Start or end of the visual (soft-wrapped) line holding `head`; the
    /// leaf's edge when it has no geometry.
    fn visual_line_edge(&self, head: BlockPosition, end: bool) -> BlockPosition {
        let target = self.frame.borrow().line_edge(head, end).unwrap_or_else(|| {
            let offset = if end {
                self.model.doc.leaf_len(head.block).unwrap_or(0)
            } else {
                0
            };
            BlockPosition::new(head.block, offset)
        });
        self.model.doc.clamp(target)
    }

    /// Where a D21 line delete stops: the visual line edge in text, the code
    /// line (between newlines) in a code block; always inside `head`'s leaf.
    fn delete_line_target(&self, head: BlockPosition, end: bool) -> BlockPosition {
        if let Some(code) = self.model.doc.plain(head.block) {
            let offset = if end {
                code[head.offset..]
                    .find('\n')
                    .map_or(code.len(), |i| head.offset + i)
            } else {
                code[..head.offset].rfind('\n').map_or(0, |i| i + 1)
            };
            return BlockPosition::new(head.block, offset);
        }
        let target = self.visual_line_edge(head, end);
        if target.block == head.block {
            target
        } else {
            head
        }
    }

    /// Where a D21 word delete stops: the word motion's boundary, but never
    /// past an inline atom (an adjacent atom is deleted on its own), and
    /// never outside `head`'s leaf.
    fn delete_word_target(&self, head: BlockPosition, forward: bool) -> BlockPosition {
        use super::inline::ATOM_CHAR;
        let Some(text) = self.model.doc.leaf_text(head.block) else {
            return head;
        };
        let adjacent = if forward {
            text[head.offset..].chars().next()
        } else {
            text[..head.offset].chars().next_back()
        };
        let atom = ATOM_CHAR.len_utf8();
        match adjacent {
            None => return head,
            Some(ATOM_CHAR) if forward => {
                return BlockPosition::new(head.block, head.offset + atom);
            }
            Some(ATOM_CHAR) => return BlockPosition::new(head.block, head.offset - atom),
            Some(_) => {}
        }
        let step = self.step_word(head, forward);
        if step.block != head.block {
            return head;
        }
        let offset = if forward {
            text[head.offset..step.offset]
                .find(ATOM_CHAR)
                .map_or(step.offset, |i| head.offset + i)
        } else {
            text[step.offset..head.offset]
                .rfind(ATOM_CHAR)
                .map_or(step.offset, |i| step.offset + i + atom)
        };
        self.model.doc.clamp(BlockPosition::new(head.block, offset))
    }

    /// D21: delete a word or to the line edge. A range (or block / cell
    /// selection) deletes just the selection; at the leaf's edge it is a
    /// plain Backspace / Delete, except in a table cell, where it does
    /// nothing.
    fn delete_by(&mut self, line: bool, forward: bool, cx: &mut Context<Self>) {
        self.end_composition();
        if self.readonly {
            return;
        }
        if self.reveal_delete_neighbour(forward) {
            cx.notify();
            return;
        }
        let origin = if forward {
            EditOrigin::DeleteForward
        } else {
            EditOrigin::Backspace
        };
        let head = match self.model.selection() {
            BlockSelection::Text { anchor, head } if anchor == head => *head,
            _ => return self.edit(origin, |m| m.delete(forward), cx),
        };
        let target = if line {
            self.delete_line_target(head, forward)
        } else {
            self.delete_word_target(head, forward)
        };
        if line {
            self.model.break_coalescing();
        }
        if target == head {
            if super::table::table_of(&self.model.doc, head.block).is_none() {
                self.edit(origin, |m| m.delete(forward), cx);
            }
        } else {
            let origin = if forward {
                EditOrigin::WordDelete
            } else {
                EditOrigin::WordBackspace
            };
            self.edit(origin, |m| m.delete_span(target, head, forward), cx);
        }
        if line {
            self.model.break_coalescing();
        }
    }

    /// D21 Option+Up/Down: the start / end of the block, or of the previous
    /// / next one when already there.
    fn paragraph_edge(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        if self.collapse_blocks(forward, cx) {
            return;
        }
        let Some((_, head)) = self.head_anchor() else {
            return;
        };
        let doc = &self.model.doc;
        let len = doc.leaf_len(head.block).unwrap_or(0);
        let mut pos = head;
        if (forward && pos.offset >= len) || (!forward && pos.offset == 0) {
            pos = self.step_horizontal(pos, forward);
        }
        let offset = if forward {
            doc.leaf_len(pos.block).unwrap_or(0)
        } else {
            0
        };
        let target = doc.clamp(BlockPosition::new(pos.block, offset));
        self.goal_x = None;
        self.move_to(target, extend, cx);
    }

    pub(crate) fn on_delete_word_left(
        &mut self,
        _: &DeleteWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_by(false, false, cx);
    }
    pub(crate) fn on_delete_word_right(
        &mut self,
        _: &DeleteWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_by(false, true, cx);
    }
    pub(crate) fn on_delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_by(true, false, cx);
    }
    pub(crate) fn on_delete_to_line_end(
        &mut self,
        _: &DeleteToLineEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_by(true, true, cx);
    }
    pub(crate) fn on_move_paragraph_start(
        &mut self,
        _: &MoveParagraphStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paragraph_edge(false, false, cx);
    }
    pub(crate) fn on_move_paragraph_end(
        &mut self,
        _: &MoveParagraphEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paragraph_edge(true, false, cx);
    }
    pub(crate) fn on_select_paragraph_start(
        &mut self,
        _: &SelectParagraphStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paragraph_edge(false, true, cx);
    }
    pub(crate) fn on_select_paragraph_end(
        &mut self,
        _: &SelectParagraphEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paragraph_edge(true, true, cx);
    }

    /// The link drawn under the window point `at`: its leaf, byte range
    /// and url.
    pub fn link_at(&self, at: Point<Pixels>) -> Option<(BlockId, Range<usize>, SharedString)> {
        let pos = {
            let frame = self.frame.borrow();
            let pos = frame.hit_test(at)?;
            if !frame.leaf(pos.block)?.bounds().contains(&at) {
                return None;
            }
            pos
        };
        let inline = self.model.doc.inline(pos.block)?;
        let url = inline.mark_after(pos.offset)?.link.as_ref()?.url.clone();
        let range = link_extent(inline, pos.offset, &url)?;
        Some((pos.block, range, url))
    }

    /// Window-space bounds covering an inline byte range inside `block`.
    pub fn link_span_window_bounds(
        &self,
        block: BlockId,
        range: Range<usize>,
    ) -> Option<Bounds<Pixels>> {
        let frame = self.frame.borrow();
        let width = self.style.caret_width();
        let start = frame.caret_bounds(BlockPosition::new(block, range.start), width)?;
        let end = frame.caret_bounds(BlockPosition::new(block, range.end), width)?;
        Some(start.union(&end))
    }

    /// The url of the link under the mouse, if any (D14 hover).
    pub fn hovered_link(&self) -> Option<&SharedString> {
        self.hovered_link.as_ref()
    }

    /// Detailed geometry, span, text, and URL for the currently hovered link.
    pub fn hovered_link_info(&self) -> Option<HoveredLinkInfo> {
        let url = self.hovered_link.clone()?;
        let (block, range) = self.hovered_link_span.clone()?;
        let inline = self.model.doc.inline(block)?;
        if range.end > inline.text().len() {
            return None;
        }
        let (text, _, _) = BlockEditorModel::expand_inline_plain(&inline.slice(range.clone()));
        let bounds = self.link_span_window_bounds(block, range.clone())?;
        Some(HoveredLinkInfo {
            block,
            range,
            text: SharedString::from(text),
            url,
            bounds,
        })
    }

    /// Detailed geometry, span, text, and URL for the link at the current caret.
    pub fn link_span_at_caret(&self) -> Option<HoveredLinkInfo> {
        let (block, range, url) = self.link_range_at_caret()?;
        let inline = self.model.doc.inline(block)?;
        let (text, _, _) = BlockEditorModel::expand_inline_plain(&inline.slice(range.clone()));
        let bounds = self.link_span_window_bounds(block, range.clone())?;
        Some(HoveredLinkInfo {
            block,
            range,
            text: SharedString::from(text),
            url,
            bounds,
        })
    }

    /// Single-block non-empty text selection span, plain text, and window bounds.
    pub fn selection_text_span(&self) -> Option<(BlockId, Range<usize>, SharedString, Bounds<Pixels>)> {
        let BlockSelection::Text { anchor, head } = self.model.selection else {
            return None;
        };
        if anchor.block != head.block || anchor.offset == head.offset {
            return None;
        }
        let lo = anchor.offset.min(head.offset);
        let hi = anchor.offset.max(head.offset);
        let range = lo..hi;
        let inline = self.model.doc.inline(anchor.block)?;
        let (text, _, _) = BlockEditorModel::expand_inline_plain(&inline.slice(range.clone()));
        let bounds = self.link_span_window_bounds(anchor.block, range.clone())?;
        Some((anchor.block, range, SharedString::from(text), bounds))
    }

    pub(crate) fn hover_at(&mut self, at: Point<Pixels>, secondary: bool, cx: &mut Context<Self>) {
        self.hover_table(at, cx);
        let next_image = if self.readonly || self.image_policy == super::ImagePolicy::Placeholder {
            None
        } else {
            self.image_at(at).map(|(pos, _)| pos)
        };
        let next_image_grip = self
            .image_resize_grip_hit_with_hover(at, next_image)
            .map(|(_, side, _, _)| side);
        if next_image != self.hovered_image || next_image_grip != self.hovered_image_grip {
            self.hovered_image = next_image;
            self.hovered_image_grip = next_image_grip;
            cx.notify();
        }
        let link = self.link_at(at);
        let url = link.as_ref().map(|(_, _, url)| url.clone());
        let span = link.map(|(block, range, _)| (block, range));
        let footnote_link = url.as_ref().is_some_and(|url| {
            url.starts_with(REFERENCE_URL_PREFIX) || url.starts_with(BACKREF_URL_PREFIX)
        });
        let hand = self.task_checkbox_at(at).is_some() || footnote_link || (secondary && url.is_some());
        if hand != self.pointer_hand {
            self.pointer_hand = hand;
            cx.notify();
        }
        if url != self.hovered_link || span != self.hovered_link_span {
            self.hovered_link = url.clone();
            self.hovered_link_span = span;
            cx.emit(BlockEditorEvent::LinkHovered { url });
            cx.notify();
        }
    }

    pub(crate) fn clear_inline_hover(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        if self.hovered_image.take().is_some() || self.hovered_image_grip.take().is_some() {
            changed = true;
        }
        if self.pointer_hand {
            self.pointer_hand = false;
            changed = true;
        }
        if self.hovered_link.take().is_some() || self.hovered_link_span.take().is_some() {
            cx.emit(BlockEditorEvent::LinkHovered { url: None });
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    pub(crate) fn clear_hover(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        if !self.table_hover.is_empty()
            || self.grip_hover
            || !self.table_add_visible.is_empty()
            || self.table_add_hover.is_some()
        {
            self.table_hover.clear();
            self.grip_hover = false;
            self.table_add_visible.clear();
            self.table_add_hover = None;
            changed = true;
        }
        if self.hovered_image.take().is_some() || self.hovered_image_grip.take().is_some() {
            changed = true;
        }
        if self.pointer_hand {
            self.pointer_hand = false;
            changed = true;
        }
        if self.hovered_link.take().is_some() || self.hovered_link_span.take().is_some() {
            cx.emit(BlockEditorEvent::LinkHovered { url: None });
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    /// Cmd/Ctrl+click: emit [`BlockEditorEvent::LinkClicked`] for the link
    /// under `at`. Returns whether there was one.
    pub(crate) fn follow_link_at(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        match self.link_at(at) {
            Some((_, _, url)) if !url.starts_with(REFERENCE_URL_PREFIX) => {
                cx.emit(BlockEditorEvent::LinkClicked { url });
                true
            }
            Some(_) => false,
            None => false,
        }
    }

    pub(crate) fn footnote_link_at(&self, at: Point<Pixels>) -> bool {
        self.link_at(at).is_some_and(|(_, _, url)| {
            url.starts_with(REFERENCE_URL_PREFIX) || url.starts_with(BACKREF_URL_PREFIX)
        })
    }

    /// Move to a footnote definition or to one specific body reference.
    pub fn navigate_to_footnote(
        &mut self,
        identifier: &str,
        occurrence: Option<usize>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(selection) = self.model.footnote_selection(identifier, occurrence) else {
            return false;
        };
        self.navigate_to_selection(selection, cx).is_ok()
    }

    /// The url of the link at the caret (or the selection start).
    pub fn link_at_caret(&self) -> Option<SharedString> {
        self.link_range_at_caret().map(|(_, _, url)| url)
    }

    /// If the caret is inside a highlight, return the span and its saved quote identity.
    pub fn highlight_at_caret(&self) -> Option<(BlockId, Range<usize>, String, usize)> {
        let (block, range) = self.highlight_span_at_caret()?;
        let (quote, occurrence) = self.quote_and_occurrence_in_span(block, range.clone())?;
        Some((block, range, quote, occurrence))
    }

    pub fn highlight_span_at_caret(&self) -> Option<(BlockId, Range<usize>)> {
        let head = match &self.model.selection {
            BlockSelection::Text { anchor, head } if anchor == head => *head,
            _ => return None,
        };
        let inline = self.model.doc.inline(head.block)?;
        // Single-pass zero-allocation scan: merge contiguous highlighted pieces
        // on the fly and return the span covering `head.offset` if any.
        let mut active: Option<Range<usize>> = None;
        for (range, marks, _) in inline.pieces() {
            if marks.highlight.is_some() {
                match &mut active {
                    Some(span) => span.end = range.end,
                    None => active = Some(range),
                }
            } else if let Some(span) = active.take() {
                if span.start <= head.offset && head.offset <= span.end {
                    return Some((head.block, span));
                }
                if span.start > head.offset {
                    return None;
                }
            } else if range.start > head.offset {
                return None;
            }
        }
        active
            .filter(|span| span.start <= head.offset && head.offset <= span.end)
            .map(|span| (head.block, span))
    }

    fn link_range_at_caret(&self) -> Option<(BlockId, Range<usize>, SharedString)> {
        let head = match &self.model.selection {
            BlockSelection::Text { anchor, head } => {
                if anchor.block == head.block && anchor.offset < head.offset {
                    *anchor
                } else {
                    *head
                }
            }
            _ => return None,
        };
        let inline = self.model.doc.inline(head.block)?;
        let mark = inline
            .mark_after(head.offset)
            .filter(|m| m.link.is_some())
            .or_else(|| inline.mark_before(head.offset))?;
        let url = mark.link.as_ref()?.url.clone();
        let probe = if inline
            .mark_after(head.offset)
            .is_some_and(|m| m.link.is_some())
        {
            head.offset
        } else {
            head.offset.checked_sub(1)?
        };
        let range = link_extent(inline, probe, &url)?;
        Some((head.block, range, url))
    }

    /// Cmd/Ctrl+K: ask the host for its link popover.
    pub fn request_link_edit(&mut self, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let url = self.link_at_caret();
        cx.emit(BlockEditorEvent::EditLinkRequested { url });
    }

    pub(crate) fn on_edit_link(&mut self, _: &EditLink, _: &mut Window, cx: &mut Context<Self>) {
        self.request_link_edit(cx);
    }

    /// Add, change (`Some(url)`) or remove (`None`) the link on the
    /// selection, or on the whole link at a collapsed caret. One undo step.
    pub fn set_link(&mut self, url: Option<&str>, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let collapsed = matches!(
            &self.model.selection,
            BlockSelection::Text { anchor, head } if anchor == head
        );
        if collapsed && let Some((block, range, _)) = self.link_range_at_caret() {
            let _ = self.model.set_selection(BlockSelection::Text {
                anchor: BlockPosition::new(block, range.start),
                head: BlockPosition::new(block, range.end),
            });
        } else if collapsed {
            return;
        }
        let change = match url.map(str::trim).filter(|u| !u.is_empty()) {
            Some(url) => super::marks::MarkChange::new().with_link(url.to_string(), None),
            None => super::marks::MarkChange::new().clear(MarkKind::Link),
        };
        self.model.break_coalescing();
        let _ = self.run(EditorCommand::ApplyMark(change), cx);
        self.model.break_coalescing();
    }

    /// The task checkbox drawn left of a task item's first line under
    /// `at`: the item's text leaf and whether it is checked.
    /// Mouse-down on a task checkbox: toggle it while preserving the selection
    /// and viewport, even when the caret is offscreen. Returns whether it was one.
    pub(crate) fn click_checkbox(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        match self.task_checkbox_at(at) {
            Some((leaf, checked)) if !self.readonly => {
                self.end_composition();
                self.dragging = false;
                self.set_task_checked(leaf, !checked, cx);
                self.reveal.set(false);
                true
            }
            _ => false,
        }
    }

    pub(crate) fn task_checkbox_at(&self, at: Point<Pixels>) -> Option<(BlockId, bool)> {
        use super::kind::BlockKindData;
        use gpui::px;
        let frame = self.frame.borrow();
        frame.leaves.iter().find_map(|leaf| {
            let b = leaf.bounds();
            let line = px(28.).min(b.size.height);
            if !(at.y >= b.top()
                && at.y < b.top() + line
                && at.x < b.left()
                && at.x >= b.left() - px(28.))
            {
                return None;
            }
            let block = leaf.info.block;
            let (item, index) = self.model.doc.index_in_parent(block)?;
            match self.model.doc.kind(item) {
                Some(BlockKindData::ListItem {
                    checked: Some(c), ..
                }) if index == 0 => Some((block, *c)),
                _ => None,
            }
        })
    }

    /// An exact image-atom selection owns the resize handle.
    fn selected_image(&self) -> Option<(BlockPosition, &ImageNode, &TextMark)> {
        let BlockSelection::Text { anchor, head } = *self.model.selection() else {
            return None;
        };
        if anchor.block != head.block || anchor.offset.abs_diff(head.offset) != ATOM_LEN {
            return None;
        }
        let start = anchor.offset.min(head.offset);
        self.model
            .doc
            .inline(anchor.block)?
            .pieces()
            .find_map(|(range, marks, atom)| match atom {
                Some(InlineAtom::Image(image)) if range.start == start => {
                    Some((BlockPosition::new(anchor.block, start), image, marks))
                }
                _ => None,
            })
    }

    fn image_at(&self, at: Point<Pixels>) -> Option<(BlockPosition, Bounds<Pixels>)> {
        let frame = self.frame.borrow();
        for leaf in &frame.leaves {
            let lb = leaf.bounds();
            if at.y < lb.top() - px(4.)
                || at.y > lb.bottom() + px(4.)
                || at.x < lb.left() - px(14.)
                || at.x > lb.right() + px(14.)
            {
                continue;
            }
            let Some(inline) = self.model.doc.inline(leaf.info.block) else {
                continue;
            };
            for (range, _, atom) in inline.pieces() {
                if matches!(atom, Some(InlineAtom::Image(_)))
                    && let Some(bounds) = leaf.atom_bounds(range.start)
                {
                    let reach = Bounds::new(
                        point(bounds.left() - px(10.), bounds.top() - px(2.)),
                        size(bounds.size.width + px(20.), bounds.size.height + px(4.)),
                    );
                    if reach.contains(&at) {
                        return Some((BlockPosition::new(leaf.info.block, range.start), bounds));
                    }
                }
            }
        }
        None
    }

    fn exact_image_at(&self, at: Point<Pixels>) -> Option<(BlockPosition, ImageNode)> {
        let frame = self.frame.borrow();
        for leaf in &frame.leaves {
            let lb = leaf.bounds();
            if at.y < lb.top() - px(4.)
                || at.y > lb.bottom() + px(4.)
                || at.x < lb.left() - px(4.)
                || at.x > lb.right() + px(4.)
            {
                continue;
            }
            if let Some(viewport) = frame.table_viewport_for_block(leaf.info.block)
                && !viewport.contains(&at)
            {
                continue;
            }
            let Some(inline) = self.model.doc.inline(leaf.info.block) else {
                continue;
            };
            for (range, _, atom) in inline.pieces() {
                if let Some(InlineAtom::Image(image)) = atom
                    && let Some(bounds) = leaf.atom_bounds(range.start)
                    && bounds.contains(&at)
                {
                    return Some((
                        BlockPosition::new(leaf.info.block, range.start),
                        image.clone(),
                    ));
                }
            }
        }
        None
    }

    /// Image under a context-menu pointer, without changing the selection.
    pub fn image_url_at(&self, at: Point<Pixels>) -> Option<String> {
        if self.image_policy == super::ImagePolicy::Placeholder {
            return None;
        }
        let (_, image) = self.exact_image_at(at)?;
        Some(image.url.to_string()).filter(|url| !url.trim().is_empty())
    }

    pub(crate) fn activate_image_at(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        if self.image_policy == super::ImagePolicy::Placeholder {
            return false;
        }
        let Some((pos, image)) = self.exact_image_at(at) else {
            return false;
        };
        let url = image.url.to_string();
        if url.trim().is_empty() {
            return false;
        }
        self.goal_x = None;
        self.dragging = false;
        self.block_drag = None;
        self.end_composition();
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos,
            head: BlockPosition::new(pos.block, pos.offset + ATOM_LEN),
        });
        self.selection_changed(cx);
        cx.emit(BlockEditorEvent::ImageActivated {
            url: url.into(),
            alt: image.alt.clone(),
            title: image.title.clone(),
        });
        true
    }

    fn is_standalone_image(&self, pos: BlockPosition) -> bool {
        self.model
            .doc
            .inline(pos.block)
            .is_some_and(|inline| inline.len() == ATOM_LEN && pos.offset == 0)
    }

    pub(crate) fn active_image_override(&self) -> Option<super::direct::ImageResizeOverride> {
        let drag = self.image_resize?;
        Some(super::direct::ImageResizeOverride {
            block: drag.pos.block,
            offset: drag.pos.offset,
            width: drag.preview_size.width,
            height: drag.preview_size.height,
        })
    }

    pub(crate) fn is_image_resizing(&self) -> bool {
        self.image_resize.is_some()
    }

    pub(crate) fn active_image_resize_label(&self) -> Option<(Bounds<Pixels>, String)> {
        let drag = self.image_resize?;
        let bounds = self
            .frame
            .borrow()
            .leaf(drag.pos.block)?
            .atom_bounds(drag.pos.offset)?;
        Some((bounds, drag.label()))
    }

    /// Returns `(pos, bounds, both_sides, selected_or_dragging)` for the image
    /// that currently shows resize grips (dragging > selected > hovered).
    pub(crate) fn active_image_for_grips(&self) -> Option<(BlockPosition, Bounds<Pixels>, bool, bool)> {
        self.active_image_for_grips_with_hover(self.hovered_image)
    }

    fn active_image_for_grips_with_hover(
        &self,
        hovered: Option<BlockPosition>,
    ) -> Option<(BlockPosition, Bounds<Pixels>, bool, bool)> {
        if self.readonly || self.image_policy == super::ImagePolicy::Placeholder {
            return None;
        }
        let (pos, active_ring) = if let Some(drag) = self.image_resize {
            (drag.pos, true)
        } else if let Some((pos, _, _)) = self.selected_image() {
            (pos, true)
        } else if let Some(pos) = hovered {
            (pos, false)
        } else {
            return None;
        };
        let bounds = self.frame.borrow().leaf(pos.block)?.atom_bounds(pos.offset)?;
        if bounds.size.width <= Pixels::ZERO || bounds.size.height <= Pixels::ZERO {
            return None;
        }
        Some((pos, bounds, self.is_standalone_image(pos), active_ring))
    }

    pub(crate) fn image_resize_grips(bounds: Bounds<Pixels>, both: bool) -> Vec<(f32, Bounds<Pixels>)> {
        let pill_w = px(6.);
        let inset = px(8.);
        let pill_h = px(36.).min(bounds.size.height * 0.42);
        let (w, h, inset) = if pill_h < px(12.) || bounds.size.width < px(28.) {
            (px(5.), bounds.size.height.min(px(16.)), px(3.))
        } else {
            (pill_w, pill_h, inset)
        };
        let top = bounds.top() + (bounds.size.height - h) / 2.;
        let mut out = Vec::with_capacity(if both { 2 } else { 1 });
        if both {
            out.push((
                -1.0,
                Bounds::new(point(bounds.left() + inset, top), size(w, h)),
            ));
        }
        out.push((
            1.0,
            Bounds::new(point(bounds.right() - inset - w, top), size(w, h)),
        ));
        out
    }

    pub(crate) fn image_resize_grip_active(&self, side: f32) -> bool {
        self.image_resize.is_some_and(|d| d.side == side)
            || self.hovered_image_grip == Some(side)
    }

    fn image_resize_grip_hit_with_hover(
        &self,
        at: Point<Pixels>,
        hovered: Option<BlockPosition>,
    ) -> Option<(BlockPosition, f32, Bounds<Pixels>, bool)> {
        let (pos, bounds, both, _) = self.active_image_for_grips_with_hover(hovered)?;
        for (side, grip) in Self::image_resize_grips(bounds, both) {
            if grip.dilate(px(6.)).contains(&at) {
                return Some((pos, side, bounds, both));
            }
        }
        None
    }

    pub(crate) fn start_image_resize(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some((pos, side, bounds, both)) =
            self.image_resize_grip_hit_with_hover(at, self.hovered_image)
        else {
            return false;
        };
        self.end_composition();
        self.image_caption_edit = None;
        // Avoid painting a text-selection wash over the image while resizing.
        if self.selected_image().is_some() {
            let _ = self.model.set_selection(BlockSelection::caret(pos));
        }
        let max_width = {
            let frame = self.frame.borrow();
            frame
                .column_bounds_for_block(pos.block)
                .or(frame.content)
                .map_or(bounds.size.width, |c| c.size.width.max(bounds.size.width))
        };
        self.image_resize = Some(ImageResize {
            pos,
            side,
            both,
            start_x: at.x,
            original_size: bounds.size,
            max_width,
            preview_size: bounds.size,
        });
        cx.notify();
        true
    }

    pub(crate) fn move_image_resize(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.image_resize.as_mut() else {
            return false;
        };
        let next = drag.size_at(at);
        if (next.width - drag.preview_size.width).abs() < px(0.5) {
            return true;
        }
        drag.preview_size = next;
        let block = drag.pos.block;
        let path = self.model.doc.path(block);
        self.invalidate_fold_height(&path);
        cx.notify();
        true
    }

    pub(crate) fn cancel_image_resize(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.image_resize.take() else {
            return false;
        };
        let path = self.model.doc.path(drag.pos.block);
        self.invalidate_fold_height(&path);
        cx.notify();
        true
    }

    pub(crate) fn finish_image_resize(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.image_resize.take() else {
            return;
        };
        let dimensions = drag.size_at(at);
        let path = self.model.doc.path(drag.pos.block);
        self.invalidate_fold_height(&path);
        cx.notify();
        if (dimensions.width - drag.original_size.width).abs() < px(1.) {
            return;
        }
        let pos = drag.pos;
        let Some((image, marks)) = self
            .model
            .doc
            .inline(pos.block)
            .and_then(|inline| {
                inline.pieces().find_map(|(range, marks, atom)| match atom {
                    Some(InlineAtom::Image(image)) if range.start == pos.offset => {
                        Some((image.clone(), marks.clone()))
                    }
                    _ => None,
                })
            })
        else {
            return;
        };
        let mut image = image;
        image.width = Some(dimensions.width.into());
        image.height = Some(dimensions.height.into());
        let replacement = InlineText::atom(InlineAtom::Image(image), marks);
        let origin = EditOrigin::Command("resize_image");
        self.edit(
            origin,
            |model| {
                model.transact(origin, |tx| {
                    tx.replace_text(pos.block, pos.offset..pos.offset + ATOM_LEN, replacement)?;
                    Ok(None)
                })?;
                Ok(())
            },
            cx,
        );
    }

    pub fn is_standalone_image_block(&self, block: BlockId) -> bool {
        self.standalone_image_node(block).is_some()
    }

    pub(crate) fn standalone_image_node(
        &self,
        block: BlockId,
    ) -> Option<gpui_kit::base::text::editor_host::ImageNode> {
        let inline = self.model.doc.inline(block)?;
        if inline.len() != ATOM_LEN {
            return None;
        }
        inline.pieces().find_map(|(range, _, atom)| match atom {
            Some(InlineAtom::Image(image)) if range.start == 0 => Some(image.clone()),
            _ => None,
        })
    }

    pub fn image_caption(&self, pos: BlockPosition) -> Option<SharedString> {
        let inline = self.model.doc.inline(pos.block)?;
        inline.pieces().find_map(|(range, _, atom)| match atom {
            Some(InlineAtom::Image(image)) if range.start == pos.offset => image.title.clone(),
            _ => None,
        })
    }

    pub fn set_image_caption(
        &mut self,
        pos: BlockPosition,
        caption: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.readonly {
            return false;
        }
        let Some((mut image, marks)) = self.model.doc.inline(pos.block).and_then(|inline| {
            inline.pieces().find_map(|(range, marks, atom)| match atom {
                Some(InlineAtom::Image(image)) if range.start == pos.offset => {
                    Some((image.clone(), marks.clone()))
                }
                _ => None,
            })
        }) else {
            return false;
        };
        let next_title = normalize_image_caption(caption);
        if image.title == next_title {
            return false;
        }
        image.title = next_title;
        let replacement = InlineText::atom(InlineAtom::Image(image), marks);
        let path = self.model.doc.path(pos.block);
        self.invalidate_fold_height(&path);
        let origin = EditOrigin::Command("set_image_caption");
        self.edit(
            origin,
            |model| {
                model.transact(origin, |tx| {
                    tx.replace_text(pos.block, pos.offset..pos.offset + ATOM_LEN, replacement)?;
                    Ok(None)
                })?;
                Ok(())
            },
            cx,
        );
        true
    }

    pub fn start_image_caption_edit(
        &mut self,
        pos: BlockPosition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.readonly || self.image_policy == super::ImagePolicy::Placeholder {
            return false;
        }
        if !self.is_standalone_image(pos) {
            return false;
        }
        let Some(current) = self.model.doc.inline(pos.block).and_then(|inline| {
            inline.pieces().find_map(|(range, _, atom)| match atom {
                Some(InlineAtom::Image(image)) if range.start == pos.offset => {
                    Some(image.title.clone().unwrap_or_default())
                }
                _ => None,
            })
        }) else {
            return false;
        };
        self.end_composition();
        self.image_resize = None;
        let input = cx.new(|cx| {
            gpui_kit::component::input::InputState::new(window, cx)
                .placeholder("添加图片标题…")
                .default_value(current)
        });
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &gpui_kit::component::input::InputEvent, window, cx| match event {
                gpui_kit::component::input::InputEvent::PressEnter { .. } => {
                    this.commit_image_caption_edit(true, window, cx);
                }
                gpui_kit::component::input::InputEvent::Blur => {
                    this.commit_image_caption_edit(false, window, cx);
                }
                _ => {}
            },
        );
        input.update(cx, |state, cx| {
            state.focus(window, cx);
        });
        self.image_caption_edit = Some(ImageCaptionEdit {
            pos,
            input,
            _subscription: sub,
        });
        cx.notify();
        true
    }

    pub fn edit_image_caption_for_block(
        &mut self,
        block: BlockId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_standalone_image_block(block) {
            return false;
        }
        self.start_image_caption_edit(BlockPosition::new(block, 0), window, cx)
    }

    pub(crate) fn commit_image_caption_edit(
        &mut self,
        restore_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.image_caption_edit.take() else {
            return;
        };
        let value = edit.input.read(cx).value().to_string();
        self.set_image_caption(edit.pos, Some(&value), cx);
        if restore_focus {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub(crate) fn cancel_image_caption_edit(
        &mut self,
        restore_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.image_caption_edit.take().is_none() {
            return;
        }
        if restore_focus {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub(crate) fn on_edit_image_caption(
        &mut self,
        _: &EditImageCaption,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        let target = self
            .selected_image()
            .map(|(pos, _, _)| pos)
            .filter(|&pos| self.is_standalone_image(pos))
            .or_else(|| {
                let block = match self.model.selection() {
                    BlockSelection::Text { head, .. } => head.block,
                    BlockSelection::Blocks { head, .. } | BlockSelection::Cells { head, .. } => {
                        *head
                    }
                };
                self.is_standalone_image_block(block)
                    .then_some(BlockPosition::new(block, 0))
            })
            .or_else(|| {
                self.hovered_image
                    .filter(|&pos| self.is_standalone_image(pos))
            });
        if let Some(pos) = target {
            self.start_image_caption_edit(pos, window, cx);
        }
    }

    pub(crate) fn active_image_caption_edit(
        &self,
        block: BlockId,
    ) -> Option<Entity<gpui_kit::component::input::InputState>> {
        self.image_caption_edit
            .as_ref()
            .filter(|edit| edit.pos == BlockPosition::new(block, 0))
            .map(|edit| edit.input.clone())
    }

    pub(crate) fn active_image_for_caption_button(
        &self,
    ) -> Option<(BlockPosition, Bounds<Pixels>, bool)> {
        if self.readonly
            || self.image_policy == super::ImagePolicy::Placeholder
            || self.image_resize.is_some()
            || self.image_caption_edit.is_some()
        {
            return None;
        }
        let (pos, bounds, both, _) = self.active_image_for_grips()?;
        if !both || bounds.size.width < px(72.) {
            return None;
        }
        let has_caption = self
            .image_caption(pos)
            .is_some_and(|title| !title.trim().is_empty());
        Some((pos, bounds, has_caption))
    }

    /// Mouse: place or extend the caret at a window point.
    pub(crate) fn mouse_at(&mut self, at: Point<Pixels>, extend: bool, cx: &mut Context<Self>) {
        // Non-text blocks are selectable objects across their whole visible box;
        // code keeps text editing in its body and node selection at its handle.
        let atom = self.frame.borrow().leaves.iter()
            .find(|leaf| leaf.info.atomic && leaf.bounds().contains(&at))
            .map(|leaf| leaf.info.block);
        if !extend && let Some(block) = atom.or_else(|| self.block_handle_at(at)) {
            self.goal_x = None;
            self.end_composition();
            let _ = self.model.set_selection(BlockSelection::Blocks {
                anchor: block,
                head: block,
            });
            self.dragging = false;
            self.selection_changed(cx);
            return;
        }
        let hit = self.frame.borrow().hit_test(at);
        // A click on an inline atom selects the whole atom (#3113).
        if !extend && let Some(pos) = hit.and_then(|pos| self.atom_under(pos, at)) {
            self.goal_x = None;
            self.end_composition();
            let _ = self.model.set_selection(BlockSelection::Text {
                anchor: pos,
                head: BlockPosition::new(
                    pos.block,
                    pos.offset + super::inline::ATOM_CHAR.len_utf8(),
                ),
            });
            self.selection_changed(cx);
            return;
        }
        if let Some(pos) = hit {
            self.goal_x = None;
            let pos = self.model.doc.clamp(pos);
            self.move_to(pos, extend, cx);
        }
    }

    /// Double-click: the word at the caret; triple-click: the whole block.
    pub(crate) fn select_unit(&mut self, block: bool, cx: &mut Context<Self>) {
        let Some(caret) = self.model.caret() else {
            return;
        };
        let Some(text) = self.model.doc.leaf_text(caret.block) else {
            return;
        };
        let range = if block {
            0..text.len()
        } else {
            match crate::support::word_range_at(text, caret.offset) {
                Some(r) => r,
                None => return,
            }
        };
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(caret.block, range.start),
            head: BlockPosition::new(caret.block, range.end),
        });
        self.dragging = false;
        self.selection_changed(cx);
    }

    /// Top-level blocks with laid-out geometry, in document order, with the
    /// union of their leaves' bounds (D22).
    pub(crate) fn top_level_bounds(&self) -> Vec<(usize, BlockId, Bounds<Pixels>)> {
        let doc = &self.model.doc;
        let frame = self.frame.borrow();
        let children = doc.children(doc.root);
        let mut out: Vec<(usize, BlockId, Bounds<Pixels>)> = Vec::new();
        let mut child_ix = 0;
        for leaf in &frame.leaves {
            let mut top = leaf.info.block;
            while let Some(parent) = doc.parent(top) {
                if parent == doc.root {
                    break;
                }
                top = parent;
            }
            while child_ix < children.len() && children[child_ix] != top {
                child_ix += 1;
            }
            let Some(&top) = children.get(child_ix) else {
                continue;
            };
            let b = leaf.bounds();
            match out.last_mut() {
                Some((last_ix, _, bounds)) if *last_ix == child_ix => *bounds = bounds.union(&b),
                _ => out.push((child_ix, top, b)),
            }
        }
        for (_, id, bounds) in &mut out {
            if let Some(&cols_b) = frame.columns_boxes.get(id) {
                *bounds = bounds.union(&cols_b);
            }
        }
        out
    }

    fn column_child_bounds(&self, column: BlockId) -> Vec<(usize, BlockId, Bounds<Pixels>)> {
        let doc = &self.model.doc;
        let frame = self.frame.borrow();
        let children = doc.children(column);
        let mut out: Vec<(usize, BlockId, Bounds<Pixels>)> = Vec::new();
        let mut child_ix = 0;
        for leaf in &frame.leaves {
            if frame.leaf_column.get(&leaf.info.block) != Some(&column) {
                continue;
            }
            let mut cur = leaf.info.block;
            while let Some(parent) = doc.parent(cur) {
                if parent == column {
                    break;
                }
                cur = parent;
            }
            while child_ix < children.len() && children[child_ix] != cur {
                child_ix += 1;
            }
            let Some(&child_id) = children.get(child_ix) else {
                continue;
            };
            let b = leaf.bounds();
            match out.last_mut() {
                Some((last_ix, _, bounds)) if *last_ix == child_ix => *bounds = bounds.union(&b),
                _ => out.push((child_ix, child_id, b)),
            }
        }
        out
    }

    /// D22: the top-level table or code block whose edge handle
    /// (`block_handle_at`) is under `at`; only those can be dragged.
    pub(crate) fn drag_handle_at(&self, at: Point<Pixels>) -> Option<BlockId> {
        if self.readonly {
            return None;
        }
        let block = self.block_handle_at(at)?;
        let doc = &self.model.doc;
        // A code block's handle is its leaf; tables report the table.
        let top = doc.path(block).get(1).copied()?;
        (top == block || matches!(doc.kind(block), Some(BlockKindData::Footnote { .. })))
            .then_some(block)
    }

    /// D22: the gap between top-level blocks nearest the pointer in the editor viewport.
    pub fn block_insertion_gap_at(&self, at: Point<Pixels>) -> Option<usize> {
        if self.readonly {
            return None;
        }
        // An untracked scroll handle has empty bounds, as in a standalone editor.
        if let Some(handle) = &self.scroll_handle {
            let viewport = handle.bounds();
            if !viewport.is_empty() && !viewport.contains(&at) {
                return None;
            }
        }
        let blocks = self.top_level_bounds();
        let len = self.model.doc.children(self.model.doc.root).len();
        if blocks.is_empty() {
            return None;
        }
        let gap = blocks
            .iter()
            .find(|(_, _, b)| at.y < b.center().y)
            .map_or_else(
                || blocks.last().map_or(len, |(ix, _, _)| ix + 1),
                |(ix, _, _)| *ix,
            );
        let doc = &self.model.doc;
        let has_header = matches!(doc.kind(doc.children(doc.root)[0]), Some(BlockKindData::FrontMatter { .. }));
        Some(gap.max(usize::from(has_header)))
    }

    /// Show the block insertion mark for an external drag accepted by the host.
    pub fn set_external_block_drag_over(&mut self, over: bool, cx: &mut Context<Self>) {
        if self.external_block_drag_over != over {
            self.external_block_drag_over = over;
            cx.notify();
        }
    }

    /// Update the two-way external text drop target (inline caret vs inter-block gap).
    pub fn set_external_text_drag_over(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let next = at.and_then(|pt| self.text_drop_target_at(pt));
        if self.external_text_drop_target != next {
            self.external_text_drop_target = next;
            cx.notify();
        }
    }

    pub(crate) fn text_drop_target_at(&self, at: Point<Pixels>) -> Option<ExternalTextDropTarget> {
        if self.readonly {
            return None;
        }
        if let Some(handle) = &self.scroll_handle {
            let viewport = handle.bounds();
            if !viewport.is_empty() && !viewport.contains(&at) {
                return None;
            }
        }
        let frame = self.frame.borrow();
        if let Some(content) = frame.content
            && at.y < content.top() - px(12.)
        {
            return None;
        }
        if let Some((cell, _)) = frame.cell_boxes.iter().find(|(_, b)| b.contains(&at))
            && let Some(leaf) = frame.leaf(*cell)
            && (self.model.doc.inline(*cell).is_some() || self.model.doc.plain(*cell).is_some())
        {
            return Some(ExternalTextDropTarget::Inline(BlockPosition::new(
                *cell,
                leaf.offset_at(at),
            )));
        }

        for leaf in &frame.leaves {
            if self
                .model
                .doc
                .kind(leaf.info.block)
                .is_some_and(BlockKindData::is_table_cell)
            {
                continue;
            }
            let in_frontmatter = self
                .model
                .doc
                .path(leaf.info.block)
                .get(1)
                .and_then(|top| self.model.doc.kind(*top))
                .is_some_and(|k| matches!(k, BlockKindData::FrontMatter { .. }));
            if in_frontmatter {
                continue;
            }
            let b = leaf.bounds();
            if at.y < b.top() || at.y > b.bottom() {
                continue;
            }
            if leaf.info.atomic {
                if b.contains(&at) {
                    break;
                }
                continue;
            }
            if at.x < b.left() - px(4.) || at.x > b.right() + px(24.) {
                continue;
            }
            let is_code = matches!(
                self.model.doc.kind(leaf.info.block),
                Some(BlockKindData::CodeBlock { .. })
            );
            if !is_code {
                let is_top_empty_para =
                    self.model.doc.kind(leaf.info.block) == Some(&BlockKindData::Paragraph)
                        && leaf.info.len == 0
                        && !self
                            .model
                            .doc
                            .path(leaf.info.block)
                            .iter()
                            .any(|id| self.model.doc.kind(*id).is_some_and(BlockKindData::is_table_cell));
                if is_top_empty_para {
                    break;
                }
                if b.size.height >= px(16.)
                    && (at.y < b.top() + px(2.) || at.y > b.bottom() - px(2.))
                {
                    break;
                }
            }
            return Some(ExternalTextDropTarget::Inline(BlockPosition::new(
                leaf.info.block,
                leaf.offset_at(at),
            )));
        }
        drop(frame);
        self.block_insertion_gap_at(at)
            .map(ExternalTextDropTarget::BlockGap)
    }

    /// Drop external plain text using the two-way rule:
    /// - Inside/tail of an existing editable block: insert as literal plain text.
    /// - Between blocks (or in blank/empty space): parse as Markdown blocks with settle glide.
    pub fn drop_external_text(
        &mut self,
        at: Point<Pixels>,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Result<bool, CommandError> {
        let target = self
            .external_text_drop_target
            .take()
            .or_else(|| self.text_drop_target_at(at));
        if self.readonly || text.is_empty() {
            cx.notify();
            return Ok(false);
        }
        let Some(target) = target else {
            cx.notify();
            return Ok(false);
        };

        match target {
            ExternalTextDropTarget::Inline(pos) => {
                let is_cell = self
                    .model
                    .doc
                    .kind(pos.block)
                    .is_some_and(BlockKindData::is_table_cell);
                let plain = if is_cell && text.contains(['\r', '\n']) {
                    std::borrow::Cow::Owned(text.replace("\r\n", " ").replace(['\r', '\n'], " "))
                } else {
                    std::borrow::Cow::Borrowed(text)
                };
                self.end_composition();
                self.model.set_selection(BlockSelection::caret(pos))?;
                self.model.insert_text(&plain, EditOrigin::Paste)?;
                self.after_edit(EditOrigin::Paste, cx);
                self.reveal.set(true);
                Ok(true)
            }
            ExternalTextDropTarget::BlockGap(gap) => {
                let origin = EditOrigin::Paste;
                self.end_composition();
                let ids = self.model.insert_markdown_blocks_at_gap(
                    gap,
                    text,
                    self.rule_on(RuleKind::Footnote),
                    origin,
                )?;
                self.after_edit(origin, cx);
                self.reveal.set(false);
                self.block_drop_settle = Some(BlockDropSettle {
                    blocks: ids,
                    card_origin: block_drag_card_origin(at, DEFAULT_BLOCK_GRAB_OFFSET, 1.),
                    moved: true,
                    started_at: Instant::now(),
                });
                Ok(true)
            }
        }
    }

    /// Insert standalone image blocks at a gap from the current layout, in
    /// one undo step. The drop leaves the viewport anchored at the gap.
    pub fn drop_image_blocks(
        &mut self,
        gap: usize,
        release: Point<Pixels>,
        images: Vec<ImageNode>,
        cx: &mut Context<Self>,
    ) -> Result<(), CommandError> {
        use super::step::DetachedBlock;

        if self.readonly || images.is_empty() {
            return Ok(());
        }
        let blocks: Vec<_> = images
            .into_iter()
            .map(|image| DetachedBlock::paragraph(InlineText::atom(InlineAtom::Image(image), TextMark::default())))
            .collect();
        let ids: Vec<_> = blocks.iter().map(|block| block.id).collect();
        let last = *ids.last().expect("drop contains images");
        let origin = EditOrigin::Command("drop_image_blocks");
        self.end_composition();
        self.model.transact(origin, |tx| {
            let root = tx.doc.root;
            let children = tx.doc.children(root);
            // Replace the sole empty editing paragraph in a blank document.
            let gap = if let [only] = children
                && matches!(tx.doc.kind(*only), Some(BlockKindData::Paragraph))
                && tx.doc.leaf_len(*only) == Some(0)
            {
                tx.remove(root, 0..1)?;
                0
            } else {
                gap
            };
            tx.insert(root, gap, blocks)?;
            let caret = tx.doc.last_leaf_in(last);
            Ok(Some(BlockSelection::Text { anchor: caret, head: caret }))
        })?;
        self.after_edit(origin, cx);
        self.reveal.set(false);
        self.block_drop_settle = Some(BlockDropSettle {
            blocks: ids,
            // A file drag has no measured source block, just like an unmeasured block drag.
            card_origin: block_drag_card_origin(release, DEFAULT_BLOCK_GRAB_OFFSET, 1.),
            moved: true,
            started_at: Instant::now(),
        });
        Ok(())
    }

    /// D22: mouse-down on a handle arms a drag (the click itself is handled
    /// as before).
    pub(crate) fn arm_block_drag(&mut self, at: Point<Pixels>) {
        self.block_drag = None;
        if let Some(block) = self.drag_handle_at(at) {
            self.arm_block_target_drag(block, at);
        }
    }

    /// Arm reordering from a host-provided handle for either a single list item
    /// or a top-level document block (respecting active multi-block selection).
    pub fn arm_block_target_drag(&mut self, block: BlockId, at: Point<Pixels>) {
        let doc = &self.model.doc;
        if self.readonly
            || matches!(
                doc.kind(block),
                Some(BlockKindData::FrontMatter { .. } | BlockKindData::FootnoteSection)
            )
        {
            self.block_drag = None;
            return;
        }
        if matches!(doc.kind(block), Some(BlockKindData::Footnote { .. })) {
            self.block_drag = None;
            return;
        }
        if doc.parent(block) == Some(doc.root) {
            self.arm_top_block_drag(block, at);
            return;
        }
        if let Some(parent) = doc.parent(block)
            && matches!(doc.kind(parent), Some(BlockKindData::Column { .. }))
        {
            if let Some((sel_parent, range)) = self.model.selected_blocks()
                && sel_parent == parent
                && range.len() > 1
            {
                let slice: Vec<BlockId> = doc
                    .children(parent)
                    .get(range)
                    .unwrap_or_default()
                    .to_vec();
                if slice.contains(&block) {
                    self.block_drag = Some(self.new_block_drag(slice, at));
                    return;
                }
            }
            self.block_drag = Some(self.new_block_drag(vec![block], at));
            return;
        }
        if matches!(
            doc.kind(block),
            Some(BlockKindData::ListItem { .. } | BlockKindData::Footnote { .. })
        ) {
            if let Some((parent, range)) = self.model.selected_blocks()
                && parent == doc.root
                && range.len() > 1
            {
                let slice: Vec<BlockId> = doc
                    .children(parent)
                    .get(range)
                    .unwrap_or_default()
                    .iter()
                    .copied()
                    .filter(|id| !matches!(doc.kind(*id), Some(BlockKindData::FrontMatter { .. })))
                    .collect();
                if doc.path(block).iter().any(|ancestor| slice.contains(ancestor)) {
                    self.block_drag = Some(self.new_block_drag(slice, at));
                    return;
                }
            }
            self.block_drag = Some(self.new_block_drag(vec![block], at));
            return;
        }
        self.block_drag = None;
    }

    fn drag_group_bounds(&self, blocks: &[BlockId]) -> Option<Bounds<Pixels>> {
        if let Some(item) = self.is_single_reorderable_item_drag(blocks) {
            if let Some(target) = self.handle_targets().into_iter().find(|t| t.block == item) {
                return Some(target.bounds);
            }
        }
        let top = self.top_level_bounds();
        let targets = self.handle_targets();
        let mut union: Option<Bounds<Pixels>> = None;
        for id in blocks {
            let found = top
                .iter()
                .find(|(_, bid, _)| bid == id)
                .map(|(_, _, b)| *b)
                .or_else(|| targets.iter().find(|t| t.block == *id).map(|t| t.bounds));
            if let Some(b) = found {
                union = Some(match union {
                    Some(acc) => acc.union(&b),
                    None => b,
                });
            }
        }
        union
    }

    fn new_block_drag(&self, blocks: Vec<BlockId>, at: Point<Pixels>) -> BlockDrag {
        let content = self.frame.borrow().content;
        let group = self.drag_group_bounds(&blocks);
        let fallback_width = content.map(|c| c.size.width).unwrap_or(px(560.));
        let (grab_offset, width) = match group {
            Some(b) => {
                let raw = at - b.origin;
                // Keep card anchored near its real position while preventing extreme vertical drift
                // when grabbing a very tall block near the bottom.
                let clamped_y = raw.y.clamp(px(-16.), px(280.));
                let clamped_x = raw.x.clamp(px(-48.), b.size.width.max(px(48.)));
                let w = if b.size.width > px(40.) { b.size.width } else { fallback_width };
                (gpui::point(clamped_x, clamped_y), w)
            }
            None => (DEFAULT_BLOCK_GRAB_OFFSET, fallback_width),
        };
        BlockDrag {
            blocks,
            start: at,
            current: at,
            follower: folio_ui::PointerFollower::new(at, std::time::Instant::now()),
            grab_offset,
            width,
            started_at: None,
            active: false,
        }
    }

    fn is_single_reorderable_item_drag(&self, blocks: &[BlockId]) -> Option<BlockId> {
        let &[item] = blocks else {
            return None;
        };
        matches!(
            self.model.doc.kind(item),
            Some(BlockKindData::ListItem { .. })
        )
        .then_some(item)
    }

    fn column_drop_target_at(&self, at: Point<Pixels>, blocks: &[BlockId]) -> Option<BlockDropTarget> {
        let doc = &self.model.doc;
        if blocks.iter().any(|id| {
            matches!(
                doc.kind(*id),
                Some(
                    BlockKindData::Columns
                        | BlockKindData::FrontMatter { .. }
                        | BlockKindData::FootnoteSection
                        | BlockKindData::Footnote { .. }
                )
            )
        }) {
            return None;
        }
        if let Some(handle) = &self.scroll_handle {
            let viewport = handle.bounds();
            if !viewport.is_empty()
                && (at.y < viewport.top()
                    || at.y > viewport.bottom()
                    || at.x < viewport.left() - DRAG_VIEWPORT_H_SLACK
                    || at.x > viewport.right() + DRAG_VIEWPORT_H_SLACK)
            {
                return None;
            }
        }
        let content = self.frame.borrow().content?;
        let top_bounds = self.top_level_bounds();
        let dragged_item = self.is_single_reorderable_item_drag(blocks);
        let dragged_sole_list = dragged_item.and_then(|item| {
            let (list, _) = doc.index_in_parent(item)?;
            (doc.children(list).len() == 1).then_some(list)
        });
        let first_drag = *blocks.first()?;
        let src_parent = doc.parent(first_drag);
        let src_empties = src_parent.is_some_and(|p| doc.children(p).len() == blocks.len());

        for &(_, top_id, top_b) in &top_bounds {
            if at.y < top_b.top() || at.y > top_b.bottom() {
                continue;
            }
            if matches!(doc.kind(top_id), Some(BlockKindData::Columns)) {
                let cols = doc.children(top_id);
                let frame = self.frame.borrow();
                let col_rects: Vec<(usize, BlockId, Bounds<Pixels>)> = cols
                    .iter()
                    .enumerate()
                    .filter_map(|(ix, &cid)| frame.column_boxes.get(&cid).map(|&b| (ix, cid, b)))
                    .collect();
                drop(frame);
                if col_rects.is_empty() {
                    continue;
                }
                let side_by_side = col_rects.len() >= 2
                    && (col_rects[1].2.left() - col_rects[0].2.left()).abs() >= px(4.);
                let same_cols_reordering = src_empties
                    && src_parent.is_some_and(|p| doc.parent(p) == Some(top_id));
                let can_add_col = cols.len() < super::kind::MAX_COLUMNS
                    && f32::from(content.size.width) >= (cols.len() + 1) as f32 * MIN_COLUMN_PX
                        + cols.len() as f32 * COLUMN_GUTTER_PX;
                if side_by_side && (can_add_col || same_cols_reordering) {
                    let first_col = col_rects.first().unwrap().2;
                    let last_col = col_rects.last().unwrap().2;
                    if at.x >= content.left() - DRAG_CARD_EDGE_OUTER_SLACK
                        && at.x <= first_col.left() + px(26.)
                    {
                        return Some(BlockDropTarget::ColumnSplit {
                            columns: top_id,
                            index: 0,
                        });
                    }
                    if at.x >= last_col.right() - px(26.)
                        && at.x <= content.right() + DRAG_CARD_EDGE_OUTER_SLACK
                    {
                        return Some(BlockDropTarget::ColumnSplit {
                            columns: top_id,
                            index: cols.len(),
                        });
                    }
                    for pair in col_rects.windows(2) {
                        let (_, _, left_b) = pair[0];
                        let (right_ix, _, right_b) = pair[1];
                        if at.x >= left_b.right() - px(12.) && at.x <= right_b.left() + px(12.) {
                            return Some(BlockDropTarget::ColumnSplit {
                                columns: top_id,
                                index: right_ix,
                            });
                        }
                    }
                }
                // Let the very top/bottom 6px border of the whole Columns row fall through to TopGap.
                if at.y < top_b.top() + px(6.) || at.y > top_b.bottom() - px(6.) {
                    return None;
                }
                // Pick the column under or nearest to `at`.
                let (_, col_id, _) = col_rects
                    .iter()
                    .min_by(|(_, _, a), (_, _, b)| {
                        let dx = |r: Bounds<Pixels>| {
                            if at.x < r.left() { r.left() - at.x }
                            else if at.x > r.right() { at.x - r.right() }
                            else { px(0.) }
                        };
                        let dy = |r: Bounds<Pixels>| {
                            if at.y < r.top() { r.top() - at.y }
                            else if at.y > r.bottom() { at.y - r.bottom() }
                            else { px(0.) }
                        };
                        if side_by_side {
                            dx(*a).partial_cmp(&dx(*b)).unwrap_or(std::cmp::Ordering::Equal)
                        } else {
                            dy(*a).partial_cmp(&dy(*b)).unwrap_or(std::cmp::Ordering::Equal)
                        }
                    })
                    .copied()?;
                let child_bounds = self.column_child_bounds(col_id);
                let col_children_len = doc.children(col_id).len();
                let slot = child_bounds
                    .iter()
                    .find(|(_, _, b)| at.y < b.center().y)
                    .map(|(ix, _, _)| *ix)
                    .unwrap_or(col_children_len);
                return Some(BlockDropTarget::ColumnGap {
                    column: col_id,
                    index: slot,
                });
            }

            // Regular top-level block: check left/right edge vertical blue bar to create 2 columns.
            if matches!(
                doc.kind(top_id),
                Some(BlockKindData::FrontMatter { .. } | BlockKindData::FootnoteSection)
            ) || blocks.contains(&top_id)
                || dragged_sole_list == Some(top_id)
                || f32::from(content.size.width) < NARROW_STACK_WIDTH_PX
            {
                continue;
            }
            let inset_y = if top_b.size.height >= px(32.) { px(4.) } else { px(0.) };
            if at.y < top_b.top() + inset_y || at.y > top_b.bottom() - inset_y {
                continue;
            }
            let edge_w = (content.size.width * 0.16).clamp(px(36.), px(64.));
            if at.x >= content.left() - DRAG_CARD_EDGE_OUTER_SLACK
                && at.x <= content.left() + edge_w
            {
                return Some(BlockDropTarget::BesideBlock {
                    block: top_id,
                    after: false,
                });
            }
            if at.x >= content.right() - edge_w
                && at.x <= content.right() + DRAG_CARD_EDGE_OUTER_SLACK
            {
                return Some(BlockDropTarget::BesideBlock {
                    block: top_id,
                    after: true,
                });
            }
        }
        None
    }

    fn drop_target_at(&self, at: Point<Pixels>, blocks: &[BlockId]) -> Option<BlockDropTarget> {
        if let Some(col_target) = self.column_drop_target_at(at, blocks) {
            return Some(col_target);
        }
        let Some(dragged_item) = self.is_single_reorderable_item_drag(blocks) else {
            if self
                .top_level_bounds()
                .iter()
                .any(|(_, id, bounds)| {
                    self.model.doc.kind(*id) == Some(&BlockKindData::FootnoteSection)
                        && bounds.contains(&at)
                })
            {
                return None;
            }
            return self.block_insertion_gap_at(at).map(BlockDropTarget::TopGap);
        };
        let dragged_from_footnotes = self
            .model
            .doc
            .parent(dragged_item)
            .is_some_and(|parent| {
                matches!(self.model.doc.kind(parent), Some(BlockKindData::FootnoteSection))
            });
        if let Some(handle) = &self.scroll_handle {
            let viewport = handle.bounds();
            if !viewport.is_empty() && !viewport.contains(&at) {
                return None;
            }
        }
        let doc = &self.model.doc;
        let targets = self.handle_targets();
        if targets.is_empty() {
            return None;
        }
        let has_header = doc
            .children(doc.root)
            .first()
            .and_then(|id| doc.kind(*id))
            .is_some_and(|k| matches!(k, BlockKindData::FrontMatter { .. }));

        let gap_ix = targets
            .iter()
            .position(|t| at.y < t.bounds.center().y)
            .unwrap_or(targets.len());
        let prev = gap_ix.checked_sub(1).and_then(|i| targets.get(i));
        let next = targets.get(gap_ix);

        let list_gap_for = |item_id: BlockId, after: bool| -> Option<BlockDropTarget> {
            if !matches!(
                doc.kind(item_id),
                Some(BlockKindData::ListItem { .. } | BlockKindData::Footnote { .. })
            ) {
                return None;
            }
            let (list, ix) = doc.index_in_parent(item_id)?;
            let target_is_footnote = doc.kind(list)
                == Some(&BlockKindData::FootnoteSection);
            if dragged_from_footnotes != target_is_footnote {
                return None;
            }
            if doc.path(list).contains(&dragged_item) {
                return None;
            }
            Some(BlockDropTarget::ListGap {
                list,
                index: if after { ix + 1 } else { ix },
            })
        };

        if let (Some(p), Some(n)) = (prev, next) {
            let next_is_footnote = doc
                .path(n.block)
                .get(1)
                .and_then(|top| doc.kind(*top))
                == Some(&BlockKindData::FootnoteSection);
            if next_is_footnote {
                return list_gap_for(n.block, false);
            }
            if let (Some((p_list, _)), Some((n_list, n_ix))) = (
                matches!(
                    doc.kind(p.block),
                    Some(BlockKindData::ListItem { .. } | BlockKindData::Footnote { .. })
                )
                    .then(|| doc.index_in_parent(p.block))
                    .flatten(),
                matches!(
                    doc.kind(n.block),
                    Some(BlockKindData::ListItem { .. } | BlockKindData::Footnote { .. })
                )
                    .then(|| doc.index_in_parent(n.block))
                    .flatten(),
            ) {
                if p_list == n_list
                    && (doc.kind(p_list) == Some(&BlockKindData::FootnoteSection))
                        == dragged_from_footnotes
                    && !doc.path(n_list).contains(&dragged_item)
                {
                    return Some(BlockDropTarget::ListGap {
                        list: n_list,
                        index: n_ix,
                    });
                }
                if let Some(gap) = list_gap_for(p.block, true) {
                    return Some(gap);
                }
                if let Some(gap) = list_gap_for(n.block, false) {
                    return Some(gap);
                }
            }
            let top_block = doc.path(n.block).get(1).copied()?;
            let (_, root_ix) = doc.index_in_parent(top_block)?;
            return (!dragged_from_footnotes)
                .then_some(BlockDropTarget::TopGap(root_ix.max(usize::from(has_header))));
        }

        if let Some(n) = next {
            if let Some(gap) = list_gap_for(n.block, false) {
                return Some(gap);
            }
            if !dragged_from_footnotes
                && doc
                    .path(n.block)
                    .get(1)
                    .and_then(|top| doc.kind(*top))
                    == Some(&BlockKindData::FootnoteSection)
            {
                return None;
            }
            let top_block = doc.path(n.block).get(1).copied()?;
            let (_, root_ix) = doc.index_in_parent(top_block)?;
            return (!dragged_from_footnotes)
                .then_some(BlockDropTarget::TopGap(root_ix.max(usize::from(has_header))));
        }

        if let Some(p) = prev {
            if let Some(gap) = list_gap_for(p.block, true) {
                return Some(gap);
            }
            let top_block = doc.path(p.block).get(1).copied()?;
            let (_, root_ix) = doc.index_in_parent(top_block)?;
            return (!dragged_from_footnotes).then_some(BlockDropTarget::TopGap(root_ix + 1));
        }

        None
    }

    /// Arm reordering from a host-provided handle for a top-level document block.
    /// When `block` belongs to an active top-level multi-block selection, drags the whole group.
    pub fn arm_top_block_drag(&mut self, block: BlockId, at: Point<Pixels>) {
        let doc = &self.model.doc;
        if self.readonly
            || doc.parent(block) != Some(doc.root)
            || matches!(
                doc.kind(block),
                Some(BlockKindData::FrontMatter { .. } | BlockKindData::FootnoteSection)
            )
        {
            self.block_drag = None;
            return;
        }
        let blocks = match self.model.selected_blocks() {
            Some((parent, range)) if parent == doc.root => {
                let slice: Vec<BlockId> = doc
                    .children(parent)
                    .get(range)
                    .unwrap_or_default()
                    .iter()
                    .copied()
                    .filter(|id| !matches!(doc.kind(*id), Some(BlockKindData::FrontMatter { .. })))
                    .collect();
                if slice
                    .iter()
                    .any(|id| doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
                {
                    self.block_drag = None;
                    return;
                }
                if slice.contains(&block) {
                    slice
                } else {
                    vec![block]
                }
            }
            _ => vec![block],
        };
        self.block_drag = Some(self.new_block_drag(blocks, at));
    }

    /// Whether the armed press has crossed the drag threshold and owns the gesture.
    pub fn is_block_dragging(&self) -> bool {
        self.block_drag.as_ref().is_some_and(|drag| drag.active)
    }

    /// Current lift-in progress for an active block drag (light snappy pop curve).
    pub(crate) fn block_drag_lift(&self, reduce_motion: bool) -> (f32, bool) {
        let Some(started) = self.block_drag.as_ref().filter(|d| d.active).and_then(|d| d.started_at) else {
            return (1., false);
        };
        if reduce_motion {
            return (1., false);
        }
        folio_ui::lift_pop_curve(started.elapsed().as_secs_f32())
    }

    /// Steps the human-hand smoothed pointer follower for an active block drag.
    pub(crate) fn step_block_drag_follower(
        &mut self,
        now: std::time::Instant,
        reduce_motion: bool,
    ) -> Option<(Point<Pixels>, bool)> {
        let drag = self.block_drag.as_mut().filter(|d| d.active)?;
        Some(drag.follower.step(now, reduce_motion))
    }

    /// Updates and advances staggered ripple avoidance around the active block drop gap.
    pub(crate) fn step_block_ripple(
        &self,
        now: std::time::Instant,
        reduce_motion: bool,
    ) -> bool {
        let mut ripple = self.block_ripple.borrow_mut();
        let active_target = self
            .block_drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|drag| {
                // Hide ripple when hovering original slot or outside valid drop targets.
                self.drop_indicator()?;
                self.drop_target_at(drag.current, &drag.blocks)
                    .map(|target| (drag, target))
            });

        match active_target {
            Some((drag, BlockDropTarget::TopGap(to))) => {
                let doc = &self.model.doc;
                let children = doc.children(doc.root);
                let mut before = Vec::new();
                let mut after = Vec::new();
                for (ix, &id) in children.iter().enumerate() {
                    if drag.blocks.contains(&id)
                        || matches!(
                            doc.kind(id),
                            Some(
                                BlockKindData::FrontMatter { .. }
                                    | BlockKindData::FootnoteSection
                            )
                        )
                    {
                        continue;
                    }
                    if ix < to {
                        before.push(id);
                    } else {
                        after.push(id);
                    }
                }
                let mut neighbors = Vec::with_capacity(14);
                for (n, &id) in before.iter().rev().take(7).enumerate() {
                    neighbors.push((id, -1.0_f32, n));
                }
                for (n, &id) in after.iter().take(7).enumerate() {
                    neighbors.push((id, 1.0_f32, n));
                }
                let gap_id = (1u64 << 60) ^ (to as u64);
                ripple.set_gap(gap_id, neighbors, now);
            }
            Some((drag, BlockDropTarget::ColumnGap { column, index })) => {
                let doc = &self.model.doc;
                let children = doc.children(column);
                let mut before = Vec::new();
                let mut after = Vec::new();
                for (ix, &id) in children.iter().enumerate() {
                    if drag.blocks.contains(&id) {
                        continue;
                    }
                    if ix < index {
                        before.push(id);
                    } else {
                        after.push(id);
                    }
                }
                let mut neighbors = Vec::with_capacity(14);
                for (n, &id) in before.iter().rev().take(7).enumerate() {
                    neighbors.push((id, -1.0_f32, n));
                }
                for (n, &id) in after.iter().take(7).enumerate() {
                    neighbors.push((id, 1.0_f32, n));
                }
                let gap_id = (2u64 << 60) ^ (column.as_u64().rotate_left(16)) ^ (index as u64);
                ripple.set_gap(gap_id, neighbors, now);
            }
            Some((drag, BlockDropTarget::ListGap { list, index })) => {
                let doc = &self.model.doc;
                let children = doc.children(list);
                let mut before = Vec::new();
                let mut after = Vec::new();
                for (ix, &id) in children.iter().enumerate() {
                    if drag.blocks.contains(&id) {
                        continue;
                    }
                    if ix < index {
                        before.push(id);
                    } else {
                        after.push(id);
                    }
                }
                let mut neighbors = Vec::with_capacity(14);
                for (n, &id) in before.iter().rev().take(7).enumerate() {
                    neighbors.push((id, -1.0_f32, n));
                }
                for (n, &id) in after.iter().take(7).enumerate() {
                    neighbors.push((id, 1.0_f32, n));
                }
                let gap_id = (3u64 << 60) ^ (list.as_u64().rotate_left(16)) ^ (index as u64);
                ripple.set_gap(gap_id, neighbors, now);
            }
            _ => {
                ripple.clear_gap(now);
            }
        }
        ripple.advance(now, reduce_motion)
    }

    /// Cancel an active block drag (e.g. Escape) and smoothly snap back to original place.
    pub(crate) fn cancel_block_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.block_drag.take() else {
            return false;
        };
        let now = std::time::Instant::now();
        self.block_ripple.borrow_mut().clear_gap(now);
        if drag.active {
            let lift = drag
                .started_at
                .map(|t0| folio_ui::lift_pop_curve(t0.elapsed().as_secs_f32()).0)
                .unwrap_or(1.);
            let card_origin = block_drag_card_origin(drag.follower.current(), drag.grab_offset, lift);
            self.block_drop_settle = Some(BlockDropSettle {
                blocks: drag.blocks,
                card_origin,
                moved: false,
                started_at: now,
            });
            cx.emit(BlockEditorEvent::BlockDragEnded);
            cx.notify();
            return true;
        }
        false
    }

    /// D22: pointer moved with the button down. Returns whether a block
    /// drag owns the move (no text selection then).
    pub(crate) fn block_drag_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        use gpui::px;
        let Some(mut drag) = self.block_drag.clone() else {
            return false;
        };
        let now = std::time::Instant::now();
        if !drag.active {
            let d = at - drag.start;
            if d.x.abs().max(d.y.abs()) < px(6.) {
                return false;
            }
            drag.active = true;
            drag.started_at = Some(now);
            drag.follower = folio_ui::PointerFollower::new(at, now);
            self.block_drop_settle = None;
            self.block_drop_indicator.borrow_mut().reset();
            self.dragging = false;
            self.marquee = None;
            self.end_composition();
            if let (Some(&anchor), Some(&head)) = (drag.blocks.first(), drag.blocks.last()) {
                let _ = self.model.set_selection(BlockSelection::Blocks { anchor, head });
                self.selection_changed(cx);
            }
        }
        drag.current = at;
        drag.follower.set_target(at);
        self.block_drag = Some(drag);
        cx.notify();
        true
    }

    /// D22: button released. Drops an active drag (one undo step).
    pub(crate) fn finish_block_drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.block_drag.take() else {
            return;
        };
        let now = std::time::Instant::now();
        self.block_ripple.borrow_mut().clear_gap(now);
        if drag.active {
            let lift = drag
                .started_at
                .map(|t0| folio_ui::lift_pop_curve(t0.elapsed().as_secs_f32()).0)
                .unwrap_or(1.);
            let card_origin = block_drag_card_origin(drag.follower.current(), drag.grab_offset, lift);
            let mut moved = false;
            // Resolve against the current layout and release position, including any scroll.
            if let Some(target) = self.drop_target_at(at, &drag.blocks) {
                let before_rev = self.model.structure_revision();
                self.model.break_coalescing();
                if let Some(item) = self.is_single_reorderable_item_drag(&drag.blocks) {
                    self.edit(
                        EditOrigin::Command("move_list_item"),
                        |m| m.move_list_item_to(item, target).map(|_| ()),
                        cx,
                    );
                } else {
                    self.edit(
                        EditOrigin::Command("move_block_to"),
                        |m| m.move_blocks_to_target(&drag.blocks, target).map(|_| ()),
                        cx,
                    );
                }
                self.model.break_coalescing();
                // Keep the viewport anchored where the user dropped the block(s).
                self.reveal.set(false);
                self.scroll_glide.borrow_mut().cancel();
                moved = self.model.structure_revision() != before_rev;
            }
            self.block_drop_settle = Some(BlockDropSettle {
                blocks: drag.blocks,
                card_origin,
                moved,
                started_at: now,
            });
            cx.emit(BlockEditorEvent::BlockDragEnded);
            cx.notify();
        }
    }

    /// D22: where to paint the drop indicator of an active drag: a line in
    /// a valid reorder gap, spanning the editor's content column (or list indent).
    pub(crate) fn drop_indicator(&self) -> Option<Bounds<Pixels>> {
        use gpui::{point, px, size};
        let drag = self.block_drag.as_ref().filter(|d| d.active)?;
        // Scrolling changes the hit geometry even while the pointer stays still.
        let target = self.drop_target_at(drag.current, &drag.blocks)?;
        let content = self.frame.borrow().content?;
        let doc = &self.model.doc;

        match target {
            BlockDropTarget::TopGap(to) => {
                if let Some(item) = self.is_single_reorderable_item_drag(&drag.blocks) {
                    if let Some((orig_list, _)) = doc.index_in_parent(item)
                        && doc.parent(orig_list) == Some(doc.root)
                        && doc.children(orig_list).len() == 1
                        && let Some((_, root_ix)) = doc.index_in_parent(orig_list)
                        && (root_ix..=root_ix + 1).contains(&to)
                    {
                        return None;
                    }
                } else {
                    let first = *drag.blocks.first()?;
                    let (parent, start) = doc.index_in_parent(first)?;
                    let end = start + drag.blocks.len();
                    if parent == doc.root && (start..=end).contains(&to) {
                        return None;
                    }
                }
                self.block_insertion_line(to)
            }
            BlockDropTarget::ListGap { list, index } => {
                let dragged_item = self.is_single_reorderable_item_drag(&drag.blocks)?;
                if let Some((orig_list, orig_ix)) = doc.index_in_parent(dragged_item)
                    && orig_list == list
                    && (index == orig_ix || index == orig_ix + 1)
                {
                    return None;
                }
                let list_children = doc.children(list);
                let targets = self.handle_targets();
                let prev_bounds = index
                    .checked_sub(1)
                    .and_then(|i| list_children.get(i))
                    .and_then(|id| targets.iter().find(|t| t.block == *id))
                    .map(|t| t.bounds);
                let next_bounds = list_children
                    .get(index)
                    .and_then(|id| targets.iter().find(|t| t.block == *id))
                    .map(|t| t.bounds);
                let (y, left) = match (prev_bounds, next_bounds) {
                    (Some(a), Some(b)) => ((a.bottom() + b.top()) / 2., a.left().min(b.left())),
                    (None, Some(b)) => (b.top() - px(3.), b.left()),
                    (Some(a), None) => (a.bottom() + px(3.), a.left()),
                    (None, None) => return None,
                };
                let right_bound = self
                    .frame
                    .borrow()
                    .column_bounds_for_block(list)
                    .map(|c| c.right())
                    .unwrap_or_else(|| content.right());
                let line_left = left.max(content.left());
                let line_width = (right_bound - line_left).max(px(24.));
                Some(gpui::Bounds::new(
                    point(line_left, y - px(1.)),
                    size(line_width, px(2.)),
                ))
            }
            BlockDropTarget::ColumnGap { column, index } => {
                let first = *drag.blocks.first()?;
                if let Some((parent, start)) = doc.index_in_parent(first)
                    && parent == column
                    && (start..=start + drag.blocks.len()).contains(&index)
                {
                    return None;
                }
                let col_b = *self.frame.borrow().column_boxes.get(&column)?;
                let child_bounds = self.column_child_bounds(column);
                let prev = child_bounds.iter().rev().find(|(ix, _, _)| *ix < index);
                let next = child_bounds.iter().find(|(ix, _, _)| *ix >= index);
                let y = match (prev, next) {
                    (Some((_, _, a)), Some((_, _, b))) => (a.bottom() + b.top()) / 2.,
                    (None, Some((_, _, b))) => b.top() - px(3.),
                    (Some((_, _, a)), None) => a.bottom() + px(3.),
                    (None, None) => col_b.top() + px(2.),
                };
                Some(Bounds::new(
                    point(col_b.left(), y - px(1.)),
                    size(col_b.size.width.max(px(24.)), px(2.5)),
                ))
            }
            BlockDropTarget::BesideBlock { block, after } => {
                let (_, _, b) = self
                    .top_level_bounds()
                    .into_iter()
                    .find(|(_, id, _)| *id == block)?;
                let x = if after {
                    content.right() + px(3.)
                } else {
                    content.left() - px(6.5)
                };
                Some(Bounds::new(
                    point(x, b.top()),
                    size(px(3.5), b.size.height.max(px(24.))),
                ))
            }
            BlockDropTarget::ColumnSplit { columns, index } => {
                let frame = self.frame.borrow();
                let cols_b = *frame.columns_boxes.get(&columns)?;
                let cols = doc.children(columns);
                let x = if index == 0 {
                    content.left() - px(6.5)
                } else if index >= cols.len() {
                    content.right() + px(3.)
                } else {
                    let left_b = frame.column_boxes.get(&cols[index - 1])?;
                    let right_b = frame.column_boxes.get(&cols[index])?;
                    (left_b.right() + right_b.left()) / 2. - px(1.75)
                };
                Some(Bounds::new(
                    point(x, cols_b.top()),
                    size(px(3.5), cols_b.size.height.max(px(28.))),
                ))
            }
        }
    }

    /// Subtle preview highlight zone during active block drag into/beside columns.
    /// Returns `(bounds, fill_alpha, is_new_column)`.
    pub(crate) fn drop_preview_zone(&self) -> Option<(Bounds<Pixels>, f32, bool)> {
        use gpui::{point, px, size};
        let drag = self.block_drag.as_ref().filter(|d| d.active)?;
        let target = self.drop_target_at(drag.current, &drag.blocks)?;
        let content = self.frame.borrow().content?;
        let doc = &self.model.doc;
        match target {
            BlockDropTarget::BesideBlock { block, after } => {
                let (_, _, b) = self
                    .top_level_bounds()
                    .into_iter()
                    .find(|(_, id, _)| *id == block)?;
                let band_w = (content.size.width * 0.34).clamp(px(96.), px(220.));
                let x = if after {
                    content.right() - band_w
                } else {
                    content.left()
                };
                Some((
                    Bounds::new(point(x, b.top() - px(2.)), size(band_w, (b.size.height + px(4.)).max(px(28.)))),
                    0.095,
                    true,
                ))
            }
            BlockDropTarget::ColumnSplit { columns, index } => {
                let frame = self.frame.borrow();
                let cols_b = *frame.columns_boxes.get(&columns)?;
                let cols = doc.children(columns);
                let band_w = px(44.);
                let x = if index == 0 {
                    content.left() - px(4.)
                } else if index >= cols.len() {
                    content.right() - band_w + px(4.)
                } else {
                    let left_b = frame.column_boxes.get(&cols[index - 1])?;
                    let right_b = frame.column_boxes.get(&cols[index])?;
                    (left_b.right() + right_b.left()) / 2. - band_w / 2.
                };
                Some((
                    Bounds::new(point(x, cols_b.top() - px(2.)), size(band_w, (cols_b.size.height + px(4.)).max(px(32.)))),
                    0.095,
                    true,
                ))
            }
            BlockDropTarget::ColumnGap { column, .. } => {
                let col_b = *self.frame.borrow().column_boxes.get(&column)?;
                Some((
                    Bounds::from_corners(
                        point(col_b.left() - px(5.), col_b.top() - px(4.)),
                        point(col_b.right() + px(5.), col_b.bottom() + px(4.)),
                    ),
                    0.04,
                    false,
                ))
            }
            _ => None,
        }
    }

    pub(crate) fn block_insertion_line(&self, gap: usize) -> Option<Bounds<Pixels>> {
        let content = self.frame.borrow().content?;
        let blocks = self.top_level_bounds();
        let prev = blocks.iter().rev().find(|(ix, _, _)| *ix < gap);
        let next = blocks.iter().find(|(ix, _, _)| *ix >= gap);
        let y = match (prev, next) {
            (Some((_, _, a)), Some((_, _, b))) => (a.bottom() + b.top()) / 2.,
            (None, Some((_, _, b))) => b.top() - px(3.),
            (Some((_, _, a)), None) => a.bottom() + px(3.),
            (None, None) => return None,
        };
        Some(Bounds::new(
            point(content.left(), y - px(1.)),
            size(content.size.width, px(2.)),
        ))
    }

    fn current_scroll_offset(&self) -> Point<Pixels> {
        self.scroll_handle
            .as_ref()
            .map_or_else(Point::default, |scroll| scroll.offset())
    }

    /// Whether `at` falls in blank space (outer margins, inter-block gaps, or
    /// empty whitespace to the right of a short text line) rather than on text,
    /// a table cell, a code block body, or an atomic block.
    pub(crate) fn is_blank_at(&self, at: Point<Pixels>) -> bool {
        use gpui::px;
        let frame = self.frame.borrow();
        if frame.grids.iter().any(|g| g.bounds.contains(&at))
            || frame.cell_boxes.values().any(|b| b.contains(&at))
            || frame.table_viewports.values().any(|b| b.contains(&at))
        {
            return false;
        }
        if frame.content.is_some_and(|c| !c.contains(&at)) {
            return true;
        }
        for leaf in &frame.leaves {
            let b = leaf.bounds();
            if at.y < b.top() || at.y > b.bottom() {
                continue;
            }
            if leaf.info.atomic {
                if b.contains(&at) {
                    return false;
                }
                continue;
            }
            if matches!(
                self.model.doc.kind(leaf.info.block),
                Some(BlockKindData::CodeBlock { .. })
            ) {
                if b.contains(&at) {
                    return false;
                }
                continue;
            }
            if at.x < b.left() - px(4.) {
                continue;
            }
            let offset = leaf.offset_at(at);
            let caret_x = leaf.caret_point(offset).x;
            let slack = (leaf.line_height() * 0.6).max(px(16.));
            if (at.x - caret_x).abs() <= slack {
                return false;
            }
        }
        true
    }

    /// Arm a marquee block selection from the host's outer blank area (margins
    /// or trailing space outside the editor column). Returns `true` if armed.
    pub fn begin_outer_marquee(&mut self, at: Point<Pixels>) -> bool {
        if self.dragging
            || self.marquee.is_some()
            || self.block_drag.is_some()
            || self.image_resize.is_some()
            || self.is_table_interacting()
            || !self.is_blank_at(at)
        {
            return false;
        }
        self.marquee = Some(MarqueeSelection {
            start_window: at,
            start_scroll: self.current_scroll_offset(),
            current: at,
            active: false,
            anchor_block: None,
            from_outer_blank: true,
        });
        true
    }

    /// Arm a marquee block selection from blank space inside the editor column.
    pub(crate) fn arm_inner_marquee(&mut self, at: Point<Pixels>) {
        self.marquee = Some(MarqueeSelection {
            start_window: at,
            start_scroll: self.current_scroll_offset(),
            current: at,
            active: false,
            anchor_block: None,
            from_outer_blank: false,
        });
    }

    pub fn is_marquee_active(&self) -> bool {
        self.marquee.as_ref().is_some_and(|m| m.active)
    }

    pub(crate) fn has_marquee(&self) -> bool {
        self.marquee.is_some()
    }

    /// Active marquee rectangle in current window coordinates, compensated for
    /// any scroll that occurred since the drag began.
    pub(crate) fn marquee_rect(&self) -> Option<Bounds<Pixels>> {
        let m = self.marquee.as_ref().filter(|m| m.active)?;
        let start = m.start_window + (self.current_scroll_offset() - m.start_scroll);
        let end = m.current;
        Some(Bounds::from_corners(
            gpui::point(start.x.min(end.x), start.y.min(end.y)),
            gpui::point(start.x.max(end.x), start.y.max(end.y)),
        ))
    }

    fn apply_marquee_selection(&mut self, cx: &mut Context<Self>) {
        let Some(rect) = self.marquee_rect() else {
            return;
        };
        let content = self.frame.borrow().content;
        let overlaps_content_x =
            content.is_none_or(|c| c.left() < rect.right() && c.right() > rect.left());
        if !overlaps_content_x {
            if let Some(m) = self.marquee.as_mut() {
                m.anchor_block = None;
            }
            if self.model.is_block_selection() {
                self.collapse_blocks(false, cx);
            }
            return;
        }
        let targets = self.handle_targets();
        let mut hit_first: Option<BlockId> = None;
        let mut hit_last: Option<BlockId> = None;
        for target in &targets {
            let b = target.bounds;
            let row = if let Some(c) = content {
                Bounds::from_corners(
                    gpui::point(c.left().min(b.left()), b.top()),
                    gpui::point(c.right().max(b.right()), b.bottom()),
                )
            } else {
                b
            };
            let intersects = row.left() < rect.right()
                && row.right() > rect.left()
                && row.top() < rect.bottom()
                && row.bottom() > rect.top();
            if intersects {
                if hit_first.is_none() {
                    hit_first = Some(target.block);
                }
                hit_last = Some(target.block);
            }
        }
        if let (Some(lo), Some(hi)) = (hit_first, hit_last) {
            let start_y = self.marquee.as_ref().map_or(rect.top(), |m| {
                (m.start_window + (self.current_scroll_offset() - m.start_scroll)).y
            });
            let current_y = self.marquee.as_ref().map_or(rect.bottom(), |m| m.current.y);
            let anchor_block = {
                let m = self.marquee.as_mut().expect("active marquee");
                *m.anchor_block
                    .get_or_insert(if start_y <= current_y { lo } else { hi })
            };
            let doc = &self.model.doc;
            let rank_of = |block: BlockId| doc.order.rank(doc.first_leaf_in(block).block);
            let (final_first, final_last) = if doc.get(anchor_block).is_some() {
                let active_edge = if start_y <= current_y { hi } else { lo };
                if rank_of(anchor_block) <= rank_of(active_edge) {
                    (anchor_block, active_edge)
                } else {
                    (active_edge, anchor_block)
                }
            } else {
                (lo, hi)
            };
            let next = BlockSelection::Blocks {
                anchor: final_first,
                head: final_last,
            };
            if *self.model.selection() != next {
                let _ = self.model.set_selection(next);
                self.selection_changed(cx);
            }
        } else {
            if let Some(m) = self.marquee.as_mut() {
                m.anchor_block = None;
            }
            if self.model.is_block_selection() {
                self.collapse_blocks(false, cx);
            }
        }
    }

    /// Update an armed or active marquee on pointer move. Returns `true` when
    /// the marquee owns the drag (suppressing text drag selection).
    pub(crate) fn update_marquee(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        use gpui::px;
        let Some(m) = self.marquee.as_mut() else {
            return false;
        };
        m.current = at;
        if !m.active {
            let d = at - m.start_window;
            if d.x.abs().max(d.y.abs()) < px(4.) {
                return true;
            }
            m.active = true;
            self.dragging = false;
            self.end_composition();
        }
        self.apply_marquee_selection(cx);
        cx.notify();
        true
    }

    /// Finish the marquee gesture on mouse-up. An unactivated press in the outer
    /// blank area behaves like a normal click (places the caret nearest `at`).
    pub(crate) fn finish_marquee(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(m) = self.marquee.take() else {
            return;
        };
        if m.active {
            cx.notify();
        } else if m.from_outer_blank {
            self.mouse_at(at, false, cx);
        }
    }

    /// Desired per-frame vertical scroll delta for an active drag at a viewport edge.
    fn drag_autoscroll_delta(&self) -> Option<Pixels> {
        use gpui::px;
        let scroll = self.scroll_handle.as_ref()?;
        let viewport = scroll.bounds();
        if viewport.is_empty() {
            return None;
        }
        let y = if let Some(drag) = self.block_drag.as_ref().filter(|drag| drag.active) {
            if drag.current.x < viewport.left() || drag.current.x > viewport.right() {
                return None;
            }
            drag.current.y
        } else {
            self.marquee.as_ref().filter(|m| m.active)?.current.y
        };
        let edge = px(44.).min(viewport.size.height / 2.);
        let delta = if y < viewport.top() + edge {
            px(10. * f32::from((viewport.top() + edge - y) / edge).clamp(0.15, 2.0))
        } else if y > viewport.bottom() - edge {
            px(-10. * f32::from((y - (viewport.bottom() - edge)) / edge).clamp(0.15, 2.0))
        } else {
            return None;
        };
        let cur = scroll.offset();
        let max = scroll.max_offset();
        let next_y = (cur.y + delta).clamp(-max.y, px(0.));
        ((next_y - cur.y).abs() >= px(0.5)).then_some(next_y - cur.y)
    }

    pub(crate) fn drag_needs_autoscroll(&self) -> bool {
        self.drag_autoscroll_delta().is_some()
    }

    pub(crate) fn step_drag_autoscroll(&mut self, cx: &mut Context<Self>) {
        // The gesture may have ended since the frame was requested.
        let Some(delta_y) = self.drag_autoscroll_delta() else {
            return;
        };
        if let Some(scroll) = &self.scroll_handle {
            let cur = scroll.offset();
            scroll.set_offset(gpui::point(cur.x, cur.y + delta_y));
        }
        self.apply_marquee_selection(cx);
        cx.notify();
    }

    /// Whole-table handles: a square straddling each table frame's outer
    /// top-left corner, clear of the column grips (above the cells) and the
    /// row grips (left of the cells).
    #[cfg(test)]
    pub(crate) fn table_handles(&self) -> Vec<(BlockId, Bounds<Pixels>)> {
        use gpui::{point, px, size};
        self.frame
            .borrow()
            .grids
            .iter()
            .map(|g| {
                let o = g.bounds.origin;
                let s = px(TABLE_HANDLE_SIZE);
                (
                    g.table,
                    Bounds::new(
                        point(o.x - px(TABLE_HANDLE_OUTSET), o.y - px(TABLE_HANDLE_OUTSET)),
                        size(s, s),
                    ),
                )
            })
            .collect()
    }

    /// The code block (by the strip left of its text, inside the block's padding)
    /// whose handle is under `at`. Whole-table selection/drag is handled by the
    /// host's unified six-dot block handle instead of a separate corner square.
    pub(crate) fn block_handle_at(&self, at: Point<Pixels>) -> Option<BlockId> {
        use gpui::px;
        let in_edge = |b: &Bounds<Pixels>| {
            at.y >= b.top() && at.y < b.bottom() && at.x < b.left() && at.x >= b.left() - px(24.)
        };
        let frame = self.frame.borrow();
        frame
            .leaves
            .iter()
            .find(|leaf| self.model.doc.plain(leaf.info.block).is_some() && in_edge(&leaf.bounds()))
            .map(|leaf| leaf.info.block)
    }

    /// The start of the inline atom drawn under the window point `at` in
    /// the leaf a hit test found.
    fn atom_under(&self, pos: BlockPosition, at: Point<Pixels>) -> Option<BlockPosition> {
        let frame = self.frame.borrow();
        let range = frame.leaf(pos.block)?.atom_at(at)?;
        Some(BlockPosition::new(pos.block, range.start))
    }

    fn toggle_mark(&mut self, kind: MarkKind, cx: &mut Context<Self>) {
        let _ = self.run(EditorCommand::ToggleMark(kind), cx);
    }

    /// The selection as clipboard text, and whether it is the editor's own
    /// inline Markdown (D17): then the copy is tagged with
    /// [`COPY_TAG`] so paste parses it back.
    fn selected_text(&self) -> (String, CopyKind) {
        if let Some(table) = self.model.cells_markdown() {
            return (table, CopyKind::Blocks);
        }
        if let Some((parent, range)) = self.model.selected_blocks() {
            let ids = &self.model.doc.children(parent)[range];
            return (
                super::serialize::join_blocks(&self.model.doc, ids),
                CopyKind::Blocks,
            );
        }
        let Ok(range) = self.model.doc.resolve_selection(self.model.selection()) else {
            return (String::new(), CopyKind::External);
        };
        // Several blocks: Markdown for the whole selection (D18).
        if range.start.block != range.end.block
            && let Some(markdown) = super::slice::selection_markdown(&self.model.doc, range)
        {
            return (markdown, CopyKind::Blocks);
        }
        let mut inline_only = true;
        let text = self
            .model
            .text_ranges(range)
            .into_iter()
            .filter_map(|(id, lo, hi)| {
                // Marks and inline atoms copy as Markdown (an image as
                // `![alt](url)`, never the U+FFFC placeholder, #3113). A
                // partial selection serializes as its own inline, so
                // delimiters are always balanced at the cut edges.
                if let Some(inline) = self.model.doc.inline(id) {
                    return Some(super::serialize::inline_markdown(&inline.slice(lo..hi)));
                }
                inline_only = false;
                let text = self.model.doc.leaf_text(id)?;
                text.get(lo..hi).map(str::to_string)
            })
            .collect::<Vec<_>>()
            .join("\n");
        (
            text,
            if inline_only {
                CopyKind::Inline
            } else {
                CopyKind::External
            },
        )
    }

    // ---- action handlers --------------------------------------------------

    fn detect_armed_delete(&self, forward: bool) -> Option<crate::support::ArmedDelete> {
        let pos = self.model.caret()?;
        if !self.selection_ranges().is_empty() || self.model.doc.plain(pos.block).is_some() {
            return None;
        }
        // Caret directly on a block-level display formula / custom object:
        // arm the formula block itself before removing it.
        if matches!(self.model.doc.kind(pos.block), Some(BlockKindData::Custom)) {
            return Some(crate::support::ArmedDelete {
                caret: pos,
                forward,
                target: crate::support::ArmedTarget::AdjacentBlock { block: pos.block },
            });
        }
        let inline = self.model.doc.inline(pos.block)?;
        let text = inline.text();

        // 1. Empty balanced delimiter pair around the caret on Backspace.
        if !forward && let Some(range) = empty_pair_around(text, pos.offset) {
            return Some(crate::support::ArmedDelete {
                caret: pos,
                forward,
                target: crate::support::ArmedTarget::EmptyPair {
                    block: pos.block,
                    range,
                },
            });
        }

        // 2. Inline atom (inline formula / image) or outer edge of a link/citation.
        if !forward && pos.offset > 0 {
            if let Some((prev_ix, prev_ch)) = text[..pos.offset].char_indices().next_back() {
                if prev_ch == super::inline::ATOM_CHAR {
                    return Some(crate::support::ArmedDelete {
                        caret: pos,
                        forward,
                        target: crate::support::ArmedTarget::InlineSpan {
                            block: pos.block,
                            range: prev_ix..pos.offset,
                        },
                    });
                }
                if let Some(url) = link_url_at(inline, prev_ix) {
                    let inside_same = pos.offset < text.len()
                        && link_url_at(inline, pos.offset).as_ref() == Some(&url);
                    if !inside_same
                        && let Some(range) = link_extent(inline, prev_ix, &url)
                    {
                        return Some(crate::support::ArmedDelete {
                            caret: pos,
                            forward,
                            target: crate::support::ArmedTarget::InlineSpan {
                                block: pos.block,
                                range,
                            },
                        });
                    }
                }
            }
        } else if forward && pos.offset < text.len() {
            if let Some(next_ch) = text[pos.offset..].chars().next() {
                if next_ch == super::inline::ATOM_CHAR {
                    return Some(crate::support::ArmedDelete {
                        caret: pos,
                        forward,
                        target: crate::support::ArmedTarget::InlineSpan {
                            block: pos.block,
                            range: pos.offset..pos.offset + next_ch.len_utf8(),
                        },
                    });
                }
                if let Some(url) = link_url_at(inline, pos.offset) {
                    let inside_same = pos.offset > 0
                        && text[..pos.offset]
                            .char_indices()
                            .next_back()
                            .and_then(|(ix, _)| link_url_at(inline, ix))
                            .as_ref()
                            == Some(&url);
                    if !inside_same
                        && let Some(range) = link_extent(inline, pos.offset, &url)
                    {
                        return Some(crate::support::ArmedDelete {
                            caret: pos,
                            forward,
                            target: crate::support::ArmedTarget::InlineSpan {
                                block: pos.block,
                                range,
                            },
                        });
                    }
                }
            }
        }

        None
    }

    fn try_armed_delete(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        if self.readonly {
            return false;
        }
        let detected = self.detect_armed_delete(forward);
        if self.armed_delete.is_some() && self.armed_delete == detected {
            let Some(armed) = self.armed_delete.take() else {
                return false;
            };
            let origin = if forward {
                EditOrigin::DeleteForward
            } else {
                EditOrigin::Backspace
            };
            match armed.target {
                crate::support::ArmedTarget::InlineSpan { block, range }
                | crate::support::ArmedTarget::EmptyPair { block, range } => {
                    let _ = self.model.set_selection(BlockSelection::Text {
                        anchor: BlockPosition::new(block, range.start),
                        head: BlockPosition::new(block, range.end),
                    });
                    self.edit(origin, |m| m.delete(forward), cx);
                }
                crate::support::ArmedTarget::AdjacentBlock { block } => {
                    if self.model.caret().is_some_and(|c| c.block == block) {
                        self.edit(origin, |m| m.delete(forward), cx);
                    } else {
                        self.delete_block_target(block, cx);
                    }
                }
            }
            return true;
        }
        if let Some(armed) = detected {
            self.armed_delete = Some(armed);
            self.pause_blink(cx);
            cx.notify();
            return true;
        }
        if self.armed_delete.take().is_some() {
            cx.notify();
        }
        false
    }

    pub(crate) fn on_backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.end_composition();
        if let Some(caret) = self.model.caret()
            && caret.offset == 0
            && self.remove_if_empty_frontmatter(caret.block, cx)
        {
            return;
        }
        if self.reveal_delete_neighbour(false) { cx.notify(); return; }
        if self.try_armed_delete(false, cx) { return; }
        self.edit(EditOrigin::Backspace, |m| m.delete(false), cx);
    }
    pub(crate) fn on_delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.end_composition();
        if self.reveal_delete_neighbour(true) { cx.notify(); return; }
        if self.try_armed_delete(true, cx) { return; }
        self.edit(EditOrigin::DeleteForward, |m| m.delete(true), cx);
    }
    pub(crate) fn on_enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.readonly || self.is_composing() {
            return;
        }
        if let Some(block) = self.model.selected_blocks().and_then(|(parent, range)| {
            let ids = &self.model.doc.children(parent)[range];
            (ids.len() == 1).then_some(ids[0])
        }) && self.code_preview_matches(block)
        {
            if self.code_preview_hides_source(block) {
                let origin = EditOrigin::Command("insert_paragraph_after");
                self.edit(
                    origin,
                    |m| {
                        m.transact(origin, |tx| {
                            let parent = tx.doc.parent(block).unwrap_or(tx.doc.root);
                            let idx = tx
                                .doc
                                .children(parent)
                                .iter()
                                .position(|&id| id == block)
                                .map_or_else(|| tx.doc.children(parent).len(), |i| i + 1);
                            let para = crate::step::DetachedBlock::paragraph(InlineText::default());
                            let para_id = para.id;
                            tx.insert(parent, idx, vec![para])?;
                            Ok(Some(BlockSelection::caret(BlockPosition::new(para_id, 0))))
                        })?;
                        Ok(())
                    },
                    cx,
                );
            } else {
                self.enter_code_preview_source(block, cx);
            }
            return;
        }
        if let Some(h) = self.slash_key_handler.clone()
            && h(self, "enter", window, cx)
        {
            return;
        }
        if self.submit_policy == SubmitPolicy::Enter {
            cx.emit(BlockEditorEvent::SubmitRequested);
            return;
        }
        self.newline(cx);
    }
    pub(crate) fn on_structural_enter(
        &mut self,
        _: &StructuralEnter,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly || self.is_composing() {
            return;
        }
        self.newline(cx);
    }
    fn newline(&mut self, cx: &mut Context<Self>) {
        self.end_composition();
        if !self.readonly
            && matches!(self.model.selection(), BlockSelection::Text { anchor, head } if anchor == head)
            && let Some(caret) = self.model.caret()
            && let Some((fold, 0)) = self.model.doc.index_in_parent(caret.block)
            && matches!(self.model.doc.kind(fold), Some(super::kind::BlockKindData::Fold { .. }))
            && !self.is_fold_open(fold)
            && self.model.doc.leaf_len(caret.block) == Some(caret.offset)
        {
            self.edit(EditOrigin::Command("exit_fold"), |model| model.insert_after_fold(fold), cx);
            return;
        }
        // "```lang" then Enter: a code block.
        if !self.readonly
            && self.rule_on(RuleKind::CodeFence)
            && let Some(caret) = self.model.caret()
            && self.model.doc.kind(caret.block) == Some(&super::kind::BlockKindData::Paragraph)
            && caret.offset == self.model.doc.leaf_len(caret.block).unwrap_or(0)
            && let Some(lang) = self
                .model
                .doc
                .inline(caret.block)
                .and_then(|i| code_fence(i.text()))
        {
            self.fence_to_code_block(caret.block, lang, cx);
            return;
        }
        // Enter in a table cell (D13).
        if !self.readonly && self.model.current_cell().is_some() {
            self.model.break_coalescing();
            self.edit(
                EditOrigin::Command("table_enter"),
                |m| m.table_enter().map(|_| ()),
                cx,
            );
            self.model.break_coalescing();
            return;
        }
        // "| a | b |" then Enter at the end of a paragraph: a table.
        if !self.readonly
            && self.rule_on(RuleKind::Table)
            && let Some(caret) = self.model.caret()
            && caret.offset == self.model.doc.leaf_len(caret.block).unwrap_or(0)
            && self
                .model
                .doc
                .inline(caret.block)
                .is_some_and(|i| super::table::table_row_cells(i.text()).is_some())
        {
            let block = caret.block;
            self.model.break_coalescing();
            self.edit(
                EditOrigin::InputRule("table"),
                |m| m.paragraph_to_table(block).map(|_| ()),
                cx,
            );
            self.model.break_coalescing();
            return;
        }
        // Typing "---" + Enter on a line inside a FrontMatter block closes it
        // and moves the caret into the body paragraph below.
        if !self.readonly
            && let Some(caret) = self.model.caret()
            && matches!(
                self.model.doc.kind(caret.block),
                Some(super::kind::BlockKindData::FrontMatter { .. })
            )
            && let Some(text) = self.model.doc.plain(caret.block)
            && caret.offset == text.len()
        {
            let line_start = text.rfind('\n').map_or(0, |idx| idx + 1);
            let last_line = text[line_start..].trim();
            if last_line == "---" || last_line == "..." {
                let block = caret.block;
                let trimmed = if line_start > 0 {
                    text[..line_start - 1].to_owned()
                } else {
                    String::new()
                };
                if trimmed.trim().is_empty() {
                    self.code_preview_source = None;
                    self.edit(
                        EditOrigin::InputRule("frontmatter_close"),
                        |m| m.remove_block_cleanly(block).map(|_| ()),
                        cx,
                    );
                } else {
                    self.code_preview_source = None;
                    self.edit(
                        EditOrigin::InputRule("frontmatter_close"),
                        |m| {
                            m.replace_plain_block(block, &trimmed)?;
                            let _ = m.set_selection(BlockSelection::caret(BlockPosition::new(
                                block,
                                trimmed.len(),
                            )));
                            m.exit_block_edge(true).map(|_| ())
                        },
                        cx,
                    );
                }
                return;
            }
        }
        // "---" then Enter in an otherwise empty paragraph: Front Matter at the
        // very start of the document, horizontal rule everywhere else.
        if !self.readonly
            && self.rule_on(RuleKind::HorizontalRule)
            && let Some(caret) = self.model.caret()
            && self.model.doc.kind(caret.block) == Some(&super::kind::BlockKindData::Paragraph)
            && self.model.doc.inline(caret.block).map(|i| i.text()) == Some("---")
        {
            let block = caret.block;
            let at_doc_start = self
                .model
                .doc
                .children(self.model.doc.root)
                .first()
                == Some(&block);
            self.model.break_coalescing();
            self.model.history.begin_transaction();
            let _ = self.model.set_selection(BlockSelection::Text {
                anchor: BlockPosition::new(block, 0),
                head: BlockPosition::new(block, 3),
            });
            let _ = self.model.delete(false);
            let created_fm = if at_doc_start {
                self.model.paragraph_to_frontmatter().ok()
            } else {
                let _ = self.model.paragraph_to_rule();
                None
            };
            self.model.history.commit_transaction();
            self.model.break_coalescing();
            if let Some(fm_id) = created_fm {
                self.code_preview_source = Some(fm_id);
                self.after_edit(EditOrigin::InputRule("frontmatter"), cx);
            } else {
                self.after_edit(EditOrigin::InputRule("horizontal_rule"), cx);
            }
            return;
        }
        self.edit(EditOrigin::Command("split_block"), |m| m.split_block(), cx);
    }
    /// Shift+Enter (Ctrl+Enter in composer mode): a cell soft break;
    /// structural Enter elsewhere, without submission.
    pub(crate) fn on_soft_break(&mut self, _: &SoftBreak, _: &mut Window, cx: &mut Context<Self>) {
        if self.readonly || self.is_composing() {
            return;
        }
        self.end_composition();
        if self.model.current_cell().is_some() {
            self.model.break_coalescing();
            self.edit(
                EditOrigin::Command("cell_soft_break"),
                |m| m.cell_soft_break().map(|_| ()),
                cx,
            );
            self.model.break_coalescing();
        } else {
            self.newline(cx);
        }
    }

    /// Cmd/Ctrl+Enter: leave a table to the block after it.
    pub(crate) fn on_exit_block(&mut self, _: &ExitBlock, _: &mut Window, cx: &mut Context<Self>) {
        if self.readonly || self.is_composing() {
            return;
        }
        if matches!(
            self.submit_policy,
            SubmitPolicy::Enter | SubmitPolicy::ModifiedEnter
        ) {
            cx.emit(BlockEditorEvent::SubmitRequested);
            return;
        }
        self.end_composition();
        if self.readonly || self.model.current_cell().is_none() {
            cx.propagate();
            return;
        }
        self.model.break_coalescing();
        self.edit(
            EditOrigin::Command("table_exit"),
            |m| m.exit_table().map(|_| ()),
            cx,
        );
        self.model.break_coalescing();
    }
    pub(crate) fn on_exit_code_block_source(
        &mut self,
        _: &ExitCodeBlockSource,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.armed_delete.take().is_some() {
            cx.notify();
            return;
        }
        if self.code_preview_source.is_some() {
            self.exit_code_preview_source(cx);
        } else {
            cx.propagate();
        }
    }
    pub(crate) fn on_move_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(false, false, cx);
    }
    pub(crate) fn on_move_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(true, false, cx);
    }
    pub(crate) fn on_move_up(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(h) = self.slash_key_handler.clone()
            && h(self, "up", window, cx)
        {
            return;
        }
        self.vertical(false, false, cx);
    }
    pub(crate) fn on_move_down(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(h) = self.slash_key_handler.clone()
            && h(self, "down", window, cx)
        {
            return;
        }
        self.vertical(true, false, cx);
    }
    pub(crate) fn on_move_home(&mut self, _: &MoveHome, _: &mut Window, cx: &mut Context<Self>) {
        self.line_edge(false, false, cx);
    }
    pub(crate) fn on_move_end(&mut self, _: &MoveEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.line_edge(true, false, cx);
    }
    pub(crate) fn on_select_left(
        &mut self,
        _: &SelectLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.horizontal(false, true, cx);
    }
    pub(crate) fn on_select_right(
        &mut self,
        _: &SelectRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.horizontal(true, true, cx);
    }
    pub(crate) fn on_select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(false, true, cx);
    }
    pub(crate) fn on_select_down(
        &mut self,
        _: &SelectDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.vertical(true, true, cx);
    }
    pub(crate) fn on_select_home(
        &mut self,
        _: &SelectHome,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.line_edge(false, true, cx);
    }
    pub(crate) fn on_select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.line_edge(true, true, cx);
    }
    pub(crate) fn on_move_doc_start(
        &mut self,
        _: &MoveDocStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goal_x = None;
        self.move_to(self.model.doc.first_caret(), false, cx);
    }
    pub(crate) fn on_move_doc_end(
        &mut self,
        _: &MoveDocEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goal_x = None;
        self.move_to(self.model.doc.last_caret(), false, cx);
    }
    pub(crate) fn on_select_doc_start(
        &mut self,
        _: &SelectDocStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goal_x = None;
        self.move_to(self.model.doc.first_caret(), true, cx);
    }
    pub(crate) fn on_select_doc_end(
        &mut self,
        _: &SelectDocEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goal_x = None;
        self.move_to(self.model.doc.last_caret(), true, cx);
    }
    pub(crate) fn on_select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.end_composition();
        let _ = self.model.run(EditorCommand::SelectAll);
        self.selection_changed(cx);
        // The selection head is at the end of the document. Keep the current viewport.
        self.reveal.set(false);
    }
    pub(crate) fn on_expand_selection(
        &mut self,
        _: &ExpandSelection,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_composition();
        let current = self.model.selection().clone();
        let Some(next) = next_expanded_selection(&self.model.doc, &current) else {
            return;
        };
        if next == current {
            return;
        }
        self.selection_ladder.push(current);
        self.in_ladder = true;
        let _ = self.model.set_selection(next);
        self.selection_changed(cx);
        self.in_ladder = false;
    }
    pub(crate) fn on_shrink_selection(
        &mut self,
        _: &ShrinkSelection,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_composition();
        let Some(prev) = self.selection_ladder.pop() else {
            return;
        };
        self.in_ladder = true;
        if self.model.set_selection(prev).is_ok() {
            self.selection_changed(cx);
        }
        self.in_ladder = false;
    }
    pub(crate) fn on_undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.end_composition();
        self.undo(cx);
    }
    pub(crate) fn on_redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        self.end_composition();
        self.redo(cx);
    }
    pub(crate) fn on_normal_text(
        &mut self,
        _: &NormalText,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        self.end_composition();
        self.model.break_coalescing();
        let _ = self.run(EditorCommand::SetBlockKind(BlockKind::Paragraph), cx);
        self.model.break_coalescing();
    }
    pub(crate) fn on_close_table_menu(
        &mut self,
        _: &CloseTableMenu,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cancel_block_drag(cx) {
            return;
        }
        if self.cancel_image_resize(cx) {
            return;
        }
        if self.cancel_column_resize(cx) {
            return;
        }
        if self.cancel_table_interactions(cx) {
            return;
        }
        self.close_table_menu(cx);
    }
    fn table_key(&mut self, edit: Option<crate::TableEdit>, cx: &mut Context<Self>) {
        if self.readonly || self.model.current_cell().is_none() {
            cx.propagate();
            return;
        }
        self.end_composition();
        self.close_table_menu(cx);
        if let Some(edit) = edit {
            self.model.break_coalescing();
            let _ = self.run(EditorCommand::EditTable(edit), cx);
            self.model.break_coalescing();
        }
    }
    pub(crate) fn on_table_insert_column_left(
        &mut self,
        _: &TableInsertColumnLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.table_key(Some(crate::TableEdit::AddColumnLeft), cx);
    }
    pub(crate) fn on_table_insert_column_right(
        &mut self,
        _: &TableInsertColumnRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.table_key(Some(crate::TableEdit::AddColumnRight), cx);
    }
    pub(crate) fn on_table_insert_row_above(
        &mut self,
        _: &TableInsertRowAbove,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.table_key(Some(crate::TableEdit::AddRowAbove), cx);
    }
    pub(crate) fn on_table_insert_row_below(
        &mut self,
        _: &TableInsertRowBelow,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.table_key(Some(crate::TableEdit::AddRowBelow), cx);
    }
    /// Cmd/Ctrl+Alt+Backspace: whole column(s) selected → delete them;
    /// otherwise delete the row(s) of the caret / cell selection, unless
    /// that includes the header row (then nothing happens).
    pub(crate) fn on_table_delete_line(
        &mut self,
        _: &TableDeleteLine,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let edit = self.table_delete_edit();
        self.table_key(edit, cx);
    }
    /// What Cmd/Ctrl+Alt+Backspace does here (`None`: nothing).
    pub fn table_delete_edit(&self) -> Option<crate::TableEdit> {
        if self.model.whole_columns_selected() {
            return Some(crate::TableEdit::RemoveColumn);
        }
        let (_, rows, _) = self.model.table_span()?;
        (*rows.start() > 0).then_some(crate::TableEdit::RemoveRow)
    }
    pub(crate) fn on_toggle_bold(
        &mut self,
        _: &ToggleBold,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_mark(MarkKind::Bold, cx);
    }
    pub(crate) fn on_toggle_italic(
        &mut self,
        _: &ToggleItalic,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_mark(MarkKind::Italic, cx);
    }
    pub(crate) fn on_toggle_underline(
        &mut self,
        _: &ToggleUnderline,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_mark(MarkKind::Underline, cx);
    }
    pub(crate) fn on_toggle_strikethrough(
        &mut self,
        _: &ToggleStrikethrough,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_mark(MarkKind::Strikethrough, cx);
    }
    pub(crate) fn on_toggle_highlight(
        &mut self,
        _: &ToggleHighlight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_mark(MarkKind::Highlight, cx);
    }
    pub(crate) fn on_toggle_code(
        &mut self,
        _: &ToggleCode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_mark(MarkKind::Code, cx);
    }
    fn try_tab_exit_scope(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pos) = self.model.caret() else {
            return false;
        };
        if !self.selection_ranges().is_empty()
            || self.model.doc.plain(pos.block).is_some()
            || self.model.doc.kind(pos.block).is_some_and(BlockKindData::is_table_cell)
        {
            return false;
        }
        let Some(inline) = self.model.doc.inline(pos.block) else {
            return false;
        };
        // 1. Inside or at trailing edge of an inline format mark (code/bold/italic/link/etc.).
        if let Some((_, scope_end)) =
            active_inline_mark_scope(inline, pos.offset, self.model.stored_marks.as_ref())
        {
            if pos.offset < scope_end {
                let _ = self
                    .model
                    .set_selection(BlockSelection::caret(BlockPosition::new(pos.block, scope_end)));
                self.model.stored_marks = Some(gpui_kit::base::text::editor_host::TextMark::default());
                self.selection_changed(cx);
                return true;
            }
            if has_any_inline_mark(&self.model.active_marks()) {
                self.model.stored_marks = Some(gpui_kit::base::text::editor_host::TextMark::default());
                self.pause_blink(cx);
                cx.notify();
                return true;
            }
        }
        // 2. Inside a balanced bracket/quote/inline-code pair: jump past closing delimiter.
        let text = inline.text();
        if let Some(pair) = enclosing_pair(text, pos.offset) {
            let _ = self
                .model
                .set_selection(BlockSelection::caret(BlockPosition::new(pos.block, pair.outer_end)));
            self.model.stored_marks = Some(gpui_kit::base::text::editor_host::TextMark::default());
            self.selection_changed(cx);
            return true;
        }
        false
    }

    fn try_shift_tab_enter_scope(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pos) = self.model.caret() else {
            return false;
        };
        if !self.selection_ranges().is_empty()
            || self.model.doc.plain(pos.block).is_some()
            || self.model.doc.kind(pos.block).is_some_and(BlockKindData::is_table_cell)
        {
            return false;
        }
        let Some(inline) = self.model.doc.inline(pos.block) else {
            return false;
        };
        let text = inline.text();
        if let Some(inner_end) = pair_ending_at(text, pos.offset) {
            let _ = self
                .model
                .set_selection(BlockSelection::caret(BlockPosition::new(pos.block, inner_end)));
            self.selection_changed(cx);
            return true;
        }
        if pos.offset > 0
            && self.model.stored_marks.is_some()
            && let Some((prev_ix, _)) = text[..pos.offset].char_indices().next_back()
            && inline_mark_at(inline, prev_ix).is_some()
        {
            self.model.stored_marks = None;
            self.pause_blink(cx);
            cx.notify();
            return true;
        }
        false
    }

    fn try_smart_pair(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let mut chars = text.chars();
        let (Some(ch), None) = (chars.next(), chars.next()) else {
            return false;
        };

        // 1. Wrap a single-block non-empty text selection in a balanced pair.
        if let BlockSelection::Text { anchor, head } = self.model.selection().clone()
            && anchor.block == head.block
            && anchor.offset != head.offset
            && let Some(close) = wrap_pair_closer(ch)
        {
            let block = head.block;
            let lo = anchor.offset.min(head.offset);
            let hi = anchor.offset.max(head.offset);
            let open = text;
            let is_plain = self.model.doc.plain(block).is_some();
            let math_wrap = !is_plain && ch == '$' && self.rule_on(RuleKind::Math);
            let code_wrap = !is_plain && ch == '`' && self.rule_on(RuleKind::InlineMarks);
            self.edit(
                EditOrigin::Typing,
                |model| {
                    model.transact(EditOrigin::Typing, |tx| {
                        if is_plain {
                            tx.replace_plain(block, hi..hi, close)?;
                            tx.replace_plain(block, lo..lo, open)?;
                        } else {
                            let mark_hi = tx
                                .doc
                                .inline(block)
                                .and_then(|in_| in_.mark_after(hi).cloned())
                                .unwrap_or_default();
                            let mark_lo = tx
                                .doc
                                .inline(block)
                                .and_then(|in_| in_.mark_after(lo).cloned())
                                .unwrap_or_default();
                            tx.replace_text(
                                block,
                                hi..hi,
                                super::inline::InlineText::plain(close, mark_hi),
                            )?;
                            tx.replace_text(
                                block,
                                lo..lo,
                                super::inline::InlineText::plain(open, mark_lo),
                            )?;
                        }
                        let next_sel = if math_wrap || code_wrap {
                            BlockSelection::caret(BlockPosition::new(
                                block,
                                hi + open.len() + close.len(),
                            ))
                        } else {
                            BlockSelection::Text {
                                anchor: BlockPosition::new(block, lo + open.len()),
                                head: BlockPosition::new(block, hi + open.len()),
                            }
                        };
                        Ok(Some(next_sel))
                    })?;
                    Ok(())
                },
                cx,
            );
            if math_wrap {
                self.edit(EditOrigin::InputRule("math"), |m| m.apply_math_rule(), cx);
            } else if code_wrap {
                self.apply_mark_rule(cx);
            }
            return true;
        }

        // Remaining rules apply only at a collapsed caret.
        let Some(pos) = self.model.caret().filter(|_| self.selection_ranges().is_empty()) else {
            return false;
        };
        let is_plain = self.model.doc.plain(pos.block).is_some();
        let Some(leaf_text) = self.model.doc.leaf_text(pos.block) else {
            return false;
        };
        let before = &leaf_text[..pos.offset];
        let after = &leaf_text[pos.offset..];
        let prev_ch = before.chars().next_back();
        let next_ch = after.chars().next();

        // 2. Escape auto-closed `[|]` -> `[[|` (wiki-links) and `` `|` `` -> `` ``| `` (code fences).
        if !is_plain
            && ((ch == '[' && prev_ch == Some('[') && next_ch == Some(']'))
                || (ch == '`' && prev_ch == Some('`') && next_ch == Some('`')))
        {
            let close_len = next_ch.map_or(0, char::len_utf8);
            self.edit(
                EditOrigin::Typing,
                |model| {
                    model.transact(EditOrigin::Typing, |tx| {
                        let mark = tx
                            .doc
                            .inline(pos.block)
                            .and_then(|in_| in_.mark_after(pos.offset).cloned())
                            .unwrap_or_default();
                        tx.replace_text(
                            pos.block,
                            pos.offset..pos.offset + close_len,
                            super::inline::InlineText::plain(text, mark),
                        )?;
                        Ok(Some(BlockSelection::caret(BlockPosition::new(
                            pos.block,
                            pos.offset + text.len(),
                        ))))
                    })?;
                    Ok(())
                },
                cx,
            );
            return true;
        }

        // 3. Overtype matching closer (including ASCII `)` over full-width `）`).
        if let Some(next) = next_ch
            && ((ch == next && matches!(ch, ')' | ']' | '}' | '"' | '”' | '」' | '）' | '`'))
                || (ch == ')' && next == '）'))
        {
            let _ = self.model.set_selection(BlockSelection::caret(BlockPosition::new(
                pos.block,
                pos.offset + next.len_utf8(),
            )));
            self.selection_changed(cx);
            if !is_plain && ch == '`' && self.rule_on(RuleKind::InlineMarks) {
                self.apply_mark_rule(cx);
            } else if !is_plain && ch == ')' && self.rule_on(RuleKind::Link) {
                self.apply_link_rule(cx);
            } else if !is_plain && ch == ']' && self.rule_on(RuleKind::Footnote) {
                self.edit(
                    EditOrigin::InputRule("footnote"),
                    |model| model.apply_typed_footnote().map(|_| ()),
                    cx,
                );
            }
            return true;
        }

        // 4. Auto-close opener when not followed by a word char.
        // (`$` is intentionally excluded here so `apply_math_rule` won't fire on the first char.)
        let close = match ch {
            '(' => Some(")"),
            '[' => Some("]"),
            '{' => Some("}"),
            '“' => Some("”"),
            '「' => Some("」"),
            '（' => Some("）"),
            '"' => (!prev_ch.is_some_and(char::is_alphanumeric)).then_some("\""),
            '`' if !is_plain => (!prev_ch.is_some_and(|c| c.is_alphanumeric() || c == '`')).then_some("`"),
            _ => None,
        };
        if let Some(close) = close
            && !next_ch.is_some_and(char::is_alphanumeric)
        {
            let pair_str = format!("{text}{close}");
            let open_len = text.len();
            self.edit(
                EditOrigin::Typing,
                |model| {
                    model.transact(EditOrigin::Typing, |tx| {
                        if is_plain {
                            tx.replace_plain(pos.block, pos.offset..pos.offset, &pair_str)?;
                        } else {
                            let mark = model_or_inherited_mark(tx.doc, pos);
                            tx.replace_text(
                                pos.block,
                                pos.offset..pos.offset,
                                super::inline::InlineText::plain(&pair_str, mark),
                            )?;
                        }
                        Ok(Some(BlockSelection::caret(BlockPosition::new(
                            pos.block,
                            pos.offset + open_len,
                        ))))
                    })?;
                    Ok(())
                },
                cx,
            );
            return true;
        }

        false
    }

    pub(crate) fn on_indent(&mut self, _: &Indent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(h) = self.slash_key_handler.clone()
            && h(self, "tab", window, cx)
        {
            return;
        }
        if self.try_tab_exit_scope(cx) {
            return;
        }
        let _ = self.run(EditorCommand::Indent, cx);
    }
    pub(crate) fn on_outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        if self.model.can_outdent() {
            let _ = self.run(EditorCommand::Outdent, cx);
            return;
        }
        if self.try_shift_tab_enter_scope(cx) {
            return;
        }
        let _ = self.run(EditorCommand::Outdent, cx);
    }
    pub(crate) fn on_copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let (text, kind) = self.selected_text();
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(match kind.tag() {
            Some(tag) => ClipboardItem::new_string_with_metadata(text, tag.to_string()),
            None => ClipboardItem::new_string(text),
        });
    }
    pub(crate) fn on_cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        self.end_composition();
        self.on_copy(&Copy, window, cx);
        self.edit(
            EditOrigin::Cut,
            |m| m.run(EditorCommand::DeleteSelection).map(|_| ()),
            cx,
        );
    }
    pub(crate) fn on_paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        if let Some(item) = cx.read_from_clipboard() {
            self.paste(item, false, cx);
        }
    }
    pub(crate) fn on_native_paste(
        &mut self,
        _: &gpui_kit::base::input::Paste,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.on_paste(&Paste, window, cx);
    }
    pub(crate) fn on_paste_plain(
        &mut self,
        _: &PastePlain,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        if let Some(item) = cx.read_from_clipboard() {
            self.paste(item, true, cx);
        }
    }

    /// Deliver semantic clipboard content. `plain` bypasses Markdown import.
    /// With Host policy this emits one request; there is no fallback insertion
    /// until the owner resolves it, so mixed image/text entries cannot double
    /// insert. This method itself never reads the system clipboard.
    pub fn paste(&mut self, item: ClipboardItem, plain: bool, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        self.end_composition();
        if self.clipboard_policy == ClipboardPolicy::Host {
            self.paste_sequence += 1;
            self.pending_paste = Some(self.paste_sequence);
            let request = PasteRequest {
                range: self.model.capture(self.model.selection.clone()),
                plain,
                copy: CopyKind::of(&item),
                sequence: self.paste_sequence,
            };
            cx.emit(BlockEditorEvent::PasteRequested { request, item });
        } else if let Some(text) = item.text() {
            self.paste_text(&text, plain, CopyKind::of(&item), cx);
        }
    }

    /// Resolve an intercepted paste with text not consumed by the host's other
    /// admissions (e.g. image attachments). `None` means wholly handled or
    /// rejected. Returns false when navigation/edits made the request stale.
    pub fn is_paste_current(&self, request: &PasteRequest) -> bool {
        !self.readonly
            && self.pending_paste == Some(request.sequence)
            && self.model.is_capture_current(&request.range)
    }
    pub fn apply_paste(
        &mut self,
        request: &PasteRequest,
        text: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_paste_current(request) {
            return false;
        }
        self.pending_paste = None;
        if let Some(text) = text {
            self.paste_text(text, request.plain, request.copy, cx);
        }
        true
    }
    fn paste_text(&mut self, text: &str, plain: bool, copy: CopyKind, cx: &mut Context<Self>) {
        let convert_footnotes =
            !plain && self.rule_on(RuleKind::Footnote) && text.contains("[^") && text.contains(']');
        self.edit(
            EditOrigin::Paste,
            |model| {
                let before_snapshot = convert_footnotes.then(|| {
                    let start_block = model.caret().map(|pos| pos.block);
                    let leaves: std::collections::HashSet<BlockId> =
                        model.doc.walk_leaves().into_iter().collect();
                    (start_block, leaves)
                });
                let apply_pasted_footnotes =
                    |model: &mut BlockEditorModel| -> Result<(), super::command::CommandError> {
                        if let Some((start_block, before_leaves)) = &before_snapshot {
                            let end_block = model.caret().map(|pos| pos.block);
                            let touched: Vec<BlockId> = model
                                .doc
                                .walk_leaves()
                                .into_iter()
                                .filter(|id| {
                                    !before_leaves.contains(id)
                                        || *start_block == Some(*id)
                                        || end_block == Some(*id)
                                })
                                .collect();
                            model.apply_footnote_rules_in_blocks(&touched, EditOrigin::Paste)?;
                        }
                        Ok(())
                    };
                if !plain && copy == CopyKind::Blocks && model.paste_blocks_markdown(text)? {
                    apply_pasted_footnotes(model)?;
                    return Ok(());
                }
                if !plain && copy != CopyKind::External && model.paste_inline_markdown(text)? {
                    model.apply_math_rule()?;
                    apply_pasted_footnotes(model)?;
                    return Ok(());
                }
                if !plain && model.paste_blocks(text)? {
                    apply_pasted_footnotes(model)?;
                    return Ok(());
                }
                model.insert_text(text, EditOrigin::Paste)?;
                model.apply_math_rule()?;
                apply_pasted_footnotes(model)
            },
            cx,
        );
    }

    /// Markdown input rules (design §5.3): `# `..`###### `, `- `/`* `/`+ `
    /// and `1. ` at the start of a plain paragraph. The conversion is its own
    /// undo group after the typing, so one undo reverts it and keeps the
    /// typed text.
    fn apply_input_rule(&mut self, cx: &mut Context<Self>) {
        use super::kind::BlockKindData;
        let Some(caret) = self.model.caret() else {
            return;
        };
        let doc = &self.model.doc;
        if doc.kind(caret.block) != Some(&BlockKindData::Paragraph) {
            return;
        }
        // "```lang " typed into an otherwise empty paragraph.
        if self.rule_on(RuleKind::CodeFence)
            && let Some(lang) = doc
                .inline(caret.block)
                .and_then(|i| code_fence(i.text().strip_suffix(' ')?))
                .filter(|_| caret.offset == doc.leaf_len(caret.block).unwrap_or(0))
        {
            self.fence_to_code_block(caret.block, lang, cx);
            return;
        }
        let in_list = doc
            .parent(caret.block)
            .and_then(|parent| doc.kind(parent))
            .is_some_and(|kind| matches!(kind, BlockKindData::ListItem { .. }));
        let Some(text) = doc.inline(caret.block).map(|i| i.text().to_string()) else {
            return;
        };
        let prefix = &text[..caret.offset.min(text.len())];
        let Some(marker) = prefix.strip_suffix(' ') else {
            return;
        };
        let task = match marker {
            "[ ]" => Some(false),
            "[x]" | "[X]" => Some(true),
            _ => None,
        };
        let (commands, rule) = if self.rule_on(RuleKind::Heading)
            && !marker.is_empty()
            && marker.len() <= 6
            && marker.bytes().all(|b| b == b'#')
        {
            let level = marker.len() as u8;
            (
                vec![EditorCommand::SetBlockKind(BlockKind::Heading { level })],
                "heading",
            )
        } else if self.rule_on(RuleKind::BulletList)
            && !in_list
            && matches!(marker, "-" | "*" | "+")
        {
            (
                vec![EditorCommand::ToggleList { ordered: false }],
                "bullet_list",
            )
        } else if self.rule_on(RuleKind::OrderedList)
            && !in_list
            && marker.len() >= 2
            && marker.ends_with('.')
            && marker[..marker.len() - 1]
                .bytes()
                .all(|b| b.is_ascii_digit())
        {
            (
                vec![EditorCommand::ToggleList { ordered: true }],
                "ordered_list",
            )
        } else if self.rule_on(RuleKind::TaskItem)
            && let Some(checked) = task
        {
            let mut commands = Vec::new();
            if !in_list {
                commands.push(EditorCommand::ToggleList { ordered: false });
            }
            commands.push(EditorCommand::SetTaskChecked(checked));
            (commands, "task_item")
        } else if self.rule_on(RuleKind::Blockquote) && marker == ">" {
            (Vec::new(), "blockquote")
        } else {
            return;
        };
        let block = caret.block;
        let len = prefix.len();
        self.model.break_coalescing();
        self.model.history.begin_transaction();
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(block, 0),
            head: BlockPosition::new(block, len),
        });
        let _ = self.model.delete(false);
        if commands.is_empty() {
            let _ = self.model.wrap_in_blockquote();
        }
        for command in commands {
            let _ = self.model.run(command);
        }
        self.model.history.commit_transaction();
        self.model.break_coalescing();
        self.after_edit(EditOrigin::InputRule(rule), cx);
    }

    /// Link input rule: `[text](url)` typed, on the closing `)`, becomes
    /// `text` with a link mark. One undo group: undo restores the source.
    fn apply_link_rule(&mut self, cx: &mut Context<Self>) {
        let Some(caret) = self.model.caret() else {
            return;
        };
        let Some(inline) = self.model.doc.inline(caret.block) else {
            return;
        };
        let Some((start, text, url)) = link_rule(inline.text(), caret.offset) else {
            return;
        };
        let block = caret.block;
        let pos = |offset| BlockPosition::new(block, offset);
        let text_end = start + 1 + text.len();
        self.model.break_coalescing();
        self.model.history.begin_transaction();
        // Drop "](url)" then "[".
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos(text_end),
            head: pos(caret.offset),
        });
        let _ = self.model.delete(false);
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos(start),
            head: pos(start + 1),
        });
        let _ = self.model.delete(false);
        let end = start + text.len();
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos(start),
            head: pos(end),
        });
        let _ = self.model.run(EditorCommand::ApplyMark(
            super::marks::MarkChange::new().with_link(url, None),
        ));
        let _ = self.model.set_selection(BlockSelection::caret(pos(end)));
        let after = super::marks::MarkChange::new()
            .clear(super::marks::MarkKind::Link)
            .apply(&self.model.active_marks().0);
        self.model.history.commit_transaction();
        self.model.break_coalescing();
        self.model.stored_marks = Some(after);
        self.after_edit(EditOrigin::InputRule("link"), cx);
    }

    /// Inline-mark input rules: a closing `` ` ``, `*`, `**` or `~~` typed
    /// after an opening one in the same leaf turns the text between into
    /// code, italic, bold or strikethrough and drops the delimiters. One undo
    /// group of its own: undo restores the literal delimiters.
    fn apply_mark_rule(&mut self, cx: &mut Context<Self>) {
        let Some(caret) = self.model.caret() else {
            return;
        };
        let Some(inline) = self.model.doc.inline(caret.block) else {
            return;
        };
        let Some((open, close, kind, typed_opening)) = mark_rule(inline, caret.offset) else {
            return;
        };
        let block = caret.block;
        let d = close.len();
        let pos = |offset| BlockPosition::new(block, offset);
        self.model.break_coalescing();
        self.model.history.begin_transaction();
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos(close.start),
            head: pos(close.end),
        });
        let _ = self.model.delete(false);
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos(open.start),
            head: pos(open.end),
        });
        let _ = self.model.delete(false);
        let end = close.start - d;
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos(open.start),
            head: pos(end),
        });
        let _ = self.model.run(EditorCommand::ApplyMark(
            super::marks::MarkChange::new().set(kind),
        ));
        // The caret stays where the user typed: after the span when the
        // closing delimiter came last, before it when the opening one did.
        let caret_at = if typed_opening { open.start } else { end };
        let _ = self
            .model
            .set_selection(BlockSelection::caret(pos(caret_at)));
        // Text typed next is outside the new span.
        let after = super::marks::MarkChange::new()
            .clear(kind)
            .apply(&self.model.active_marks().0);
        self.model.history.commit_transaction();
        self.model.break_coalescing();
        self.model.stored_marks = Some(after);
        self.after_edit(EditOrigin::InputRule("inline_mark"), cx);
    }

    /// Replace a typed code fence with an empty code block, caret inside,
    /// as its own undo group (one undo restores the typed fence).
    fn fence_to_code_block(&mut self, block: BlockId, lang: String, cx: &mut Context<Self>) {
        let len = self.model.doc.leaf_len(block).unwrap_or(0);
        self.model.break_coalescing();
        self.model.history.begin_transaction();
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(block, 0),
            head: BlockPosition::new(block, len),
        });
        let _ = self.model.delete(false);
        let (lang, meta) = lang
            .split_once(char::is_whitespace)
            .map_or((lang.as_str(), None), |(lang, meta)| {
                (lang, Some(meta.trim_start().to_owned()))
            });
        let _ = self.model.set_code_block_info(Some(lang.to_owned()), meta);
        self.model.history.commit_transaction();
        self.model.break_coalescing();
        self.after_edit(EditOrigin::InputRule("code_block"), cx);
    }

    // ---- IME ---------------------------------------------------------------

    /// The IME sees the caret leaf as its document.
    fn ime_block(&self) -> Option<BlockId> {
        if let Some(m) = &self.marked {
            return Some(m.block);
        }
        let (_, head) = self.head_anchor()?;
        Some(head.block)
    }

    fn ime_text(&self) -> &str {
        self.ime_block()
            .and_then(|id| self.model.doc.leaf_text(id))
            .unwrap_or("")
    }

    fn select_utf16(&mut self, block: BlockId, range16: Range<usize>) {
        let text = self.ime_text();
        let range = utf16_to_byte(text, range16.start)..utf16_to_byte(text, range16.end);
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(block, range.start),
            head: BlockPosition::new(block, range.end),
        });
    }

    fn select_marked_or(&mut self, range16: Option<Range<usize>>) {
        let Some(block) = self.ime_block() else {
            return;
        };
        if let Some(range16) = range16 {
            self.select_utf16(block, range16);
        } else if let Some(m) = self.marked.clone() {
            let _ = self.model.set_selection(BlockSelection::Text {
                anchor: BlockPosition::new(m.block, m.range.start),
                head: BlockPosition::new(m.block, m.range.end),
            });
        }
    }
}

fn command_name(command: &EditorCommand) -> &'static str {
    match command {
        EditorCommand::ToggleMark(_) => "toggle_mark",
        EditorCommand::ApplyMark(_) => "apply_mark",
        EditorCommand::SetBlockKind(_) => "set_block_kind",
        EditorCommand::TurnInto(_) => "turn_into",
        EditorCommand::ToggleList { .. } => "toggle_list",
        EditorCommand::ToggleTask => "toggle_task",
        EditorCommand::ToggleBlockquote => "toggle_blockquote",
        EditorCommand::SetTaskChecked(_) => "set_task_checked",
        EditorCommand::Indent => "indent",
        EditorCommand::Outdent => "outdent",
        EditorCommand::MoveBlocks { .. } => "move_blocks",
        EditorCommand::InsertBlock(_) => "insert_block",
        EditorCommand::SelectAll => "select_all",
        EditorCommand::DeleteSelection => "delete_selection",
        EditorCommand::SetCodeBlock { .. } => "code_block",
        EditorCommand::InsertTable { .. } => "insert_table",
        EditorCommand::EditTable(_) => "edit_table",
    }
}

pub(crate) fn utf16_to_byte(text: &str, utf16: usize) -> usize {
    let mut count = 0;
    for (ix, ch) in text.char_indices() {
        if count >= utf16 {
            return ix;
        }
        count += ch.len_utf16();
    }
    text.len()
}

pub(crate) fn byte_to_utf16(text: &str, byte: usize) -> usize {
    text.get(..byte.min(text.len()))
        .map(|s| s.encode_utf16().count())
        .unwrap_or(0)
}

impl EntityInputHandler for BlockEditorState {
    fn text_for_range(
        &mut self,
        range16: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.ime_text();
        let range = utf16_to_byte(text, range16.start)..utf16_to_byte(text, range16.end);
        adjusted.replace(byte_to_utf16(text, range.start)..byte_to_utf16(text, range.end));
        text.get(range).map(str::to_string)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (anchor, head) = self.head_anchor()?;
        let text = self.ime_text();
        // Cross-block selections are reported as the caret leaf's part.
        let in_leaf = |p: BlockPosition| {
            if p.block == head.block {
                p.offset
            } else if self.model.doc.cmp_positions(p, head).ok() == Some(std::cmp::Ordering::Less) {
                0
            } else {
                text.len()
            }
        };
        let (a, h) = (in_leaf(anchor), head.offset);
        Some(UTF16Selection {
            range: byte_to_utf16(text, a.min(h))..byte_to_utf16(text, a.max(h)),
            reversed: h < a,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let m = self.marked.as_ref()?;
        let text = self.model.doc.leaf_text(m.block)?;
        Some(byte_to_utf16(text, m.range.start)..byte_to_utf16(text, m.range.end))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.pause_blink(cx);
        self.end_composition();
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        BlockEditorState::paste(self, item, false, cx);
    }

    fn replace_text_in_range(
        &mut self,
        range16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        self.pause_blink(cx);
        let composing = self.marked.is_some();
        let explicit_range = range16.is_some();
        self.select_marked_or(range16);
        if !composing && !explicit_range && self.try_smart_pair(text, cx) {
            self.end_composition();
            return;
        }
        let origin = if composing {
            EditOrigin::Ime
        } else {
            EditOrigin::Typing
        };
        self.edit(origin, |m| m.insert_text(text, origin), cx);
        self.end_composition();
        // A completed pair may already surround the caret (e.g. $$|$$).
        // Skip scanning multiline siblings on ordinary prose keystrokes that
        // cannot possibly form a math delimiter.
        if self.rule_on(RuleKind::Math)
            && (text.contains(['$', '\\', '[', ']', '(', ')'])
                || self
                    .model
                    .caret()
                    .and_then(|pos| self.model.doc.leaf_text(pos.block))
                    .is_some_and(|leaf| leaf.contains(['$', '\\'])))
        {
            self.edit(
                EditOrigin::InputRule("math"),
                |model| model.apply_math_rule(),
                cx,
            );
        }
        if text == " " {
            self.apply_input_rule(cx);
        } else if text.ends_with(['`', '*', '~']) && self.rule_on(RuleKind::InlineMarks) {
            self.apply_mark_rule(cx);
        } else if text.ends_with(')') && self.rule_on(RuleKind::Link) {
            self.apply_link_rule(cx);
        } else if (text.ends_with([']', '[', '^'])
            || (text.contains("[^") && text.contains(']')))
            && self.rule_on(RuleKind::Footnote)
        {
            self.edit(
                EditOrigin::InputRule("footnote"),
                |model| {
                    if !model.apply_typed_footnote()?
                        && text.contains("[^")
                        && text.contains(']')
                        && let Some(pos) = model.caret()
                    {
                        model.apply_footnote_rules_in_blocks(
                            &[pos.block],
                            EditOrigin::InputRule("footnote"),
                        )?;
                    }
                    Ok(())
                },
                cx,
            );
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range16: Option<Range<usize>>,
        new_text: &str,
        new_selected16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        self.pause_blink(cx);
        if new_text.is_empty() {
            // Cancelled composition: remove the marked text, close the group.
            if let Some(marked) = self.marked.clone() {
                self.select_marked_or(None);
                if !marked.range.is_empty() {
                    self.edit(EditOrigin::Ime, |m| m.delete(false), cx);
                }
            }
            self.end_composition();
            return;
        }
        self.select_marked_or(range16);
        let start = match self.model.doc.resolve_selection(self.model.selection()) {
            Ok(range) => range.start,
            Err(_) => return,
        };
        if !self.composition_open {
            // The whole composition is one undo step. Opened only once
            // something is about to be inserted; always closed by
            // `end_composition`.
            self.model.history.begin_transaction();
            self.composition_open = true;
        }
        let revision = self.model.revision();
        self.edit(
            EditOrigin::Ime,
            |m| m.insert_text(new_text, EditOrigin::Ime),
            cx,
        );
        let inserted = self.model.revision() != revision;
        let Some((_, head)) = self.head_anchor().filter(|_| inserted) else {
            // Nothing was inserted (e.g. into a code block): close the group.
            self.end_composition();
            return;
        };
        let block = head.block;
        let begin = if block == start.block {
            start.offset
        } else {
            head.offset.saturating_sub(new_text.len())
        };
        let range = begin..begin + new_text.len();
        self.marked = Some(Marked {
            block,
            range: range.clone(),
        });
        if let Some(sel16) = new_selected16 {
            let sel = utf16_to_byte(new_text, sel16.start)..utf16_to_byte(new_text, sel16.end);
            let _ = self.model.set_selection(BlockSelection::Text {
                anchor: BlockPosition::new(block, range.start + sel.start),
                head: BlockPosition::new(block, range.start + sel.end),
            });
        }
    }

    fn bounds_for_range(
        &mut self,
        range16: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let block = self.ime_block()?;
        let text = self.ime_text();
        let start = utf16_to_byte(text, range16.start);
        let end = utf16_to_byte(text, range16.end);
        let frame = self.frame.borrow();
        let width = self.style.caret_width();
        let a = frame.caret_bounds(BlockPosition::new(block, start), width)?;
        let b = frame.caret_bounds(BlockPosition::new(block, end), width)?;
        Some(Bounds::from_corners(
            a.origin,
            gpui::point(
                b.origin.x.max(a.origin.x + width),
                a.origin.y + a.size.height,
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        at: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let pos = self.frame.borrow().hit_test(at)?;
        if Some(pos.block) != self.ime_block() {
            return None;
        }
        Some(byte_to_utf16(self.ime_text(), pos.offset))
    }
}

/// The link URL covering `offset`, if any.
fn link_url_at(inline: &super::inline::InlineText, offset: usize) -> Option<SharedString> {
    inline.pieces().find_map(|(r, marks, _)| {
        (r.start <= offset && offset < r.end)
            .then(|| marks.link.as_ref().map(|l| l.url.clone()))
            .flatten()
    })
}

fn model_or_inherited_mark(
    doc: &super::document::EditorDocument,
    pos: BlockPosition,
) -> gpui_kit::base::text::editor_host::TextMark {
    doc.inline(pos.block)
        .and_then(|in_| in_.mark_after(pos.offset).cloned())
        .unwrap_or_default()
}

fn wrap_pair_closer(open: char) -> Option<&'static str> {
    match open {
        '(' => Some(")"),
        '[' => Some("]"),
        '{' => Some("}"),
        '"' => Some("\""),
        '“' => Some("”"),
        '「' => Some("」"),
        '（' => Some("）"),
        '`' => Some("`"),
        '$' => Some("$"),
        _ => None,
    }
}

fn has_any_inline_mark(marks: &super::MarkSet) -> bool {
    marks.has(MarkKind::Bold)
        || marks.has(MarkKind::Italic)
        || marks.has(MarkKind::Code)
        || marks.has(MarkKind::Strikethrough)
        || marks.has(MarkKind::Underline)
        || marks.has(MarkKind::Highlight)
        || marks.has(MarkKind::Link)
}

fn text_mark_has_format(mark: &gpui_kit::base::text::editor_host::TextMark) -> bool {
    mark.bold
        || mark.italic
        || mark.code
        || mark.strikethrough
        || mark.underline
        || mark.highlight.is_some()
        || mark.link.is_some()
}

fn inline_mark_at(
    inline: &super::inline::InlineText,
    offset: usize,
) -> Option<gpui_kit::base::text::editor_host::TextMark> {
    inline.pieces().find_map(|(r, marks, _)| {
        (r.start <= offset && offset < r.end && text_mark_has_format(marks)).then(|| marks.clone())
    })
}

/// Returns `(start, end)` of the contiguous inline-formatted run around `offset`, if any.
fn active_inline_mark_scope(
    inline: &super::inline::InlineText,
    offset: usize,
    stored: Option<&gpui_kit::base::text::editor_host::TextMark>,
) -> Option<(usize, usize)> {
    if let Some(m) = stored
        && !text_mark_has_format(m)
    {
        return None;
    }
    let pieces: Vec<_> = inline
        .pieces()
        .map(|(r, m, _)| (r, m.clone()))
        .collect();
    if pieces.is_empty() {
        return None;
    }
    let ix = pieces
        .iter()
        .position(|(r, m)| r.start <= offset && offset < r.end && text_mark_has_format(m))
        .or_else(|| {
            (offset > 0).then(|| {
                pieces.iter().position(|(r, m)| r.end == offset && text_mark_has_format(m))
            })?
        })?;
    let target = &pieces[ix].1;
    let mut lo = ix;
    while lo > 0 && pieces[lo - 1].1 == *target {
        lo -= 1;
    }
    let mut hi = ix;
    while hi + 1 < pieces.len() && pieces[hi + 1].1 == *target {
        hi += 1;
    }
    Some((pieces[lo].0.start, pieces[hi].0.end))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BalancedPair {
    pub(crate) outer_start: usize,
    pub(crate) inner_start: usize,
    pub(crate) inner_end: usize,
    pub(crate) outer_end: usize,
}

const PAIR_KINDS: &[(char, char)] = &[
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('“', '”'),
    ('「', '」'),
    ('（', '）'),
    ('"', '"'),
    ('`', '`'),
];

fn all_balanced_pairs(text: &str) -> Vec<BalancedPair> {
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut pairs = Vec::new();
    for (byte_ix, ch) in text.char_indices() {
        let mut handled = false;
        for (kind_ix, &(open, close)) in PAIR_KINDS.iter().enumerate() {
            if open == close && ch == open {
                if let Some(pos) = stack.iter().rposition(|&(k, _)| k == kind_ix) {
                    let (_, open_ix) = stack[pos];
                    stack.truncate(pos);
                    pairs.push(BalancedPair {
                        outer_start: open_ix,
                        inner_start: open_ix + open.len_utf8(),
                        inner_end: byte_ix,
                        outer_end: byte_ix + close.len_utf8(),
                    });
                } else {
                    stack.push((kind_ix, byte_ix));
                }
                handled = true;
                break;
            }
            if ch == open {
                stack.push((kind_ix, byte_ix));
                handled = true;
                break;
            }
            if ch == close {
                if let Some(pos) = stack.iter().rposition(|&(k, _)| k == kind_ix) {
                    let (_, open_ix) = stack[pos];
                    stack.truncate(pos);
                    pairs.push(BalancedPair {
                        outer_start: open_ix,
                        inner_start: open_ix + open.len_utf8(),
                        inner_end: byte_ix,
                        outer_end: byte_ix + close.len_utf8(),
                    });
                }
                handled = true;
                break;
            }
        }
        let _ = handled;
    }
    pairs
}

/// Innermost balanced pair enclosing `offset` (strictly inside delimiters).
pub(crate) fn enclosing_pair(text: &str, offset: usize) -> Option<BalancedPair> {
    all_balanced_pairs(text)
        .into_iter()
        .filter(|p| p.inner_start <= offset && offset <= p.inner_end)
        .min_by_key(|p| p.outer_end - p.outer_start)
}

/// If a balanced pair ends right at `offset`, returns its `inner_end` for Shift+Tab re-entry.
pub(crate) fn pair_ending_at(text: &str, offset: usize) -> Option<usize> {
    all_balanced_pairs(text)
        .into_iter()
        .find(|p| p.outer_end == offset)
        .map(|p| p.inner_end)
}

fn is_cjk_ideograph(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

fn cjk_run_at(text: &str, offset: usize) -> Option<Range<usize>> {
    if text.is_empty() {
        return None;
    }
    let at = offset.min(text.len());
    let anchor = if at < text.len() && text[at..].chars().next().is_some_and(is_cjk_ideograph) {
        at
    } else if at > 0
        && let Some((prev, ch)) = text[..at].char_indices().next_back()
        && is_cjk_ideograph(ch)
    {
        prev
    } else {
        return None;
    };
    let mut start = anchor;
    for (ix, ch) in text[..anchor].char_indices().rev() {
        if is_cjk_ideograph(ch) {
            start = ix;
        } else {
            break;
        }
    }
    let mut end = anchor;
    for (rel, ch) in text[anchor..].char_indices() {
        if is_cjk_ideograph(ch) {
            end = anchor + rel + ch.len_utf8();
        } else {
            break;
        }
    }
    (start < end).then_some(start..end)
}

pub(crate) fn sentence_range_around(text: &str, lo: usize, hi: usize) -> Option<Range<usize>> {
    if text.is_empty() {
        return None;
    }
    let is_end_punct = |c: char| matches!(c, '.' | '!' | '?' | '。' | '！' | '？' | '；' | '\n');
    let mut start = 0;
    for (ix, ch) in text[..lo.min(text.len())].char_indices().rev() {
        if is_end_punct(ch) {
            let after = ix + ch.len_utf8();
            // Skip ASCII decimal like `3.14`.
            if ch == '.'
                && text[..ix].chars().next_back().is_some_and(|c| c.is_ascii_digit())
                && text[after..].chars().next().is_some_and(|c| c.is_ascii_digit())
            {
                continue;
            }
            start = after;
            break;
        }
    }
    while start < lo && text[start..].chars().next().is_some_and(char::is_whitespace) {
        start += text[start..].chars().next().map_or(0, char::len_utf8);
    }

    let mut end = text.len();
    for (rel, ch) in text[hi.min(text.len())..].char_indices() {
        if is_end_punct(ch) {
            let abs = hi + rel;
            let after = abs + ch.len_utf8();
            if ch == '.'
                && text[..abs].chars().next_back().is_some_and(|c| c.is_ascii_digit())
                && text[after..].chars().next().is_some_and(|c| c.is_ascii_digit())
            {
                continue;
            }
            end = if ch == '\n' { abs } else { after };
            break;
        }
    }
    while end > hi && text[..end].chars().next_back().is_some_and(char::is_whitespace) {
        if let Some((prev, _)) = text[..end].char_indices().next_back() {
            end = prev;
        } else {
            break;
        }
    }
    (start < end && (start < lo || end > hi)).then_some(start..end)
}

/// Computes the next strictly larger semantic selection rung:
/// word/atom -> inner/outer balanced pair -> inline format run -> sentence ->
/// leaf/paragraph -> ancestor container(s) -> full document.
pub(crate) fn next_expanded_selection(
    doc: &super::document::EditorDocument,
    current: &BlockSelection,
) -> Option<BlockSelection> {
    let resolved = doc.resolve_selection(current).ok()?;
    let mut candidates: Vec<(usize, BlockSelection)> = Vec::new();

    if resolved.start.block == resolved.end.block {
        let block = resolved.start.block;
        let lo = resolved.start.offset;
        let hi = resolved.end.offset;
        if let Some(text) = doc.leaf_text(block) {
            let mut push_range = |r: Range<usize>| {
                if r.start <= lo && r.end >= hi && (r.start < lo || r.end > hi) {
                    candidates.push((
                        r.end - r.start,
                        BlockSelection::Text {
                            anchor: BlockPosition::new(block, r.start),
                            head: BlockPosition::new(block, r.end),
                        },
                    ));
                }
            };
            // 1. Word / inline atom / CJK phrase when collapsed.
            if lo == hi {
                if let Some((prev_ix, prev_ch)) = text[..lo].char_indices().next_back()
                    && prev_ch == super::inline::ATOM_CHAR
                {
                    push_range(prev_ix..lo);
                } else if let Some(next_ch) = text[lo..].chars().next()
                    && next_ch == super::inline::ATOM_CHAR
                {
                    push_range(lo..lo + next_ch.len_utf8());
                } else if let Some(cjk) = cjk_run_at(text, lo) {
                    push_range(cjk);
                } else if let Some(word) = crate::support::word_range_at(text, lo) {
                    push_range(word);
                }
            }
            // 2. Enclosing balanced pairs (inner then outer).
            for pair in all_balanced_pairs(text) {
                if pair.inner_start <= lo && hi <= pair.inner_end {
                    push_range(pair.inner_start..pair.inner_end);
                }
                if pair.outer_start <= lo && hi <= pair.outer_end {
                    push_range(pair.outer_start..pair.outer_end);
                }
            }
            // 3. Contiguous inline format mark run.
            if let Some(inline) = doc.inline(block)
                && let Some((ms, me)) = active_inline_mark_scope(inline, lo, None)
            {
                push_range(ms..me);
            }
            // 4. Sentence around selection.
            if let Some(sent) = sentence_range_around(text, lo, hi) {
                push_range(sent);
            }
            // 5. Whole leaf.
            push_range(0..text.len());
        }
    }

    if let Some((_, best)) = candidates.into_iter().min_by_key(|(len, _)| *len) {
        return Some(best);
    }

    // 6. Climb ancestor containers from the common ancestor up to the document root.
    let leaves = doc.walk_leaves();
    let subtree_selection = |container: BlockId| -> Option<BlockSelection> {
        let mut first = None;
        let mut last = None;
        for &leaf in &leaves {
            let inside = leaf == container || doc.path(leaf).contains(&container);
            if inside {
                if first.is_none() {
                    first = Some(leaf);
                }
                last = Some(leaf);
            }
        }
        let (first, last) = (first?, last?);
        let end_len = doc.leaf_len(last).unwrap_or(0);
        Some(BlockSelection::Text {
            anchor: BlockPosition::new(first, 0),
            head: BlockPosition::new(last, end_len),
        })
    };

    let mut ancestor = Some(resolved.start.block);
    while let Some(node) = ancestor {
        if let Some(sel) = subtree_selection(node)
            && let Ok(cand) = doc.resolve_selection(&sel)
        {
            let covers_start = doc.cmp_positions(cand.start, resolved.start).ok()
                .is_some_and(|o| o != std::cmp::Ordering::Greater);
            let covers_end = doc.cmp_positions(cand.end, resolved.end).ok()
                .is_some_and(|o| o != std::cmp::Ordering::Less);
            let strictly_larger = cand.start != resolved.start || cand.end != resolved.end;
            if covers_start && covers_end && strictly_larger {
                return Some(sel);
            }
        }
        ancestor = doc.parent(node);
    }

    // 7. Full document fallback.
    let full = BlockSelection::Text {
        anchor: doc.first_caret(),
        head: doc.last_caret(),
    };
    (full != *current).then_some(full)
}

/// If the characters immediately before and after `offset` form a balanced empty pair,
/// returns the byte range covering both delimiters.
pub(crate) fn empty_pair_around(text: &str, offset: usize) -> Option<Range<usize>> {
    if offset == 0 || offset >= text.len() {
        return None;
    }
    let (prev_ix, prev_ch) = text[..offset].char_indices().next_back()?;
    let next_ch = text[offset..].chars().next()?;
    let matched = matches!(
        (prev_ch, next_ch),
        ('(', ')')
            | ('[', ']')
            | ('{', '}')
            | ('"', '"')
            | ('“', '”')
            | ('「', '」')
            | ('（', '）')
            | ('$', '$')
            | ('`', '`')
    );
    matched.then_some(prev_ix..offset + next_ch.len_utf8())
}

/// The byte range of the contiguous run linking to `url` around `offset`.
fn link_extent(
    inline: &super::inline::InlineText,
    offset: usize,
    url: &SharedString,
) -> Option<Range<usize>> {
    let pieces: Vec<_> = inline
        .pieces()
        .map(|(range, marks, _)| (range, marks.link.as_ref().map(|l| l.url.clone())))
        .collect();
    let ix = pieces
        .iter()
        .position(|(r, _)| r.start <= offset && offset < r.end)?;
    let same = |i: usize| pieces[i].1.as_ref() == Some(url);
    let (mut lo, mut hi) = (ix, ix);
    while lo > 0 && same(lo - 1) {
        lo -= 1;
    }
    while hi + 1 < pieces.len() && same(hi + 1) {
        hi += 1;
    }
    Some(pieces[lo].0.start..pieces[hi].0.end)
}

/// `[text](url)` ending at `caret`: the `[` offset, the text and the url.
fn link_rule(text: &str, caret: usize) -> Option<(usize, String, String)> {
    let before = text.get(..caret)?.strip_suffix(')')?;
    let open_paren = before.rfind("](")?;
    let url = &before[open_paren + 2..];
    if url.is_empty() || url.contains(char::is_whitespace) {
        return None;
    }
    let head = &before[..open_paren];
    let open = head.rfind('[')?;
    let label = &head[open + 1..];
    if label.is_empty() || label.contains(['[', ']']) {
        return None;
    }
    Some((open, label.to_string(), url.to_string()))
}

/// The language of a typed code fence (```` ``` ```` plus an optional word).
fn code_fence(text: &str) -> Option<String> {
    let lang = text.strip_prefix("```")?;
    lang.chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '+' | '-' | '_' | '#' | '.'))
        .then(|| lang.to_string())
}

/// The `(opening delimiter, closing delimiter, mark, typed_opening)` of an
/// inline-mark input rule completed by the delimiter just typed before
/// `caret`. Either order works: the closing delimiter typed after the text
/// (`*it*`), or, when the text already ends with one, the opening delimiter
/// typed in front of it (`it*`, caret moved back, `*`). Nothing fires inside
/// inline code, across an atom, around empty / space-padded content, or for
/// an escaped (`\`) delimiter.
fn mark_rule(
    inline: &super::inline::InlineText,
    caret: usize,
) -> Option<(Range<usize>, Range<usize>, MarkKind, bool)> {
    let text = inline.text();
    let prefix = text.get(..caret)?;
    let (delim, kind) = typed_delimiter(prefix)?;
    let typed = caret - delim.len()..caret;
    let pair = closing_pair(text, typed.clone(), delim)
        .map(|open| (open, typed.clone(), false))
        .or_else(|| opening_pair(text, typed.clone(), delim).map(|close| (typed, close, true)))?;
    let (open, close, typed_opening) = pair;
    let content = &text[open.end..close.start];
    if content.is_empty()
        || content.contains(super::inline::ATOM_CHAR)
        || (kind != MarkKind::Code
            && (content.starts_with(char::is_whitespace) || content.ends_with(char::is_whitespace)))
    {
        return None;
    }
    let in_code = inline
        .pieces()
        .any(|(r, m, _)| m.code && r.start < close.end && r.end > open.start);
    (!in_code).then_some((open, close, kind, typed_opening))
}

/// The delimiter ending `prefix` and its mark (longest first).
fn typed_delimiter(prefix: &str) -> Option<(&'static str, MarkKind)> {
    if prefix.ends_with('`') {
        Some(("`", MarkKind::Code))
    } else if prefix.ends_with("~~") {
        Some(("~~", MarkKind::Strikethrough))
    } else if prefix.ends_with("**") {
        Some(("**", MarkKind::Bold))
    } else if prefix.ends_with('*') {
        Some(("*", MarkKind::Italic))
    } else {
        None
    }
}

/// Forward order: the opening `delim` before the just-typed closing one.
fn closing_pair(text: &str, close: Range<usize>, delim: &str) -> Option<Range<usize>> {
    let before = &text[..close.start];
    let start = before.rfind(delim)?;
    // `*` must not be half of a `**`.
    if delim == "*" && (before[..start].ends_with('*') || before.ends_with('*')) {
        return None;
    }
    Some(start..start + delim.len())
}

/// Reverse order: `delim` was just typed in front of text that already ends
/// with a matching closing `delim`. Both delimiters must sit on word edges
/// (so `2*3` or `snake_case*` style punctuation inside words stays literal),
/// neither may be escaped or half of a longer run of the same character, and
/// the closing one is the nearest after the caret.
fn opening_pair(text: &str, open: Range<usize>, delim: &str) -> Option<Range<usize>> {
    let ch = delim.chars().next()?;
    let before = &text[..open.start];
    let after = &text[open.end..];
    if before.ends_with(ch) || before.ends_with('\\') || after.starts_with(ch) {
        return None;
    }
    if before
        .chars()
        .next_back()
        .is_some_and(char::is_alphanumeric)
    {
        return None;
    }
    let rel = after.find(delim)?;
    let close = open.end + rel..open.end + rel + delim.len();
    let (inner, tail) = (&text[open.end..close.start], &text[close.end..]);
    if inner.ends_with(ch) || inner.ends_with('\\') || tail.starts_with(ch) {
        return None;
    }
    if tail.chars().next().is_some_and(char::is_alphanumeric) {
        return None;
    }
    Some(close)
}
