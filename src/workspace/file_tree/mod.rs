//! File tree state, selection tracking, and directory listing synchronization.

#[cfg(windows)]
mod open_with;
mod import_modals;
mod operations;
mod render;

use import_modals::ImportModalState;

use super::Workspace;
use crate::{
    files::{self, ProjectFile},
    ui::{FoldClip, SharedSelectionIndicator},
};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) const PROJECT_ROW_HEIGHT: f32 = 28.;
const FOLDER_LANDING: Duration = Duration::from_millis(220);

struct TreeSelectionDrag {
    start: Point<Pixels>,
    current: Point<Pixels>,
    original: BTreeSet<String>,
    moved: bool,
}

struct TreeDropHover {
    row: String,
    directory: String,
    started: Instant,
}

impl TreeSelectionDrag {
    fn bounds(&self) -> Bounds<Pixels> {
        Bounds::from_corners(
            point(self.start.x.min(self.current.x), self.start.y.min(self.current.y)),
            point(self.start.x.max(self.current.x), self.start.y.max(self.current.y)),
        )
    }
}

#[derive(Clone)]
enum NameAction {
    CreateFolder,
    RenameFile(String),
    RenameFolder(String),
    RenameProject(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SidebarSpaceKind {
    Project,
    DefaultSpace,
    LooseFiles,
}

enum SidebarTarget {
    Space(SidebarSpaceKind),
    File(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TreeClipboardMode {
    Copy,
    Cut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TreeClipboardEntry {
    File(String),
    Folder(String),
}

impl TreeClipboardEntry {
    pub(super) fn path(&self) -> &str {
        match self {
            Self::File(path) | Self::Folder(path) => path,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TreeClipboard {
    pub(super) project_id: String,
    pub(super) mode: TreeClipboardMode,
    pub(super) entries: Vec<TreeClipboardEntry>,
    pub(super) os_fingerprint: Option<u64>,
}

pub(super) struct CachedTreeEntry {
    pub(super) path: String,
    pub(super) folder: bool,
    pub(super) file_index: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SortedTreeCacheKey {
    pub(super) is_directory: bool,
    pub(super) project_id: Option<String>,
    pub(super) listing_revision: u64,
    pub(super) loose_files: Option<BTreeSet<String>>,
    pub(super) tag_revision: u64,
    pub(super) query: String,
}

pub(super) struct SortedTreeCache {
    pub(super) key: SortedTreeCacheKey,
    pub(super) entries: Rc<Vec<CachedTreeEntry>>,
}

/// The file listing comes from disk. Search, selection, drag and trash visibility
/// are view state, while collapsed folders are captured in the workspace session.
pub(super) struct FileTree {
    files: Vec<ProjectFile>,
    folders: Vec<String>,
    pub(super) listing_revision: u64,
    sorted_cache: Option<SortedTreeCache>,
    searching: bool,
    search_input: Entity<InputState>,
    collapsed_folders: BTreeSet<String>,
    tag_collapsed_folders: BTreeSet<String>,
    folder_folds: BTreeMap<String, FoldClip>,
    dragged_folder: Rc<RefCell<Option<String>>>,
    drop_hover: Rc<RefCell<Option<TreeDropHover>>>,
    folder_landing: Option<(String, Instant)>,
    focused_folder: Option<String>,
    focused_file: Option<String>,
    selected_files: BTreeSet<String>,
    clipboard: Option<TreeClipboard>,
    pending_selection: Option<Rc<SidebarTarget>>,
    space_selection: SharedSelectionIndicator<SidebarSpaceKind>,
    folder_selection: SharedSelectionIndicator<String>,
    file_selection: SharedSelectionIndicator<String>,
    tree_row_bounds: Arc<Mutex<BTreeMap<String, (bool, Bounds<Pixels>)>>>,
    tree_drag: Option<TreeSelectionDrag>,
    trash_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    more_menu_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    dragging_tree_item: Arc<AtomicBool>,
    dragging_tree_files: Arc<AtomicBool>,
    dragging_files_can_split: Arc<AtomicBool>,
    work_area_drop_bounds: Arc<Mutex<crate::terminal::WorkAreaDropBounds>>,
    file_tree_focus: FocusHandle,
    file_scroll: ScrollHandle,
    name_action: Option<NameAction>,
    name_dialog_active: bool,
    name_dialog_presence: crate::ui::MotionPresence,
    name_input: Entity<InputState>,
    import_modal: ImportModalState,
}

impl FileTree {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let name_input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&name_input, window, |app, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) && app.tree.name_dialog_active {
                if let Err(error) = app.apply_name(window, cx) {
                    app.report(error, cx);
                }
            }
        }).detach();
        let search_input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&search_input, |app, _, _: &InputEvent, cx| {
            if app.tags.is_filtered() {
                app.prune_tag_selection(cx);
            }
            cx.notify();
        }).detach();
        let import_modal = ImportModalState::new(window, cx);
        Self {
            files: Vec::new(),
            folders: Vec::new(),
            listing_revision: 0,
            sorted_cache: None,
            searching: false,
            search_input,
            collapsed_folders: BTreeSet::new(),
            tag_collapsed_folders: BTreeSet::new(),
            folder_folds: BTreeMap::new(),
            dragged_folder: Rc::default(),
            drop_hover: Rc::default(),
            folder_landing: None,
            focused_folder: None,
            focused_file: None,
            selected_files: BTreeSet::new(),
            clipboard: None,
            pending_selection: None,
            space_selection: SharedSelectionIndicator::default(),
            folder_selection: SharedSelectionIndicator::default(),
            file_selection: SharedSelectionIndicator::default(),
            tree_row_bounds: Arc::new(Mutex::new(BTreeMap::new())),
            tree_drag: None,
            trash_bounds: Arc::new(Mutex::new(None)),
            more_menu_bounds: Arc::new(Mutex::new(None)),
            dragging_tree_item: Arc::new(AtomicBool::new(false)),
            dragging_tree_files: Arc::new(AtomicBool::new(false)),
            dragging_files_can_split: Arc::new(AtomicBool::new(false)),
            work_area_drop_bounds: Arc::new(Mutex::new(Default::default())),
            file_tree_focus: cx.focus_handle(),
            file_scroll: ScrollHandle::new(),
            name_action: None,
            name_dialog_active: false,
            name_dialog_presence: crate::ui::MotionPresence::default(),
            name_input,
            import_modal,
        }
    }

    pub(super) fn files(&self) -> &[ProjectFile] {
        &self.files
    }

    pub(super) fn folders(&self) -> &[String] {
        &self.folders
    }

    pub(super) fn selected_files(&self) -> &BTreeSet<String> {
        &self.selected_files
    }

    pub(super) fn focused_folder(&self) -> Option<&str> {
        self.focused_folder.as_deref()
    }

    pub(super) fn collapsed_folders(&self) -> &BTreeSet<String> {
        &self.collapsed_folders
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        self.file_tree_focus.focus(window, cx);
    }

    pub(super) fn scroll_to_tags(&self) {
        self.file_scroll.set_offset(point(px(0.), px(0.)));
    }

    pub(super) fn is_peek_locked(&self, window: &Window, cx: &App) -> bool {
        self.name_dialog_active
            || self.import_modal.is_open()
            || self.tree_drag.is_some()
            || (self.searching && self.search_input.read(cx).focus_handle(cx).is_focused(window))
            || (cx.has_active_drag() && self.dragging_tree_item.load(Ordering::Relaxed))
    }

    pub(super) fn trash_bounds(&self) -> Option<Bounds<Pixels>> {
        *self.trash_bounds.lock().expect("trash bounds")
    }

    pub(super) fn more_menu_bounds(&self) -> Option<Bounds<Pixels>> {
        *self.more_menu_bounds.lock().expect("more menu bounds")
    }

    pub(super) fn name_dialog_open(&self) -> bool {
        self.name_dialog_active
    }

    pub(super) fn import_modal_open(&self) -> bool {
        self.import_modal.is_open()
    }

    pub(super) fn dismiss_overlays(&mut self) {
        self.name_dialog_active = false;
        self.import_modal.dismiss();
        self.searching = false;
        if self
            .clipboard
            .as_ref()
            .is_some_and(|clip| clip.mode == TreeClipboardMode::Cut)
        {
            self.clipboard = None;
        }
    }

    pub(super) fn is_cut_folder(&self, project_id: &str, folder: &str) -> bool {
        let Some(clip) = self
            .clipboard
            .as_ref()
            .filter(|clip| clip.mode == TreeClipboardMode::Cut && clip.project_id == project_id)
        else {
            return false;
        };
        clip.entries.iter().any(|entry| match entry {
            TreeClipboardEntry::Folder(cut_folder) => {
                folder == cut_folder
                    || folder
                        .strip_prefix(cut_folder.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            }
            TreeClipboardEntry::File(_) => false,
        })
    }

    pub(super) fn is_cut_file(&self, project_id: &str, file: &str) -> bool {
        let Some(clip) = self
            .clipboard
            .as_ref()
            .filter(|clip| clip.mode == TreeClipboardMode::Cut && clip.project_id == project_id)
        else {
            return false;
        };
        clip.entries.iter().any(|entry| match entry {
            TreeClipboardEntry::File(cut_file) => cut_file == file,
            TreeClipboardEntry::Folder(cut_folder) => file
                .strip_prefix(cut_folder.as_str())
                .is_some_and(|rest| rest.starts_with('/')),
        })
    }

    pub(super) fn prune_clipboard_path(&mut self, path: &str) {
        if let Some(clip) = &mut self.clipboard {
            clip.entries.retain(|entry| entry.path() != path);
            if clip.entries.is_empty() {
                self.clipboard = None;
            }
        }
    }

    pub(super) fn prune_clipboard_folder(&mut self, folder: &str) {
        if let Some(clip) = &mut self.clipboard {
            clip.entries.retain(|entry| {
                let path = entry.path();
                path != folder
                    && !path
                        .strip_prefix(folder)
                        .is_some_and(|rest| rest.starts_with('/'))
            });
            if clip.entries.is_empty() {
                self.clipboard = None;
            }
        }
    }

    pub(super) fn sync_drag_state(&self, has_active_drag: bool) {
        // GPUI also ends cancelled drags without calling any drop handler.
        if !has_active_drag && self.dragging_tree_item.swap(false, Ordering::Relaxed) {
            self.dragging_tree_files.store(false, Ordering::Relaxed);
            self.dragging_files_can_split.store(false, Ordering::Relaxed);
            self.dragged_folder.borrow_mut().take();
            self.clear_work_area_drop_bounds();
        }
    }

    pub(super) fn is_dragging_files(&self, has_active_drag: bool) -> bool {
        has_active_drag && self.dragging_tree_files.load(Ordering::Relaxed)
    }

    pub(super) fn dragged_files_can_split(&self) -> bool {
        self.dragging_files_can_split.load(Ordering::Relaxed)
    }

    pub(super) fn work_area_drop_bounds(&self) -> Arc<Mutex<crate::terminal::WorkAreaDropBounds>> {
        self.work_area_drop_bounds.clone()
    }

    pub(super) fn clear_work_area_drop_bounds(&self) {
        *self.work_area_drop_bounds.lock().expect("work area drop bounds") = Default::default();
    }

    pub(super) fn clear_trash_bounds(&self) {
        *self.trash_bounds.lock().expect("trash bounds") = None;
        *self.more_menu_bounds.lock().expect("more menu bounds") = None;
    }

    pub(super) fn replace_listing(&mut self, files: Vec<ProjectFile>, folders: Vec<String>) {
        self.files = files;
        self.folders = folders;
        self.listing_revision += 1;
        if self.focused_folder.as_ref().is_some_and(|folder| !self.folders.contains(folder)) {
            self.focused_folder = None;
        }
    }

    pub(super) fn take_listing(&mut self) -> (Vec<ProjectFile>, Vec<String>) {
        self.listing_revision += 1;
        (std::mem::take(&mut self.files), std::mem::take(&mut self.folders))
    }

    pub(super) fn forget_recycled_file(&mut self, path: &str) {
        self.files.retain(|file| file.path != path);
        self.listing_revision += 1;
        self.selected_files.remove(path);
        if self.focused_file.as_deref() == Some(path) {
            self.focused_file = None;
        }
        self.prune_clipboard_path(path);
    }

    pub(super) fn reload_watched_listing(&mut self, root: &Path) -> io::Result<()> {
        let (files, folders) = files::list_project(root)?;
        self.replace_listing(files, folders);
        Ok(())
    }

    pub(super) fn insert_file(&mut self, file: ProjectFile) {
        insert_project_file(&mut self.files, &mut self.folders, file);
        self.listing_revision += 1;
    }

    pub(super) fn insert_folder(&mut self, rel_folder: &str) {
        if insert_folder_with_ancestors(&mut self.folders, rel_folder) {
            self.listing_revision += 1;
        }
    }

    pub(super) fn apply_file_rename(&mut self, old: &str, new: &str, new_kind: files::FileKind) {
        apply_project_file_rename(&mut self.files, &mut self.folders, old, new, new_kind);
        self.listing_revision += 1;
    }

    pub(super) fn apply_file_moves(&mut self, moves: &[(String, String)]) {
        if moves.is_empty() {
            return;
        }
        for (old, new) in moves {
            let kind = files::FileKind::for_open_path(Path::new(new));
            apply_project_file_rename(&mut self.files, &mut self.folders, old, new, kind);
        }
        self.listing_revision += 1;
    }

    pub(super) fn apply_folder_relocate(&mut self, old: &str, renamed: &str) {
        apply_project_folder_relocate(&mut self.files, &mut self.folders, old, renamed);
        self.listing_revision += 1;
        if self.focused_folder.as_ref().is_some_and(|folder| !self.folders.contains(folder)) {
            self.focused_folder = None;
        }
    }

    pub(super) fn reset_selection(&mut self) {
        self.pending_selection = None;
        self.focused_folder = None;
        self.selected_files.clear();
    }

    pub(super) fn cancel_pending_selection(&mut self, cx: &mut Context<Workspace>) {
        if self.pending_selection.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn clear_directory(&mut self) {
        self.files.clear();
        self.folders.clear();
        self.listing_revision += 1;
        self.sorted_cache = None;
        self.collapsed_folders.clear();
        self.tag_collapsed_folders.clear();
        self.folder_folds.clear();
        self.folder_landing = None;
        self.clipboard = None;
        self.reset_selection();
    }

    pub(super) fn restore_collapsed_folders(&mut self, saved: Option<BTreeSet<String>>) {
        self.collapsed_folders = saved.unwrap_or_else(|| self.folders.iter().cloned().collect());
        self.tag_collapsed_folders.clear();
        self.folder_folds.clear();
        self.folder_landing = None;
    }

    pub(super) fn collapse_all_folders(&mut self, tag_filtered: bool) -> bool {
        let target = if tag_filtered {
            &mut self.tag_collapsed_folders
        } else {
            &mut self.collapsed_folders
        };
        let mut changed = !self.folder_folds.is_empty();
        for folder in &self.folders {
            changed |= target.insert(folder.clone());
        }
        self.folder_folds.clear();
        changed
    }

    pub(super) fn relocate_file(&mut self, old: &str, new: &str) {
        if self.focused_file.as_deref() == Some(old) {
            self.focused_file = Some(new.to_owned());
        }
        if self.selected_files.remove(old) {
            self.selected_files.insert(new.to_owned());
        }
        if let Some(clip) = &mut self.clipboard {
            for entry in &mut clip.entries {
                if let TreeClipboardEntry::File(path) = entry
                    && path == old
                {
                    *path = new.to_owned();
                }
            }
        }
    }
}

fn cmp_ci_path(a: &str, b: &str) -> std::cmp::Ordering {
    let mut a_chars = a.chars().flat_map(char::to_lowercase);
    let mut b_chars = b.chars().flat_map(char::to_lowercase);
    loop {
        match (a_chars.next(), b_chars.next()) {
            (Some(ac), Some(bc)) => match ac.cmp(&bc) {
                std::cmp::Ordering::Equal => continue,
                ord => return ord,
            },
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (None, None) => return a.cmp(b),
        }
    }
}

fn insert_folder_with_ancestors(folders: &mut Vec<String>, rel_folder: &str) -> bool {
    let clean = rel_folder.trim().trim_matches(['/', '\\']).replace('\\', "/");
    if clean.is_empty() {
        return false;
    }
    let parts: Vec<&str> = clean.split('/').filter(|p| !p.is_empty()).collect();
    if parts
        .iter()
        .any(|part| files::EXCLUDED_DIRECTORIES.contains(part))
    {
        return false;
    }
    let mut changed = false;
    let mut prefix = String::new();
    for part in parts {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        if let Err(idx) = folders.binary_search_by(|existing| cmp_ci_path(existing, &prefix)) {
            folders.insert(idx, prefix.clone());
            changed = true;
        }
    }
    changed
}

fn insert_project_file(files_list: &mut Vec<ProjectFile>, folders: &mut Vec<String>, file: ProjectFile) {
    if let Some((parent, _)) = file.path.rsplit_once('/') {
        insert_folder_with_ancestors(folders, parent);
    }
    match files_list.binary_search_by(|existing| cmp_ci_path(&existing.path, &file.path)) {
        Ok(idx) => files_list[idx] = file,
        Err(idx) => files_list.insert(idx, file),
    }
}

fn apply_project_file_rename(
    files_list: &mut Vec<ProjectFile>,
    folders: &mut Vec<String>,
    old: &str,
    new: &str,
    new_kind: files::FileKind,
) {
    if let Ok(idx) = files_list.binary_search_by(|existing| cmp_ci_path(&existing.path, old)) {
        files_list.remove(idx);
    } else {
        files_list.retain(|existing| existing.path != old);
    }
    insert_project_file(
        files_list,
        folders,
        ProjectFile {
            path: new.to_owned(),
            kind: new_kind,
        },
    );
}

fn apply_project_folder_relocate(
    files_list: &mut Vec<ProjectFile>,
    folders: &mut Vec<String>,
    old: &str,
    renamed: &str,
) {
    for folder in folders.iter_mut() {
        if let Some(mapped) =
            files::remap_project_path_by(folder, std::iter::once((old, renamed)), true, str::eq)
        {
            *folder = mapped;
        }
    }
    insert_folder_with_ancestors(folders, renamed);
    folders.sort_by(|a, b| cmp_ci_path(a, b));
    folders.dedup();

    for file in files_list.iter_mut() {
        if let Some(mapped) =
            files::remap_project_path_by(&file.path, std::iter::once((old, renamed)), true, str::eq)
        {
            file.path = mapped;
        }
    }
    files_list.sort_by(|a, b| cmp_ci_path(&a.path, &b.path));
    files_list.dedup_by(|a, b| a.path == b.path);
}

#[cfg(test)]
mod incremental_tree_tests {
    use super::*;
    use crate::files::FileKind;

    #[::core::prelude::v1::test]
    fn incremental_mutations_preserve_sorted_order_and_folder_ancestors() {
        let mut files = vec![
            ProjectFile { path: "alpha.md".into(), kind: FileKind::Markdown },
            ProjectFile { path: "notes/b.md".into(), kind: FileKind::Markdown },
            ProjectFile { path: "notes/sub/c.md".into(), kind: FileKind::Markdown },
        ];
        let mut folders = vec!["notes".into(), "notes/sub".into()];

        // Insert file in new nested folder inserts ancestors in sorted order.
        insert_project_file(
            &mut files,
            &mut folders,
            ProjectFile { path: "Drafts/2026/idea.md".into(), kind: FileKind::Markdown },
        );
        assert_eq!(folders, vec!["Drafts", "Drafts/2026", "notes", "notes/sub"]);
        assert_eq!(
            files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            vec!["alpha.md", "Drafts/2026/idea.md", "notes/b.md", "notes/sub/c.md"]
        );

        // Rename file moves it to exact sorted position and updates FileKind.
        apply_project_file_rename(&mut files, &mut folders, "alpha.md", "notes/alpha.tex", FileKind::Text);
        assert_eq!(
            files.iter().map(|f| (f.path.as_str(), f.kind)).collect::<Vec<_>>(),
            vec![
                ("Drafts/2026/idea.md", FileKind::Markdown),
                ("notes/alpha.tex", FileKind::Text),
                ("notes/b.md", FileKind::Markdown),
                ("notes/sub/c.md", FileKind::Markdown),
            ]
        );

        // Relocate folder updates folder, child folders, and all descendant files.
        apply_project_folder_relocate(&mut files, &mut folders, "notes", "Archive/notes");
        assert_eq!(
            folders,
            vec!["Archive", "Archive/notes", "Archive/notes/sub", "Drafts", "Drafts/2026"]
        );
        assert_eq!(
            files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            vec![
                "Archive/notes/alpha.tex",
                "Archive/notes/b.md",
                "Archive/notes/sub/c.md",
                "Drafts/2026/idea.md",
            ]
        );
    }
}
