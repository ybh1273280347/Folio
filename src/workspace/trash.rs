//! Bottom-anchored Trash popover with multi-project union selection,
//! file-type & search filtering, flat chronological list, and batch restore/purge.

use super::{
    UndoFileDelete, Workspace,
    dialogs::{Dialog, DialogButtons},
};
use crate::{
    files::FileKind,
    i18n::workspace as text,
    theme::Palette,
    ui::{FolioDropdownMenuExt, FolioMenuItem, MotionPresence, RADIUS, RevealAnchor, SPACING},
};
use folio_ui::DropdownSearchField;
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{
        button::{Button, ButtonVariants},
        input::{InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const DEFAULT_PROJECT_ID: &str = "__folio_default";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum TrashKindFilter {
    Markdown,
    Pdf,
    Canvas,
    Base,
    Image,
    Other,
}

impl TrashKindFilter {
    const ALL_VARIANTS: [Self; 6] = [
        Self::Markdown,
        Self::Pdf,
        Self::Canvas,
        Self::Base,
        Self::Image,
        Self::Other,
    ];

    fn matches(self, relative: &str) -> bool {
        let kind = crate::files::relevant_kind(Path::new(relative));
        match self {
            Self::Markdown => kind == Some(FileKind::Markdown),
            Self::Pdf => kind == Some(FileKind::Pdf),
            Self::Canvas => kind == Some(FileKind::Canvas),
            Self::Base => kind == Some(FileKind::Base),
            Self::Image => kind == Some(FileKind::Image),
            Self::Other => matches!(
                kind,
                Some(FileKind::Text | FileKind::Html | FileKind::Drawio) | None
            ),
        }
    }

    fn option_label(self) -> &'static str {
        match self {
            Self::Markdown => text::TRASH_TYPE_MARKDOWN.get(),
            Self::Pdf => text::TRASH_TYPE_PDF.get(),
            Self::Canvas => text::TRASH_TYPE_CANVAS.get(),
            Self::Base => text::TRASH_TYPE_BASE.get(),
            Self::Image => text::TRASH_TYPE_IMAGE.get(),
            Self::Other => text::TRASH_TYPE_OTHER.get(),
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Markdown => IconName::BookOpen,
            Self::Pdf => IconName::FileText,
            Self::Canvas => IconName::LayoutGrid,
            Self::Base => IconName::Table2,
            Self::Image => IconName::Image,
            Self::Other => IconName::File,
        }
    }
}

fn kind_chip_label(selected_kinds: &BTreeSet<TrashKindFilter>) -> String {
    match selected_kinds.len() {
        0 => text::TRASH_TYPE_FILTER.get().to_owned(),
        1 => selected_kinds
            .iter()
            .next()
            .expect("one selected kind")
            .option_label()
            .to_owned(),
        n if n == TrashKindFilter::ALL_VARIANTS.len() => text::TRASH_TYPE_ALL_OPTION.get().to_owned(),
        n => {
            let first = selected_kinds
                .iter()
                .next()
                .expect("at least one selected kind")
                .option_label();
            format!("{first} +{}", n - 1)
        }
    }
}

fn kind_chip_icon(selected_kinds: &BTreeSet<TrashKindFilter>) -> IconName {
    if selected_kinds.len() == 1 {
        selected_kinds
            .iter()
            .next()
            .expect("one selected kind")
            .icon()
    } else {
        IconName::FileText
    }
}

pub(super) struct TrashView {
    entries: Vec<crate::trash::TrashEntry>,
    open: bool,
    presence: RefCell<MotionPresence>,
    selected_projects: BTreeSet<String>,
    selected_kinds: BTreeSet<TrashKindFilter>,
    selected_entries: BTreeSet<String>,
    search_input: Entity<InputState>,
    scroll: ScrollHandle,
    next_cleanup: Instant,
    last_rendered_minute: u64,
}

impl TrashView {
    pub(super) fn record_deleted(&mut self, entry: crate::trash::TrashEntry) {
        self.entries.push(entry);
    }

    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(text::TRASH_SEARCH_PLACEHOLDER.get())
        });
        cx.subscribe(&search_input, |app, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && app.trash.open {
                cx.notify();
            }
        })
        .detach();
        Self {
            entries: Vec::new(),
            open: false,
            presence: RefCell::new(MotionPresence::default()),
            selected_projects: BTreeSet::new(),
            selected_kinds: BTreeSet::new(),
            selected_entries: BTreeSet::new(),
            search_input,
            scroll: ScrollHandle::new(),
            next_cleanup: Instant::now(),
            last_rendered_minute: current_epoch_secs() / 60,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn dismiss(&mut self) {
        self.open = false;
        self.selected_entries.clear();
    }

    pub(super) fn dismiss_step(&mut self) -> bool {
        if self.open {
            self.open = false;
            self.selected_entries.clear();
            return true;
        }
        false
    }

    fn prune_selected_entries(&mut self) {
        self.selected_entries
            .retain(|id| self.entries.iter().any(|entry| &entry.id == id));
    }
}

#[derive(Clone, Debug)]
struct ProjectMeta {
    id: String,
    name: String,
    is_current: bool,
    is_registered: bool,
}

#[derive(Clone, Debug)]
struct TrashProjectOption {
    key: String,
    name: String,
    is_current: bool,
    is_registered: bool,
    count: usize,
    latest_deleted_at: u64,
}

#[derive(Clone)]
struct TrashListItem {
    entry: crate::trash::TrashEntry,
    project_name: String,
    is_current_project: bool,
    root_exists: bool,
    file_name: String,
    dir_path: Option<String>,
}

fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn fg_alpha(hex: u32, alpha: f32) -> Rgba {
    let mut color = gpui_kit::rgb(hex);
    color.a = alpha;
    color
}

fn format_remaining_countdown(deleted_at: u64, now: u64) -> (String, bool) {
    let expires = deleted_at.saturating_add(crate::trash::RETENTION_SECS);
    let remaining = expires.saturating_sub(now);
    let urgent = remaining <= 24 * 3600;
    let days = remaining / (24 * 3600);
    let hours = (remaining % (24 * 3600)) / 3600;
    let label = if days > 0 && hours > 0 {
        format!("{days}d {hours}h")
    } else if days > 0 {
        format!("{days}d")
    } else if hours > 0 {
        format!("{hours}h")
    } else {
        "<1h".to_owned()
    };
    (label, urgent)
}

fn format_local_timestamp(timestamp: u64) -> String {
    chrono::DateTime::from_timestamp(timestamp as i64, 0)
        .map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn split_relative_path(relative: &str) -> (String, Option<String>) {
    let normalized = relative.replace('\\', "/");
    let parts: Vec<&str> = normalized
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    match parts.split_last() {
        Some((file, dirs)) if !dirs.is_empty() => ((*file).to_owned(), Some(dirs.join(" / "))),
        Some((file, _)) => ((*file).to_owned(), None),
        None => (relative.to_owned(), None),
    }
}

fn fallback_project_name(root: &Path) -> String {
    root.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| root.display().to_string())
}

fn resolve_entry_project(
    entry: &crate::trash::TrashEntry,
    active_project_id: Option<&str>,
    meta_map: &HashMap<&str, &ProjectMeta>,
) -> (String, String, bool, bool) {
    if let Some(meta) = meta_map.get(entry.project_id.as_str()).copied() {
        (
            meta.id.clone(),
            meta.name.clone(),
            meta.is_current,
            meta.is_registered,
        )
    } else if entry.project_id == DEFAULT_PROJECT_ID {
        (
            DEFAULT_PROJECT_ID.to_owned(),
            text::DEFAULT_SPACE.get().to_owned(),
            active_project_id == Some(DEFAULT_PROJECT_ID),
            true,
        )
    } else {
        (
            format!("orphan:{}:{}", entry.project_id, entry.project_root.display()),
            fallback_project_name(&entry.project_root),
            active_project_id == Some(entry.project_id.as_str()),
            false,
        )
    }
}

fn build_project_options(
    entries: &[crate::trash::TrashEntry],
    active_project_id: Option<&str>,
    metas: &[ProjectMeta],
) -> Vec<TrashProjectOption> {
    let meta_map: HashMap<&str, &ProjectMeta> = metas
        .iter()
        .map(|meta| (meta.id.as_str(), meta))
        .collect();
    let mut by_key: HashMap<String, TrashProjectOption> = HashMap::new();

    for meta in metas {
        by_key.insert(
            meta.id.clone(),
            TrashProjectOption {
                key: meta.id.clone(),
                name: meta.name.clone(),
                is_current: meta.is_current,
                is_registered: meta.is_registered,
                count: 0,
                latest_deleted_at: 0,
            },
        );
    }

    for entry in entries {
        let (key, name, is_current, is_registered) =
            resolve_entry_project(entry, active_project_id, &meta_map);
        let opt = by_key
            .entry(key.clone())
            .or_insert_with(|| TrashProjectOption {
                key,
                name,
                is_current,
                is_registered,
                count: 0,
                latest_deleted_at: 0,
            });
        opt.count += 1;
        if entry.deleted_at > opt.latest_deleted_at {
            opt.latest_deleted_at = entry.deleted_at;
        }
    }

    let mut options: Vec<TrashProjectOption> = by_key.into_values().collect();
    options.sort_by(|left, right| {
        right
            .is_current
            .cmp(&left.is_current)
            .then_with(|| (right.count > 0).cmp(&(left.count > 0)))
            .then_with(|| right.is_registered.cmp(&left.is_registered))
            .then_with(|| right.latest_deleted_at.cmp(&left.latest_deleted_at))
            .then_with(|| left.name.cmp(&right.name))
    });
    options
}

fn filter_trash_items(
    entries: &[crate::trash::TrashEntry],
    active_project_id: Option<&str>,
    metas: &[ProjectMeta],
    selected_projects: &BTreeSet<String>,
    selected_kinds: &BTreeSet<TrashKindFilter>,
    query: &str,
) -> Vec<TrashListItem> {
    if selected_projects.is_empty() {
        return Vec::new();
    }
    let meta_map: HashMap<&str, &ProjectMeta> = metas
        .iter()
        .map(|meta| (meta.id.as_str(), meta))
        .collect();
    let needle = query.trim().to_lowercase();
    let mut root_exists_cache: HashMap<&Path, bool> = HashMap::new();

    let mut items = Vec::new();
    for entry in entries {
        let (project_key, project_name, is_current_project, _) =
            resolve_entry_project(entry, active_project_id, &meta_map);
        if !selected_projects.contains(&project_key) {
            continue;
        }
        if !selected_kinds.is_empty()
            && !selected_kinds
                .iter()
                .any(|kind| kind.matches(&entry.relative))
        {
            continue;
        }
        let (file_name, dir_path) = split_relative_path(&entry.relative);
        if !needle.is_empty() {
            let normalized_rel = entry.relative.replace('\\', "/").to_lowercase();
            let file_lower = file_name.to_lowercase();
            let proj_lower = project_name.to_lowercase();
            if !file_lower.contains(&needle)
                && !normalized_rel.contains(&needle)
                && !proj_lower.contains(&needle)
            {
                continue;
            }
        }
        let root_exists = *root_exists_cache
            .entry(entry.project_root.as_path())
            .or_insert_with(|| entry.project_root.is_dir());
        items.push(TrashListItem {
            entry: entry.clone(),
            project_name,
            is_current_project,
            root_exists,
            file_name,
            dir_path,
        });
    }

    items.sort_by(|left, right| {
        right
            .entry
            .deleted_at
            .cmp(&left.entry.deleted_at)
            .then_with(|| right.entry.deleted_at_nanos.cmp(&left.entry.deleted_at_nanos))
            .then_with(|| right.entry.id.cmp(&left.entry.id))
    });
    items
}

fn project_chip_label(
    options: &[TrashProjectOption],
    selected_projects: &BTreeSet<String>,
) -> String {
    let selected_opts: Vec<&TrashProjectOption> = options
        .iter()
        .filter(|opt| selected_projects.contains(&opt.key))
        .collect();
    match selected_opts.len() {
        0 => text::TRASH_NO_PROJECTS_SELECTED.get().to_owned(),
        1 => selected_opts[0].name.clone(),
        n if !options.is_empty() && n == options.len() => text::TRASH_SCOPE_ALL.get().to_owned(),
        n => format!("{} +{}", selected_opts[0].name, n - 1),
    }
}

impl Workspace {
    pub(super) fn open_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_project_menu(cx);
        self.trash.open = true;
        self.trash.selected_kinds.clear();
        self.trash.selected_entries.clear();
        self.trash.last_rendered_minute = current_epoch_secs() / 60;
        self.trash.scroll.set_offset(point(px(0.), px(0.)));

        self.trash.selected_projects.clear();
        if let Some(project) = self.projects.directory() {
            self.trash.selected_projects.insert(project.id.clone());
        } else {
            let metas = self.project_metas();
            let options = build_project_options(&self.trash.entries, None, &metas);
            for opt in &options {
                if opt.count > 0 {
                    self.trash.selected_projects.insert(opt.key.clone());
                }
            }
            if self.trash.selected_projects.is_empty() {
                self.trash
                    .selected_projects
                    .insert(DEFAULT_PROJECT_ID.to_owned());
            }
        }

        self.trash.search_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn close_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.trash.is_open() {
            return;
        }
        let search_focused = self
            .trash
            .search_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        self.trash.dismiss();
        if search_focused {
            self.focus_active_or_workspace(window, cx);
        }
        cx.notify();
    }

    pub(super) fn dismiss_trash_overlay(&mut self, cx: &mut Context<Self>) {
        if self.trash.dismiss_step() {
            cx.notify();
        }
    }

    pub(super) fn poll_trash(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        if Instant::now() >= self.trash.next_cleanup {
            self.trash.next_cleanup = Instant::now() + Duration::from_secs(3600);
            match crate::trash::cleanup().and_then(|_| Ok(crate::trash::list()?)) {
                Ok(entries) => {
                    self.trash.entries = entries;
                    self.trash.prune_selected_entries();
                }
                Err(error) => self.report(error, cx),
            }
            changed = true;
        }
        if self.trash.open {
            let minute = current_epoch_secs() / 60;
            if minute != self.trash.last_rendered_minute {
                self.trash.last_rendered_minute = minute;
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    pub(super) fn undo_file_delete(
        &mut self,
        _: &UndoFileDelete,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.projects.directory() else {
            return;
        };
        let Some(entry) = self
            .trash
            .entries
            .iter()
            .rev()
            .find(|entry| entry.project_id == project.id)
        else {
            return;
        };
        let ids = self
            .trash
            .entries
            .iter()
            .filter(|candidate| candidate.batch == entry.batch)
            .map(|candidate| candidate.id.clone())
            .collect();
        self.restore_trash(ids, window, cx);
    }

    fn restore_trash(
        &mut self,
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_in_flight_sync();
        let mut index = 0;
        while let Some(id) = ids.get(index).cloned() {
            let Some(entry) = self
                .trash
                .entries
                .iter()
                .find(|entry| entry.id == id)
                .cloned()
            else {
                index += 1;
                continue;
            };
            if !entry.project_root.is_dir() {
                self.report(text::REPORT_TRASH_PARENT_MISSING.get(), cx);
                return;
            }
            let mut target = entry.project_root.join(&entry.relative);
            if target.exists() {
                let retry = ids[index..].to_vec();
                let Some(choice) = self.ask(
                    Dialog::TrashConflict,
                    text::DIALOG_TRASH_CONFLICT_TITLE.get().into(),
                    target.display().to_string(),
                    DialogButtons::RestoreConflict,
                    cx,
                    move |app, window, cx| app.restore_trash(retry, window, cx),
                ) else {
                    return;
                };
                match choice {
                    rfd::MessageDialogResult::Yes => {
                        if self.projects.directory().is_some_and(|project| {
                            project.id == entry.project_id
                                && project.root_path() == entry.project_root
                        }) {
                            self.delete_paths(vec![entry.relative.clone()], None, window, cx);
                            if target.exists() {
                                return;
                            }
                        } else {
                            let batch = uuid::Uuid::new_v4().to_string();
                            match crate::trash::put(
                                &entry.project_id,
                                &entry.project_root,
                                &entry.relative,
                                &batch,
                                false,
                            ) {
                                Ok(replaced) => self.trash.entries.push(replaced),
                                Err(error) => {
                                    self.report(error, cx);
                                    return;
                                }
                            }
                        }
                    }
                    rfd::MessageDialogResult::No => {
                        let original = target.clone();
                        let stem = original.file_stem().expect("file name").to_string_lossy();
                        let extension = original
                            .extension()
                            .map(|value| format!(".{}", value.to_string_lossy()))
                            .unwrap_or_default();
                        let mut number = 1;
                        while target.exists() {
                            target =
                                original.with_file_name(format!("{stem} ({number}){extension}"));
                            number += 1;
                        }
                    }
                    _ => {
                        index += 1;
                        continue;
                    }
                }
            }
            let result = std::fs::create_dir_all(target.parent().expect("file parent"))
                .map_err(Into::into)
                .and_then(|_| crate::trash::restore(&entry, &target));
            if let Err(error) = result {
                self.report(error, cx);
                return;
            }
            self.trash.entries.retain(|item| item.id != id);
            self.trash.selected_entries.remove(&id);
            if entry.was_main && target == entry.project_root.join(&entry.relative) {
                if let Err(error) = self
                    .projects
                    .restore_main_file(&entry.project_id, &entry.relative)
                {
                    self.report(error, cx);
                }
            }
            index += 1;
        }
        if let Err(error) = self.refresh_files(window, cx) {
            self.report(error, cx);
        }
        self.refresh_active_backlinks(cx);
        self.push_canvas_backlinks_to_open_panes(cx);
        self.refresh_kb_after_restore(cx);
        cx.notify();
    }

    pub(super) fn purge_trash(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let all = ids.len() > 1 || ids.len() == self.trash.entries.len();
        let retry = ids.clone();
        if self.ask(
            if all {
                Dialog::TrashClear
            } else {
                Dialog::TrashPurge
            },
            text::dialog_purge_title(ids.len()),
            text::DIALOG_PURGE_BODY.get().into(),
            DialogButtons::Confirm(text::DIALOG_PURGE_CONFIRM.get().into()),
            cx,
            move |app, _, cx| app.purge_trash(retry, cx),
        ) != Some(rfd::MessageDialogResult::Ok)
        {
            return;
        }
        self.cancel_in_flight_sync();
        for id in ids {
            if let Some(entry) = self
                .trash
                .entries
                .iter()
                .find(|entry| entry.id == id)
                .cloned()
            {
                if let Err(error) = crate::trash::purge(&entry) {
                    self.report(error, cx);
                    return;
                }
                self.trash.entries.retain(|entry| entry.id != id);
                self.trash.selected_entries.remove(&id);
            }
        }
        cx.notify();
    }

    fn project_metas(&self) -> Vec<ProjectMeta> {
        let active_id = self.projects.directory().map(|project| project.id.as_str());
        let mut metas = Vec::with_capacity(self.projects.registered().len() + 1);
        metas.push(ProjectMeta {
            id: DEFAULT_PROJECT_ID.to_owned(),
            name: text::DEFAULT_SPACE.get().to_owned(),
            is_current: active_id == Some(DEFAULT_PROJECT_ID),
            is_registered: true,
        });
        for project in self.projects.registered() {
            metas.push(ProjectMeta {
                id: project.id.clone(),
                name: project.name.clone(),
                is_current: active_id == Some(project.id.as_str()),
                is_registered: true,
            });
        }
        metas
    }

    pub(super) fn render_trash_popover(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.trash.open;
        if self.zen_mode {
            return None;
        }
        let palette = self.settings.theme.palette;
        let dark = palette.is_dark();
        let ui_font = f32::from(self.settings.interface_font_size).clamp(12., 20.);
        let row_font = (ui_font - 1.0).clamp(11.5, 12.5);
        let meta_font = (row_font - 1.5).max(10.5);
        let chip_font = (ui_font - 2.0).clamp(10.5, 11.5);

        let active_id = self.projects.directory().map(|project| project.id.as_str());
        let metas = self.project_metas();
        let project_options = build_project_options(&self.trash.entries, active_id, &metas);
        let query = self.trash.search_input.read(cx).value().to_string();
        let query_active = !query.trim().is_empty();
        let empty_kinds = BTreeSet::new();
        let items = filter_trash_items(
            &self.trash.entries,
            active_id,
            &metas,
            &self.trash.selected_projects,
            &self.trash.selected_kinds,
            &query,
        );
        let all_in_selected_projects = filter_trash_items(
            &self.trash.entries,
            active_id,
            &metas,
            &self.trash.selected_projects,
            &empty_kinds,
            "",
        );

        let visible_ids: Vec<String> = items.iter().map(|item| item.entry.id.clone()).collect();
        let visible_restorable_ids: Vec<String> = items
            .iter()
            .filter(|item| item.root_exists)
            .map(|item| item.entry.id.clone())
            .collect();
        let selected_visible_ids: Vec<String> = items
            .iter()
            .filter(|item| self.trash.selected_entries.contains(&item.entry.id))
            .map(|item| item.entry.id.clone())
            .collect();
        let selected_visible_restorable_ids: Vec<String> = items
            .iter()
            .filter(|item| item.root_exists && self.trash.selected_entries.contains(&item.entry.id))
            .map(|item| item.entry.id.clone())
            .collect();
        let visible_count = items.len();
        let selected_count = selected_visible_ids.len();
        let total_trash_count = self.trash.entries.len();
        let show_project_in_subtitle = self.trash.selected_projects.len() > 1
            || items.iter().any(|item| !item.is_current_project);

        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);
        let on_accent = gpui_kit::rgb(palette.on_accent);
        let danger = gpui_kit::rgb(palette.danger);
        let danger_hover_bg = if dark { 0x3b1d22 } else { 0xfff1f0 };
        let chip_active_bg = palette.accent_alpha(if dark { 0.18 } else { 0.10 });
        let chip_idle_bg = fg_alpha(palette.text, if dark { 0.06 } else { 0.045 });
        let divider_color = gpui_kit::rgb(palette.divider);

        let viewport = window.viewport_size();
        let viewport_w = f32::from(viewport.width);
        let viewport_h = f32::from(viewport.height);
        let popover_w = 368.0_f32.min((viewport_w - 20.0).max(280.0));
        let popover_h = (viewport_h - crate::ui::TITLEBAR_HEIGHT - 32.0).clamp(280.0, 480.0);
        let (left, bottom) = if let Some(more_bounds) = self.tree.more_menu_bounds() {
            let preferred_left = f32::from(more_bounds.right()) + 12.0;
            let left = preferred_left.clamp(8.0, (viewport_w - popover_w - 8.0).max(8.0));
            let bottom = (viewport_h - f32::from(more_bounds.bottom()) - 4.0).clamp(8.0, 48.0);
            (left, bottom)
        } else if let Some(bounds) = self.tree.trash_bounds() {
            let preferred_left = f32::from(bounds.right()) + 40.0;
            let left = preferred_left.clamp(8.0, (viewport_w - popover_w - 8.0).max(8.0));
            let bottom = (viewport_h - f32::from(bounds.bottom()) - 4.0).clamp(8.0, 48.0);
            (left, bottom)
        } else {
            (10.0, 12.0)
        };

        let projects_customized = match active_id {
            Some(id) => {
                self.trash.selected_projects.len() != 1
                    || !self.trash.selected_projects.contains(id)
            }
            None => !self.trash.selected_projects.is_empty(),
        };
        let project_chip_text =
            project_chip_label(&project_options, &self.trash.selected_projects);
        let proj_menu_app = cx.entity();
        let proj_menu_options = project_options.clone();
        let proj_active_key = active_id.map(str::to_owned);
        let project_chip = Button::new("trash-filter-projects")
            .ghost()
            .compact()
            .h(px(24.))
            .max_w(px(136.))
            .px(px(6.))
            .rounded(RADIUS.chip)
            .bg(if projects_customized {
                chip_active_bg
            } else {
                chip_idle_bg
            })
            .text_color(if projects_customized {
                accent
            } else {
                text_color
            })
            .text_size(px(chip_font))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .min_w_0()
                    .child(
                        crate::ui::icon(IconName::Folder)
                            .size(px(11.5))
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(project_chip_text),
                    )
                    .child(
                        crate::ui::icon(IconName::ChevronDown)
                            .size(px(10.))
                            .flex_shrink_0()
                            .opacity(0.75),
                    ),
            )
            .folio_dropdown_menu(move |mut menu, _, cx| {
                let selected_snapshot = proj_menu_app.read(cx).trash.selected_projects.clone();
                let all_keys: Vec<String> =
                    proj_menu_options.iter().map(|opt| opt.key.clone()).collect();
                let all_selected = !proj_menu_options.is_empty()
                    && proj_menu_options
                        .iter()
                        .all(|opt| selected_snapshot.contains(&opt.key));
                menu = menu.min_w(px(204.)).compact();
                let select_all_app = proj_menu_app.clone();
                menu = menu.item(
                    FolioMenuItem::new(text::TRASH_SELECT_ALL.get())
                        .icon(IconName::Folder)
                        .on_click(move |_, _, cx| {
                            select_all_app.update(cx, |app, cx| {
                                if all_selected {
                                    app.trash.selected_projects.clear();
                                } else {
                                    for key in &all_keys {
                                        app.trash.selected_projects.insert(key.clone());
                                    }
                                }
                                cx.notify();
                            });
                        }),
                );
                if let Some(active_key) = proj_active_key.clone() {
                    let only_app = proj_menu_app.clone();
                    menu = menu.item(
                        FolioMenuItem::new(text::TRASH_ONLY_CURRENT.get())
                            .icon(IconName::RotateCcw)
                            .on_click(move |_, _, cx| {
                                only_app.update(cx, |app, cx| {
                                    app.trash.selected_projects.clear();
                                    app.trash.selected_projects.insert(active_key.clone());
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu = menu.separator();
                for opt in &proj_menu_options {
                    let toggle_app = proj_menu_app.clone();
                    let key = opt.key.clone();
                    let checked = selected_snapshot.contains(&opt.key);
                    let mut label = opt.name.clone();
                    if opt.is_current {
                        label.push_str(&format!(" ({})", text::TRASH_CURRENT_BADGE.get()));
                    } else if !opt.is_registered {
                        label.push_str(&format!(" ({})", text::TRASH_PROJECT_REMOVED.get()));
                    }
                    menu = menu.item(
                        FolioMenuItem::new(label)
                            .icon(IconName::Folder)
                            .shortcut(opt.count.to_string())
                            .checked(checked)
                            .keep_open(true)
                            .on_click(move |_, _, cx| {
                                toggle_app.update(cx, |app, cx| {
                                    if !app.trash.selected_projects.remove(&key) {
                                        app.trash.selected_projects.insert(key.clone());
                                    }
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });

        let kind_chip_active = !self.trash.selected_kinds.is_empty();
        let kind_label = kind_chip_label(&self.trash.selected_kinds);
        let kind_icon = kind_chip_icon(&self.trash.selected_kinds);
        let kind_menu_app = cx.entity();
        let kind_total_count = all_in_selected_projects.len();
        let kind_counts: Vec<(TrashKindFilter, usize)> = TrashKindFilter::ALL_VARIANTS
            .into_iter()
            .map(|kind| {
                let count = all_in_selected_projects
                    .iter()
                    .filter(|item| kind.matches(&item.entry.relative))
                    .count();
                (kind, count)
            })
            .collect();
        let kind_chip = Button::new("trash-filter-kind")
            .ghost()
            .compact()
            .h(px(24.))
            .max_w(px(120.))
            .px(px(6.))
            .rounded(RADIUS.chip)
            .flex_shrink_0()
            .bg(if kind_chip_active {
                chip_active_bg
            } else {
                chip_idle_bg
            })
            .text_color(if kind_chip_active { accent } else { text_color })
            .text_size(px(chip_font))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .min_w_0()
                    .child(
                        crate::ui::icon(kind_icon)
                            .size(px(11.5))
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(kind_label),
                    )
                    .child(
                        crate::ui::icon(IconName::ChevronDown)
                            .size(px(10.))
                            .flex_shrink_0()
                            .opacity(0.75),
                    ),
            )
            .folio_dropdown_menu(move |mut menu, _, cx| {
                let selected_snapshot = kind_menu_app.read(cx).trash.selected_kinds.clone();
                let reset_app = kind_menu_app.clone();
                menu = menu
                    .min_w(px(156.))
                    .compact()
                    .item(
                        FolioMenuItem::new(text::TRASH_TYPE_ALL_OPTION.get())
                            .icon(IconName::FileText)
                            .shortcut(kind_total_count.to_string())
                            .on_click(move |_, _, cx| {
                                reset_app.update(cx, |app, cx| {
                                    app.trash.selected_kinds.clear();
                                    cx.notify();
                                });
                            }),
                    )
                    .separator();
                for &(kind, count) in &kind_counts {
                    let app = kind_menu_app.clone();
                    let checked = selected_snapshot.contains(&kind);
                    menu = menu.item(
                        FolioMenuItem::new(kind.option_label())
                            .icon(kind.icon())
                            .shortcut(count.to_string())
                            .checked(checked)
                            .keep_open(true)
                            .on_click(move |_, _, cx| {
                                app.update(cx, |app, cx| {
                                    if !app.trash.selected_kinds.remove(&kind) {
                                        app.trash.selected_kinds.insert(kind);
                                    }
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });

        let acting_on_selection = selected_count > 0;
        let batch_restore_ids = if acting_on_selection {
            selected_visible_restorable_ids
        } else {
            visible_restorable_ids
        };
        let batch_purge_ids = if acting_on_selection {
            selected_visible_ids
        } else {
            visible_ids
        };
        let restore_all_disabled = batch_restore_ids.is_empty();
        let purge_all_disabled = batch_purge_ids.is_empty();
        let restore_all_count = batch_restore_ids.len();
        let purge_all_count = batch_purge_ids.len();
        let restore_all_label = if acting_on_selection {
            text::TRASH_RESTORE_CHECKED.get()
        } else {
            text::TRASH_RESTORE_ALL.get()
        };
        let purge_all_label = if acting_on_selection {
            text::TRASH_PURGE_CHECKED.get()
        } else {
            text::TRASH_PURGE_ALL.get()
        };
        let restore_all_tip = if restore_all_count > 0 {
            format!("{restore_all_label} ({restore_all_count})")
        } else {
            restore_all_label.to_owned()
        };
        let purge_all_tip = if purge_all_count > 0 {
            format!("{purge_all_label} ({purge_all_count})")
        } else {
            purge_all_label.to_owned()
        };
        let restore_all_ids = batch_restore_ids;
        let purge_all_ids = batch_purge_ids;

        let restore_all_btn = div()
            .id("trash-restore-visible")
            .size(px(26.))
            .rounded(RADIUS.chip)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .text_color(if restore_all_disabled {
                fg_alpha(palette.muted, 0.42)
            } else {
                muted
            })
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(restore_all_tip.clone())
                    .build(window, cx)
            })
            .when(!restore_all_disabled, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(hover_bg).text_color(text_color))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |app, _, window, cx| {
                        cx.stop_propagation();
                        app.restore_trash(restore_all_ids.clone(), window, cx);
                    }))
            })
            .child(crate::ui::icon(IconName::RotateCcw).size(px(14.)));

        let purge_all_btn = div()
            .id("trash-purge-visible")
            .size(px(26.))
            .rounded(RADIUS.chip)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .text_color(if purge_all_disabled {
                fg_alpha(palette.muted, 0.42)
            } else {
                danger
            })
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(purge_all_tip.clone()).build(window, cx)
            })
            .when(!purge_all_disabled, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(gpui_kit::rgb(danger_hover_bg)).text_color(danger))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cx.stop_propagation();
                        app.purge_trash(purge_all_ids.clone(), cx);
                    }))
            })
            .child(crate::ui::icon(IconName::Trash).size(px(14.)));

        let now = current_epoch_secs();
        let list_body: AnyElement = if items.is_empty() {
            self.render_trash_popover_empty_state(
                palette,
                row_font,
                meta_font,
                active_id,
                total_trash_count,
                query_active,
                kind_chip_active,
                &project_options,
                cx,
            )
        } else {
            let rows = items.into_iter().map(|item| {
                self.render_trash_popover_row(
                    palette,
                    dark,
                    row_font,
                    meta_font,
                    now,
                    show_project_in_subtitle,
                    item,
                    cx,
                )
            });
            div()
                .w_full()
                .px(px(6.))
                .py(px(4.))
                .pr(px(12.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(rows)
                .into_any_element()
        };

        let scroll_list = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("trash-popover-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.trash.scroll)
                    .child(list_body),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(crate::ui::scrollbar_vertical_popover(&self.trash.scroll)),
            );

        let footer_right = if acting_on_selection {
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .child(
                    div()
                        .text_color(accent)
                        .font_medium()
                        .child(format!("{selected_count}/{visible_count}")),
                )
                .child(
                    div()
                        .id("trash-clear-checked")
                        .size(px(16.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_color(muted)
                        .hover(move |s| s.bg(hover_bg).text_color(text_color))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|app, _, _, cx| {
                            cx.stop_propagation();
                            app.trash.selected_entries.clear();
                            cx.notify();
                        }))
                        .child(crate::ui::icon(IconName::Close).size(px(10.))),
                )
                .into_any_element()
        } else {
            div()
                .flex_shrink_0()
                .child(text::trash_item_count(visible_count))
                .into_any_element()
        };

        let footer_bar = div()
            .flex_shrink_0()
            .h(px(30.))
            .px(SPACING.inset)
            .border_t_1()
            .border_color(divider_color)
            .bg(fg_alpha(palette.text, if dark { 0.03 } else { 0.02 }))
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.inline)
            .text_size(px(meta_font))
            .text_color(muted)
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(text::TRASH_RETENTION_NOTICE.get()),
            )
            .child(footer_right);

        let card = crate::ui::popover_card("trash-popover")
            .relative()
            .w(px(popover_w))
            .h(px(popover_h))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .px(SPACING.inset)
                    .pt(SPACING.inset_compact)
                    .pb(SPACING.inline)
                    .child(
                        DropdownSearchField::new(&self.trash.search_input)
                            .text_size(px(row_font)),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(SPACING.inset)
                    .pb(SPACING.inline)
                    .border_b_1()
                    .border_color(divider_color)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .child(project_chip)
                            .child(kind_chip),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(restore_all_btn)
                            .child(purge_all_btn),
                    ),
            )
            .child(scroll_list)
            .child(footer_bar);

        let _ = (accent, on_accent);
        crate::ui::popover_panel(
            "trash-popover-panel",
            open,
            &self.trash.presence,
            div()
                .absolute()
                .bottom(px(bottom))
                .left(px(left))
                .font_family(crate::ui::sans_font(&self.settings.interface_font))
                .child(card),
            RevealAnchor::BottomLeft,
            px(crate::ui::TITLEBAR_HEIGHT),
            cx.listener(|app, _, window, cx| {
                cx.stop_propagation();
                app.close_trash(window, cx);
            }),
            cx.reduce_motion(),
            window,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_trash_popover_empty_state(
        &self,
        palette: Palette,
        row_font: f32,
        meta_font: f32,
        active_id: Option<&str>,
        total_trash_count: usize,
        query_active: bool,
        kind_filter_active: bool,
        project_options: &[TrashProjectOption],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = gpui_kit::rgb(palette.muted);
        let text_color = gpui_kit::rgb(palette.text);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);
        let on_accent = gpui_kit::rgb(palette.on_accent);

        let (icon, message, hint, action): (
            IconName,
            String,
            Option<String>,
            Option<AnyElement>,
        ) = if self.trash.selected_projects.is_empty() {
            let active_key = active_id.map(str::to_owned);
            let all_keys: Vec<String> = project_options
                .iter()
                .filter(|opt| opt.count > 0)
                .map(|opt| opt.key.clone())
                .collect();
            let label = if active_key.is_some() {
                text::TRASH_SELECT_CURRENT.get()
            } else {
                text::TRASH_VIEW_ALL_PROJECTS.get()
            };
            (
                IconName::Folder,
                text::TRASH_SELECT_PROJECT_HINT.get().to_owned(),
                None,
                Some(
                    div()
                        .id("trash-empty-select-project")
                        .h(px(28.))
                        .px(SPACING.inset)
                        .rounded(RADIUS.control)
                        .bg(accent)
                        .text_color(on_accent)
                        .text_size(px(meta_font))
                        .font_medium()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(key) = &active_key {
                                app.trash.selected_projects.insert(key.clone());
                            } else {
                                for key in &all_keys {
                                    app.trash.selected_projects.insert(key.clone());
                                }
                            }
                            cx.notify();
                        }))
                        .child(label)
                        .into_any_element(),
                ),
            )
        } else if query_active || kind_filter_active {
            (
                IconName::Search,
                text::TRASH_NO_MATCHES.get().to_owned(),
                None,
                Some(
                    div()
                        .id("trash-empty-clear-filter")
                        .h(px(28.))
                        .px(SPACING.inset)
                        .rounded(RADIUS.control)
                        .bg(palette.paper_surface())
                        .border_1()
                        .border_color(palette.paper_border())
                        .text_color(text_color)
                        .text_size(px(meta_font))
                        .font_medium()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.trash.selected_kinds.clear();
                            app.trash
                                .search_input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                            cx.notify();
                        }))
                        .child(text::TRASH_CLEAR_FILTER.get())
                        .into_any_element(),
                ),
            )
        } else if total_trash_count > 0 {
            let all_keys: Vec<String> = project_options
                .iter()
                .filter(|opt| opt.count > 0)
                .map(|opt| opt.key.clone())
                .collect();
            (
                IconName::Trash,
                text::TRASH_EMPTY_PROJECT.get().to_owned(),
                Some(text::trash_other_projects_hint(total_trash_count)),
                Some(
                    div()
                        .id("trash-empty-view-all")
                        .h(px(28.))
                        .px(SPACING.inset)
                        .rounded(RADIUS.control)
                        .bg(accent)
                        .text_color(on_accent)
                        .text_size(px(meta_font))
                        .font_medium()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            for key in &all_keys {
                                app.trash.selected_projects.insert(key.clone());
                            }
                            cx.notify();
                        }))
                        .child(text::TRASH_VIEW_ALL_PROJECTS.get())
                        .into_any_element(),
                ),
            )
        } else {
            (
                IconName::Trash,
                text::TRASH_EMPTY.get().to_owned(),
                None,
                None,
            )
        };

        div()
            .w_full()
            .h_full()
            .px(SPACING.group)
            .py(SPACING.section)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(SPACING.inline)
            .child(
                div()
                    .size(px(36.))
                    .rounded_full()
                    .bg(fg_alpha(palette.text, 0.05))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(muted)
                    .child(crate::ui::icon(icon).size(px(17.))),
            )
            .child(
                div()
                    .text_size(px(row_font))
                    .font_medium()
                    .text_color(text_color)
                    .child(message),
            )
            .when_some(hint, |box_div, hint| {
                box_div.child(
                    div()
                        .text_size(px(meta_font))
                        .text_color(muted)
                        .child(hint),
                )
            })
            .when_some(action, |box_div, btn| {
                box_div.child(div().pt(SPACING.inline_tight).child(btn))
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_trash_popover_row(
        &self,
        palette: Palette,
        dark: bool,
        row_font: f32,
        meta_font: f32,
        now: u64,
        show_project_in_subtitle: bool,
        item: TrashListItem,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let entry = item.entry;
        let is_checked = self.trash.selected_entries.contains(&entry.id);
        let (countdown, urgent) = format_remaining_countdown(entry.deleted_at, now);
        let deleted_str = format_local_timestamp(entry.deleted_at);
        let expires_str =
            format_local_timestamp(entry.deleted_at.saturating_add(crate::trash::RETENTION_SECS));
        let time_tooltip = text::trash_time_tooltip(&deleted_str, &expires_str);

        let toggle_id = entry.id.clone();
        let restore_id = entry.id.clone();
        let purge_id = entry.id.clone();
        let is_asset = crate::files::is_asset(Path::new(&entry.relative));
        let file_icon = crate::ui::file_icon(&entry.relative, is_asset, entry.was_main);

        let hover_bg = gpui_kit::rgb(palette.hover);
        let selected_bg = palette.accent_alpha(if dark { 0.14 } else { 0.08 });
        let accent = gpui_kit::rgb(palette.accent);
        let on_accent = gpui_kit::rgb(palette.on_accent);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let danger = gpui_kit::rgb(palette.danger);
        let danger_hover_bg = if dark { 0x3b1d22 } else { 0xfff1f0 };
        let warn_fg = gpui_kit::rgb(if dark { 0xe7bd7c } else { 0xb45309 });
        let root_exists = item.root_exists;

        let mut subtitle_parts: Vec<String> = Vec::new();
        if show_project_in_subtitle {
            subtitle_parts.push(item.project_name);
        }
        if let Some(dir) = item.dir_path {
            subtitle_parts.push(dir);
        }
        let subtitle_prefix = subtitle_parts.join(" · ");

        let restore_btn = div()
            .id(SharedString::from(format!("trash-pop-restore-{}", entry.id)))
            .size(px(26.))
            .rounded(RADIUS.chip)
            .flex()
            .items_center()
            .justify_center()
            .text_color(if root_exists {
                muted
            } else {
                fg_alpha(palette.muted, 0.4)
            })
            .when(root_exists, |btn| {
                btn.cursor_pointer()
                    .hover(move |s| s.bg(fg_alpha(palette.text, 0.08)).text_color(text_color))
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(text::TRASH_RESTORE.get())
                            .build(window, cx)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |app, _, window, cx| {
                        cx.stop_propagation();
                        app.restore_trash(vec![restore_id.clone()], window, cx);
                    }))
            })
            .when(!root_exists, |btn| {
                btn.tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(text::TRASH_DIR_MISSING.get())
                        .build(window, cx)
                })
            })
            .child(crate::ui::icon(IconName::RotateCcw).size(px(13.)));

        let purge_btn = div()
            .id(SharedString::from(format!("trash-pop-purge-{}", entry.id)))
            .size(px(26.))
            .rounded(RADIUS.chip)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(muted)
            .hover(move |s| s.bg(gpui_kit::rgb(danger_hover_bg)).text_color(danger))
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(text::TRASH_PURGE.get())
                    .build(window, cx)
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.purge_trash(vec![purge_id.clone()], cx);
            }))
            .child(crate::ui::icon(IconName::Trash).size(px(13.)));

        let row_group = SharedString::from(format!("trash-pop-row-grp-{}", entry.id));
        let row_checkbox = div()
            .size(px(14.))
            .rounded(px(4.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .when(is_checked, |cb| {
                cb.bg(accent)
                    .border_1()
                    .border_color(accent)
                    .text_color(on_accent)
                    .child(crate::ui::icon(IconName::Check).size(px(9.5)))
            })
            .when(!is_checked, |cb| {
                let grp = row_group.clone();
                cb.bg(palette.paper_surface())
                    .border_1()
                    .border_color(fg_alpha(palette.muted, 0.45))
                    .opacity(0.55)
                    .group_hover(grp, |s| s.opacity(1.0).border_color(accent))
            });

        div()
            .id(SharedString::from(format!("trash-pop-row-{}", entry.id)))
            .group(row_group.clone())
            .w_full()
            .min_h(px(40.))
            .px(SPACING.inline)
            .py(px(4.))
            .rounded(RADIUS.chip)
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.inline)
            .cursor_pointer()
            .when(is_checked, |row| row.bg(selected_bg))
            .hover(move |s| s.bg(if is_checked { selected_bg } else { hover_bg }))
            .on_click(cx.listener(move |app, _, _, cx| {
                if !app.trash.selected_entries.remove(&toggle_id) {
                    app.trash.selected_entries.insert(toggle_id.clone());
                }
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(row_checkbox)
                    .child(div().flex_shrink_0().child(file_icon))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .min_w_0()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .whitespace_nowrap()
                                            .text_size(px(row_font))
                                            .text_color(text_color)
                                            .child(item.file_name),
                                    )
                                    .when(entry.was_main, |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(5.))
                                                .py(px(1.))
                                                .rounded(RADIUS.chip)
                                                .bg(palette.accent_alpha(0.12))
                                                .text_size(px(10.))
                                                .text_color(gpui_kit::rgb(palette.accent))
                                                .child(text::TRASH_MAIN_FILE_BADGE.get()),
                                        )
                                    })
                                    .when(!root_exists, |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(5.))
                                                .py(px(1.))
                                                .rounded(RADIUS.chip)
                                                .bg(fg_alpha(palette.danger, 0.12))
                                                .text_size(px(10.))
                                                .text_color(danger)
                                                .child(text::TRASH_DIR_MISSING.get()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .min_w_0()
                                    .text_size(px(meta_font))
                                    .text_color(muted)
                                    .when(!subtitle_prefix.is_empty(), |sub| {
                                        sub.child(
                                            div()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .whitespace_nowrap()
                                                .child(subtitle_prefix),
                                        )
                                        .child(div().flex_shrink_0().child("·"))
                                    })
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "trash-pop-time-{}",
                                                entry.id
                                            )))
                                            .flex_shrink_0()
                                            .when(urgent, |el| el.text_color(warn_fg).font_medium())
                                            .tooltip(move |window, cx| {
                                                gpui_kit::component::tooltip::Tooltip::new(
                                                    time_tooltip.clone(),
                                                )
                                                .build(window, cx)
                                            })
                                            .child(countdown),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .opacity(0.0)
                    .group_hover(row_group, |s| s.opacity(1.0))
                    .child(restore_btn)
                    .child(purge_btn),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ProjectMeta, TrashKindFilter, build_project_options, filter_trash_items,
        format_remaining_countdown, kind_chip_label, project_chip_label, split_relative_path,
    };
    use std::{collections::BTreeSet, path::PathBuf};

    fn sample_entry(
        id: &str,
        project_id: &str,
        root: &str,
        relative: &str,
        deleted_at: u64,
    ) -> crate::trash::TrashEntry {
        crate::trash::TrashEntry {
            id: id.to_owned(),
            batch: "b1".to_owned(),
            project_id: project_id.to_owned(),
            project_root: PathBuf::from(root),
            relative: relative.to_owned(),
            deleted_at,
            deleted_at_nanos: 0,
            was_main: false,
            file_id: None,
        }
    }

    #[test]
    fn countdown_formats_and_marks_urgency() {
        let now = 1_700_000_000;
        let seven_days = crate::trash::RETENTION_SECS;

        assert_eq!(
            format_remaining_countdown(now - 3600, now),
            ("6d 23h".to_owned(), false)
        );
        assert_eq!(
            format_remaining_countdown(now - (seven_days - 3 * 24 * 3600), now),
            ("3d".to_owned(), false)
        );
        assert_eq!(
            format_remaining_countdown(now - (seven_days - 24 * 3600), now),
            ("1d".to_owned(), true)
        );
        assert_eq!(
            format_remaining_countdown(now - (seven_days - 14 * 3600), now),
            ("14h".to_owned(), true)
        );
        assert_eq!(
            format_remaining_countdown(now - (seven_days - 1800), now),
            ("<1h".to_owned(), true)
        );
        assert_eq!(
            format_remaining_countdown(now - seven_days - 500, now),
            ("<1h".to_owned(), true)
        );
    }

    #[test]
    fn split_relative_path_handles_nested_and_root_paths() {
        assert_eq!(
            split_relative_path("Notes/1/Untitled.md"),
            ("Untitled.md".to_owned(), Some("Notes / 1".to_owned()))
        );
        assert_eq!(
            split_relative_path(r"images\Untitled\paste.png"),
            ("paste.png".to_owned(), Some("images / Untitled".to_owned()))
        );
        assert_eq!(
            split_relative_path("main.tex"),
            ("main.tex".to_owned(), None)
        );
    }

    #[test]
    fn project_union_flattens_chronologically_and_filters_by_kind_and_query() {
        let entries = vec![
            sample_entry("1", "p2", "/tmp/p2", "chapters/ch1.pdf", 100),
            sample_entry("2", "p1", "/tmp/p1", "Notes/1/a.md", 200),
            sample_entry("3", "p1", "/tmp/p1", "Notes/1/b.md", 300),
            sample_entry("4", "orphan", "/tmp/orphan-proj", "lost.tex", 500),
            sample_entry("5", "p2", "/tmp/p2", "diagram.canvas", 400),
        ];
        let metas = vec![
            ProjectMeta {
                id: "p1".to_owned(),
                name: "Data Structures".to_owned(),
                is_current: true,
                is_registered: true,
            },
            ProjectMeta {
                id: "p2".to_owned(),
                name: "Calculus".to_owned(),
                is_current: false,
                is_registered: true,
            },
        ];

        let options = build_project_options(&entries, Some("p1"), &metas);
        assert_eq!(
            options.iter().map(|o| (o.name.as_str(), o.count)).collect::<Vec<_>>(),
            vec![("Data Structures", 2), ("Calculus", 2), ("orphan-proj", 1)]
        );
        assert!(!options[2].is_registered);

        // Single current project, all kinds (empty kind set)
        let mut selected = BTreeSet::from(["p1".to_owned()]);
        let empty_kinds = BTreeSet::new();
        let current_only = filter_trash_items(
            &entries,
            Some("p1"),
            &metas,
            &selected,
            &empty_kinds,
            "",
        );
        assert_eq!(
            current_only.iter().map(|i| i.entry.id.as_str()).collect::<Vec<_>>(),
            vec!["3", "2"]
        );
        assert_eq!(project_chip_label(&options, &selected), "Data Structures");

        // Union of p1 + p2 -> flat reverse chronological order
        selected.insert("p2".to_owned());
        let union = filter_trash_items(
            &entries,
            Some("p1"),
            &metas,
            &selected,
            &empty_kinds,
            "",
        );
        assert_eq!(
            union.iter().map(|i| i.entry.id.as_str()).collect::<Vec<_>>(),
            vec!["5", "3", "2", "1"]
        );
        assert_eq!(project_chip_label(&options, &selected), "Data Structures +1");

        // Multi-select kind filter on union (Pdf U Canvas)
        let kinds_pdf_canvas = BTreeSet::from([TrashKindFilter::Pdf, TrashKindFilter::Canvas]);
        let pdf_and_canvas = filter_trash_items(
            &entries,
            Some("p1"),
            &metas,
            &selected,
            &kinds_pdf_canvas,
            "",
        );
        assert_eq!(
            pdf_and_canvas.iter().map(|i| i.entry.id.as_str()).collect::<Vec<_>>(),
            vec!["5", "1"]
        );
        assert_eq!(kind_chip_label(&kinds_pdf_canvas), "PDF +1");

        // Include orphan + single kind + query
        selected.insert(options[2].key.clone());
        let kinds_other = BTreeSet::from([TrashKindFilter::Other]);
        let tex_only = filter_trash_items(
            &entries,
            Some("p1"),
            &metas,
            &selected,
            &kinds_other,
            "lost",
        );
        assert_eq!(
            tex_only.iter().map(|i| i.entry.id.as_str()).collect::<Vec<_>>(),
            vec!["4"]
        );
    }
}
