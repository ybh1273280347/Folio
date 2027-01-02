//! Shared AI conversation, tool block, model, and typography types.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{assets::IconName, *};
use serde_json::Value;

use super::{
    confirmation::{ConfirmationContent, TagApproval},
    diff::FileDiff,
    quote::SelectionQuote,
    render::UserMessageBody,
    rpc::WorkspaceToolRequest,
};
use crate::model::AppSettings;
use crate::ui::SPACING;

pub enum AiPaneEvent {
    ReviewTurn {
        session: String,
        turn: String,
        root: PathBuf,
        focus_path: Option<String>,
    },
    UndoTurn {
        session: String,
        turn: String,
        root: PathBuf,
    },
    QuestionsChanged,
    LocateQuestion(super::Question),
    WorkspaceTool(WorkspaceToolRequest),
    UndoTags(Vec<crate::tags::agent::TagConfirmation>),
    OpenFile(PathBuf),
    OpenLink(PathBuf, Option<String>),
    BackToHub,
    ToggleMaximize,
    OpenMermaidLightbox {
        tree: Arc<usvg::Tree>,
        image: Arc<RenderImage>,
    },
    OpenTableLightbox {
        markdown: SharedString,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachedFile {
    pub display: String,
    pub path: PathBuf,
}

#[derive(Clone)]
pub(super) struct AnswerQuotePopover {
    pub(super) message: usize,
    pub(super) part: usize,
    pub(super) end: Point<Pixels>,
    pub(super) range: Option<std::ops::Range<usize>>,
    pub(super) quote: SelectionQuote,
    pub(super) position: Point<Pixels>,
    pub(super) scroll_offset: Point<Pixels>,
}

#[derive(Clone, Debug)]
pub(super) struct ModelInfo {
    pub(super) provider: String,
    pub(super) id: String,
    pub(super) name: String,
    pub(super) reasoning: bool,
}

#[derive(Clone, Debug)]
pub(super) struct ContextUsage {
    pub(super) tokens: Option<u64>,
    pub(super) context_window: u64,
    pub(super) percent: Option<u64>,
}

#[derive(Clone, Debug)]
pub(super) struct PiCommandInfo {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) source: String,
}

#[derive(Clone)]
pub(super) struct PastedImage {
    pub(super) id: u64,
    pub(super) image: Arc<gpui::Image>,
    pub(super) mime_type: String,
    pub(super) data_b64: String,
    pub(super) label: String,
}

#[derive(Clone, Debug)]
pub(super) struct ToolBlock {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) args: Value,
    args_pretty: RefCell<Option<SharedString>>,
    pub(super) summary: String,
    pub(super) output: String,
    pub(super) is_error: bool,
    pub(super) done: bool,
    pub(super) duration_ms: Option<u64>,
    pub(super) diffs: Vec<FileDiff>,
    pub(super) approval: Option<TagApproval>,
}

impl ToolBlock {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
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
    ) -> Self {
        Self {
            id,
            name,
            args,
            args_pretty: RefCell::new(None),
            summary,
            output,
            is_error,
            done,
            duration_ms,
            diffs,
            approval,
        }
    }

    pub(super) fn set_args(&mut self, args: Value) {
        self.args = args;
        *self.args_pretty.get_mut() = None;
    }

    /// Lazily pretty-print `args` once and reuse the `SharedString` across streaming frames.
    pub(super) fn args_pretty(&self) -> Option<SharedString> {
        if self.args.is_null() {
            return None;
        }
        let mut cache = self.args_pretty.borrow_mut();
        if let Some(cached) = cache.as_ref() {
            return Some(cached.clone());
        }
        let pretty: SharedString = serde_json::to_string_pretty(&self.args)
            .expect("tool arguments are JSON")
            .into();
        *cache = Some(pretty.clone());
        Some(pretty)
    }
}

#[derive(Clone, Debug)]
pub(super) enum AssistantPart {
    Thinking {
        text: String,
        duration_ms: Option<u64>,
        streaming: bool,
    },
    Text(markdown_editor::StreamingMath),
    Tool(ToolBlock),
}

#[derive(Clone)]
pub(super) enum ChatMessage {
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
        dismissed: bool,
    },
}

/// Each turn starts at the user message's immediate transcript scroll-child index.
pub(super) struct TurnAnchor {
    pub(super) item: usize,
    pub(super) preview: String,
    pub(super) assistant_preview: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) enum PendingUiKind {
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
pub(super) struct PendingExtensionUi {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) kind: PendingUiKind,
}

#[derive(Clone, Debug)]
pub(super) enum SlashAction {
    ToggleActiveContext,
    Compact,
    MountSkill(String),
}

#[derive(Clone, Debug)]
pub(super) struct SlashItem {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) subtitle: String,
    pub(super) icon: IconName,
    pub(super) action: SlashAction,
}

#[derive(Clone, Copy)]
pub(super) struct AiTypography {
    pub(super) body: Pixels,
    pub(super) sm: Pixels,
    pub(super) xs: Pixels,
}

impl AiTypography {
    pub(super) fn from_settings(settings: &AppSettings) -> Self {
        let base = settings.ai_font_size as f32;
        Self {
            body: px(base),
            sm: px((base - 1.5).max(10.5)),
            xs: px((base - 2.5).max(9.5)),
        }
    }
}

pub(super) const AI_COMPOSER_MAX_WIDTH: Pixels = px(720.);
pub(super) const AI_WELCOME_ICON_SIZE: Pixels = px(64.);
pub(super) const AI_WELCOME_ICON_TITLE_GAP: Pixels = SPACING.group_tight;
pub(super) const AI_COPY_BUTTON_SIZE: Pixels = px(20.);
pub(super) const AI_COPY_ICON_SIZE: Pixels = px(12.);
pub(super) const AI_COPY_BUTTON_RADIUS: Pixels = px(5.);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum StreamPartKey {
    Text(usize, usize),
    Thinking(usize, usize),
    ToolArgs(usize, usize),
    ToolOutput(usize, usize),
}
