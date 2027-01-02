//! Native GPUI conversation view; the manager owns project tabs and the shared SDK host.

mod chat_pane;
mod composer;
mod confirmation;
mod diff;
mod find;
mod manager;
mod media_tools;
mod process_view;
mod questions;
mod quote;
mod render;
mod rpc;
mod scroll_glide;
mod session;
mod stream;
mod thinking;
mod transcript_layout;
mod turn_changes;
mod types;
mod waiting;

pub use manager::AiPane;
pub(crate) use questions::{
    Question, QuestionSource, find_source_question_range, question_editor,
    question_highlight_color, question_input, source_question_from_selection,
};
pub use quote::SelectionQuote;
pub(crate) use rpc::{WorkspaceToolAction, WorkspaceToolRequest, canonical_project_key};
pub use types::{AiPaneEvent, AttachedFile};

use confirmation::{ApprovalState, ConfirmationContent, TagApproval};
use diff::{DiffLine, EditPatch, FileDiff};
use media_tools::*;
use process_view::*;
use quote::{decode_prompt_body, encode_prompt_body, split_injected_prompt};
use render::{UserMessageBody, inline_quote_token};
use rpc::{RpcClient, RpcImage, RpcInbound};
use scroll_glide::{ScrollGlide, ScrollGlideTarget};
use session::{Session, SessionChanges};
use thinking::render_thinking_detail;
use transcript_layout::TranscriptHeightIndex;
use types::*;

use crate::math::{MathDisplaySize, MathReady, MathRenderer};
use crate::mermaid::{MermaidEvent, MermaidRenderer};
use crate::model::{AppSettings, ToolExecutionView};
use crate::terminal::{DraggedFolder, DraggedPaths};
use crate::theme::{Palette, color as theme_color, palette as active_palette};
use crate::ui::{RADIUS, SPACING};
use crate::markdown::{LinkHost, LinkPopover, LinkPopoverView, LinkTrigger};
use base64::Engine as _;
use gpui::{
    ClipboardEntry, EntityInputHandler, ExternalPaths, ImageFormat, MouseButton, ObjectFit,
    ScrollEvent, ScrollHandle, Subscription,
};
use crate::ui::{FolioTooltipExt as _, with_folio_tooltip};
use gpui_kit::{
    assets::IconName,
    base::{
        StyledExt, TextSelection,
        motion::Easing,
        text::{CaretAffinity, MarkdownExtensions, RangeHighlight, TextView, TextViewMotion, TextViewState, TextViewStyle},
    },
    component::{
        Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        diff::{Diff, DiffChangeIndicator, DiffHunkSeparator, DiffState},
        input::{
            Enter, Escape, IndentInline, InlineToken, InputContent, InputEvent, InputState,
            InputToken, MoveDown, MoveUp, Textarea, TextareaState,
        },
        tooltip::Tooltip,
    },
    prelude::FluentBuilder,
    *,
};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet},
    io::Write,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

impl EventEmitter<AiPaneEvent> for AiPane {}
impl EventEmitter<AiPaneEvent> for ChatPane {}

#[derive(Clone, PartialEq, Eq)]
struct MdStyleKey {
    is_dark: bool,
    surface: u32,
    text: u32,
    muted: u32,
    accent: u32,
    border: u32,
    code_bg: u32,
    settings_code_bg: u32,
    body_size_bits: u32,
    inline_code_scale_bits: u32,
    block_code_scale_bits: u32,
    inline_code_font: String,
    block_code_font: String,
}

struct ChatPane {
    find: find::TranscriptFind,
    session: Rc<RefCell<Session>>,
    project_name: Option<String>,
    settings: AppSettings,
    active_file: Option<AttachedFile>,
    attach_active_file: bool,
    quote_popover: Option<AnswerQuotePopover>,
    quote_drag: Option<(Point<Pixels>, usize, usize)>,
    questions: Rc<Vec<Question>>,
    answer_views: RefCell<HashMap<(usize, usize), questions::AnswerView>>,
    submitted_questions: Vec<Question>,
    question_input: Entity<TextareaState>,
    question_bounds: Rc<Cell<Bounds<Pixels>>>,
    editing_question: Option<questions::EditingQuestion>,
    question_overflow: Option<Point<Pixels>>,
    question_scroll: ScrollHandle,
    quote_bounds: Rc<Cell<Bounds<Pixels>>>,
    links: LinkPopover,
    link_velocity: crate::ui::PointerVelocityTracker,
    pasted_images: Vec<PastedImage>,
    overlay: Option<(Arc<gpui::Image>, Option<FocusHandle>)>,
    overlay_open: bool,
    overlay_presence: crate::ui::MotionPresence,
    overlay_focus: FocusHandle,
    editing_entry: Option<String>,
    edit_input: Entity<TextareaState>,
    next_image_id: u64,
    pending_ext_prefill: Option<(String, bool)>,
    pending_composer_text: Option<String>,
    submitted_draft: composer::SubmittedDraft<PastedImage>,
    ext_input: Entity<InputState>,
    ext_textarea: Entity<TextareaState>,
    toast: Option<(String, bool)>,
    toast_task: Task<()>,
    toast_anim_gen: u64,
    transcript_reset_gen: u64,
    startup_error_task: Task<()>,
    error_dismiss_tasks: HashMap<(u8, usize), Task<()>>,
    minimap_hover_index: Option<usize>,
    minimap_pending_index: Option<usize>,
    minimap_display_index: Option<usize>,
    minimap_rail_hovered: bool,
    minimap_dragging: bool,
    minimap_rail_bounds: Rc<Cell<Bounds<Pixels>>>,
    minimap_clock: crate::ui::HoverIntentClock,
    minimap_presence: std::cell::RefCell<crate::ui::MotionPresence>,
    minimap_velocity: crate::ui::PointerVelocityTracker,
    minimap_warm_until: Option<std::time::Instant>,
    model_popover_open: bool,
    model_popover_anim_gen: u64,
    model_search_input: Entity<InputState>,
    favorite_models: HashSet<String>,
    slash_anim_gen: u64,
    slash_was_open: bool,
    slash_index: usize,
    slash_scroll: ScrollHandle,
    last_input_text: String,
    prompt_display: composer::PromptDisplay,
    dismissed_slash_text: Option<String>,
    collapsed_tool_groups: HashSet<(usize, usize)>,
    expanded_thinking: HashSet<(usize, usize)>,
    expanded_diffs: HashSet<(usize, usize)>,
    expanded_tag_receipts: HashSet<String>,
    expanded_approval_groups: HashSet<String>,
    toggled_task_processes: HashSet<usize>,
    viewed_diff_files: HashSet<String>,
    turn_changes: HashMap<String, turn_changes::TurnChangeSummary>,
    turn_diff_cache: turn_changes::DiffCountsCache,
    expanded_turn_cards: HashSet<String>,
    turn_changes_loaded: bool,
    turn_changes_gen: u64,
    turn_changes_task: Task<()>,
    input: Entity<TextareaState>,
    _math: Entity<MathRenderer>,
    _mermaid: Entity<MermaidRenderer>,
    md_extensions: MarkdownExtensions,
    cached_md_style: Option<(MdStyleKey, TextViewStyle)>,
    transcript_layout: Rc<RefCell<TranscriptHeightIndex>>,
    mounted_item_slots: HashMap<usize, usize>,
    message_to_item: Vec<usize>,
    turn_preview_cache: HashMap<usize, (usize, usize, usize, Option<String>)>,
    header_height_px: Rc<Cell<f32>>,
    scroll: ScrollHandle,
    stick_to_bottom: bool,
    scroll_glide: ScrollGlide,
    scroll_glide_target: Option<ScrollGlideTarget>,
    stream_pacers: HashMap<StreamPartKey, stream::StreamPacer>,
    waiting_state: waiting::WaitingState,
    waiting_visual: Option<waiting::WaitingVisual>,
    last_stream_frame: Option<std::time::Instant>,
    stream_epoch: std::time::Instant,
    action_bar_reveal: HashMap<usize, std::time::Instant>,
    _subscriptions: Vec<Subscription>,
}
