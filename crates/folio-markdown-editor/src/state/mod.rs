//! BlockEditorState: the entity around [BlockEditorModel] (design §6).

mod actions;
mod columns_handles;
mod drag_marquee;
mod fold_scroll;
mod ime;
mod link_image;
mod navigation;
mod search_quote;

pub(crate) use ime::next_expanded_selection;
use ime::*;

use crate::{
    ImagePolicy, command, direct, document, html_table_model, import, inline, kind, marks,
    serialize, slice, step, table,
};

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
    marks::{MarkKind, MarkSet},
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
        KeyBinding::new("shift-enter", SoftBreak, Some("BlockEditor && table_cell")),
        // In the composer Shift+Enter stays structural, even inside a table.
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
    /// The user activated the identifier beside a footnote definition.
    EditFootnoteRequested {
        identifier: SharedString,
        anchor_bounds: Bounds<Pixels>,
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
    /// The incoming region would overwrite part of a merged cell or exceed the table.
    TablePasteMismatch,
    /// Click on a table's expand/preview action button.
    TablePreviewRequested {
        markdown: SharedString,
    },
    /// Click on a runnable shell code block's run button.
    CodeBlockRunRequested {
        language: SharedString,
        code: SharedString,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOutcome {
    pub matched_index: usize,
    pub total: usize,
    pub invalid_regex: bool,
}

struct SearchCache {
    query: String,
    options: SearchOptions,
    compiled_regex: Option<regex::Regex>,
    invalid_regex: bool,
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
    pub(crate) standalone_image_embed:
        Option<(super::code_preview::ImageEmbedMatcher, super::code_preview::ImageEmbedRenderer)>,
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
    pub(crate) diff_overlay: Option<super::diff::DiffOverlay>,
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
            standalone_image_embed: None,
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
            diff_overlay: None,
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
        let in_cell = matches!(self.model.selection(), BlockSelection::Text { anchor, head }
            if anchor.block == head.block && self.model.doc.kind(head.block).is_some_and(BlockKindData::is_table_cell));
        match (self.submit_policy == SubmitPolicy::Enter, cancelable) {
            (true, false) => "BlockEditor submit=enter",
            (true, true) => "BlockEditor submit=enter table_menu",
            (false, false) if in_cell => "BlockEditor table_cell",
            (false, true) if in_cell => "BlockEditor table_cell table_menu",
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

    /// Register a custom block renderer for standalone image syntax targeting non-raster
    /// resources (e.g. `![](Cards/note.card.md)` sticky card embeds).
    pub fn set_standalone_image_embed(
        &mut self,
        matcher: impl Fn(&ImageNode) -> bool + Send + Sync + 'static,
        renderer: impl Fn(BlockId, &ImageNode, bool, &mut Window, &mut App) -> AnyElement
            + Send
            + Sync
            + 'static,
        cx: &mut Context<Self>,
    ) {
        self.standalone_image_embed = Some((Arc::new(matcher), Arc::new(renderer)));
        self.clear_projection_cache();
        cx.notify();
    }

    pub(crate) fn standalone_image_embed_for(
        &self,
        block: BlockId,
    ) -> Option<(ImageNode, super::code_preview::ImageEmbedRenderer)> {
        let (matcher, renderer) = self.standalone_image_embed.as_ref()?;
        let image = self.standalone_image_node(block)?;
        matcher(&image).then(|| (image, renderer.clone()))
    }

    pub(crate) fn is_standalone_image_embed(&self, block: BlockId) -> bool {
        let Some((matcher, _)) = self.standalone_image_embed.as_ref() else {
            return false;
        };
        self.standalone_image_node(block)
            .is_some_and(|image| matcher(&image))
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
        self.diff_overlay = None;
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
        self.diff_overlay = None;
        self.search_cache.get_mut().take();
        cx.notify();
        Ok(())
    }

    /// Replace the read-only editor with a merged WYSIWYG diff between
    /// `base_markdown` and `target_markdown`, returning navigable change spans.
    pub fn set_diff_sources(
        &mut self,
        base_markdown: &str,
        target_markdown: &str,
        is_dark: bool,
        cx: &mut Context<Self>,
    ) -> Result<Vec<super::diff::DiffChange>, SharedString> {
        let built = super::diff::build_diff_document(
            base_markdown,
            target_markdown,
            self.model.doc.extensions.clone(),
            is_dark,
        )?;
        self.model.replace_document(built.doc);
        self.diff_overlay = Some(built.overlay);
        self.reveal.set(false);
        self.navigation_jump.set(None);
        self.image_resize = None;
        self.image_caption_edit = None;
        self.reset_code_preview_selection();
        self.fold_open.clear();
        self.fold_motion.clear();
        self.fold_body_heights
            .lock()
            .expect("fold body heights")
            .clear();
        self.fold_collapsed_heights
            .lock()
            .expect("fold collapsed heights")
            .clear();
        self.fold_scroll_anchor_active.set(false);
        self.marked = None;
        self.composition_open = false;
        self.pending_paste = None;
        self.projection.invalidate();
        self.search_cache.get_mut().take();
        cx.notify();
        Ok(built.changes)
    }

    /// Highlight a specific diff change and smoothly scroll its primary block into view.
    pub fn set_active_diff_change(
        &mut self,
        change_index: Option<usize>,
        jump_block: Option<BlockId>,
        cx: &mut Context<Self>,
    ) {
        if let Some(overlay) = self.diff_overlay.as_mut() {
            overlay.active_change = change_index;
        }
        if let Some(block) = jump_block {
            let pos = self.model.doc.first_leaf_in(block);
            let _ = self.model.set_selection(BlockSelection::caret(pos));
            self.reveal_selection_folds();
            self.reveal.set(true);
            self.navigation_jump.set(Some(pos.block));
        }
        cx.notify();
    }

    /// Attach or clear the hover action button shown on diff-decorated blocks.
    pub fn set_diff_block_action(
        &mut self,
        action: Option<super::diff::DiffBlockAction>,
        cx: &mut Context<Self>,
    ) {
        if let Some(overlay) = self.diff_overlay.as_mut() {
            overlay.action = action;
            cx.notify();
        }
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

    pub fn replace_captured_with_markdown(
        &mut self,
        range: &mut super::CapturedRange,
        markdown: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), super::CapturedRangeError> {
        if self.readonly || self.marked.is_some() {
            return Err(super::CapturedRangeError::Stale);
        }
        self.model.replace_captured_with_markdown(range, markdown)?;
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
                if self.model.html_cells_selected() {
                    return self.model.selected_cells()?.into_iter().flatten()
                        .filter_map(|id| frame.cell_boxes.get(&id).copied())
                        .reduce(|bounds, next| bounds.union(&next));
                }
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

    /// Visible rows of a transient text range, without changing focus or the live selection.
    pub fn text_range_window_rects(&self, selection: &BlockSelection) -> Vec<Bounds<Pixels>> {
        let Ok(range) = self.model.doc.resolve_selection(selection) else { return Vec::new() };
        let frame = self.frame.borrow();
        let mut rows = Vec::new();
        for (block, lo, hi) in self.model.text_ranges(range) {
            if let Some(leaf) = frame.leaf(block) {
                rows.extend(leaf.range_rects(lo..hi));
            }
        }
        rows
    }

    pub fn highlighted_end_bounds(&self, end: BlockPosition) -> Option<Bounds<Pixels>> {
        let bounds = self.frame.borrow().caret_bounds(end, self.style.caret_width())?;
        self.model.doc.inline(end.block)?.mark_before(end.offset)?.highlight?;
        Some(bounds)
    }

    /// Full-line rectangles for inline fluorescent highlights, partitioned by
    /// the nearest background-bearing container ancestor (callout / fold) so
    /// each container paints highlights after its own tinted surface fill and
    /// before text/math glyphs, avoiding color shifts.
    pub(crate) fn highlight_rects_by_owner(
        &self,
    ) -> (
        Vec<(BlockId, Bounds<Pixels>, Hsla)>,
        std::collections::HashMap<BlockId, Vec<(BlockId, Bounds<Pixels>, Hsla)>>,
    ) {
        let frame = self.frame.borrow();
        let mut root_out = Vec::new();
        let mut surface_out: std::collections::HashMap<BlockId, Vec<(BlockId, Bounds<Pixels>, Hsla)>> =
            std::collections::HashMap::new();
        for leaf in &frame.leaves {
            let Some(inline) = self.model.doc.inline(leaf.info.block) else {
                continue;
            };
            let line_height = leaf.line_height();
            let y_padding = (line_height - leaf.caret_height()) / 2.;
            let target = match highlight_surface_owner(&self.model.doc, leaf.info.block) {
                Some(owner) => surface_out.entry(owner).or_default(),
                None => &mut root_out,
            };
            let mut active_color: Option<Hsla> = None;
            let mut run_rows: Vec<Bounds<Pixels>> = Vec::new();
            let flush = |target: &mut Vec<(BlockId, Bounds<Pixels>, Hsla)>,
                         active_color: &mut Option<Hsla>,
                         run_rows: &mut Vec<Bounds<Pixels>>| {
                if let Some(color) = active_color.take() {
                    for rect in run_rows.drain(..) {
                        target.push((leaf.info.block, rect, color));
                    }
                } else {
                    run_rows.clear();
                }
            };
            for (range, marks, atom) in inline.pieces() {
                let Some(color) = marks.highlight else {
                    flush(target, &mut active_color, &mut run_rows);
                    continue;
                };
                if active_color != Some(color) {
                    flush(target, &mut active_color, &mut run_rows);
                    active_color = Some(color);
                }
                if atom.is_some()
                    && let Some(atom_rect) = leaf.atom_bounds(range.start)
                {
                    merge_highlight_run_rows(&mut run_rows, atom_rect);
                    continue;
                }
                for mut rect in leaf.range_rects(range) {
                    rect.origin.y -= y_padding;
                    rect.size.height = line_height;
                    merge_highlight_run_rows(&mut run_rows, rect);
                }
            }
            flush(target, &mut active_color, &mut run_rows);
        }
        (root_out, surface_out)
    }
}

fn highlight_surface_owner(
    doc: &super::document::EditorDocument,
    block: BlockId,
) -> Option<BlockId> {
    if doc.block_style(block).bg_color.is_some() {
        return Some(block);
    }
    let mut cur = doc.parent(block);
    while let Some(id) = cur {
        if matches!(
            doc.kind(id),
            Some(super::kind::BlockKindData::Alert { .. } | super::kind::BlockKindData::Fold { .. })
        ) || doc.block_style(id).bg_color.is_some()
        {
            return Some(id);
        }
        cur = doc.parent(id);
    }
    None
}

/// Merge `rect` into an existing visual row within the same contiguous
/// highlighted span only when their vertical ranges substantially overlap
/// (>45% of the shorter box). This aligns taller inline atoms (such as math
/// with subscripts) with text on the same row without merging adjacent rows
/// whose expanded line boxes touch or slightly overlap.
fn merge_highlight_run_rows(run_rows: &mut Vec<Bounds<Pixels>>, rect: Bounds<Pixels>) {
    let same_row = run_rows.iter_mut().find(|other| {
        let overlap = other.bottom().min(rect.bottom()) - other.top().max(rect.top());
        let min_h = other.size.height.min(rect.size.height);
        overlap > min_h * 0.45
    });
    if let Some(other) = same_row {
        let left = other.left().min(rect.left());
        let top = other.top().min(rect.top());
        let right = other.right().max(rect.right());
        let bottom = other.bottom().max(rect.bottom());
        *other = Bounds::from_corners(point(left, top), point(right, bottom));
    } else {
        run_rows.push(rect);
    }
}

impl BlockEditorState {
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
        if let Err(CommandError::TablePasteMismatch) = f(&mut self.model) {
            cx.emit(BlockEditorEvent::TablePasteMismatch);
        }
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

}

#[cfg(test)]
mod highlight_rect_tests {
    use super::*;

    #[test]
    fn same_row_merges_text_and_taller_math() {
        let mut rows = Vec::new();
        merge_highlight_run_rows(&mut rows, Bounds::new(point(px(10.), px(100.)), size(px(80.), px(28.))));
        merge_highlight_run_rows(&mut rows, Bounds::new(point(px(90.), px(98.)), size(px(40.), px(33.))));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].left(), px(10.));
        assert_eq!(rows[0].right(), px(130.));
        assert_eq!(rows[0].top(), px(98.));
        assert_eq!(rows[0].bottom(), px(131.));
    }

    #[test]
    fn adjacent_rows_with_slight_overlap_do_not_merge() {
        let mut rows = Vec::new();
        merge_highlight_run_rows(&mut rows, Bounds::new(point(px(10.), px(100.)), size(px(300.), px(28.))));
        // Line 2 starts 2px above Line 1's expanded bottom due to baseline shift.
        merge_highlight_run_rows(&mut rows, Bounds::new(point(px(10.), px(126.)), size(px(140.), px(28.))));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].right(), px(310.));
        assert_eq!(rows[1].right(), px(150.));
    }
}
