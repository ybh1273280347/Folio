//! Native GPUI conversation view; the manager owns project tabs and the shared SDK host.
mod confirmation;
mod diff;
mod rpc;
mod manager;
mod quote;
mod session;
mod render;
mod stream;
mod thinking;
mod waiting;
use session::{Session, SessionChanges};
pub use manager::AiPane;
pub(crate) use rpc::canonical_project_key;
pub(crate) use rpc::{WorkspaceToolAction, WorkspaceToolRequest};
pub use quote::SelectionQuote;
use quote::{decode_prompt_body, encode_prompt_body, split_injected_prompt};
use render::{UserMessageBody, inline_quote_token};

use crate::math::{MathDisplaySize, MathReady, MathRenderer};
use base64::Engine as _;
use gpui_kit::component::Sizable;
use crate::mermaid::{MermaidEvent, MermaidRenderer};
use crate::model::{AppSettings, ToolExecutionView};
use crate::terminal::{DraggedFolder, DraggedPaths};
use crate::theme::{Palette, color as theme_color, palette as active_palette};
use crate::ui::SPACING;
use confirmation::{ApprovalState, ConfirmationContent, TagApproval};
use diff::{DiffLine, EditPatch, FileDiff};
use gpui::{
    ClipboardEntry, EntityInputHandler, ExternalPaths, ImageFormat, MouseButton, ObjectFit,
    ScrollEvent, ScrollHandle, Subscription,
};
use gpui_kit::{
    assets::IconName,
    base::{
        Scrollbar, ScrollbarMode, StyledExt, TextSelection,
        motion::Easing,
        text::{MarkdownExtensions, TextView, TextViewMotion, TextViewStyle},
    },
    component::{
        button::{Button, ButtonCustomVariant, ButtonVariants},
        diff::{Diff, DiffChangeIndicator, DiffHunkSeparator, DiffState},
        input::{
            Enter, Escape, IndentInline, InlineToken, InputContent, InputEvent, InputState, InputToken,
            MoveDown, MoveUp, Textarea, TextareaState,
        },
        tooltip::Tooltip,
    },
    prelude::FluentBuilder,
    *,
};
use rpc::{RpcClient, RpcImage, RpcInbound};
use serde_json::Value;
use thinking::render_thinking_detail;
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

pub enum AiPaneEvent {
    WorkspaceTool(WorkspaceToolRequest),
    UndoTags(Vec<crate::tags::agent::TagConfirmation>),
    OpenFile(PathBuf),
    BackToHub,
    ToggleMaximize,
    OpenMermaidLightbox {
        tree: Arc<usvg::Tree>,
        image: Arc<RenderImage>,
    },
}
impl EventEmitter<AiPaneEvent> for AiPane {}
impl EventEmitter<AiPaneEvent> for ChatPane {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachedFile {
    pub display: String,
    pub path: PathBuf,
}

#[derive(Clone)]
struct AnswerQuotePopover {
    quote: SelectionQuote,
    position: Point<Pixels>,
    scroll_offset: Point<Pixels>,
}

#[derive(Clone, Debug)]
struct ModelInfo {
    provider: String,
    id: String,
    name: String,
    reasoning: bool,
}

#[derive(Clone, Debug)]
struct ContextUsage {
    tokens: Option<u64>,
    context_window: u64,
    percent: Option<u64>,
}

#[derive(Clone, Debug)]
struct PiCommandInfo {
    name: String,
    description: String,
    source: String,
}

#[derive(Clone)]
struct PastedImage {
    id: u64,
    image: Arc<gpui::Image>,
    mime_type: String,
    data_b64: String,
    label: String,
}

#[derive(Clone, Debug)]
struct ToolBlock {
    id: String,
    name: String,
    args: Value,
    summary: String,
    output: String,
    is_error: bool,
    done: bool,
    duration_ms: Option<u64>,
    diffs: Vec<FileDiff>,
    approval: Option<TagApproval>,
}

#[derive(Clone, Debug)]
enum AssistantPart {
    Thinking {
        text: String,
        duration_ms: Option<u64>,
        streaming: bool,
    },
    Text(markdown_editor::StreamingMath),
    Tool(ToolBlock),
}

#[derive(Clone)]
enum ChatMessage {
    User {
        entry_id: Option<String>,
        body: UserMessageBody,
        // Context injected ahead of the editable body, such as file references and quotes.
        prompt_prefix: String,
        // Pi stores user-message timestamps as Unix milliseconds.
        timestamp_ms: Option<i64>,
        attached_file: Option<String>,
        mounted_skills: Vec<String>,
        quotes: Vec<SelectionQuote>,
        images: Vec<Arc<gpui::Image>>,
    },
    Assistant {
        parts: Vec<AssistantPart>,
        error: Option<String>,
        streaming: bool,
        duration_ms: Option<u64>,
    },
    Notice {
        text: String,
        is_error: bool,
    },
}

/// Each turn starts at the user message's immediate transcript scroll-child index.
pub(super) struct TurnAnchor {
    pub(super) item: usize,
    pub(super) preview: String,
    pub(super) assistant_preview: Option<String>,
}

#[derive(Clone, Debug)]
enum PendingUiKind {
    Confirm(ConfirmationContent),
    Select {
        options: Vec<String>,
    },
    TextInput {
        placeholder: String,
        multiline: bool,
    },
}

#[derive(Clone)]
struct PendingExtensionUi {
    id: String,
    title: String,
    kind: PendingUiKind,
}

#[derive(Clone, Debug)]
enum SlashAction {
    ToggleActiveContext,
    Compact,
    MountSkill(String),
}

#[derive(Clone, Debug)]
struct SlashItem {
    id: String,
    title: String,
    subtitle: String,
    icon: IconName,
    action: SlashAction,
}

#[derive(Clone, Copy)]
struct AiTypography {
    body: Pixels,
    sm: Pixels,
    xs: Pixels,
}

impl AiTypography {
    fn from_settings(settings: &AppSettings) -> Self {
        let base = settings.ai_font_size as f32;
        Self {
            body: px(base),
            sm: px((base - 1.5).max(10.5)),
            xs: px((base - 2.5).max(9.5)),
        }
    }
}

const AI_COMPOSER_MAX_WIDTH: Pixels = px(720.);
const AI_WELCOME_ICON_SIZE: Pixels = px(64.);
const AI_WELCOME_ICON_TITLE_GAP: Pixels = SPACING.group_tight;
const AI_COPY_BUTTON_SIZE: Pixels = px(20.);
const AI_COPY_ICON_SIZE: Pixels = px(12.);
const AI_COPY_BUTTON_RADIUS: Pixels = px(5.);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum StreamPartKey {
    Text(usize, usize),
    Thinking(usize, usize),
    ToolArgs(usize, usize),
    ToolOutput(usize, usize),
}

struct ChatPane {
    session: Rc<RefCell<Session>>,
    project_name: Option<String>,
    settings: AppSettings,
    active_file: Option<AttachedFile>,
    attach_active_file: bool,
    quote_popover: Option<AnswerQuotePopover>,
    quote_drag: Option<Point<Pixels>>,
    quote_bounds: Rc<Cell<Bounds<Pixels>>>,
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
    submitted_draft: Option<(InputContent, Vec<PastedImage>)>,
    restore_submitted_draft: bool,
    ext_input: Entity<InputState>,
    ext_textarea: Entity<TextareaState>,
    toast: Option<(String, bool)>,
    toast_task: Task<()>,
    toast_anim_gen: u64,
    minimap_hover_index: Option<usize>,
    minimap_rail_hovered: bool,
    minimap_dragging: bool,
    minimap_rail_bounds: Rc<Cell<Bounds<Pixels>>>,
    model_popover_open: bool,
    model_popover_anim_gen: u64,
    model_search_input: Entity<InputState>,
    favorite_models: HashSet<String>,
    slash_anim_gen: u64,
    slash_was_open: bool,
    slash_index: usize,
    slash_scroll: ScrollHandle,
    last_input_text: String,
    dismissed_slash_text: Option<String>,
    collapsed_tool_groups: HashSet<(usize, usize)>,
    expanded_thinking: HashSet<(usize, usize)>,
    expanded_diffs: HashSet<(usize, usize)>,
    expanded_tag_receipts: HashSet<String>,
    expanded_approval_groups: HashSet<String>,
    toggled_task_processes: HashSet<usize>,
    viewed_diff_files: HashSet<String>,
    input: Entity<TextareaState>,
    _math: Entity<MathRenderer>,
    _mermaid: Entity<MermaidRenderer>,
    md_extensions: MarkdownExtensions,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScrollGlideTarget {
    Item(usize),
    Bottom,
}

/// Smooth viewport glide for AI transcript jumps.
#[derive(Clone, Debug, Default)]
struct ScrollGlide {
    moving: bool,
    to: f32,
    lead: f32,
    start_vel: f32,
    deadline: Duration,
    started: Option<std::time::Instant>,
    last_applied: Option<f32>,
}

impl ScrollGlide {
    const SETTLE_EPS: f32 = 0.35;
    const JUMP_DURATION: Duration = Duration::from_millis(480);

    fn is_moving(&self) -> bool {
        self.moving
    }

    fn cancel(&mut self) {
        self.moving = false;
        self.last_applied = None;
    }

    fn sync_external(&mut self, actual_y: f32) -> bool {
        if let Some(last) = self.last_applied
            && (actual_y - last).abs() > 1.5
        {
            self.cancel();
            return true;
        }
        false
    }

    fn to(&mut self, current: f32, target: f32, now: std::time::Instant, duration: Duration) {
        if self.moving && (self.to - target).abs() <= 0.25 {
            return;
        }
        let deadline = duration.max(Duration::from_millis(50));
        let mut lead = current - target;
        let mut start_vel = 0.0_f32;
        if self.moving {
            let (pos, cur_vel, moving) = self.sample(now);
            lead = pos - target;
            if moving {
                // Clamp inherited velocity to the monotonic Hermite bound so
                // retargeting never overshoots or bounces like a spring.
                let delta = target - pos;
                let max_vel = 3.0 * delta.abs() / deadline.as_secs_f32();
                start_vel = if delta.abs() > 0.25 && cur_vel * delta > 0.0 {
                    cur_vel.abs().min(max_vel) * delta.signum()
                } else {
                    0.0
                };
            }
        }
        self.moving = true;
        self.to = target;
        self.lead = lead;
        self.start_vel = start_vel;
        self.deadline = deadline;
        self.started = Some(now);
        self.last_applied = Some(current);
    }

    fn step(
        &mut self,
        current: f32,
        min_y: f32,
        max_y: f32,
        now: std::time::Instant,
        animate: bool,
    ) -> (f32, bool) {
        if !self.moving {
            return (current, false);
        }
        if self.sync_external(current) {
            return (current, false);
        }
        let clamped_to = self.to.clamp(min_y, max_y);
        if (clamped_to - self.to).abs() > 0.25 {
            self.to = clamped_to;
        }
        let (pos, _, moving) = if animate {
            self.sample(now)
        } else {
            (self.to, 0.0, false)
        };
        let pos = pos.clamp(min_y, max_y);
        self.moving = moving && (pos - self.to).abs() > Self::SETTLE_EPS;
        if !self.moving {
            self.last_applied = None;
            return (self.to, false);
        }
        self.last_applied = Some(pos);
        (pos, true)
    }

    fn sample(&self, now: std::time::Instant) -> (f32, f32, bool) {
        let elapsed = self
            .started
            .map(|s| now.saturating_duration_since(s))
            .unwrap_or_default();
        if elapsed >= self.deadline {
            return (self.to, 0.0, false);
        }
        let duration = self.deadline.as_secs_f32();
        let u = (elapsed.as_secs_f32() / duration).clamp(0.0, 1.0);
        let u2 = u * u;
        let u3 = u2 * u;
        let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
        let h10 = u3 - 2.0 * u2 + u;
        let dh00 = (6.0 * u2 - 6.0 * u) / duration;
        let dh10 = 3.0 * u2 - 4.0 * u + 1.0;
        let offset = self.lead * h00 + self.start_vel * duration * h10;
        let velocity = self.lead * dh00 + self.start_vel * dh10;
        (self.to + offset, velocity, true)
    }
}

impl ChatPane {
    pub fn new(
        session: Rc<RefCell<Session>>,
        settings: AppSettings,
        math: Entity<MathRenderer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mermaid = cx.new(|cx| MermaidRenderer::new(true, cx));
        let md_extensions = crate::markdown::extensions::preview_markdown_extensions(
            &math, MathDisplaySize::Ai, cx,
        )
            .plugin(mermaid.read(cx).plugin(mermaid.downgrade()));
        let sub_math = cx.subscribe(&math, |_, _, event: &MathReady, cx| {
            if matches!(event, MathReady::Ready) {
                cx.notify();
            }
        });
        let sub_mermaid = cx.subscribe(&mermaid, |_, _, event: &MermaidEvent, cx| match event {
            MermaidEvent::Ready => cx.notify(),
            MermaidEvent::OpenLightbox { tree, image } => {
                cx.emit(AiPaneEvent::OpenMermaidLightbox {
                    tree: Arc::clone(tree),
                    image: Arc::clone(image),
                });
            }
        });
        let quote_view = cx.entity().downgrade();
        let quote_window = window.window_handle();
        let sub_pane_keys = cx.intercept_keystrokes(move |event, window, cx| {
            let modifiers = event.keystroke.modifiers;
            if window.window_handle() == quote_window
                && event.keystroke.key == "l"
                && modifiers.control
                && modifiers.number_of_modifiers() == 1
            {
                let _ = quote_view.update(cx, |pane, cx| {
                    if pane.quote_popover.is_some() {
                        pane.insert_answer_quote(window, cx);
                        cx.stop_propagation();
                    }
                });
            }
            if window.window_handle() == quote_window
                && event.keystroke.key == "escape"
                && event.keystroke.modifiers.number_of_modifiers() == 0
            {
                let _ = quote_view.update(cx, |pane, cx| {
                    if pane.overlay.is_some() && pane.overlay_focus.contains_focused(window, cx) {
                        pane.close_overlay(window, cx);
                        cx.stop_propagation();
                    } else if pane.editing_entry.is_some()
                        && pane.edit_input.read(cx).focus_handle(cx).contains_focused(window, cx)
                    {
                        if !pane.session.borrow().is_rewinding {
                            pane.editing_entry = None;
                            pane.focus(window, cx);
                            cx.notify();
                        }
                        cx.stop_propagation();
                    } else if pane.minimap_hover_index.is_some() || pane.minimap_rail_hovered {
                        pane.minimap_hover_index = None;
                        pane.minimap_rail_hovered = false;
                        pane.minimap_dragging = false;
                        cx.notify();
                        cx.stop_propagation();
                    } else if pane.quote_popover.is_some() {
                        pane.dismiss_quote(cx);
                        cx.stop_propagation();
                    }
                });
            }
        });
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 7)
                .submit_on_enter(true)
        });
        let edit_input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 7).submit_on_enter(true));
        let sub_edit = cx.subscribe_in(&edit_input, window, |pane, _, event: &InputEvent, _, cx| {
            match event {
                InputEvent::PressEnter { shift: false, .. } => pane.submit_inline_edit(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }
        });
        let model_search_input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::ai::MODEL_SEARCH_PLACEHOLDER.get()));
        let ext_input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::ai::EXT_INPUT_PLACEHOLDER.get()));
        let ext_textarea = cx.new(|cx| TextareaState::new(window, cx).placeholder(crate::i18n::ai::EXT_TEXTAREA_PLACEHOLDER.get()));

        let sub_input = cx.subscribe_in(
            &input,
            window,
            |pane, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let val = state.read(cx).value().to_string();
                    if val != pane.last_input_text {
                        pane.last_input_text = val.clone();
                        pane.slash_index = 0;
                    }
                    if pane.dismissed_slash_text.as_deref() != Some(val.as_str()) {
                        pane.dismissed_slash_text = None;
                    }
                    let is_open = pane
                        .slash_query(cx)
                        .is_some_and(|q| !pane.filtered_slash_items(&q).is_empty());
                    if is_open && !pane.slash_was_open {
                        pane.slash_anim_gen = pane.slash_anim_gen.wrapping_add(1);
                    }
                    pane.slash_was_open = is_open;
                    cx.notify();
                }
                InputEvent::PressEnter { shift: false, .. } => {
                    if let Some(q) = pane.slash_query(cx)
                        && !pane.filtered_slash_items(&q).is_empty()
                    {
                        return;
                    }
                    pane.send_prompt(window, cx);
                }
                _ => {}
            },
        );
        let sub_model_search = cx.subscribe(&model_search_input, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        let sub_ext = cx.subscribe_in(
            &ext_input,
            window,
            |pane, _, event: &InputEvent, _window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    pane.submit_pending_ext_text(false, cx);
                }
            },
        );

        let pane = Self {
            session,
            project_name: None,
            settings,
            active_file: None,
            attach_active_file: false,
            quote_popover: None,
            quote_drag: None,
            quote_bounds: Rc::new(Cell::new(Bounds::default())),
            pasted_images: Vec::new(),
            overlay: None,
            overlay_open: false,
            overlay_presence: crate::ui::MotionPresence::default(),
            overlay_focus: cx.focus_handle(),
            editing_entry: None,
            edit_input,
            next_image_id: 1,
            pending_ext_prefill: None,
            pending_composer_text: None,
            submitted_draft: None,
            restore_submitted_draft: false,
            ext_input,
            ext_textarea,
            toast: None,
            toast_task: Task::ready(()),
            toast_anim_gen: 0,
            minimap_hover_index: None,
            minimap_rail_hovered: false,
            minimap_dragging: false,
            minimap_rail_bounds: Rc::new(Cell::new(Bounds::default())),
            model_popover_open: false,
            model_popover_anim_gen: 0,
            model_search_input,
            favorite_models: load_favorite_models(),
            slash_anim_gen: 0,
            slash_was_open: false,
            slash_index: 0,
            slash_scroll: ScrollHandle::new(),
            last_input_text: String::new(),
            dismissed_slash_text: None,
            collapsed_tool_groups: HashSet::new(),
            expanded_thinking: HashSet::new(),
            expanded_diffs: HashSet::new(),
            expanded_tag_receipts: HashSet::new(),
            expanded_approval_groups: HashSet::new(),
            toggled_task_processes: HashSet::new(),
            viewed_diff_files: HashSet::new(),
            input,
            _math: math,
            _mermaid: mermaid,
            md_extensions,
            scroll: ScrollHandle::new(),
            stick_to_bottom: true,
            scroll_glide: ScrollGlide::default(),
            scroll_glide_target: None,
            stream_pacers: HashMap::new(),
            waiting_state: waiting::WaitingState::default(),
            waiting_visual: None,
            last_stream_frame: None,
            stream_epoch: std::time::Instant::now(),
            action_bar_reveal: HashMap::new(),
            _subscriptions: vec![
                sub_input,
                sub_edit,
                sub_model_search,
                sub_ext,
                sub_math,
                sub_mermaid,
                sub_pane_keys,
            ],
        };
        pane
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus(window, cx);
        cx.notify();
    }

    fn apply_session_changes(&mut self, changes: SessionChanges, cx: &mut Context<Self>) {
        if changes.reset_transcript {
            self.collapsed_tool_groups.clear();
            self.expanded_thinking.clear();
            self.expanded_diffs.clear();
            self.expanded_tag_receipts.clear();
            self.expanded_approval_groups.clear();
            self.toggled_task_processes.clear();
            self.viewed_diff_files.clear();
            self.quote_popover = None;
            self.quote_drag = None;
            self.stream_pacers.clear();
            self.waiting_state.reset();
            self.waiting_visual = None;
            self.last_stream_frame = None;
            self.action_bar_reveal.clear();
        }
        if changes.follow_output {
            self.scroll_to_bottom();
        }
        if let Some((text, is_error)) = changes.toast {
            self.show_toast(text, is_error, cx);
        }
        if let Some(prefill) = changes.extension_prefill {
            self.pending_ext_prefill = Some(prefill);
        }
        if let Some(text) = changes.composer_text {
            self.pending_composer_text = Some(text);
        }
        if let Some(accepted) = changes.prompt_accepted {
            if accepted {
                self.submitted_draft = None;
            } else {
                self.restore_submitted_draft = true;
            }
        }
        if changes.edit_applied {
            self.editing_entry = None;
            self.stick_to_bottom = true;
        }
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let handle = self.input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    fn open_overlay(&mut self, image: Arc<gpui::Image>, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Some((image, window.focused(cx)));
        self.overlay_open = true;
        window.focus(&self.overlay_focus, cx);
        cx.notify();
    }

    fn submit_inline_edit(&mut self, cx: &mut Context<Self>) {
        let (body, _) = encode_prompt_body(&self.edit_input.read(cx).content());
        let result = {
            let mut session = self.session.borrow_mut();
            let Some(entry_id) = self.editing_entry.as_deref() else { return };
            let Some(ChatMessage::User { prompt_prefix, images, .. }) = session.messages.iter().find(
                |message| matches!(message, ChatMessage::User { entry_id: Some(id), .. } if id == entry_id),
            ) else { return };
            if body.is_empty() && prompt_prefix.is_empty() && images.is_empty() {
                return;
            }
            let payload = format!("{prompt_prefix}{body}");
            session.edit_message(entry_id, &payload, &decode_prompt_body(&body).text().replace('\u{2063}', ""))
        };
        if let Err(error) = result {
            self.show_toast(crate::i18n::ai::command_failed(crate::i18n::ai::EDIT_MESSAGE.get(), &error), true, cx);
        }
        cx.notify();
    }

    fn retry_turn(&mut self, run_start: usize, cx: &mut Context<Self>) {
        let result = {
            let mut session = self.session.borrow_mut();
            if session.is_streaming {
                return;
            }
            let target = session.messages[..run_start].iter().rev().find_map(|msg| {
                if let ChatMessage::User {
                    entry_id: Some(id),
                    body,
                    prompt_prefix,
                    ..
                } = msg
                {
                    let (encoded, _) = encode_prompt_body(&body.input);
                    let title = decode_prompt_body(&encoded).text().replace('\u{2063}', "");
                    Some((id.clone(), format!("{prompt_prefix}{encoded}"), title))
                } else {
                    None
                }
            });
            let Some((entry_id, payload, title)) = target else {
                return;
            };
            session.edit_message(&entry_id, &payload, &title)
        };
        if let Err(error) = result {
            self.show_toast(
                crate::i18n::ai::command_failed(crate::i18n::ai::RETRY_ANSWER.get(), &error),
                true,
                cx,
            );
        } else {
            self.stick_to_bottom = true;
            self.stream_pacers.clear();
            self.waiting_state.reset();
            self.waiting_visual = None;
            self.action_bar_reveal.remove(&run_start);
        }
        cx.notify();
    }

    fn step_stream_presentation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = std::time::Instant::now();
        let dt = self
            .last_stream_frame
            .map(|prev| now.saturating_duration_since(prev).as_secs_f32())
            .unwrap_or(1.0 / 60.0)
            .min(stream::MAX_FRAME_DT);
        let reduced_motion = cx.reduce_motion();
        let detailed_tools = self.settings.tool_execution_view == ToolExecutionView::Detailed;

        let (is_waiting_first_chunk, has_any_streaming) = {
            let session = self.session.borrow();
            let msgs = &session.messages;
            let last_assistant_start = msgs
                .iter()
                .rposition(|m| !matches!(m, ChatMessage::Assistant { .. }))
                .map(|i| i + 1)
                .unwrap_or(0);

            let mut waiting_first = false;
            let mut any_streaming = session.is_streaming;

            if last_assistant_start < msgs.len() {
                let mut total_parts = 0usize;
                for (m_idx, msg) in msgs.iter().enumerate().skip(last_assistant_start) {
                    let ChatMessage::Assistant {
                        parts, streaming, ..
                    } = msg
                    else {
                        continue;
                    };
                    if *streaming {
                        any_streaming = true;
                    }
                    let msg_streaming = *streaming || session.is_streaming;
                    for (p_idx, part) in parts.iter().enumerate() {
                        total_parts += 1;
                        match part {
                            AssistantPart::Text(text) => {
                                let key = StreamPartKey::Text(m_idx, p_idx);
                                if msg_streaming || self.stream_pacers.contains_key(&key) {
                                    let pacer = self.stream_pacers.entry(key).or_insert_with(|| {
                                        if msg_streaming {
                                            stream::StreamPacer::new(stream::ReleaseUnit::Word, 0.0)
                                        } else {
                                            stream::StreamPacer::settled(
                                                text.as_str(),
                                                stream::ReleaseUnit::Word,
                                                0.0,
                                            )
                                        }
                                    });
                                    pacer.sync_source(text.as_str(), msg_streaming);
                                }
                            }
                            AssistantPart::Thinking {
                                text,
                                streaming: p_stream,
                                ..
                            } => {
                                let key = StreamPartKey::Thinking(m_idx, p_idx);
                                let overshoot = 2.4 * stream::SOFT_EDGE_CHARS;
                                if *p_stream || self.stream_pacers.contains_key(&key) {
                                    let pacer = self.stream_pacers.entry(key).or_insert_with(|| {
                                        if *p_stream {
                                            stream::StreamPacer::new(
                                                stream::ReleaseUnit::Word,
                                                overshoot,
                                            )
                                        } else {
                                            stream::StreamPacer::settled(
                                                text,
                                                stream::ReleaseUnit::Word,
                                                overshoot,
                                            )
                                        }
                                    });
                                    pacer.sync_source(text, *p_stream);
                                }
                            }
                            AssistantPart::Tool(block) if detailed_tools => {
                                let running = !block.done;
                                let overshoot = stream::DECODE_TAIL_CHARS as f32;
                                if !block.args.is_null() {
                                    let key = StreamPartKey::ToolArgs(m_idx, p_idx);
                                    if running || self.stream_pacers.contains_key(&key) {
                                        let json = serde_json::to_string_pretty(&block.args)
                                            .expect("tool arguments are JSON");
                                        let pacer =
                                            self.stream_pacers.entry(key).or_insert_with(|| {
                                                if running {
                                                    stream::StreamPacer::new(
                                                        stream::ReleaseUnit::Letter,
                                                        overshoot,
                                                    )
                                                } else {
                                                    stream::StreamPacer::settled(
                                                        &json,
                                                        stream::ReleaseUnit::Letter,
                                                        overshoot,
                                                    )
                                                }
                                            });
                                        pacer.sync_source(&json, running);
                                    }
                                }
                                if !block.output.is_empty() {
                                    let key = StreamPartKey::ToolOutput(m_idx, p_idx);
                                    if running || self.stream_pacers.contains_key(&key) {
                                        let pacer =
                                            self.stream_pacers.entry(key).or_insert_with(|| {
                                                if running {
                                                    stream::StreamPacer::new(
                                                        stream::ReleaseUnit::Letter,
                                                        overshoot,
                                                    )
                                                } else {
                                                    stream::StreamPacer::settled(
                                                        &block.output,
                                                        stream::ReleaseUnit::Letter,
                                                        overshoot,
                                                    )
                                                }
                                            });
                                        pacer.sync_source(&block.output, running);
                                    }
                                }
                            }
                            AssistantPart::Tool(_) => {}
                        }
                    }
                }
                if any_streaming && total_parts == 0 {
                    waiting_first = true;
                }
            }
            (waiting_first, any_streaming)
        };

        let mut any_pacer_active = false;
        let mut any_text_advanced = false;
        for pacer in self.stream_pacers.values_mut() {
            let prev_len = pacer.visible_text().len();
            if pacer.advance(dt, reduced_motion) {
                any_pacer_active = true;
            }
            if pacer.visible_text().len() > prev_len {
                any_text_advanced = true;
            }
        }

        // Prune settled pacers once the stream is completely over so history stays zero-cost.
        if !has_any_streaming && !any_pacer_active {
            self.stream_pacers.retain(|_, p| !p.is_settled());
        }

        self.waiting_visual =
            self.waiting_state
                .sample(is_waiting_first_chunk, now, reduced_motion);
        let waiting_active = self
            .waiting_state
            .needs_animation_frame(is_waiting_first_chunk, reduced_motion);

        // Action bar fade-in (200ms) after a run finishes.
        let mut action_fade_active = false;
        self.action_bar_reveal.retain(|_, started| {
            let elapsed = now.saturating_duration_since(*started).as_secs_f32();
            if !reduced_motion && elapsed < 0.20 {
                action_fade_active = true;
                true
            } else {
                false
            }
        });

        if any_text_advanced && self.stick_to_bottom && !self.scroll_glide.is_moving() {
            self.scroll.scroll_to_bottom();
        }

        if any_pacer_active || waiting_active || action_fade_active || (has_any_streaming && !reduced_motion) {
            self.last_stream_frame = Some(now);
            window.request_animation_frame();
        } else {
            self.last_stream_frame = None;
        }
    }

    pub(super) fn run_has_active_pacers(&self, run_start: usize, run_end: usize) -> bool {
        self.stream_pacers.iter().any(|(key, pacer)| {
            if pacer.is_settled() {
                return false;
            }
            let msg_idx = match *key {
                StreamPartKey::Text(m, _)
                | StreamPartKey::Thinking(m, _)
                | StreamPartKey::ToolArgs(m, _)
                | StreamPartKey::ToolOutput(m, _) => m,
            };
            msg_idx >= run_start && msg_idx < run_end && pacer.is_draining()
        })
    }

    fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.overlay_open {
            return;
        }
        self.overlay_open = false;
        // Return to the composer or document that had focus before the modal opened.
        if let Some((_, previous_focus)) = &mut self.overlay {
            if let Some(previous_focus) = previous_focus.take() {
                window.focus(&previous_focus, cx);
            } else {
                window.blur(cx);
            }
        }
        cx.notify();
    }

    fn dismiss_quote(&mut self, cx: &mut Context<Self>) {
        self.quote_drag = None;
        if self.quote_popover.take().is_some() {
            cx.notify();
        }
    }

    fn quote_popover_bounds(&self, pending: &AnswerQuotePopover) -> Bounds<Pixels> {
        let bounds = self.quote_bounds.get();
        let width = px(128.).min(bounds.size.width);
        let height = px(30.);
        let x = (pending.position.x - bounds.left()).max(px(4.))
            .min((bounds.size.width - width - px(4.)).max(px(0.)));
        let above = pending.position.y - bounds.top() - height - px(8.);
        let y = if above >= px(4.) { above } else { pending.position.y - bounds.top() + px(20.) };
        let y = y.max(px(4.)).min((bounds.size.height - height - px(4.)).max(px(0.)));
        Bounds::new(point(bounds.left() + x, bounds.top() + y), size(width, height))
    }

    fn insert_answer_quote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.quote_popover.take() else { return };
        if pending.scroll_offset == self.scroll.offset() {
            self.insert_quote(pending.quote, window, cx);
            TextSelection::clear(window, cx);
        }
        self.quote_drag = None;
        cx.notify();
    }

    fn insert_quote(&mut self, quote: SelectionQuote, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            // The input owns the selection even while the source pane has focus.
            input.replace_with_token(quote.token(), window, cx)
                .expect("valid quote token in the AI composer");
            input.focus(window, cx);
        });
    }

    fn render_quote_popover(&self, palette: Palette, typo: AiTypography, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.quote_popover.as_ref()?;
        let bounds = self.quote_popover_bounds(pending);
        let origin = self.quote_bounds.get().origin;
        Some(deferred(
            div()
                .id("ai-add-selection")
                .absolute()
                .left(bounds.left() - origin.x).top(bounds.top() - origin.y)
                .w(bounds.size.width).h(bounds.size.height)
                .rounded_full().shadow_md()
                .bg(gpui_kit::rgb(palette.surface))
                .border_1().border_color(subtle_border(palette.border))
                .flex().items_center().justify_center().gap(SPACING.inline)
                .text_size(typo.sm).text_color(gpui_kit::rgb(palette.text))
                .cursor_pointer()
                .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                // The window selection may clear on press; the quote was frozen on release.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|pane, _, window, cx| pane.insert_answer_quote(window, cx)))
                .child(crate::i18n::ai::QUOTE_SELECTION.get())
                .child(div().text_size(typo.xs).text_color(gpui_kit::rgb(palette.muted)).child("Ctrl+L")),
        ).with_priority(4).into_any_element())
    }

    fn export_answer(&mut self, markdown: &str, cx: &mut Context<Self>) {
        // This view owns its project's cwd, so exports stay with the source conversation.
        let title: String = self.session.borrow().session_name.as_deref().unwrap_or(crate::i18n::ai::DEFAULT_NOTE_TITLE.get())
            .chars()
            .filter(|ch| !ch.is_control() && !r#"<>:"/\|?*"#.contains(*ch))
            .take(48)
            .collect();
        let title = title.trim_matches([' ', '.']);
        let title = if title.is_empty() { crate::i18n::ai::DEFAULT_NOTE_TITLE.get() } else { title };
        let filename = format!("{title}-{}.md", chrono::Local::now().format("%Y%m%d-%H%M%S-%3f"));
        let path = self.session.borrow().cwd.join(&filename);
        let result = std::fs::OpenOptions::new().write(true).create_new(true).open(&path)
            .and_then(|mut file| file.write_all(markdown.as_bytes()));
        match result {
            Ok(()) => {
                self.show_toast(crate::i18n::ai::export_note_ok(&filename), false, cx);
                cx.emit(AiPaneEvent::OpenFile(path));
            }
            Err(error) => self.show_toast(crate::i18n::ai::export_note_err(&error), true, cx),
        }
    }

    pub fn set_project_name(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        let name = name.filter(|s| !s.trim().is_empty());
        if self.project_name == name {
            return;
        }
        self.project_name = name;
        cx.notify();
    }

    pub fn refresh_locale(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.model_search_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::ai::MODEL_SEARCH_PLACEHOLDER.get(), window, cx);
        });
        self.ext_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::ai::EXT_INPUT_PLACEHOLDER.get(), window, cx);
        });
        self.ext_textarea.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::ai::EXT_TEXTAREA_PLACEHOLDER.get(), window, cx);
        });
    }

    pub fn sync_settings(&mut self, settings: &AppSettings, cx: &mut Context<Self>) {
        if self.settings.tool_execution_view != settings.tool_execution_view {
            self.toggled_task_processes.clear();
            if settings.tool_execution_view == ToolExecutionView::Detailed {
                self.collapsed_tool_groups.clear();
                self.expanded_approval_groups.clear();
            }
        }
        self.settings = settings.clone();
        cx.notify();
    }

    pub fn set_active_file(&mut self, file: Option<AttachedFile>, cx: &mut Context<Self>) {
        if self.active_file == file {
            return;
        }
        if file.is_none() {
            self.attach_active_file = false;
        }
        self.active_file = file;
        cx.notify();
    }

    pub fn attach_selection(
        &mut self,
        source: String,
        file: Option<AttachedFile>,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            self.insert_quote(SelectionQuote {
                source,
                text: trimmed.to_owned(),
            }, window, cx);
        }
        if let Some(f) = file {
            self.active_file = Some(f);
            self.attach_active_file = true;
        }
        self.open(window, cx);
    }

    fn effective_attached_file(&self) -> Option<&AttachedFile> {
        self.active_file
            .as_ref()
            .filter(|_| self.attach_active_file)
    }

    fn show_toast(&mut self, text: String, is_error: bool, cx: &mut Context<Self>) {
        self.toast = Some((text, is_error));
        self.toast_anim_gen = self.toast_anim_gen.wrapping_add(1);
        self.toast_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(3200))
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.toast = None;
                cx.notify();
            });
        });
        cx.notify();
    }

    fn respond_confirm(
        &mut self,
        id: &str,
        confirmed: bool,
        auto_allow_shell: bool,
        cx: &mut Context<Self>,
    ) {
        self.session.borrow_mut().respond_confirm(id, confirmed, auto_allow_shell);
        cx.notify();
    }

    fn respond_select(&mut self, option: String, cx: &mut Context<Self>) {
        self.session.borrow_mut().respond_extension(Some(&option));
        cx.notify();
    }

    fn submit_pending_ext_text(&mut self, multiline: bool, cx: &mut Context<Self>) {
        let value = if multiline {
            self.ext_textarea.read(cx).value().to_string()
        } else {
            self.ext_input.read(cx).value().to_string()
        };
        self.session.borrow_mut().respond_extension(Some(&value));
        cx.notify();
    }

    fn cancel_pending_ext(&mut self, cx: &mut Context<Self>) {
        self.session.borrow_mut().respond_extension(None);
        cx.notify();
    }

    fn slash_span_and_query(&self, cx: &App) -> Option<(Range<usize>, String)> {
        let state = self.input.read(cx);
        let content = state.content();
        let text = content.text().as_ref();
        if self.dismissed_slash_text.as_deref() == Some(text) {
            return None;
        }
        let cursor = state.selected_range().start.min(text.len());
        if !text.is_char_boundary(cursor) {
            return None;
        }
        if content
            .tokens()
            .iter()
            .any(|sp| sp.range().start < cursor && cursor < sp.range().end)
        {
            return None;
        }
        let min_start = content
            .tokens()
            .iter()
            .filter(|sp| sp.range().end <= cursor)
            .map(|sp| sp.range().end)
            .max()
            .unwrap_or(0);
        let slice = text.get(min_start..cursor)?;
        let word_rel_start = slice
            .char_indices()
            .rfind(|(_, ch)| ch.is_whitespace())
            .map(|(idx, ch)| idx + ch.len_utf8())
            .unwrap_or(0);
        let word_start = min_start + word_rel_start;
        let word = text.get(word_start..cursor)?;
        let query = word.strip_prefix('/')?;
        if query.contains(char::is_whitespace) {
            return None;
        }
        Some((word_start..cursor, query.to_ascii_lowercase()))
    }

    fn slash_query(&self, cx: &App) -> Option<String> {
        self.slash_span_and_query(cx).map(|(_, q)| q)
    }

    fn current_slash_items(&self, cx: &App) -> Vec<SlashItem> {
        self.slash_query(cx)
            .as_deref()
            .map(|q| self.filtered_slash_items(q))
            .unwrap_or_default()
    }

    fn slash_items(&self) -> Vec<SlashItem> {
        let pct_label = self.session.borrow().context_usage
            .as_ref()
            .and_then(|cu| cu.percent)
            .map(|pct| format!("{pct}%"))
            .unwrap_or_default();

        let mut items = Vec::new();
        if let Some(file) = &self.active_file {
            if self.attach_active_file {
                items.push(SlashItem {
                    id: "detach-active-context".into(),
                    title: crate::i18n::ai::DETACH_CURRENT_CTX_TITLE.get().into(),
                    subtitle: format!("@{}", file.display),
                    icon: IconName::FileText,
                    action: SlashAction::ToggleActiveContext,
                });
            } else {
                items.push(SlashItem {
                    id: "attach-active-context".into(),
                    title: crate::i18n::ai::ATTACH_CURRENT_CTX_TITLE.get().into(),
                    subtitle: format!("@{}", file.display),
                    icon: IconName::FileText,
                    action: SlashAction::ToggleActiveContext,
                });
            }
        }
        items.push(SlashItem {
            id: "compact".into(),
            title: crate::i18n::ai::COMPACT_TITLE.get().into(),
            subtitle: pct_label,
            icon: IconName::CircleDot,
            action: SlashAction::Compact,
        });

        for cmd in &self.session.borrow().commands {
            if cmd.source != "skill" {
                continue;
            }
            let display_name = cmd
                .name
                .strip_prefix("skill:")
                .unwrap_or(&cmd.name)
                .to_owned();
            items.push(SlashItem {
                id: cmd.name.clone(),
                title: display_name,
                subtitle: cmd.description.clone(),
                icon: IconName::Sparkles,
                action: SlashAction::MountSkill(cmd.name.clone()),
            });
        }
        items
    }

    fn filtered_slash_items(&self, query: &str) -> Vec<SlashItem> {
        self.slash_items()
            .into_iter()
            .filter(|item| {
                query.is_empty()
                    || item.id.to_ascii_lowercase().contains(query)
                    || item.title.to_ascii_lowercase().contains(query)
                    || item.subtitle.to_ascii_lowercase().contains(query)
            })
            .collect()
    }

    fn execute_slash_item(
        &mut self,
        item: SlashItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismissed_slash_text = None;
        self.slash_index = 0;
        self.slash_was_open = false;
        let slash_range = self.slash_span_and_query(cx).map(|(r, _)| r);
        let clear_slash_span = |pane: &Self, window: &mut Window, cx: &mut Context<Self>| {
            pane.input.update(cx, |input, cx| {
                if let Some(range) = slash_range.clone() {
                    replace_utf8_range(input, range, "", window, cx);
                } else {
                    input.set_value(String::new(), window, cx);
                }
                input.focus(window, cx);
            });
        };

        match item.action {
            SlashAction::ToggleActiveContext => {
                self.attach_active_file = !self.attach_active_file;
                clear_slash_span(self, window, cx);
            }
            SlashAction::Compact => {
                clear_slash_span(self, window, cx);
                self.compact_context(cx);
            }
            SlashAction::MountSkill(skill) => {
                let short = skill.strip_prefix("skill:").unwrap_or(&skill).to_owned();
                let token_id = format!("skill:{short}");
                let token_text = format!("/skill:{short}");
                let token = InlineToken::new(token_id, token_text).with_label(short);
                self.input.update(cx, |input, cx| {
                    let range = slash_range.unwrap_or_else(|| input.selected_range());
                    if input
                        .replace_range_with_token(range, token, window, cx)
                        .is_ok()
                    {
                        input.insert(" ", window, cx);
                    }
                    input.focus(window, cx);
                });
            }
        }
        cx.notify();
    }

    fn insert_path_tokens(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        self.input.update(cx, |input, cx| {
            for path in paths {
                let rel = path_for_prompt(&self.session.borrow().cwd, path);
                if rel.trim().is_empty() {
                    continue;
                }
                let is_dir = path.is_dir();
                let base_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| rel.clone());
                let label = if is_dir && !base_name.ends_with('/') {
                    format!("{base_name}/")
                } else {
                    base_name
                };
                let prefix = if is_dir { "dir" } else { "file" };
                let token = InlineToken::new(format!("{prefix}:{rel}"), format!("@{rel}"))
                    .with_label(label);
                let sel = input.selected_range();
                if input
                    .replace_range_with_token(sel, token, window, cx)
                    .is_ok()
                {
                    input.insert(" ", window, cx);
                }
            }
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_directory(&self.session.borrow().cwd)
            .set_title(crate::i18n::ai::DIALOG_PICK_ATTACHMENT.get());
        cx.spawn_in(window, async move |this, cx| {
            let Some(files) = dialog.pick_files().await else {
                return;
            };
            let paths: Vec<PathBuf> = files.into_iter().map(|f| f.path().to_path_buf()).collect();
            let _ = this.update_in(cx, |pane, window, cx| {
                pane.insert_path_tokens(&paths, window, cx);
            });
        })
        .detach();
    }

    fn handle_paste(
        &mut self,
        item: &gpui::ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut handled = false;
        let mut attach_paths: Vec<PathBuf> = Vec::new();
        let mut added_images = false;
        let mut had_error: Option<String> = None;

        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(img) => {
                    let id = self.next_image_id;
                    self.next_image_id += 1;
                    match clipboard_image_to_pasted(id, img) {
                        Ok(pasted) => {
                            self.pasted_images.push(pasted);
                            added_images = true;
                            handled = true;
                        }
                        Err(err) => {
                            had_error = Some(err);
                            handled = true;
                        }
                    }
                }
                ClipboardEntry::ExternalPaths(ext) => {
                    for p in ext.paths() {
                        if is_image_file_path(p) {
                            let id = self.next_image_id;
                            self.next_image_id += 1;
                            match file_path_to_pasted_image(id, p) {
                                Ok(pasted) => {
                                    self.pasted_images.push(pasted);
                                    added_images = true;
                                }
                                Err(err) => {
                                    had_error = Some(err);
                                }
                            }
                        } else {
                            attach_paths.push(p.clone());
                        }
                    }
                    handled = true;
                }
                ClipboardEntry::String(_) => {}
            }
        }

        if !attach_paths.is_empty() {
            self.insert_path_tokens(&attach_paths, window, cx);
        }
        if let Some(err) = had_error {
            self.show_toast(err, true, cx);
        } else if added_images {
            cx.notify();
        }
        handled
    }

    fn toggle_favorite_model(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.favorite_models.remove(key) {
            self.favorite_models.insert(key.to_owned());
        }
        save_favorite_models(&self.favorite_models);
        cx.notify();
    }

    fn send_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.borrow();
        if session.is_streaming || session.is_rewinding {
            return;
        }
        drop(session);
        let content = self.input.read(cx).content();
        let raw_text = content.text().as_ref();
        let trimmed = raw_text.trim();
        if trimmed.is_empty() && self.pasted_images.is_empty() {
            return;
        }

        if trimmed == "/compact" && self.pasted_images.is_empty() {
            self.input.update(cx, |i, cx| i.set_value(String::new(), window, cx));
            self.compact_context(cx);
            return;
        }

        let (wire_body, skills) = encode_prompt_body(&content);
        let body = decode_prompt_body(&wire_body);

        let attached = self.effective_attached_file().cloned();
        // Keep all draft attachments until the host accepts the request.
        let rpc_images: Vec<RpcImage> = self.pasted_images
            .iter()
            .map(|p| RpcImage {
                data: p.data_b64.clone(),
                mime_type: p.mime_type.clone(),
            })
            .collect();
        let msg_images: Vec<Arc<gpui::Image>> = self.pasted_images.iter().map(|p| p.image.clone()).collect();

        let mut payload = String::new();
        if let Some(first_skill) = skills.first() {
            // `pi` splits `/skill:<name> <args>` on the first ASCII space.
            payload.push('/');
            payload.push_str(first_skill);
            payload.push_str(" \n");
        }
        if let Some(file) = &attached
            && !wire_body.starts_with('/')
        {
            let rel = path_for_prompt(&self.session.borrow().cwd, &file.path);
            payload.push('@');
            payload.push_str(&rel);
            payload.push_str("\n\n");
        }
        let prompt_prefix = payload.clone();
        payload.push_str(&wire_body);

        let title = body.text().replace('\u{2063}', "");
        let message = ChatMessage::User {
            entry_id: None,
            body: UserMessageBody::new(body),
            prompt_prefix,
            timestamp_ms: Some(chrono::Utc::now().timestamp_millis()),
            attached_file: attached.map(|f| f.display),
            mounted_skills: skills,
            quotes: Vec::new(),
            images: msg_images,
        };
        let result = self.session.borrow_mut().submit_prompt(&payload, &rpc_images, &title, message);
        match result {
            Ok(true) => {}
            Ok(false) => {
                cx.notify();
                return;
            }
            Err(err) => {
                self.show_toast(crate::i18n::ai::send_failed(&err), true, cx);
                return;
            }
        }
        // A successful write to the host pipe is not yet a durable Pi message.
        self.submitted_draft = Some((content, std::mem::take(&mut self.pasted_images)));
        self.quote_popover = None;
        self.input.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
        });
        self.stick_to_bottom = true;
        self.scroll_to_bottom();
        cx.notify();
    }

    fn abort(&mut self, cx: &mut Context<Self>) {
        if let Some(client) = &self.session.borrow().client {
            let _ = client.abort();
        }
        cx.notify();
    }

    fn compact_context(&mut self, cx: &mut Context<Self>) {
        self.session.borrow_mut().compact();
        cx.notify();
    }

    fn scroll_to_bottom(&self) {
        if self.stick_to_bottom && !self.scroll_glide.is_moving() {
            self.scroll.scroll_to_bottom();
        }
    }

    pub(super) fn cancel_scroll_glide(&mut self) {
        self.scroll_glide.cancel();
        self.scroll_glide_target = None;
    }

    fn turn_scroll_offset(&self, item: usize) -> Option<f32> {
        // ScrollHandle stores child bounds before applying the viewport's scroll offset.
        let bounds = self.scroll.bounds_for_item(item)?;
        Some(f32::from(self.scroll.bounds().top() + px(14.) - bounds.top()))
    }

    pub(super) fn smooth_scroll_to_item(&mut self, item: usize, cx: &mut Context<Self>) {
        self.stick_to_bottom = false;
        let max_y = f32::from(self.scroll.max_offset().y).max(0.0);
        let current_y = f32::from(self.scroll.offset().y);
        let Some(target_y) = self.turn_scroll_offset(item) else {
            self.cancel_scroll_glide();
            self.scroll.scroll_to_top_of_item(item);
            cx.notify();
            return;
        };
        let target_y = target_y.clamp(-max_y, 0.0);
        if (target_y - current_y).abs() <= 0.5 {
            self.cancel_scroll_glide();
            cx.notify();
            return;
        }
        if cx.reduce_motion() {
            self.cancel_scroll_glide();
            let offset = self.scroll.offset();
            self.scroll.set_offset(point(offset.x, px(target_y)));
        } else {
            self.scroll_glide_target = Some(ScrollGlideTarget::Item(item));
            self.scroll_glide.to(
                current_y,
                target_y,
                std::time::Instant::now(),
                ScrollGlide::JUMP_DURATION,
            );
        }
        cx.notify();
    }

    fn smooth_scroll_to_bottom(&mut self, cx: &mut Context<Self>) {
        let max_y = f32::from(self.scroll.max_offset().y).max(0.0);
        let current_y = f32::from(self.scroll.offset().y);
        let target_y = -max_y;
        if (target_y - current_y).abs() <= 0.5 || cx.reduce_motion() {
            self.cancel_scroll_glide();
            self.stick_to_bottom = true;
            self.scroll.scroll_to_bottom();
        } else {
            self.stick_to_bottom = false;
            self.scroll_glide_target = Some(ScrollGlideTarget::Bottom);
            self.scroll_glide.to(
                current_y,
                target_y,
                std::time::Instant::now(),
                ScrollGlide::JUMP_DURATION,
            );
        }
        cx.notify();
    }

    fn step_scroll_glide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.scroll_glide.is_moving() {
            return;
        }
        let now = std::time::Instant::now();
        let offset = self.scroll.offset();
        let current_y = f32::from(offset.y);
        let max_y = f32::from(self.scroll.max_offset().y).max(0.0);
        if self.scroll_glide.sync_external(current_y) {
            self.scroll_glide_target = None;
            return;
        }
        let target = match self.scroll_glide_target {
            Some(ScrollGlideTarget::Item(item)) => self.turn_scroll_offset(item),
            Some(ScrollGlideTarget::Bottom) => Some(-max_y),
            None => None,
        };
        if let Some(target) = target {
            self.scroll_glide
                .to(current_y, target.clamp(-max_y, 0.0), now, ScrollGlide::JUMP_DURATION);
        }
        let animate = !cx.reduce_motion();
        let (next_y, moving) = self.scroll_glide.step(current_y, -max_y, 0.0, now, animate);
        if (next_y - current_y).abs() > 0.05 {
            self.scroll.set_offset(point(offset.x, px(next_y)));
        }
        if moving {
            let this = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = this.update(cx, |_, cx| cx.notify());
            });
        } else {
            let reached_bottom = self.scroll_glide_target == Some(ScrollGlideTarget::Bottom);
            self.scroll_glide_target = None;
            if reached_bottom {
                self.stick_to_bottom = true;
            }
        }
    }

}

impl Render for ChatPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let overlay_open = self.overlay_open;
        let overlay_visible = self.overlay.is_some()
            && self.overlay_presence.should_render(overlay_open);
        let overlay_sample = if overlay_visible {
            if cx.reduce_motion() {
                self.overlay_presence.snap(overlay_open);
            }
            let sample = crate::ui::sample_presence(
                &mut self.overlay_presence,
                overlay_open,
                0,
                crate::ui::motion::MODAL,
                window,
            );
            if !overlay_open && !sample.active && sample.raw <= 0.0 {
                self.overlay = None;
                None
            } else {
                Some(sample)
            }
        } else {
            if self.overlay.is_some() && !overlay_open {
                self.overlay = None;
            }
            None
        };
        if let Some((text, multiline)) = self.pending_ext_prefill.take() {
            if multiline {
                self.ext_textarea.update(cx, |input, cx| {
                    input.set_value(text, window, cx);
                    input.focus(window, cx);
                });
            } else {
                self.ext_input.update(cx, |input, cx| {
                    input.set_value(text, window, cx);
                    input.focus(window, cx);
                });
            }
        }
        if let Some(text) = self.pending_composer_text.take() {
            self.input.update(cx, |input, cx| {
                input.set_value(text, window, cx);
                input.focus(window, cx);
            });
        }
        if std::mem::take(&mut self.restore_submitted_draft)
            && let Some((draft, mut images)) = self.submitted_draft.take()
        {
            self.input.update(cx, |input, cx| {
                let current = input.content();
                let restored = if current.text().is_empty() {
                    draft
                } else if draft.text().is_empty() {
                    current
                } else {
                    // Typing can continue while Pi is acknowledging an outgoing prompt.
                    let offset = draft.text().len() + 2;
                    let mut merged = InputContent::new(format!("{}\n\n{}", draft.text(), current.text()));
                    for span in draft.tokens() {
                        merged = merged.with_token(span.range(), span.token().clone())
                            .expect("draft token ranges are unchanged");
                    }
                    for span in current.tokens() {
                        let range = span.range();
                        merged = merged.with_token(
                            range.start + offset..range.end + offset, span.token().clone(),
                        ).expect("new draft tokens are shifted by the restored text");
                    }
                    merged
                };
                input.set_value(restored, window, cx);
            });
            images.append(&mut self.pasted_images);
            self.pasted_images = images;
        }

        let palette = active_palette();
        let typo = AiTypography::from_settings(&self.settings);
        let ui_font = crate::ui::sans_font(&self.settings.ai_font);

        let is_welcome = self.session.borrow().messages.is_empty()
            && self.session.borrow().startup_error.is_none()
            && self.session.borrow().pending_ui.is_none()
            && self.session.borrow().ext_widgets.is_empty();
        let md_style = self.md_style(typo.body, cx);
        let total_msgs = self.session.borrow().messages.len();
        let can_rewind = self.session.borrow().can_rewind();

        let user_bubble_bg = mix_color(
            palette.surface,
            palette.accent,
            if palette.is_dark() { 0.16 } else { 0.08 },
        );
        let user_bubble_border = mix_color(
            palette.border,
            palette.accent,
            if palette.is_dark() { 0.28 } else { 0.18 },
        );
        let drag_tint = mix_color(
            palette.surface,
            palette.accent,
            if palette.is_dark() { 0.12 } else { 0.06 },
        );

        if self.quote_popover.as_ref().is_some_and(|quote| quote.scroll_offset != self.scroll.offset()) {
            self.quote_popover = None;
        }
        let quote_bounds = self.quote_bounds.clone();
        let popover_bounds = self.quote_popover.as_ref().map(|quote| self.quote_popover_bounds(quote));
        let quote_view = cx.entity().downgrade();

        div()
            .id("folio-ai-pane")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .rounded(px(crate::workspace::CANVAS_RADIUS))
            .bg(gpui_kit::rgb(palette.surface))
            .capture_any_mouse_down(cx.listener(move |pane, event: &MouseDownEvent, _, cx| {
                pane.quote_drag = None;
                // Capture also sees scrollbar/button presses that stop bubbling inside the pane.
                if !popover_bounds.is_some_and(|bounds| bounds.contains(&event.position)) {
                    pane.dismiss_quote(cx);
                }
            }))
            .capture_any_mouse_up(cx.listener(|pane, event: &MouseUpEvent, window, cx| {
                if event.button != MouseButton::Left {
                    return;
                }
                let Some(anchor) = pane.quote_drag.take() else { return };
                let position = point(
                    anchor.x.min(event.position.x),
                    anchor.y.min(event.position.y),
                );
                let view = cx.entity().downgrade();
                // A selection can end in a different block or over a child control.
                // Capture the release here, then read the window selection after dispatch.
                window.defer(cx, move |window, cx| {
                    let text = TextSelection::selected_text(window, cx);
                    let text = text.trim();
                    if text.is_empty() {
                        return;
                    }
                    let _ = view.update(cx, |pane, cx| {
                        pane.stick_to_bottom = false;
                        pane.quote_popover = Some(AnswerQuotePopover {
                            quote: SelectionQuote {
                                source: crate::i18n::ai::AI_ANSWER_SOURCE.get().into(),
                                text: text.to_owned(),
                            },
                            position,
                            scroll_offset: pane.scroll.offset(),
                        });
                        cx.notify();
                    });
                });
            }))
            .text_color(gpui_kit::rgb(palette.text))
            .font_family(ui_font.clone())
            .text_size(typo.body)
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .drag_over::<DraggedPaths>(move |style, _, _, _| {
                style
                    .bg(drag_tint)
                    .border_color(gpui_kit::rgb(palette.accent))
            })
            .drag_over::<DraggedFolder>(move |style, _, _, _| {
                style
                    .bg(drag_tint)
                    .border_color(gpui_kit::rgb(palette.accent))
            })
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style
                    .bg(drag_tint)
                    .border_color(gpui_kit::rgb(palette.accent))
            })
            .on_drop(cx.listener(|pane, dragged: &DraggedPaths, window, cx| {
                pane.insert_path_tokens(&dragged.0, window, cx);
            }))
            .on_drop(cx.listener(|pane, dragged: &DraggedFolder, window, cx| {
                let full = pane.session.borrow().cwd.join(&dragged.0);
                pane.insert_path_tokens(&[full], window, cx);
            }))
            .on_drop(cx.listener(|pane, external: &ExternalPaths, window, cx| {
                pane.insert_path_tokens(external.paths(), window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|pane, _, _, cx| {
                    let mut changed = false;
                    if pane.model_popover_open {
                        pane.model_popover_open = false;
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down_out(cx.listener(|pane, _, _, cx| pane.dismiss_quote(cx)))
            .when(is_welcome, |root| {
                root.child(self.render_welcome(palette, typo, &ui_font, window, cx))
            })
            .when(!is_welcome, |root| {
                self.step_scroll_glide(window, cx);
                self.step_stream_presentation(window, cx);
                if (self.session.borrow().is_streaming || self.last_stream_frame.is_some())
                    && self.stick_to_bottom
                    && !self.scroll_glide.is_moving()
                {
                    self.scroll.scroll_to_bottom();
                }
                let thumb_bg = if palette.is_dark() { 0x45474b } else { 0xd9d9d7 };
                let thumb_hover = if palette.is_dark() { 0x5c5f66 } else { 0xbcbcb9 };
                let thumb_active = if palette.is_dark() { 0x72767f } else { 0xa8a8a5 };
                let mut navigation = Vec::new();

                root.child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("ai-message-stream")
                                .track_scroll(&self.scroll)
                                .size_full()
                                .overflow_y_scroll()
                                .on_scroll(cx.listener(|pane, event: &ScrollEvent, _, cx| {
                                    pane.cancel_scroll_glide();
                                    let delta_y = f32::from(event.delta.pixel_delta(px(20.)).y);
                                    let max_y = f32::from(pane.scroll.max_offset().y);
                                    let cur_y = -f32::from(pane.scroll.offset().y);
                                    let prev_stick = pane.stick_to_bottom;
                                    if delta_y > 0.5 {
                                        pane.stick_to_bottom = false;
                                    } else if cur_y >= (max_y - 28.0).max(0.0) {
                                        pane.stick_to_bottom = true;
                                    }
                                    if pane.stick_to_bottom != prev_stick {
                                        cx.notify();
                                    }
                                }))
                                .pl(px(42.))
                                .pr(SPACING.inset_surface)
                                .py(SPACING.inset_surface)
                                .flex()
                                .flex_col()
                                .gap(SPACING.group_tight)
                                .when_some(self.session.borrow().startup_error.clone(), |stream, err| {
                                    stream.child(
                                        div()
                                            .p(SPACING.inset)
                                            .rounded(px(10.))
                                            .bg(gpui_kit::rgb(palette.surface))
                                            .border_1()
                                            .border_color(gpui_kit::rgb(palette.danger))
                                            .shadow(card_shadow(palette.is_dark()))
                                            .text_size(typo.sm)
                                            .text_color(gpui_kit::rgb(palette.danger))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(SPACING.inline)
                                            .child(err)
                                            .child(
                                                Button::new("ai-retry-start")
                                                    .ghost()
                                                    .compact()
                                                    .label(crate::i18n::common::RETRY.get())
                                                    .on_click(cx.listener(|pane, _, _, cx| {
                                                        pane.session.borrow_mut().connect();
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                                })
                    .children({
                        let mut rendered_messages: Vec<AnyElement> = Vec::new();
                        let mut msg_idx = 0usize;
                        while msg_idx < total_msgs {
                            // The startup banner is also an immediate scroll child and must count toward jump indices.
                            let item = rendered_messages.len() + usize::from(self.session.borrow().startup_error.is_some());
                            match &self.session.borrow().messages[msg_idx] {
                                ChatMessage::User {
                                    entry_id,
                                    prompt_prefix: _,
                                    body,
                                    timestamp_ms: _,
                                    attached_file,
                                    mounted_skills,
                                    quotes,
                                    images,
                                } => {
                                    let editing = entry_id.is_some() && self.editing_entry == *entry_id;
                                    let display_text = body.input.text();
                                    let text = if !display_text.is_empty() {
                                        display_text.as_ref()
                                    } else if let Some(quote) = quotes.first() {
                                        quote.text.as_str()
                                    } else {
                                        attached_file.as_deref().unwrap_or(crate::i18n::ai::IMAGE_MESSAGE.get())
                                    };
                                    let preview = text.lines().map(str::trim)
                                        .find(|line| !line.is_empty()).unwrap_or_default();
                                    navigation.push(TurnAnchor {
                                        item,
                                        preview: preview.chars().take(160).collect(),
                                        assistant_preview: None,
                                    });
                                    rendered_messages.push(
                                        div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .items_end()
                                .child(
                                    div()
                                        .max_w(relative(0.9))
                                        .min_w_0()
                                        .overflow_hidden()
                                        .px(SPACING.inset_surface)
                                        .py(SPACING.stack_tight)
                                        .rounded(px(14.))
                                        .bg(user_bubble_bg)
                                        .border_1()
                                        .border_color(user_bubble_border)
                                        .shadow_2xs()
                                        .flex()
                                        .flex_col()
                                        .gap(SPACING.inline)
                                        .when(!images.is_empty(), |b| {
                                            b.child(
                                                div()
                                                    .flex()
                                                    .flex_wrap()
                                                    .gap(SPACING.inline)
                                                    .children(images.iter().enumerate().map(|(index, im)| {
                                                        let preview = im.clone();
                                                        div()
                                                            .id(SharedString::from(format!("ai-image-{msg_idx}-{index}")))
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(move |pane, _, window, cx| {
                                                                pane.open_overlay(preview.clone(), window, cx);
                                                            }))
                                                            .child(
                                                                img(im.clone())
                                                                    .w(px(72.))
                                                                    .h(px(72.))
                                                                    .rounded(px(8.))
                                                                    .object_fit(ObjectFit::Cover),
                                                            )
                                                    })),
                                            )
                                        })
                                        .when(
                                            attached_file.is_some() || !mounted_skills.is_empty(),
                                            |b| {
                                                b.child(
                                                    div()
                                                        .min_w_0()
                                                        .max_w_full()
                                                        .flex()
                                                        .flex_wrap()
                                                        .items_center()
                                                        .gap(SPACING.inline_tight)
                                                        .when_some(attached_file.as_ref(), |r, f| {
                                                            r.child(
                                                                div()
                                                                    .max_w_full()
                                                                    .min_w_0()
                                                                    .overflow_hidden()
                                                                    .px(SPACING.inset_compact)
                                                                    .py(SPACING.inline_tight)
                                                                    .rounded(px(5.))
                                                                    .bg(gpui_kit::rgb(
                                                                        palette.surface,
                                                                    ))
                                                                    .border_1()
                                                                    .border_color(subtle_border(
                                                                        palette.border,
                                                                    ))
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(SPACING.inline_tight)
                                                                    .text_size(typo.xs)
                                                                    .text_color(gpui_kit::rgb(
                                                                        palette.accent,
                                                                    ))
                                                                    .child(
                                                                        crate::ui::icon(
                                                                            IconName::FileText,
                                                                        )
                                                                        .w(px(11.))
                                                                        .h(px(11.))
                                                                        .flex_shrink_0(),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .min_w_0()
                                                                            .flex_shrink(1.)
                                                                            .overflow_hidden()
                                                                            .whitespace_nowrap()
                                                                            .text_ellipsis()
                                                                            .child(format!("@{f}")),
                                                                    ),
                                                            )
                                                        })
                                                        .children(mounted_skills.iter().map(
                                                            |sk| {
                                                                let lbl = sk
                                                                    .strip_prefix("skill:")
                                                                    .unwrap_or(sk)
                                                                    .to_owned();
                                                                div()
                                                                    .px(SPACING.inset_compact)
                                                                    .py(SPACING.inline_tight)
                                                                    .rounded(px(5.))
                                                                    .bg(gpui_kit::rgb(
                                                                        palette.surface,
                                                                    ))
                                                                    .border_1()
                                                                    .border_color(subtle_border(
                                                                        palette.border,
                                                                    ))
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(SPACING.inline_tight)
                                                                    .text_size(typo.xs)
                                                                    .text_color(gpui_kit::rgb(
                                                                        palette.muted,
                                                                    ))
                                                                    .child(
                                                                        crate::ui::icon(
                                                                            IconName::Sparkles,
                                                                        )
                                                                        .w(px(10.))
                                                                        .h(px(10.))
                                                                        .text_color(gpui_kit::rgb(
                                                                            palette.accent,
                                                                        )),
                                                                    )
                                                                    .child(lbl)
                                                            },
                                                        )),
                                                )
                                            },
                                        )
                                        .children(quotes.iter().map(|q| {
                                                div()
                                                    .px(SPACING.inset_compact)
                                                    .py(SPACING.inline_tight)
                                                    .rounded(px(6.))
                                                    .bg(gpui_kit::rgb(palette.surface))
                                                    .border_l_2()
                                                    .border_color(gpui_kit::rgb(palette.accent))
                                                    .text_size(typo.sm)
                                                    .text_color(gpui_kit::rgb(palette.muted))
                                                    .child(format!(
                                                        "{}: {}",
                                                        q.source,
                                                        q.text
                                                            .chars()
                                                            .take(160)
                                                            .collect::<String>()
                                                    ))
                                        }))
                                        .when(editing, |b| {
                                            b.w(relative(0.9)).child(
                                                Textarea::new(&self.edit_input)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .aria_label(crate::i18n::ai::EDIT_MESSAGE.get())
                                                    .font_family(ui_font.clone())
                                                    .text_size(typo.body)
                                                    .token(move |ctx, _, _| {
                                                        let quote = SelectionQuote::from_token(ctx.token())
                                                            .expect("message editor contains only quote tokens");
                                                        inline_quote_token(ctx, quote, palette, typo.body)
                                                    }),
                                            )
                                        })
                                        .when(!editing && !display_text.is_empty(), |b| {
                                            b.when_some(
                                                self.settings.markdown_line_height.ratio(),
                                                |el, ratio| el.line_height(relative(ratio)),
                                            )
                                            .child(
                                                body.render(msg_idx)
                                                .selectable(true)
                                                .style(md_style.clone())
                                                .font_family(ui_font.clone())
                                                .text_size(typo.body),
                                            )
                                        }),
                                )
                                .when(editing || !display_text.is_empty() || (can_rewind && entry_id.is_some()), |col| {
                                    col.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .pt(SPACING.inline_tight)
                                            .gap(SPACING.inline_tight)
                                            .when(!editing && !display_text.is_empty(), |row| row.child(ai_copy_button(
                                                SharedString::from(format!(
                                                    "ai-copy-user-{msg_idx}"
                                                )),
                                                crate::i18n::ai::COPY_MESSAGE.get(),
                                                crate::i18n::common::COPIED.get(),
                                                display_text.replace('\u{2063}', ""),
                                            )))
                                            .when(editing, |row| row.children(
                                                [
                                                    (false, IconName::Close, crate::i18n::common::CANCEL.get()),
                                                    (true, IconName::Check, crate::i18n::common::SAVE.get()),
                                                ].map(|(save, icon, label)| {
                                                    Button::new(SharedString::from(format!("ai-edit-{save}-{msg_idx}")))
                                                        .ghost().compact().with_size(px(16.)).w(px(22.)).h(px(22.))
                                                        .icon(crate::ui::icon(icon)).tooltip(label)
                                                        .on_click(cx.listener(move |pane, _, window, cx| {
                                                            if save {
                                                                pane.submit_inline_edit(cx);
                                                            } else if !pane.session.borrow().is_rewinding {
                                                                pane.editing_entry = None;
                                                                pane.focus(window, cx);
                                                                cx.notify();
                                                            }
                                                        }))
                                                })
                                            ))
                                            .when_some(entry_id.as_ref().filter(|_| !editing && can_rewind), |row, entry_id| {
                                                let entry_id = entry_id.clone();
                                                let body = body.input.clone();
                                                row.child(Button::new(SharedString::from(format!("ai-edit-message-{msg_idx}")))
                                                    .ghost().compact().with_size(px(16.)).w(px(22.)).h(px(22.))
                                                    .icon(crate::ui::icon(IconName::PencilLine))
                                                    .tooltip(crate::i18n::ai::EDIT_MESSAGE.get())
                                                    .on_click(cx.listener(move |pane, _, window, cx| {
                                                        pane.stick_to_bottom = false;
                                                        pane.editing_entry = Some(entry_id.clone());
                                                        pane.edit_input.update(cx, |input, cx| {
                                                            input.set_value(body.clone(), window, cx);
                                                            input.focus(window, cx);
                                                        });
                                                        cx.notify();
                                                    })))
                                            }),
                                    )
                                })
                                            .into_any_element(),
                                    );
                                    msg_idx += 1;
                                }
                                ChatMessage::Assistant { .. } => {
                                    let run_start = msg_idx;
                                    let mut run_end = msg_idx + 1;
                                    while matches!(
                                        self.session.borrow().messages.get(run_end),
                                        Some(ChatMessage::Assistant { .. })
                                    ) {
                                        run_end += 1;
                                    }
                                    if let Some(last_turn) = navigation.last_mut() {
                                        let session = self.session.borrow();
                                        let summary = session.messages[run_start..run_end]
                                            .iter()
                                            .rev()
                                            .find_map(|msg| match msg {
                                                ChatMessage::Assistant { parts, .. } => parts.iter().rev().find_map(|p| match p {
                                                    AssistantPart::Text(t) => {
                                                        let normalized: String = t
                                                            .as_str()
                                                            .split_whitespace()
                                                            .collect::<Vec<_>>()
                                                            .join(" ");
                                                        if normalized.is_empty() {
                                                            None
                                                        } else {
                                                            Some(normalized.chars().take(240).collect())
                                                        }
                                                    }
                                                    _ => None,
                                                }),
                                                _ => None,
                                            });
                                        if summary.is_some() {
                                            last_turn.assistant_preview = summary;
                                        }
                                    }
                                    rendered_messages.push(self.render_assistant_run(
                                        run_start,
                                        run_end,
                                        total_msgs,
                                        &md_style,
                                        &ui_font,
                                        palette,
                                        typo,
                                        cx,
                                    ));
                                    msg_idx = run_end;
                                }
                                ChatMessage::Notice { text, is_error } => {
                                    rendered_messages.push(
                                        div()
                                            .px(SPACING.inset)
                                            .py(SPACING.inline)
                                            .rounded(px(9.))
                                            .bg(gpui_kit::rgb(palette.surface))
                                            .border_1()
                                            .border_color(if *is_error {
                                                gpui_kit::rgb(palette.danger)
                                            } else {
                                                subtle_border(palette.border)
                                            })
                                            .text_size(typo.sm)
                                            .text_color(gpui_kit::rgb(if *is_error {
                                                palette.danger
                                            } else {
                                                palette.muted
                                            }))
                                            .child(text.clone())
                                            .into_any_element(),
                                    );
                                    msg_idx += 1;
                                }
                            }
                        }
                        rendered_messages
                    }),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(6.))
                            .bottom(px(6.))
                            .left_0()
                            .right_0()
                            .child(
                                Scrollbar::vertical(&self.scroll)
                                    .mode(ScrollbarMode::Hover)
                                    .styles(move |styles| {
                                        styles
                                            .thumb(move |style| {
                                                style
                                                    .bg(gpui_kit::rgb(thumb_bg))
                                                    .width(px(6.))
                                                    .inset(px(1.))
                                                    .radius(px(4.))
                                                    .min_length(px(24.))
                                            })
                                            .thumb_hover(move |style| {
                                                style
                                                    .bg(gpui_kit::rgb(thumb_hover))
                                                    .width(px(6.))
                                                    .inset(px(1.))
                                                    .radius(px(4.))
                                            })
                                            .thumb_active(move |style| {
                                                style
                                                    .bg(gpui_kit::rgb(thumb_active))
                                                    .width(px(6.))
                                                    .inset(px(1.))
                                                    .radius(px(4.))
                                            })
                                    }),
                            ),
                    )
                    .when(navigation.len() >= 2, |container| {
                        container.child(self.render_turn_navigation(&navigation, palette, typo, &ui_font, window, cx))
                    })
                    .when(
                        {
                            let max_y = f32::from(self.scroll.max_offset().y);
                            let cur_y = -f32::from(self.scroll.offset().y);
                            max_y > 20.0
                                && cur_y < (max_y - 28.0).max(0.0)
                                && self.scroll_glide_target != Some(ScrollGlideTarget::Bottom)
                        },
                        |container| {
                            container.child(
                                div()
                                    .absolute()
                                    .bottom(px(12.))
                                    .left_0()
                                    .right_0()
                                    .flex()
                                    .justify_center()
                                    .child(
                                        div()
                                            .id("ai-scroll-to-bottom")
                                            .size(px(32.))
                                            .rounded_full()
                                            .bg(gpui_kit::rgb(palette.surface))
                                            .border_1()
                                            .border_color(subtle_border(palette.border))
                                            .shadow(card_shadow(palette.is_dark()))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(gpui_kit::rgb(palette.hover)))
                                            .active(|s| s.bg(gpui_kit::rgb(palette.pressed)))
                                            .tooltip(|window, cx| {
                                                Tooltip::new(crate::i18n::ai::SCROLL_TO_BOTTOM.get()).build(window, cx)
                                            })
                                            .child(
                                                crate::ui::icon(IconName::ArrowDown)
                                                    .w(px(15.))
                                                    .h(px(15.))
                                                    .text_color(gpui_kit::rgb(palette.text)),
                                            )
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                pane.smooth_scroll_to_bottom(cx);
                                            })),
                                    ),
                            )
                        },
                    ),
                )
            })
            .when_some(self.session.borrow().pending_ui.as_ref(), |root, pending| {
                root.child(self.render_pending_ui(pending, palette, cx))
            })
            .when(!self.session.borrow().ext_widgets.is_empty(), |root| {
                root.child(
                    div()
                        .mx(SPACING.stack)
                        .mb(SPACING.inline_tight)
                        .p(SPACING.inset_compact)
                        .rounded(px(9.))
                        .bg(gpui_kit::rgb(palette.surface))
                        .border_1()
                        .border_color(subtle_border(palette.border))
                        .text_size(typo.sm)
                        .text_color(gpui_kit::rgb(palette.muted))
                        .children(
                            self.session.borrow().ext_widgets
                                .values()
                                .flat_map(|lines| lines.iter().cloned())
                                .map(|l| div().child(l)),
                        ),
                )
            })
            .when(!is_welcome, |root| {
                root.child(
                    div()
                        .flex_shrink_0()
                        .w_full()
                        .px(SPACING.inset)
                        .pb(SPACING.stack)
                        .pt(SPACING.inline)
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(
                            div()
                                .w_full()
                                .max_w(AI_COMPOSER_MAX_WIDTH)
                                .child(self.render_composer(palette, typo, &ui_font, window, cx)),
                        ),
                )
            })
            .child(canvas(move |bounds, _, _| quote_bounds.set(bounds), move |bounds, (), window, _| {
                let view = quote_view.clone();
                window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
                    if phase.capture() && bounds.contains(&event.position) {
                        let _ = view.update(cx, |pane, cx| {
                            // Scrolling moves the visible popover, but an active selection can continue.
                            if pane.quote_popover.take().is_some() {
                                cx.notify();
                            }
                        });
                    }
                });
            })
                .absolute().inset_0())
            .children(self.render_quote_popover(palette, typo, cx))
            .when_some(overlay_sample, |root, sample| {
                let Some((image, _)) = self.overlay.as_ref() else {
                    return root;
                };
                let viewport = window.viewport_size();
                let card = div()
                    .relative()
                    .rounded(px(12.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(palette.card_border())
                    .bg(palette.elevated_surface())
                    .shadow(palette.modal_shadow())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        img(image.clone())
                            .id("ai-image-preview")
                            .max_w(viewport.width * 0.88)
                            .max_h(viewport.height * 0.88)
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        div().absolute().top_2().right_2().child(
                            crate::ui::control_sized("close-ai-image-preview", IconName::Close, 26., 14.)
                                .bg(palette.elevated_surface())
                                .border_1()
                                .border_color(palette.card_border())
                                .tooltip(|w, cx| crate::ui::tooltip(crate::i18n::common::CLOSE.get(), w, cx))
                                .on_click(cx.listener(|pane, _, window, cx| pane.close_overlay(window, cx))),
                        ),
                    );
                root.child(
                    deferred(
                        crate::ui::modal_presence_shell(
                            "ai-image-preview-backdrop",
                            card,
                            overlay_open,
                            sample,
                        )
                        .track_focus(&self.overlay_focus)
                        .on_action(cx.listener(|pane, _: &Escape, window, cx| {
                            pane.close_overlay(window, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|pane, _, window, cx| pane.close_overlay(window, cx)),
                        ),
                    )
                    .with_priority(10),
                )
            })
    }
}

fn replace_utf8_range(
    input: &mut TextareaState,
    range: Range<usize>,
    replacement: &str,
    window: &mut Window,
    cx: &mut Context<TextareaState>,
) {
    let text = input.value();
    let start = range.start.min(text.len());
    let end = range.end.min(text.len());
    if start > end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return;
    }
    let start_u16 = text[..start].encode_utf16().count();
    let end_u16 = start_u16 + text[start..end].encode_utf16().count();
    EntityInputHandler::replace_text_in_range(
        input,
        Some(start_u16..end_u16),
        replacement,
        window,
        cx,
    );
}

fn subtle_border(_border: u32) -> Rgba {
    active_palette().subtle_border()
}

fn fg_alpha(hex: u32, alpha: f32) -> Rgba {
    let mut c = gpui_kit::rgb(hex);
    c.a = alpha;
    c
}

#[derive(Clone, Copy)]
struct ProcessStyle {
    fg_secondary: Rgba,
    fg_tertiary: Rgba,
    hover_bg: Rgba,
    guide_line: Rgba,
    diff_add: Rgba,
    diff_del: Rgba,
    error_fg: Rgba,
    unviewed_dot: Rgba,
    header_size: Pixels,
    detail_size: Pixels,
    meta_size: Pixels,
    icon_size: Pixels,
    row_gap: Pixels,
    section_gap: Pixels,
}

impl ProcessStyle {
    fn from_theme(palette: Palette, typo: AiTypography) -> Self {
        let dark = palette.is_dark();
        Self {
            fg_secondary: fg_alpha(palette.text, 0.60),
            fg_tertiary: fg_alpha(palette.text, 0.42),
            hover_bg: fg_alpha(palette.text, 0.06),
            guide_line: fg_alpha(palette.text, 0.10),
            diff_add: mix_color(palette.muted, 0x16a34a, if dark { 0.50 } else { 0.58 }),
            diff_del: mix_color(palette.muted, palette.danger, if dark { 0.50 } else { 0.58 }),
            error_fg: mix_color(palette.text, palette.danger, 0.80),
            unviewed_dot: gpui_kit::rgb(palette.accent),
            header_size: px(f32::from(typo.sm).clamp(12.5, 14.0)),
            detail_size: typo.sm,
            meta_size: typo.xs,
            icon_size: px(13.),
            row_gap: SPACING.inline_tight,
            section_gap: SPACING.group_tight,
        }
    }
}

enum ProcessStep<'a> {
    Thinking {
        msg_idx: usize,
        part_idx: usize,
        text: &'a str,
        duration_ms: Option<u64>,
        streaming: bool,
    },
    Tool {
        msg_idx: usize,
        part_idx: usize,
        block: &'a ToolBlock,
    },
}

impl ProcessStep<'_> {
    fn ids(&self) -> (usize, usize) {
        match self {
            ProcessStep::Thinking {
                msg_idx, part_idx, ..
            }
            | ProcessStep::Tool {
                msg_idx, part_idx, ..
            } => (*msg_idx, *part_idx),
        }
    }
}

fn format_duration_compact(ms: u64) -> String {
    if ms < 1000 {
        return format!("{ms}ms");
    }
    let total_secs = (ms / 1000).max(1);
    if total_secs < 60 {
        format!("{total_secs}s")
    } else {
        format!("{}m {}s", total_secs / 60, total_secs % 60)
    }
}

fn format_thinking_duration(ms: u64) -> String {
    crate::i18n::ai::format_duration_zh_en((ms / 1000).max(1))
}

fn process_group_title(steps: &[ProcessStep<'_>], is_running: bool) -> String {
    let mut has_edit = false;
    let mut has_cmd = false;
    let mut has_read = false;
    let mut has_other = false;
    let mut has_thinking = false;

    for step in steps {
        match step {
            ProcessStep::Thinking { .. } => has_thinking = true,
            ProcessStep::Tool { block, .. } => match block.name.as_str() {
                "edit" | "write" => has_edit = true,
                "bash" | "powershell" | "run_python" => has_cmd = true,
                "read" | "grep" | "find" | "ls" => has_read = true,
                _ => has_other = true,
            },
        }
    }

    let mut verbs: Vec<&'static str> = Vec::new();
    if is_running {
        if has_edit {
            verbs.push(crate::i18n::ai::VERB_EDITING_FILE.get());
        }
        if has_cmd {
            verbs.push(crate::i18n::ai::VERB_RUNNING_CMD.get());
        }
        if has_read && verbs.is_empty() {
            verbs.push(crate::i18n::ai::VERB_READING_FILE.get());
        }
        if has_other && verbs.is_empty() {
            verbs.push(crate::i18n::ai::VERB_CALLING_TOOL.get());
        }
        if verbs.is_empty() && has_thinking {
            return crate::i18n::ai::STILL_THINKING.get().to_owned();
        }
        return format!("{}…", verbs.join(" · "));
    }

    if has_edit {
        verbs.push(crate::i18n::ai::VERB_EDITED_FILE.get());
    }
    if has_cmd {
        verbs.push(crate::i18n::ai::VERB_RAN_CMD.get());
    }
    if has_read && !has_edit && !has_cmd {
        verbs.push(crate::i18n::ai::VERB_READ_FILE.get());
    } else if has_read && verbs.len() < 2 {
        verbs.push(crate::i18n::ai::VERB_READ_FILE.get());
    }
    if has_other {
        verbs.push(crate::i18n::ai::VERB_CALLED_TOOL.get());
    }
    if verbs.is_empty() && has_thinking {
        return crate::i18n::ai::THINKING_PROCESS.get().to_owned();
    }
    verbs.join(" · ")
}

fn process_group_icon(steps: &[ProcessStep<'_>]) -> IconName {
    let has_edit = steps
        .iter()
        .any(|s| matches!(s, ProcessStep::Tool { block, .. } if block.name == "edit" || block.name == "write"));
    let has_cmd = steps
        .iter()
        .any(|s| matches!(s, ProcessStep::Tool { block, .. } if matches!(block.name.as_str(), "bash" | "powershell" | "run_python")));
    let has_read = steps
        .iter()
        .any(|s| matches!(s, ProcessStep::Tool { block, .. } if matches!(block.name.as_str(), "read" | "grep" | "find" | "ls")));
    let has_tool = steps
        .iter()
        .any(|s| matches!(s, ProcessStep::Tool { .. }));
    if has_edit {
        IconName::PencilLine
    } else if has_cmd {
        IconName::Terminal
    } else if has_read {
        IconName::FileText
    } else if has_tool {
        IconName::Wrench
    } else {
        IconName::Brain
    }
}

fn render_process_header(
    id: SharedString,
    icon: Option<IconName>,
    label: String,
    is_running: bool,
    is_error: bool,
    expanded: bool,
    rose_elapsed: Option<f32>,
    ps: ProcessStyle,
) -> Stateful<Div> {
    let fg = if is_error { ps.error_fg } else { ps.fg_secondary };
    let chevron = div()
        .opacity(0.38)
        .group_hover(id.clone(), |s| s.opacity(0.85))
        .child(
            crate::ui::icon(IconName::ChevronRight)
                .w(px(12.))
                .h(px(12.))
                .text_color(fg)
                .with_animation(
                    (id.clone(), expanded as usize),
                    Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                    move |ic, t| {
                        let angle = if expanded {
                            t * std::f32::consts::FRAC_PI_2
                        } else {
                            (1.0 - t) * std::f32::consts::FRAC_PI_2
                        };
                        ic.rotate(gpui::radians(angle))
                    },
                ),
        );

    let title_el = if is_running {
        div()
            .text_size(ps.header_size)
            .text_color(fg)
            .with_animation(
                (id.clone(), 91usize),
                Animation::new(Duration::from_millis(1200)).repeat(),
                |el, t| {
                    let a = 0.55 + 0.45 * (0.5 - 0.5 * (t * std::f32::consts::TAU).cos());
                    el.opacity(a)
                },
            )
            .child(label)
            .into_any_element()
    } else {
        div()
            .text_size(ps.header_size)
            .text_color(fg)
            .child(label)
            .into_any_element()
    };

    div()
        .id(id.clone())
        .group(id.clone())
        .px(SPACING.inset_compact)
        .py(SPACING.inline_tight)
        .min_h(px(24.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap(SPACING.inline)
        .cursor_pointer()
        .hover(move |s| s.bg(ps.hover_bg))
        .when_some(icon, |row, ic| {
            let icon_el = if is_running {
                waiting::render_rose_canvas(
                    px(f32::from(ps.header_size) * 1.5),
                    1.0,
                    1.0,
                    rose_elapsed.unwrap_or(0.0),
                    fg,
                    rose_elapsed.is_none(),
                )
            } else {
                crate::ui::icon(if is_error { IconName::ShieldAlert } else { ic })
                    .w(ps.icon_size)
                    .h(ps.icon_size)
                    .flex_shrink_0()
                    .text_color(fg)
                    .into_any_element()
            };
            row.child(icon_el)
        })
        .child(title_el)
        .child(chevron)
}

#[allow(clippy::too_many_arguments)]
fn render_command_detail_row(
    id: SharedString,
    icon: IconName,
    text: String,
    done: bool,
    is_error: bool,
    duration_ms: Option<u64>,
    text_font: &SharedString,
    meta_font: &SharedString,
    ps: ProcessStyle,
) -> Stateful<Div> {
    let fg = if is_error {
        ps.error_fg
    } else {
        ps.fg_tertiary
    };
    let icon_el = if !done {
        crate::ui::icon(IconName::RefreshCw)
            .w(ps.icon_size)
            .h(ps.icon_size)
            .flex_shrink_0()
            .text_color(fg)
            .with_animation(
                (id.clone(), 1usize),
                Animation::new(Duration::from_millis(900)).repeat(),
                |svg, t| svg.rotate(gpui::radians(t * std::f32::consts::TAU)),
            )
            .into_any_element()
    } else {
        crate::ui::icon(if is_error { IconName::ShieldAlert } else { icon })
            .w(ps.icon_size)
            .h(ps.icon_size)
            .flex_shrink_0()
            .text_color(fg)
            .into_any_element()
    };

    div()
        .id(id.clone())
        .relative()
        .px(SPACING.inset_compact)
        .py(SPACING.inline_tight)
        .min_h(px(24.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_between()
        .gap(SPACING.inline)
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .flex_1()
                .min_w_0()
                .child(icon_el)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(text_font.clone())
                        .text_size(ps.detail_size)
                        .text_color(fg)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(text),
                ),
        )
        .when_some(duration_ms, |r, ms| {
            r.child(
                div()
                    .flex_shrink_0()
                    .font_family(meta_font.clone())
                    .text_size(ps.meta_size)
                    .text_color(ps.fg_tertiary)
                    .child(format_duration_compact(ms)),
            )
        })
}

#[allow(clippy::too_many_arguments)]
fn render_file_edit_row(
    id: SharedString,
    diff: &FileDiff,
    is_created: bool,
    is_error: bool,
    unviewed: bool,
    code_font: &SharedString,
    _palette: Palette,
    ps: ProcessStyle,
    on_open_file: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_toggle_diff: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let fg = if is_error {
        ps.error_fg
    } else {
        ps.fg_tertiary
    };
    let name_fg = if is_error {
        ps.error_fg
    } else {
        ps.fg_secondary
    };
    let file_name = Path::new(&diff.path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| diff.path.clone());
    let verb = if is_created {
        crate::i18n::ai::VERB_CREATED.get()
    } else {
        crate::i18n::ai::VERB_EDITED.get()
    };
    let file_path: SharedString = diff.path.clone().into();

    div()
        .id(id.clone())
        .relative()
        .px(SPACING.inset_compact)
        .py(SPACING.inline_tight)
        .min_h(px(24.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_between()
        .gap(SPACING.inline)
        .cursor_pointer()
        .hover(move |s| s.bg(ps.hover_bg))
        .on_click(on_toggle_diff)
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .flex_1()
                .min_w_0()
                .child(
                    crate::ui::icon(IconName::PencilLine)
                        .w(ps.icon_size)
                        .h(ps.icon_size)
                        .flex_shrink_0()
                        .text_color(fg),
                )
                .child(
                    div()
                        .text_size(ps.detail_size)
                        .text_color(fg)
                        .flex_shrink_0()
                        .child(verb),
                )
                .child(
                    div()
                        .id((id.clone(), 9usize))
                        .min_w_0()
                        .cursor_pointer()
                        .border_b_1()
                        .border_dashed()
                        .border_color(ps.guide_line)
                        .text_size(ps.detail_size)
                        .text_color(name_fg)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .tooltip(move |window, cx| Tooltip::new(file_path.clone()).build(window, cx))
                        .hover(move |s| s.underline().border_color(ps.fg_secondary))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(on_open_file)
                        .child(file_name),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .flex_shrink_0()
                        .font_family(code_font.clone())
                        .text_size(ps.meta_size)
                        .child(
                            div()
                                .text_color(ps.diff_add)
                                .child(format!("+{}", diff.added)),
                        )
                        .child(
                            div()
                                .text_color(ps.diff_del)
                                .child(format!("-{}", diff.removed)),
                        ),
                ),
        )
        .when(unviewed, |row| {
            row.child(
                div()
                    .size(px(5.))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(ps.unviewed_dot),
            )
        })
        .with_animation(
            (id, 3usize),
            Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
            |el, t| el.opacity(t).top(px(4.0 * (1.0 - t))),
        )
        .into_any_element()
}

#[derive(IntoElement)]
struct DiffPatchView {
    id: SharedString,
    patch: EditPatch,
}

impl RenderOnce for DiffPatchView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = gpui_kit::component::theme::Theme::global(cx);
        let rem = window.rem_size();
        // Match the native diff's row metrics so short edits hug their content.
        let font_size = rem * (f32::from(theme.mono_font_size) / 16.);
        let line_height = font_size * 1.6;
        let height = line_height * self.patch.line_numbers.len() + rem * 0.25 * self.patch.hunk_count;
        // The native marker lane is one row wide. Include the row's left
        // padding so multi-digit numbers stay inside the scroll viewport.
        let left_inset = rem * 0.5;
        let number_size = font_size.min(
            (line_height + left_inset - px(2.)) / (self.patch.line_number_digits as f32 * 0.65),
        );
        let number_color = theme.muted_foreground;
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| {
            DiffState::new([self.patch.file], cx).with_context_lines(None)
        });
        div()
            .id(self.id)
            .min_w_0()
            .rounded(px(6.))
            .overflow_hidden()
            .when(height > px(280.), |el| el.on_scroll(|_, _, cx| cx.stop_propagation()))
            .child(
                Diff::new(&state)
                    .header_visible(false)
                    .line_number(false)
                    .gutter_markers(self.patch.line_numbers.iter().cloned())
                    .render_gutter_marker(move |marker, _, _| {
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(-left_inset)
                            .right_0()
                            .pr(px(2.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .text_size(number_size)
                            .text_color(number_color)
                            .child(marker.position().line().to_string())
                    })
                    .hunk_separator(DiffHunkSeparator::Simple)
                    .change_indicator(DiffChangeIndicator::Bars)
                    .h((height + px(2.)).min(px(280.))),
            )
    }
}

fn card_shadow(_dark: bool) -> Vec<BoxShadow> {
    active_palette().card_shadow()
}

fn popover_shadow(_dark: bool) -> Vec<BoxShadow> {
    active_palette().popover_shadow()
}

fn mix_color(base: u32, tint: u32, amount: f32) -> Rgba {
    let base = gpui_kit::rgb(base);
    let tint = gpui_kit::rgb(tint);
    Rgba {
        r: base.r * (1. - amount) + tint.r * amount,
        g: base.g * (1. - amount) + tint.g * amount,
        b: base.b * (1. - amount) + tint.b * amount,
        a: 1.,
    }
}

fn short_model_name(name: &str) -> String {
    let first = name.split('·').next().unwrap_or(name).trim();
    first.chars().take(20).collect()
}

fn thinking_short_label(level: &str) -> String {
    match level {
        "off" => "Off".into(),
        "minimal" => "Minimal".into(),
        "low" => "Low".into(),
        "medium" => "Medium".into(),
        "high" => "High".into(),
        "xhigh" => "XHigh".into(),
        "max" => "Max".into(),
        other => other.to_owned(),
    }
}

fn model_brand_icon_path(model: &ModelInfo) -> Option<&'static str> {
    let provider = model.provider.to_ascii_lowercase();
    let id = model.id.to_ascii_lowercase();
    let name = model.name.to_ascii_lowercase();
    for s in [&id, &name, &provider] {
        if s.contains("claude") || s.contains("anthropic") {
            return Some("brand/claude.svg");
        }
        if s.contains("gemini") || s.contains("google") {
            return Some("brand/gemini.svg");
        }
        if s.contains("hunyuan")
            || s.starts_with("hy")
            || s.starts_with("Hy")
        {
            return Some("brand/hunyuan.svg");
        }
        if s.contains("deepseek") {
            return Some("brand/deepseek.svg");
        }
        if s.contains("qwen")
            || s.contains("tongyi")
            || s.contains("dashscope")
            || s.contains("alibaba")
        {
            return Some("brand/qwen.svg");
        }
        if s.contains("glm") || s.contains("zhipu") || s.contains("chatglm") {
            return Some("brand/zhipu.svg");
        }
        if s.contains("grok") || s.contains("xai") || s.contains("x-ai") {
            return Some("brand/grok.svg");
        }
        if s.contains("kimi") || s.contains("moonshot") {
            return Some("brand/kimi.svg");
        }
        if s.contains("minimax") {
            return Some("brand/minimax.svg");
        }
        if s.contains("mistral")
            || s.contains("codestral")
            || s.contains("mixtral")
            || s.contains("pixtral")
        {
            return Some("brand/mistral.svg");
        }
        if s.contains("llama") || s.contains("meta") {
            return Some("brand/meta.svg");
        }
        if s.contains("antigravity") {
            return Some("brand/antigravity.svg");
        }
        if s.contains("openai")
            || s.contains("codex")
            || s.contains("gpt")
            || s.starts_with("o1")
            || s.starts_with("o3")
            || s.starts_with("o4")
        {
            return Some("brand/codex.svg");
        }
    }
    None
}

fn render_model_icon(model: Option<&ModelInfo>, size: Pixels, tint: u32) -> AnyElement {
    if let Some(path) = model.and_then(model_brand_icon_path) {
        if path == "brand/codex.svg" {
            return gpui::svg()
                .path(path)
                .w(size)
                .h(size)
                .flex_shrink_0()
                .text_color(gpui_kit::rgb(tint))
                .into_any_element();
        }
        return img(path)
            .w(size)
            .h(size)
            .object_fit(ObjectFit::Contain)
            .flex_shrink_0()
            .into_any_element();
    }
    crate::ui::icon(IconName::Sparkles)
        .w(size)
        .h(size)
        .flex_shrink_0()
        .text_color(gpui_kit::rgb(tint))
        .into_any_element()
}

fn ai_copy_button(
    id: impl Into<ElementId>,
    idle_tip: &'static str,
    copied_tip: &'static str,
    text: impl Into<SharedString>,
) -> impl IntoElement {
    AiCopyButton {
        id: id.into(),
        idle_tip,
        copied_tip,
        text: text.into(),
    }
}

#[derive(IntoElement)]
struct AiCopyButton {
    id: ElementId,
    idle_tip: &'static str,
    copied_tip: &'static str,
    text: SharedString,
}

struct AiCopyFeedback {
    copied: bool,
    reset: Task<()>,
}

impl RenderOnce for AiCopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = active_palette();
        let feedback = window.use_keyed_state(self.id.clone(), cx, |_, _| AiCopyFeedback {
            copied: false,
            reset: Task::ready(()),
        });
        let copied = feedback.read(cx).copied;
        let text = self.text;
        let tip = if copied {
            self.copied_tip
        } else {
            self.idle_tip
        };
        let idle_fg = fg_alpha(palette.text, if copied { 0.85 } else { 0.55 });
        let hover_fg = fg_alpha(palette.text, 0.85);
        let hover_bg = fg_alpha(palette.text, 0.06);

        div()
            .id(self.id)
            .size(AI_COPY_BUTTON_SIZE)
            .rounded(AI_COPY_BUTTON_RADIUS)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(idle_fg)
            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
            .child(
                crate::ui::icon(if copied {
                    IconName::Check
                } else {
                    IconName::Copy
                })
                .w(AI_COPY_ICON_SIZE)
                .h(AI_COPY_ICON_SIZE),
            )
            .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.to_string()));
                feedback.update(cx, |feedback, cx| {
                    feedback.copied = true;
                    cx.notify();
                    feedback.reset = cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(1500))
                            .await;
                        let _ = this.update(cx, |feedback, cx| {
                            feedback.copied = false;
                            cx.notify();
                        });
                    });
                });
            })
    }
}

fn favorite_models_path() -> Option<PathBuf> {
    crate::storage::data_directory()
        .ok()
        .map(|d| d.join("ai-favorite-models.json"))
}

fn load_favorite_models() -> HashSet<String> {
    let Some(path) = favorite_models_path() else {
        return HashSet::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return HashSet::new();
    };
    serde_json::from_str::<Vec<String>>(&text)
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

fn save_favorite_models(favs: &HashSet<String>) {
    let Some(path) = favorite_models_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut items: Vec<&String> = favs.iter().collect();
    items.sort();
    if let Ok(json) = serde_json::to_string_pretty(&items) {
        let _ = std::fs::write(path, json);
    }
}

fn is_image_file_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
    )
}

fn convert_bytes_to_png(bytes: &[u8], src_format: image::ImageFormat) -> Result<Vec<u8>, String> {
    let decoded = image::load_from_memory_with_format(bytes, src_format)
        .map_err(|e| crate::i18n::ai::err_decode_image(&e))?;
    let mut out = Vec::new();
    decoded
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|e| crate::i18n::ai::err_encode_png(&e))?;
    Ok(out)
}

fn clipboard_image_to_pasted(id: u64, img: &gpui::Image) -> Result<PastedImage, String> {
    let (gpui_fmt, mime, bytes) = match img.format {
        ImageFormat::Png => (ImageFormat::Png, "image/png", img.bytes.clone()),
        ImageFormat::Jpeg => (ImageFormat::Jpeg, "image/jpeg", img.bytes.clone()),
        ImageFormat::Webp => (ImageFormat::Webp, "image/webp", img.bytes.clone()),
        ImageFormat::Gif => (ImageFormat::Gif, "image/gif", img.bytes.clone()),
        ImageFormat::Bmp => (
            ImageFormat::Png,
            "image/png",
            convert_bytes_to_png(&img.bytes, image::ImageFormat::Bmp)?,
        ),
        ImageFormat::Tiff => (
            ImageFormat::Png,
            "image/png",
            convert_bytes_to_png(&img.bytes, image::ImageFormat::Tiff)?,
        ),
        ImageFormat::Svg => return Err(crate::i18n::ai::ERR_PASTE_SVG.get().to_owned()),
        ImageFormat::Ico | ImageFormat::Pnm => {
            return Err(crate::i18n::ai::ERR_PASTE_IMAGE_FORMAT.get().to_owned())
        }
    };
    let data_b64 = encode_base64(&bytes);
    let render_img = Arc::new(gpui::Image::from_bytes(gpui_fmt, bytes));
    Ok(PastedImage {
        id,
        image: render_img,
        mime_type: mime.to_owned(),
        data_b64,
        label: crate::i18n::ai::image_label(id),
    })
}

impl PastedImage {
    fn from_pi(id: u64, block: &Value) -> Option<Self> {
        if block["type"].as_str()? != "image" {
            return None;
        }
        let mime_type = block["mimeType"].as_str()?;
        let format = match mime_type {
            "image/png" => ImageFormat::Png,
            "image/jpeg" => ImageFormat::Jpeg,
            "image/webp" => ImageFormat::Webp,
            "image/gif" => ImageFormat::Gif,
            _ => return None,
        };
        let data = block["data"].as_str()?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
        Some(Self {
            id,
            image: Arc::new(gpui::Image::from_bytes(format, bytes)),
            mime_type: mime_type.to_owned(),
            data_b64: data.to_owned(),
            label: crate::i18n::ai::image_label(id),
        })
    }
}

fn file_path_to_pasted_image(id: u64, path: &Path) -> Result<PastedImage, String> {
    let bytes = std::fs::read(path).map_err(|e| crate::i18n::ai::err_read_image(&e))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let (gpui_fmt, mime, final_bytes) = match ext.as_str() {
        "png" => (ImageFormat::Png, "image/png", bytes),
        "jpg" | "jpeg" => (ImageFormat::Jpeg, "image/jpeg", bytes),
        "webp" => (ImageFormat::Webp, "image/webp", bytes),
        "gif" => (ImageFormat::Gif, "image/gif", bytes),
        "bmp" => (
            ImageFormat::Png,
            "image/png",
            convert_bytes_to_png(&bytes, image::ImageFormat::Bmp)?,
        ),
        _ => return Err(crate::i18n::ai::ERR_UNSUPPORTED_IMAGE_FORMAT.get().to_owned()),
    };
    let label = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| crate::i18n::ai::image_label(id));
    let data_b64 = encode_base64(&final_bytes);
    let render_img = Arc::new(gpui::Image::from_bytes(gpui_fmt, final_bytes));
    Ok(PastedImage {
        id,
        image: render_img,
        mime_type: mime.to_owned(),
        data_b64,
        label,
    })
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn parse_model(val: &Value) -> Option<ModelInfo> {
    let id = val.get("id")?.as_str()?.to_owned();
    let provider = val
        .get("provider")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let name = val
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&id)
        .to_owned();
    let reasoning = val
        .get("reasoning")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Some(ModelInfo {
        provider,
        id,
        name,
        reasoning,
    })
}

fn extract_text_content(val: Option<&Value>) -> String {
    let Some(val) = val else {
        return String::new();
    };
    match val {
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|b| {
                if b.get("type").and_then(|v| v.as_str()) == Some("text") {
                    b.get("text").and_then(|v| v.as_str()).map(str::to_owned)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn extract_path_arg(args: &Value) -> Option<String> {
    args.get("path")
        .or_else(|| args.get("file_path"))
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

fn summarize_tool_call(name: &str, args: &Value, diffs: &[FileDiff]) -> String {
    if let Some(first) = diffs.first() {
        let fname = Path::new(&first.path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| first.path.clone());
        return crate::i18n::ai::edited_diff(&fname, first.added, first.removed);
    }
    match name {
        "folio_tags_list" => crate::i18n::ai::TOOL_TAGS_LIST.get().into(),
        "folio_files_query" => crate::i18n::ai::TOOL_FILES_QUERY.get().into(),
        "folio_file_tags_update" => {
            if let Some(folder) = args["under_directory"].as_str() {
                crate::i18n::ai::tool_edit_folder_tags(folder)
            } else {
                crate::i18n::ai::tool_edit_files_tags(args["paths"].as_array().map_or(0, Vec::len))
            }
        }
        "folio_tags_manage" => crate::i18n::ai::tool_manage_tag(args["tag"].as_str().unwrap_or_default()),
        "folio_kb_search" => {
            let summary = args["intent"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| args["searches"][0]["query"].as_str())
                .unwrap_or("");
            let query: String = summary.chars().take(48).collect();
            crate::i18n::ai::tool_kb_search(&query)
        }
        "folio_kb_status" => crate::i18n::ai::TOOL_KB_STATUS.get().into(),
        "folio_kb_reindex" => crate::i18n::ai::TOOL_KB_REINDEX.get().into(),
        "folio_graph_neighbors" => crate::i18n::ai::tool_graph_neighbors(args["path"].as_str().unwrap_or_default()),
        "folio_graph_overview" => crate::i18n::ai::TOOL_GRAPH_OVERVIEW.get().into(),
        "folio_graph_path" => crate::i18n::ai::tool_graph_path(
            args["from_path"].as_str().unwrap_or_default(),
            args["to_path"].as_str().unwrap_or_default(),
        ),
        "folio_pdf_read" => crate::i18n::ai::tool_pdf_read(args["path"].as_str().unwrap_or_default()),
        "folio_tex_compile" => {
            if let Some(folder) = args["under_directory"].as_str() {
                crate::i18n::ai::tool_compile_tex_folder(folder)
            } else if let Some(paths) = args["paths"].as_array() {
                crate::i18n::ai::tool_compile_tex_files(paths.len())
            } else {
                crate::i18n::ai::TOOL_COMPILE_TEX.get().into()
            }
        }
        "folio_drawio_read" => crate::i18n::ai::tool_drawio("read", args["path"].as_str().unwrap_or_default()),
        "folio_drawio_create" => crate::i18n::ai::tool_drawio("create", args["path"].as_str().unwrap_or_default()),
        "folio_drawio_update" => crate::i18n::ai::tool_drawio("update", args["path"].as_str().unwrap_or_default()),
        "folio_drawio_get_selection" => "读取 Draw.io 选区".into(),
        "folio_drawio_edit_cells" => format!(
            "编辑 Draw.io 元素 ({})",
            args["operations"].as_array().map_or(0, Vec::len)
        ),
        "folio_canvas_read" => format!("读取画布 {}", args["path"].as_str().unwrap_or_default()),
        "folio_canvas_get_selection" => "读取当前画布选区".into(),
        "folio_canvas_create" => format!("新建画布 {}", args["path"].as_str().unwrap_or_default()),
        "folio_canvas_apply_ops" => format!(
            "修改画布 ({} 项操作)",
            args["ops"].as_array().map_or(0, Vec::len)
        ),
        "folio_canvas_layout" => format!("整理画布导图布局 {}", args["path"].as_str().unwrap_or_default()),
        "run_python" => crate::i18n::ai::TOOL_RUN_PYTHON.get().into(),
        "bash" | "powershell" => args
            .get("command")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or(name)
            .chars()
            .take(64)
            .collect(),
        "read" | "edit" | "write" => {
            let path = extract_path_arg(args).unwrap_or_default();
            format!("{name} {path}")
        }
        "grep" | "find" | "ls" => {
            let pat = args
                .get("pattern")
                .or_else(|| args.get("path"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            format!("{name} {pat}")
        }
        _ => format!("{name} {}", serde_json::to_string(args).expect("tool arguments are JSON")),
    }
}

fn build_diffs_for_tool(
    name: &str,
    args: &Value,
    write_before: Option<&str>,
    edit_patch: Option<&str>,
) -> Vec<FileDiff> {
    let path = extract_path_arg(args).unwrap_or_else(|| "file".to_owned());
    match name {
        "edit" => {
            if let Some(patch) = edit_patch
                && let Some(diff) = FileDiff::from_edit_patch(path.clone(), patch)
            {
                return vec![diff];
            }
            let edits = args.get("edits").and_then(Value::as_array)
                .map_or(std::slice::from_ref(args), Vec::as_slice);
            let mut diff = FileDiff { path, ..Default::default() };
            for edit in edits {
                let old_t = edit
                    .get("oldText")
                    .or_else(|| edit.get("old_text"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let new_t = edit
                    .get("newText")
                    .or_else(|| edit.get("new_text"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !old_t.is_empty() || !new_t.is_empty() {
                    if !diff.lines.is_empty() && diff.lines.last() != Some(&DiffLine::Ellipsis) {
                        diff.lines.push(DiffLine::Ellipsis);
                    }
                    diff.append_preview(old_t, new_t, false);
                }
            }
            if diff.lines.is_empty() { Vec::new() } else { vec![diff] }
        }
        "write" => {
            let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
            if content.is_empty() && write_before.is_none() {
                return Vec::new();
            }
            let mut diff = FileDiff { path, ..Default::default() };
            diff.append_preview(write_before.unwrap_or(""), content, true);
            vec![diff]
        }
        _ => Vec::new(),
    }
}

fn path_for_prompt(cwd: &Path, file: &Path) -> String {
    if let Ok(rel) = file.strip_prefix(cwd) {
        return rel.to_string_lossy().replace('\\', "/");
    }
    file.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod scroll_glide_tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn glide_approaches_target_monotonically_without_overshoot() {
        let mut glide = ScrollGlide::default();
        let t0 = std::time::Instant::now();
        glide.to(0.0, -1000.0, t0, ScrollGlide::JUMP_DURATION);
        let mut prev = 0.0_f32;
        for step_ms in (16..=640).step_by(16) {
            let (pos, moving) = glide.step(
                prev,
                -1000.0,
                0.0,
                t0 + Duration::from_millis(step_ms),
                true,
            );
            assert!(pos <= prev + 0.01, "expected monotonic decrease, got {pos} after {prev}");
            assert!(pos >= -1000.0, "expected no overshoot past target, got {pos}");
            prev = pos;
            if !moving {
                break;
            }
        }
        assert!((prev - (-1000.0)).abs() <= ScrollGlide::SETTLE_EPS);
        assert!(!glide.is_moving());
    }

    #[::core::prelude::v1::test]
    fn external_scroll_cancels_active_glide() {
        let mut glide = ScrollGlide::default();
        let t0 = std::time::Instant::now();
        glide.to(0.0, -800.0, t0, ScrollGlide::JUMP_DURATION);
        let (pos, moving) = glide.step(0.0, -800.0, 0.0, t0 + Duration::from_millis(32), true);
        assert!(moving);
        let user_pos = pos + 40.0;
        let (after, still_moving) =
            glide.step(user_pos, -800.0, 0.0, t0 + Duration::from_millis(48), true);
        assert!(!still_moving);
        assert_eq!(after, user_pos);
        assert!(!glide.is_moving());
    }

    #[::core::prelude::v1::test]
    fn scroll_glide_jump_starts_smoothly_and_settles() {
        let t0 = std::time::Instant::now();
        let mut glide = ScrollGlide::default();
        glide.to(0.0, -2000.0, t0, ScrollGlide::JUMP_DURATION);
        let (y1, moving1) = glide.step(0.0, -3000.0, 0.0, t0 + Duration::from_millis(16), true);
        assert!(moving1);
        assert!(y1 < -1.0 && y1 > -50.0, "expected gentle start, got {y1}");
        let (y_end, moving_end) = glide.step(
            y1,
            -3000.0,
            0.0,
            t0 + ScrollGlide::JUMP_DURATION,
            true,
        );
        assert!(!moving_end);
        assert_eq!(y_end, -2000.0);
    }
}
