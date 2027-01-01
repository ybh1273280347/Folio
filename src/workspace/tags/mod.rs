//! Tag panel state, mode enums, and shared control helper.

mod actions;
mod view;

use super::{Workspace, EditTags, button, dialogs::{Dialog, DialogButtons}};
use crate::{files, theme::color as rgb};
use gpui_kit::{
    assets::IconName, base::StyledExt,
    component::input::{InputEvent, InputState}, prelude::FluentBuilder, *,
};
use std::{io, path::{Path, PathBuf}};
use crate::tags::{self, Change, Snapshot, Store};
use crate::ui::{
    FolioContextMenuExt, FolioDropdownMenuExt, FolioMenu, FolioMenuItem, FolioTooltipExt, RADIUS,
    SPACING, TAG_COLORS as COLORS, with_folio_tooltip,
};
use std::collections::HashMap;

pub(super) struct TagPanel {
    snapshot: Snapshot,
    filter: Vec<String>,
    revision: u64,
    input: Entity<InputState>,
    rename_input: Entity<InputState>,
    open: bool,
    mode: Mode,
    editor_open: bool,
    editor_presence: crate::ui::MotionPresence,
    creating: bool,
    renaming: Option<String>,
    coloring: Option<String>,
    create_color: u8,
    edit_index: usize,
    scan: Option<Task<()>>,
}

#[derive(Default)]
enum Mode {
    #[default]
    Browse,
    Edit {
        paths: Vec<String>,
        origin: EditOrigin,
    },
    Recover(String),
}

enum EditOrigin {
    FileTree,
    Folder(String),
    Markdown(Option<FocusHandle>),
}

enum EditCandidate {
    CreateAndAdd(String),
    Tag {
        id: String,
        name: String,
        color: u8,
        count: usize,
        total: usize,
    },
}

impl TagPanel {
    pub(super) fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn is_filtered(&self) -> bool {
        !self.filter.is_empty()
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn matches(&self, path: &str) -> bool {
        self.snapshot.has_all(path, &self.filter)
    }

    pub(super) fn sidebar_open(&self) -> bool {
        self.open && matches!(self.mode, Mode::Browse | Mode::Recover(_))
    }

    pub(super) fn is_editing(&self) -> bool {
        self.open && self.editor_open && matches!(self.mode, Mode::Edit { .. })
    }

    pub(super) fn editor_visible(&self) -> bool {
        matches!(self.mode, Mode::Edit { .. })
            && self.editor_presence.should_render(self.editor_open)
    }

    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::common::SEARCH_ELLIPSIS.get()));
        let rename_input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&input, window, |app, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => app.submit_tag_input(window, cx),
                InputEvent::Change => app.tags.edit_index = 0,
                _ => {}
            }
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&rename_input, window, |app, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                app.commit_tag_rename(window, cx);
            }
            cx.notify();
        })
        .detach();
        Self {
            snapshot: Snapshot::default(),
            filter: Vec::new(),
            revision: 0,
            input,
            rename_input,
            open: false,
            mode: Mode::Browse,
            editor_open: false,
            editor_presence: crate::ui::MotionPresence::default(),
            creating: false,
            renaming: None,
            coloring: None,
            create_color: 0,
            edit_index: 0,
            scan: None,
        }
    }

    pub(super) fn refresh_locale(&self, window: &mut Window, cx: &mut App) {
        let placeholder = match &self.mode {
            Mode::Edit { .. } => crate::i18n::tags::EDIT_TAG_PLACEHOLDER.get(),
            Mode::Browse => crate::i18n::tags::NEW_TAG_PLACEHOLDER.get(),
            Mode::Recover(_) => crate::i18n::common::SEARCH_ELLIPSIS.get(),
        };
        self.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
        });
    }

    pub(super) fn reset(&mut self) {
        self.scan = None;
        self.snapshot = Snapshot::default();
        self.filter.clear();
        self.revision += 1;
        self.open = false;
        self.mode = Mode::Browse;
        self.editor_open = false;
        self.creating = false;
        self.renaming = None;
        self.coloring = None;
        self.create_color = 0;
        self.edit_index = 0;
    }
}

fn tag_control(id: impl Into<ElementId>, icon: IconName, title: &'static str) -> Stateful<Div> {
    crate::ui::control(id, icon)
        .size(px(23.))
        .folio_tooltip("tags-bar", title)
}
