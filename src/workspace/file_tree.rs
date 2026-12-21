//! File tree actions, selection and rendering.

use super::{
    MUTED, Workspace, FindFile, CopyFilePath, PasteToFileTree,
    DeleteFileTreeItem, button,
    dialogs::{Dialog, DialogButtons},
};
use crate::{
    files::{self, ProjectFile},
    theme::color as rgb,
    ui::{
        FolioContextMenuExt, FolioDropdownMenuExt, FolioMenuItem, RADIUS, SharedSelectionIndicator,
        SPACING,
    },
};
use gpui_kit::{
    assets::IconName, base::StyledExt,
    component::{Sizable, button::{Button, ButtonVariants}, input::{InputEvent, InputState}},
    prelude::FluentBuilder, *,
};
use std::{collections::{BTreeMap, BTreeSet}, io, path::{Path, PathBuf}, sync::Arc, time::{Duration, Instant}};
use std::{cell::RefCell, rc::Rc};
use std::collections::HashMap;
use std::sync::{Mutex, atomic::{AtomicBool, Ordering}};

use crate::ui::FoldClip;

const PROJECT_ROW_HEIGHT: f32 = 28.;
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

/// The file listing comes from disk. Search, selection, drag and trash visibility
/// are view state, while collapsed folders are captured in the workspace session.
pub(super) struct FileTree {
    files: Vec<ProjectFile>,
    folders: Vec<String>,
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
        Self {
            files: Vec::new(),
            folders: Vec::new(),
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

    pub(super) fn dismiss_overlays(&mut self) {
        self.name_dialog_active = false;
        self.searching = false;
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
    }

    pub(super) fn reload_files(&mut self, root: &Path) -> io::Result<()> {
        self.files = files::list_files(root)?;
        Ok(())
    }

    pub(super) fn reload_watched_listing(&mut self, root: &Path) -> io::Result<()> {
        (self.files, self.folders) = files::list_project(root)?;
        if self.focused_folder.as_ref().is_some_and(|folder| !self.folders.contains(folder)) {
            self.focused_folder = None;
        }
        Ok(())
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
        self.collapsed_folders.clear();
        self.tag_collapsed_folders.clear();
        self.folder_folds.clear();
        self.folder_landing = None;
        self.reset_selection();
    }

    pub(super) fn restore_collapsed_folders(&mut self, saved: Option<BTreeSet<String>>) {
        self.collapsed_folders = saved.unwrap_or_else(|| self.folders.iter().cloned().collect());
        self.tag_collapsed_folders.clear();
        self.folder_folds.clear();
        self.folder_landing = None;
    }

    pub(super) fn relocate_file(&mut self, old: &str, new: &str) {
        if self.focused_file.as_deref() == Some(old) {
            self.focused_file = Some(new.to_owned());
        }
        if self.selected_files.remove(old) {
            self.selected_files.insert(new.to_owned());
        }
    }
}

#[derive(Clone, Copy)]
struct CreatablePreset {
    ext: &'static str,
    sample_path: &'static str,
    menu_label: &'static str,
    folder_label: crate::i18n::BiText,
}

const CREATABLE_PRESETS: &[CreatablePreset] = &[
    CreatablePreset {
        ext: "md",
        sample_path: "untitled.md",
        menu_label: ".md",
        folder_label: crate::i18n::workspace::MENU_NEW_MARKDOWN,
    },
    CreatablePreset {
        ext: "canvas",
        sample_path: "untitled.canvas",
        menu_label: ".canvas",
        folder_label: crate::i18n::workspace::MENU_NEW_CANVAS,
    },
    CreatablePreset {
        ext: "base",
        sample_path: "untitled.base",
        menu_label: ".base",
        folder_label: crate::i18n::workspace::MENU_NEW_BASE,
    },
    CreatablePreset {
        ext: "tex",
        sample_path: "untitled.tex",
        menu_label: ".tex",
        folder_label: crate::i18n::workspace::MENU_NEW_TEX,
    },
    CreatablePreset {
        ext: "drawio",
        sample_path: "untitled.drawio",
        menu_label: ".drawio",
        folder_label: crate::i18n::workspace::MENU_NEW_DRAWIO,
    },
    CreatablePreset {
        ext: "bib",
        sample_path: "untitled.bib",
        menu_label: ".bib",
        folder_label: crate::i18n::workspace::MENU_NEW_BIB,
    },
    CreatablePreset {
        ext: "txt",
        sample_path: "untitled.txt",
        menu_label: ".txt",
        folder_label: crate::i18n::workspace::MENU_NEW_TXT,
    },
];

fn new_file_menu_item(label: &'static str, icon: impl Fn() -> AnyElement + 'static) -> FolioMenuItem {
    FolioMenuItem::new(label).custom_icon(move |_, _| icon())
}

fn copy_file_contents_item(app: Entity<Workspace>, path: PathBuf) -> FolioMenuItem {
    use crate::i18n::workspace::{MENU_COPY_FILE_CONTENTS, REPORT_COPIED_FILE_CONTENTS};

    FolioMenuItem::new(MENU_COPY_FILE_CONTENTS.get())
        .icon(IconName::FileText)
        .on_click(move |_, _, cx| {
            app.update(cx, |app, cx| {
                // The file tree copies saved source even when the editor has a draft.
                match files::read_document_at(&path) {
                    Ok(document) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(document.text));
                        app.report(REPORT_COPIED_FILE_CONTENTS.get(), cx);
                    }
                    Err(error) => app.report(error, cx),
                }
            });
        })
}

impl Workspace {
    pub(super) fn apply_tree_filter(&mut self, cx: &App) {
        self.tree.tree_drag = None;
        self.tree.focused_folder = None;
        self.tree.tag_collapsed_folders.clear();
        self.tree.folder_folds.clear();
        self.prune_tag_selection(cx);
    }

    pub(super) fn prune_tag_selection(&mut self, cx: &App) {
        if self.tree.selected_files.is_empty() {
            return;
        }
        let query = if self.tree.searching {
            self.tree.search_input.read(cx).value().to_lowercase()
        } else {
            String::new()
        };
        let filtered = self.tags.is_filtered() || !query.is_empty();
        let available: BTreeSet<_> = self.tree.files.iter().map(|file| file.path.as_str()).collect();
        self.tree.selected_files.retain(|path| {
            available.contains(path.as_str())
                && self.tags.matches(path)
                && path.to_lowercase().contains(&query)
                && (filtered
                    || !self.tree.collapsed_folders.iter().any(|folder| {
                        path.strip_prefix(folder)
                            .is_some_and(|suffix| suffix.starts_with('/'))
                    }))
        });
    }

    pub(super) fn render_name_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.tree.name_dialog_active;
        if self.tree.name_action.is_none() {
            return None;
        }
        if !self.tree.name_dialog_presence.should_render(open) {
            self.tree.name_action = None;
            return None;
        }
        if cx.reduce_motion() {
            self.tree.name_dialog_presence.snap(open);
        }
        let sample = crate::ui::sample_presence(
            &mut self.tree.name_dialog_presence,
            open,
            crate::ui::motion::MODAL,
            window,
        );
        if !open && !sample.active && sample.raw <= 0.0 {
            self.tree.name_action = None;
            return None;
        }
        let action = self.tree.name_action.as_ref()?;
        let title = match action {
            NameAction::CreateFolder => crate::i18n::workspace::MODAL_CREATE_FOLDER.get(),
            NameAction::RenameFile(_) => crate::i18n::workspace::MODAL_RENAME_FILE.get(),
            NameAction::RenameFolder(_) => crate::i18n::workspace::MODAL_RENAME_FOLDER.get(),
            NameAction::RenameProject(_) => crate::i18n::workspace::MODAL_RENAME_PROJECT.get(),
        };
        let palette = crate::theme::palette();
        let card = div()
            .w(px(420.))
            // Dialog radius 20 with 12px padding keeps inner controls at 8 (20 - 12 = 8).
            .p(SPACING.inset)
            .rounded(RADIUS.dialog)
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.modal_shadow())
            .bg(palette.elevated_surface())
            .flex()
            .flex_col()
            .gap(SPACING.group_tight)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().font_semibold().text_color(gpui_kit::rgb(palette.text)).child(title))
                    .child(
                        crate::ui::control("close-name-dialog", IconName::Close).when(open, |control| {
                            control.on_click(cx.listener(|app, _, _, cx| {
                                app.tree.name_dialog_active = false;
                                cx.notify();
                            }))
                        }),
                    ),
            )
            .child(crate::ui::TextField::new(&self.tree.name_input))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(SPACING.stack)
                    .child(
                        crate::ui::button_secondary("cancel-name", crate::i18n::common::CANCEL.get())
                            .when(open, |button| {
                                button.on_click(cx.listener(|app, _, _, cx| {
                                    app.tree.name_dialog_active = false;
                                    cx.notify();
                                }))
                            }),
                    )
                    .child(
                        crate::ui::button_primary("apply-name", crate::i18n::common::CONFIRM.get()).on_click(
                            cx.listener(|app, _, window, cx| {
                                if let Err(error) = app.apply_name(window, cx) {
                                    app.report(error, cx);
                                }
                            }),
                        ),
                    ),
            );
        Some(
            crate::ui::modal_presence_shell("name-dialog-backdrop", card, open, sample)
                .into_any_element(),
        )
    }

    pub(super) fn start_rename_project(
        &mut self,
        id: String,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_name(NameAction::RenameProject(id), name, window, cx);
    }

    fn start_name(
        &mut self,
        action: NameAction,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tree.name_action = Some(action);
        self.tree.name_dialog_active = true;
        self.tree.name_input.update(cx, |input, cx| {
            input.set_value(value.to_owned(), window, cx);
        });
        // Let the menu and its pointer event finish before the dialog takes focus.
        let input = self.tree.name_input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |input, cx| input.focus(window, cx));
        });
        cx.notify();
    }

    pub(super) fn move_project_files(&mut self, relatives: &[String], folder: &str, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        if relatives.is_empty() {
            return Ok(());
        }
        let project = self.projects.directory().ok_or_else(|| io::Error::other(crate::i18n::workspace::ERR_SELECT_SOURCE_PROJECT.get()))?;
        if self.build.is_busy() {
            return Err(io::Error::other(crate::i18n::workspace::ERR_WAIT_BUILD_MOVE_FILE.get()));
        }
        let root = project.root_path();
        let folder = folder.trim().trim_matches(['/', '\\']).replace('\\', "/");
        if !folder.is_empty() {
            match files::create_folder(&root, &folder) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        self.move_project_document_files(&root, relatives.iter().map(String::as_str), &folder, window, cx)
    }

    fn move_tree_files(&mut self, dragged: &crate::terminal::DraggedPaths, folder: &str, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        let project = self.projects.directory().ok_or_else(|| io::Error::other(crate::i18n::workspace::ERR_SELECT_SOURCE_PROJECT.get()))?;
        if dragged.1.as_deref() != Some(project.id.as_str()) {
            return Err(io::Error::other(crate::i18n::workspace::ERR_MOVE_SAME_PROJECT_FILE_ONLY.get()));
        }
        if self.build.is_busy() {
            return Err(io::Error::other(crate::i18n::workspace::ERR_WAIT_BUILD_MOVE_FILE.get()));
        }
        let root = project.root_path();
        let relatives = dragged.0.iter().map(|source| {
            source.strip_prefix(&root)
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .map_err(|_| io::Error::other(crate::i18n::workspace::ERR_SOURCE_NOT_IN_PROJECT.get()))
        }).collect::<io::Result<Vec<_>>>()?;
        self.move_project_document_files(&root, relatives.iter().map(String::as_str), folder, window, cx)
    }

    fn move_tree_folder(&mut self, dragged: &crate::terminal::DraggedFolder, folder: &str, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        let project = self.projects.directory().ok_or_else(|| io::Error::other(crate::i18n::workspace::ERR_SELECT_SOURCE_PROJECT.get()))?;
        if dragged.1 != project.id {
            return Err(io::Error::other(crate::i18n::workspace::ERR_MOVE_SAME_PROJECT_FOLDER_ONLY.get()));
        }
        if self.build.is_busy() {
            return Err(io::Error::other(crate::i18n::workspace::ERR_WAIT_BUILD_MOVE_FOLDER.get()));
        }
        let root = project.root_path();
        let renamed = files::move_folder_into(&root, &dragged.0, folder)?;
        if renamed == dragged.0 {
            return Ok(());
        }
        self.relocate_folder_state(&dragged.0, &renamed, window, cx);
        self.tree.focused_folder = Some(renamed.clone());
        self.expand_ancestors(&renamed);
        // Folder-local .folio stores move with the directory.
        (self.tree.files, self.tree.folders) = files::list_project(&root)?;
        let relocated = [(dragged.0.clone(), renamed.clone())];
        self.relocate_document_references(&relocated, true, window, cx);
        self.projects.save()?;
        self.remember_session()?;
        if !cx.reduce_motion() {
            self.tree.folder_landing = Some((renamed, Instant::now()));
        }
        self.tree.file_tree_focus.focus(window, cx);
        cx.notify();
        Ok(())
    }

    /// Copy native file drops and clipboard files through the same project destination rules.
    fn import_external_files(
        &mut self,
        paths: &[PathBuf],
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let Some(project) = self.projects.directory() else {
            return Ok(());
        };
        let root = project.root_path();
        let destination = files::project_path(&root, if folder.is_empty() { "." } else { folder })?;
        let mut names = BTreeSet::new();
        let mut copies = Vec::with_capacity(paths.len());
        // Check the whole selection before copying so a name conflict rejects the batch.
        for source in paths {
            if !source.is_absolute() || !source.metadata()?.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    crate::i18n::workspace::ERR_IMPORT_FILES_ONLY.get(),
                ));
            }
            if !files::is_relevant(source) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    crate::i18n::workspace::err_unsupported_file_type(source),
                ));
            }
            let name = source.file_name().expect("absolute file has a name");
            let target = destination.join(name);
            let exists = match target.symlink_metadata() {
                Ok(_) => true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => return Err(error),
            };
            if exists || !names.insert(name.to_string_lossy().to_lowercase()) {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    crate::i18n::workspace::ERR_NAME_ALREADY_EXISTS.get(),
                ));
            }
            copies.push((source, target));
        }

        let mut count = 0;
        let mut visible = BTreeSet::new();
        let copied = copies.into_iter().try_for_each(|(source, target)| -> io::Result<()> {
            // Publish only a complete file, even if another process creates the target meanwhile.
            let mut staged = tempfile::NamedTempFile::new_in(&destination)?;
            io::copy(&mut std::fs::File::open(source)?, staged.as_file_mut())?;
            staged.persist_noclobber(&target).map_err(|error| error.error)?;
            count += 1;
            let relative = Path::new(folder).join(target.file_name().expect("import target has name"));
            let relative = relative.to_string_lossy().replace('\\', "/");
            self.expand_ancestors(&relative);
            visible.insert(relative);
            Ok(())
        });
        if count == 0 {
            return copied;
        }
        // Earlier files are already published if a later copy fails. Show them in the tree.
        self.trash.dismiss();
        let refreshed = self.refresh_files(window, cx);
        self.tree.focused_file = visible.first().cloned();
        self.tree.focused_folder = None;
        self.tree.selected_files = visible;
        self.tree.file_tree_focus.focus(window, cx);
        cx.notify();
        copied?;
        refreshed?;
        self.report(crate::i18n::workspace::report_imported_files(count), cx);
        Ok(())
    }

    /// A row's drop destination is the folder it represents or the parent of its file.
    fn tree_drop_target(
        &self,
        row: Stateful<Div>,
        path: &str,
        is_file: bool,
        palette: crate::theme::Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        use crate::terminal::{DraggedFolder, DraggedPaths};
        use gpui_kit::ExternalPaths;

        let destination = if is_file {
            path.rsplit_once('/').map_or("", |(parent, _)| parent)
        } else {
            path
        };
        let drop_files = destination.to_owned();
        let drop_folder = drop_files.clone();
        let import_folder = drop_files.clone();
        let folder_hover = drop_files.clone();
        let scope = drop_files.clone();
        let project = self.projects.directory().expect("drop row has project").id.clone();
        let folder_project = project.clone();
        let hover = self.tree.drop_hover.clone();
        let path = path.to_owned();
        let style_target = move |style: StyleRefinement| {
            let neutral = gpui_kit::rgb(palette.text);
            if path.is_empty() {
                return style.bg(neutral.opacity(0.06));
            }

            let mut hover = hover.borrow_mut();
            // Both layout and paint can query GPUI's drag-over style in one frame.
            // Keep the transition keyed to the hovered row across those calls.
            let now = Instant::now();
            if hover.as_ref().is_none_or(|target| target.row != path) {
                *hover = Some(TreeDropHover {
                    row: path.clone(),
                    directory: scope.clone(),
                    started: now,
                });
            }
            style
        };
        let folder_style = style_target.clone();
        row.drag_over::<DraggedPaths>(move |style, dragged, _, _| {
            if dragged.1.as_deref() == Some(project.as_str()) { style_target(style) } else { style }
        })
        .drag_over::<DraggedFolder>(move |style, dragged, _, _| {
            if dragged.1 == folder_project && !Path::new(&folder_hover).starts_with(&dragged.0) {
                folder_style(style)
            } else {
                style
            }
        })
        .drag_over::<ExternalPaths>(move |style, _, _, _| {
            style.bg(gpui_kit::rgb(palette.text).opacity(0.06))
        })
        .on_drop(cx.listener(move |app, dragged: &DraggedPaths, window, cx| {
            if let Err(error) = app.move_tree_files(dragged, &drop_files, window, cx) { app.report(error, cx); }
        }))
        .on_drop(cx.listener(move |app, dragged: &DraggedFolder, window, cx| {
            if let Err(error) = app.move_tree_folder(dragged, &drop_folder, window, cx) { app.report(error, cx); }
        }))
        .on_drop(cx.listener(move |app, dragged: &ExternalPaths, window, cx| {
            if let Err(error) = app.import_external_files(dragged.paths(), &import_folder, window, cx) {
                app.report(error, cx);
            }
        }))
    }

    fn relocate_folder_state(&mut self, old: &str, renamed: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.relocate_folder_documents(old, renamed, window, cx);
        let remap = |path: &str| {
            files::remap_project_path_by(path, std::iter::once((old, renamed)), true, str::eq)
                .unwrap_or_else(|| path.to_owned())
        };
        self.tree.collapsed_folders = self.tree.collapsed_folders.iter().map(|path| remap(path)).collect();
        self.tree.focused_folder = self.tree.focused_folder.as_deref().map(remap);
        self.tree.focused_file = self.tree.focused_file.as_deref().map(remap);
    }

    pub(super) fn expand_ancestors(&mut self, relative: &str) {
        let mut prefix = String::new();
        let parts: Vec<_> = relative.split('/').collect();
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            self.tree.collapsed_folders.remove(&prefix);
        }
    }

    pub(super) fn reveal_file_in_tree(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        if !self.settings.sidebar_open {
            self.settings.sidebar_open = true;
            self.persist_settings(cx);
        }
        self.expand_ancestors(rel_path);
        self.tree.focused_file = Some(rel_path.to_owned());
        self.tree.selected_files.clear();
        self.tree.selected_files.insert(rel_path.to_owned());
        cx.notify();
    }

    pub(super) fn new_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        let folder = self.tree.focused_folder.clone();
        self.new_preset_in("md", folder.as_deref(), window, cx)
    }

    pub(super) fn new_markdown_split(
        &mut self,
        initial_width: Option<f32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        if !self.ensure_creatable_workspace(window, cx, move |app, window, cx| {
            if let Err(error) = app.new_markdown_split(initial_width, window, cx) {
                app.report(error, cx);
            }
        })? {
            return Ok(());
        }
        self.trash.dismiss();
        let root = self.projects.directory().unwrap().root_path();
        let file = files::create_markdown_in(&root, None)?;
        self.tree.files = files::list_files(&root)?;
        self.mark_graph_dirty(cx);
        self.expand_ancestors(&file.path);
        self.open_reading_pane_with_width(&file, initial_width, window, cx);
        Ok(())
    }

    pub(super) fn new_default_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        if !self.projects.is_default() {
            if self.build.is_busy() { return Ok(()); }
            if !self.confirm_drafts(cx, |app, window, cx| {
                if let Err(error) = app.new_default_markdown(window, cx) { app.report(error, cx); }
            }) { return Ok(()); }
            self.select_project("__folio_default", window, cx)?;
        }
        self.trash.dismiss();
        self.new_preset_in("md", None, window, cx)
    }

    fn ensure_creatable_workspace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        retry: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> io::Result<bool> {
        if self.projects.directory().is_some() {
            return Ok(true);
        }
        if self.build.is_busy() {
            return Ok(false);
        }
        if !self.confirm_drafts(cx, retry) {
            return Ok(false);
        }
        self.select_project("__folio_default", window, cx)?;
        Ok(true)
    }

    fn new_preset_in(
        &mut self,
        ext: &'static str,
        folder: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let target_folder = folder.map(ToOwned::to_owned);
        if !self.ensure_creatable_workspace(window, cx, move |app, window, cx| {
            if let Err(error) = app.new_preset_in(ext, target_folder.as_deref(), window, cx) {
                app.report(error, cx);
            }
        })? {
            return Ok(());
        }
        let root = self.projects.directory().unwrap().root_path();
        let file = match ext {
            "md" => files::create_markdown_in(&root, folder)?,
            "canvas" => files::create_canvas_in(&root, folder)?,
            "base" => files::create_base_in(&root, folder)?,
            "drawio" => files::create_drawio_in(&root, folder)?,
            _ => files::create_untitled_in(&root, folder, |n| {
                crate::i18n::workspace::untitled_ext(ext, n)
            })?,
        };
        self.tree.files = files::list_files(&root)?;
        self.expand_ancestors(&file.path);
        self.mark_graph_dirty(cx);
        self.open_file(&file, window, cx)
    }

    /// Both menus use the directory chosen by their trigger. No folder means the root,
    /// even when a child folder still has focus.
    pub(super) fn populate_new_menu(
        menu: crate::ui::FolioMenu,
        app: Entity<Self>,
        folder: Option<String>,
        can_create_folder: bool,
    ) -> crate::ui::FolioMenu {
        let mut menu = menu.min_w(px(156.));
        if can_create_folder {
            let folder_app = app.clone();
            let prefix = folder.as_ref().map_or_else(String::new, |folder| format!("{folder}/"));
            menu = menu.item(
                FolioMenuItem::new(crate::i18n::workspace::MENU_NEW_FOLDER.get())
                    .icon(IconName::FolderPlus)
                    .on_click(move |_, window, cx| {
                        folder_app.update(cx, |app, cx| {
                            app.start_name(NameAction::CreateFolder, &prefix, window, cx)
                        });
                    }),
            );
        }
        for preset in CREATABLE_PRESETS {
            let preset_app = app.clone();
            let folder = folder.clone();
            let ext = preset.ext;
            let sample_path = preset.sample_path;
            menu = menu.item(
                new_file_menu_item(preset.menu_label, move || {
                    crate::ui::file_icon(sample_path, ext == "drawio", false)
                })
                .on_click(move |_, window, cx| {
                    preset_app.update(cx, |app, cx| {
                        if let Err(error) = app.new_preset_in(ext, folder.as_deref(), window, cx) {
                            app.report(error, cx);
                        }
                    });
                }),
            );
        }
        menu
    }

    fn render_new_file_split_button(&self, cx: &Context<Self>) -> AnyElement {
        let md_app = cx.entity();
        let menu_app = cx.entity();
        div()
            .flex()
            .items_center()
            .rounded(RADIUS.control)
            .child(
                button("new-markdown", "")
                    .rounded_r_none()
                    .px(SPACING.inset_compact)
                    .gap(SPACING.inline_tight)
                    .child(crate::ui::icon(IconName::Plus).w(px(12.)).h(px(12.)))
                    .child(crate::ui::icon(IconName::NotebookPen).w(px(13.)).h(px(13.)))
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(
                            crate::i18n::workspace::MENU_NEW_MARKDOWN.get(),
                        )
                        .build(window, cx)
                    })
                    .on_click(move |_, window, cx| {
                        md_app.update(cx, |app, cx| {
                            if let Err(error) = app.new_markdown(window, cx) {
                                app.report(error, cx);
                            }
                        });
                    }),
            )
            .child(div().w(px(1.)).h(px(14.)).bg(gpui_kit::rgb(crate::theme::palette().divider)))
            .child(
                Button::new("new-file-menu")
                    .ghost()
                    .compact()
                    .with_size(px(12.))
                    .w(px(20.))
                    .h(px(27.))
                    .rounded_l_none()
                    .icon(crate::ui::icon(IconName::ChevronDown).size(px(12.)))
                    .tooltip(crate::i18n::workspace::TOOLTIP_NEW_FILE_MENU.get())
                    .folio_dropdown_menu(move |menu, _, cx| {
                        let app = menu_app.read(cx);
                        Self::populate_new_menu(
                            menu,
                            menu_app.clone(),
                            app.tree.focused_folder.clone(),
                            app.projects.directory().is_some(),
                        )
                    }),
            )
            .into_any_element()
    }

    fn apply_name(&mut self, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        let name = self.tree.name_input.read(cx).value().trim().to_owned();
        match self.tree.name_action.clone().expect("modal has action") {
            NameAction::CreateFolder => {
                let root = self.projects.directory().expect("folder creation has a directory").root_path();
                files::create_folder(&root, &name)?;
                (self.tree.files, self.tree.folders) = files::list_project(&root)?;
                let created = name
                    .trim()
                    .trim_matches(['/', '\\'])
                    .replace('\\', "/");
                self.expand_ancestors(&created);
            }
            NameAction::RenameFile(path) => {
                self.rename_document(&path, &name, window, cx)?;
            }
            NameAction::RenameFolder(folder_path) => {
                let root = self.projects.directory().expect("folder tree has a directory").root_path();
                let renamed = files::rename_folder(&root, &folder_path, &name)?;
                if renamed != folder_path {
                    self.relocate_folder_state(&folder_path, &renamed, window, cx);
                    (self.tree.files, self.tree.folders) = files::list_project(&root)?;
                    let relocated = [(folder_path, renamed)];
                    self.relocate_document_references(&relocated, true, window, cx);
                    self.projects.save()?;
                }
            }
            NameAction::RenameProject(id) => {
                self.projects.rename(&id, name)?;
            }
        }
        self.remember_session()?;
        self.tree.name_dialog_active = false;
        cx.notify();
        Ok(())
    }
    pub(super) fn delete_files(&mut self, paths: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_trash(paths, None, window, cx);
    }

    pub(super) fn delete_file(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_trash(vec![path.to_owned()], None, window, cx);
    }

    fn delete_folder(&mut self, folder: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.build.is_running() {
            return;
        }
        let prefix = format!("{folder}/");
        let paths = self.tree.files
            .iter()
            .filter(|file| file.path.starts_with(&prefix))
            .map(|file| file.path.clone())
            .collect();
        self.confirm_trash(paths, Some(folder.to_owned()), window, cx);
    }

    pub(super) fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tree.selected_files.is_empty() || self.build.is_running() {
            return;
        }
        self.confirm_trash(self.tree.selected_files.iter().cloned().collect(), None, window, cx);
    }

    fn confirm_trash(&mut self, paths: Vec<String>, folder: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if (paths.is_empty() && folder.is_none()) || self.build.is_running() { return; }
        let retry = paths.clone();
        let retry_folder = folder.clone();
        use crate::i18n::workspace as text;
        let (title, body, confirm) = if folder.is_some() {
            (text::DIALOG_TRASH_FOLDER_TITLE.get().into(), text::DIALOG_TRASH_FOLDER_BODY.get(),
                crate::i18n::common::DELETE.get())
        } else {
            (text::dialog_trash_title(paths.len()), text::DIALOG_TRASH_BODY.get(), text::DIALOG_TRASH_CONFIRM.get())
        };
        if self.ask(
            Dialog::DeleteSelected,
            title,
            body.into(),
            DialogButtons::Confirm(confirm.into()),
            cx,
            move |app, window, cx| app.confirm_trash(retry, retry_folder, window, cx),
        ) != Some(rfd::MessageDialogResult::Ok)
        {
            return;
        }
        self.delete_paths(paths, folder.as_deref(), window, cx);
    }

    pub(super) fn delete_paths(&mut self, paths: Vec<String>, folder: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        for path in &paths {
            self.flush_markdown_pane(path, cx);
            if self.documents.needs_save_before_removal(path) {
                match self.save_file(path, false, cx) {
                    Ok(true) => {}
                    Ok(false) => return,
                    Err(error) => {
                        self.report(error, cx);
                        return;
                    }
                }
            }
        }
        let project = self.projects.directory().expect("files have a project").clone();
        let root = project.root_path();
        self.cancel_in_flight_sync();
        let mut deleted = Vec::new();
        let mut failed = false;
        let batch = uuid::Uuid::new_v4().to_string();
        for path in paths {
            let result = crate::trash::put(&project.id, &root, &path, &batch, project.main_file == path);
            let entry = match result {
                Ok(entry) => entry,
                Err(error) => {
                    failed = true;
                    self.report(error, cx);
                    break;
                }
            };
            deleted.push(path.clone());
            self.trash.record_deleted(entry);
            self.detach_removed_document(&path, window, cx);
            self.tree.selected_files.remove(&path);
            if self.tree.focused_file.as_deref() == Some(&path) {
                self.tree.focused_file = None;
            }
        }
        let mut removed_folder = false;
        if !failed && let Some(folder) = folder {
            let result = dunce::canonicalize(root).and_then(|root| {
                let target = files::project_path(&root, folder)?;
                // The sidebar lists real directories. A replacement link must
                // not redirect removal, even to another directory in the project.
                if target == root || target != root.join(folder) {
                    return Err(io::Error::new(io::ErrorKind::PermissionDenied,
                        crate::i18n::workspace::ERR_OUTSIDE_PROJECT.get()));
                }
                // The filesystem checks emptiness at removal time, including
                // entries hidden from the sidebar and newly created files.
                std::fs::remove_dir(target)
            });
            match result {
                Ok(()) => {
                    removed_folder = true;
                    self.tree.collapsed_folders.remove(folder);
                    self.tree.folder_folds.remove(folder);
                }
                Err(error) if matches!(error.kind(), io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotFound) => {}
                Err(error) => {
                    failed = true;
                    self.report(error, cx);
                }
            }
        }
        if deleted.is_empty() && !removed_folder {
            return;
        }
        self.documents.select_last_tab_if_closed();
        self.promote_first_reading_pane_if_tabs_empty(false, window, cx);
        let main = project.main_file.clone();
        if deleted.iter().any(|path| path == &main) {
            if let Err(error) = self.projects.remove_main_file(&project.id) {
                self.report(error, cx);
            }
        }
        if let Err(error) = self.refresh_files(window, cx) {
            self.report(error, cx);
        }
        self.refresh_active_backlinks(cx);
        if self.kb_enabled() {
            self.refresh_kb_snapshot(cx);
        }
        if let Err(error) = self.remember_session() {
            self.report(error, cx);
        }
        self.tree.file_tree_focus.focus(window, cx);
        if removed_folder && deleted.is_empty() {
            self.report(crate::i18n::workspace::REPORT_REMOVED_EMPTY_FOLDER.get(), cx);
        } else if !failed {
            self.report(crate::i18n::workspace::REPORT_MOVED_TO_TRASH.get(), cx);
        }
        cx.notify();
    }

    pub(super) fn copy_file_path(
        &mut self,
        _: &CopyFilePath,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tree.selected_files.is_empty() {
            let paths: Vec<String> = self.tree.selected_files
                .iter()
                .map(|path| self.document_path(path).to_string_lossy().into_owned())
                .collect();
            let count = paths.len();
            cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\n")));
            if count == 1 {
                self.report(crate::i18n::workspace::REPORT_COPIED_PATH.get(), cx);
            } else {
                self.report(crate::i18n::workspace::report_copied_paths(count), cx);
            }
            return;
        }
        if let Some(folder) = &self.tree.focused_folder
            && let Some(project) = self.projects.directory()
        {
            let full = project.root_path().join(folder);
            cx.write_to_clipboard(ClipboardItem::new_string(
                full.to_string_lossy().into_owned(),
            ));
            self.report(crate::i18n::workspace::REPORT_COPIED_FOLDER_PATH.get(), cx);
            return;
        }
        if !self.documents.active().is_empty() {
            let full = self.document_path(self.documents.active());
            cx.write_to_clipboard(ClipboardItem::new_string(
                full.to_string_lossy().into_owned(),
            ));
            self.report(crate::i18n::workspace::REPORT_COPIED_PATH.get(), cx);
        }
    }

    fn file_parent_relative(path: &str) -> String {
        Path::new(path)
            .parent()
            .map(|parent| parent.to_string_lossy().replace('\\', "/"))
            .filter(|parent| !parent.is_empty() && parent != ".")
            .unwrap_or_default()
    }

    fn paste_target_folder(&self) -> String {
        if let Some(folder) = self.tree.focused_folder.as_deref().filter(|f| !f.is_empty()) {
            return folder.to_owned();
        }
        if self.tree.selected_files.len() == 1
            && let Some(file) = self.tree.selected_files.iter().next()
        {
            return Self::file_parent_relative(file);
        }
        if let Some(file) = self.tree.focused_file.as_deref().filter(|f| !f.is_empty()) {
            return Self::file_parent_relative(file);
        }
        String::new()
    }

    pub(super) fn paste_to_file_tree(
        &mut self,
        _: &PasteToFileTree,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = self.paste_target_folder();
        self.paste_into_folder(&folder, true, window, cx);
    }

    fn paste_into_folder(
        &mut self,
        folder_rel: &str,
        accept_files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.projects.directory() else {
            return;
        };
        let Some(item) = cx.read_from_clipboard() else {
            self.report(crate::i18n::workspace::REPORT_NO_CLIPBOARD_IMAGE.get(), cx);
            return;
        };
        if accept_files {
            // Explorer supplies native file entries. Folio's Copy Path writes a text entry.
            let paths = item.entries().iter().find_map(|entry| match entry {
                gpui_kit::ClipboardEntry::ExternalPaths(paths) if !paths.paths().is_empty() => Some(paths.paths()),
                _ => None,
            });
            if let Some(paths) = paths {
                if let Err(error) = self.import_external_files(paths, folder_rel, window, cx) {
                    self.report(error, cx);
                }
                return;
            }
        }
        let root = project.root_path();
        let target_dir = if folder_rel.is_empty() {
            root.clone()
        } else {
            match files::project_path(&root, folder_rel) {
                Ok(path) => path,
                Err(error) => {
                    self.report(error, cx);
                    return;
                }
            }
        };

        let saved = match crate::image::save_clipboard_images_to_dir(&item, &target_dir) {
            Ok(saved) if saved.is_empty() => {
                self.report(crate::i18n::workspace::REPORT_NO_CLIPBOARD_IMAGE.get(), cx);
                return;
            }
            Ok(saved) => saved,
            Err(error) => {
                self.report(error, cx);
                return;
            }
        };

        self.trash.dismiss();
        let mut created_rel = Vec::with_capacity(saved.len());
        for path in &saved {
            if let Ok(rel) = path.strip_prefix(&root) {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                self.expand_ancestors(&rel_str);
                created_rel.push(rel_str);
            }
        }
        if let Err(error) = self.refresh_files(window, cx) {
            self.report(error, cx);
            return;
        }
        if !created_rel.is_empty() {
            self.tree.selected_files.clear();
            for rel in &created_rel {
                self.tree.selected_files.insert(rel.clone());
            }
            self.tree.focused_folder = None;
            self.tree.focused_file = created_rel.first().cloned();
        }
        if saved.len() == 1 {
            let name = saved[0]
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.report(crate::i18n::workspace::report_pasted_image(&name), cx);
        } else {
            self.report(crate::i18n::workspace::report_pasted_images(saved.len()), cx);
        }
        cx.notify();
    }

    pub(super) fn delete_file_tree_item(
        &mut self,
        _: &DeleteFileTreeItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects.directory().is_none() || self.build.is_running() {
            return;
        }
        if !self.tree.selected_files.is_empty() {
            if self.tree.selected_files.len() == 1 {
                if let Some(path) = self.tree.selected_files.iter().next().cloned() {
                    self.delete_file(&path, window, cx);
                }
            } else {
                self.delete_selected(window, cx);
            }
            return;
        }
        if let Some(folder) = self.tree.focused_folder.clone() {
            self.delete_folder(&folder, window, cx);
            return;
        }
        if !self.documents.active().is_empty() && self.tree.files.iter().any(|file| file.path == self.documents.active()) {
            let path = self.documents.active().to_owned();
            self.delete_file(&path, window, cx);
        }
    }

    pub(super) fn find_file(&mut self, _: &FindFile, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.sidebar_open = true;
        self.tree.searching = !self.tree.searching;
        if self.tree.searching {
            self.tree.search_input
                .update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn queue_sidebar_selection(
        &mut self,
        target: SidebarTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.tree.pending_selection = None;
        cx.notify();
        let space = matches!(target, SidebarTarget::Space(_));
        if space {
            if self.build.is_busy() {
                return;
            }
            // Let the existing switch handler own the dialog and its retry.
            self.flush_all_markdown_panes(cx);
            if self.documents.has_unsaved_drafts() {
                apply(self, window, cx);
                return;
            }
        }
        let token = Rc::new(target);
        self.tree.pending_selection = Some(token.clone());
        let finish = move |app: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if app.tree.pending_selection.as_ref().is_some_and(|current| Rc::ptr_eq(current, &token)) {
                app.tree.pending_selection = None;
                cx.notify();
                apply(app, window, cx);
            }
        };
        // GPUI runs frame callbacks before draw. Present the highlight first,
        // then give the sliding indicator a sample after its zero-offset paint.
        let sliding = space && !cx.reduce_motion();
        cx.on_next_frame(window, move |_, window, cx| {
            if sliding {
                cx.on_next_frame(window, move |_, window, cx| cx.on_next_frame(window, finish));
            } else {
                cx.on_next_frame(window, finish);
            }
        });
    }

    pub(super) fn render_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let active_path = match self.tree.pending_selection.as_deref() {
            Some(SidebarTarget::File(path)) => path.as_str(),
            _ => self.documents.active(),
        }.to_owned();
        self.tree.drop_hover.borrow_mut().take_if(|target| {
            !cx.has_active_drag() || !self.tree.tree_row_bounds.lock().expect("tree bounds")
                .get(&target.row).is_some_and(|(_, bounds)| bounds.contains(&window.mouse_position()))
        });
        let lifted_folder = self.tree.dragged_folder.borrow().clone();
        let now = Instant::now();
        let mut folds = BTreeMap::new();
        self.tree.folder_folds.retain(|path, fold| {
            let (progress, moving) = fold.sample(now);
            let moving = moving && !self.tree.searching && !cx.reduce_motion();
            if moving {
                folds.insert(path.clone(), (progress, fold.opening));
            }
            moving
        });
        let landing = self.tree.folder_landing.as_ref().and_then(|(path, started)| {
            let t = now.duration_since(*started).as_secs_f32() / FOLDER_LANDING.as_secs_f32();
            (t < 1. && !cx.reduce_motion()).then(|| (path.clone(), (1. - t).powi(2)))
        });
        if landing.is_none() {
            self.tree.folder_landing = None;
        }
        if !folds.is_empty() || landing.is_some() {
            window.request_animation_frame();
        }
        let dragging_tree_item = cx.has_active_drag() && self.tree.dragging_tree_item.load(Ordering::Relaxed);
        let user_project = self.projects.active_id().is_some();
        let query = if self.tree.searching {
            self.tree.search_input.read(cx).value().to_lowercase()
        } else {
            String::new()
        };
        let mut entries = BTreeMap::new();
        if self.projects.directory().is_none() {
            let mut paths: BTreeSet<_> = self.documents.tabs().iter().collect();
            if self.tags.is_filtered() {
                paths.extend(self.tags.snapshot().assigned.keys());
            }
            for path in paths {
                if self.tags.matches(path) && path.to_lowercase().contains(&query) {
                    entries.insert(path.clone(), false);
                }
            }
        } else {
            for folder in self.tree.folders
                .iter()
                .filter(|folder| !self.tags.is_filtered() && folder.to_lowercase().contains(&query))
            {
                let parts: Vec<_> = folder.split('/').collect();
                for depth in 1..=parts.len() {
                    entries.insert(parts[..depth].join("/"), true);
                }
            }
            for file in self.tree.files
                .iter()
                .filter(|file| self.tags.matches(&file.path) && file.path.to_lowercase().contains(&query))
            {
                let parts: Vec<_> = file.path.split('/').collect();
                for depth in 1..parts.len() {
                    entries.insert(parts[..depth].join("/"), true);
                }
                entries.insert(file.path.clone(), false);
            }
        }
        let no_tag_results = self.tags.is_filtered() && entries.is_empty();
        let files_by_path: HashMap<_, _> = self
            .tree
            .files
            .iter()
            .enumerate()
            .map(|(index, file)| (file.path.as_str(), index))
            .collect();
        let mut entries: Vec<_> = entries.iter().collect();
        // Group sibling files as PDF, Markdown, TeX sources/support, then other
        // extensions. Component-wise keys keep folders first and children together.
        entries.sort_by_cached_key(|(path, folder)| {
            let mut parts = path.split('/').peekable();
            let mut key = Vec::new();
            while let Some(part) = parts.next() {
                let name = part.to_lowercase();
                let extension = Path::new(&name)
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .unwrap_or_default();
                let group = if parts.peek().is_some() || **folder {
                    0
                } else if name == ".latexmkrc" {
                    3
                } else {
                    match extension {
                        "pdf" => 1,
                        "md" => 2,
                        "tex" | "ltx" | "bib" | "sty" | "cls" | "bst" | "bbx" | "cbx"
                        | "cfg" | "def" | "clo" | "ist" | "glsdefs" | "tikz" | "pgf"
                        | "asy" => 3,
                        _ => 4,
                    }
                };
                key.push((
                    group,
                    if group == 4 { extension.to_owned() } else { String::new() },
                    name,
                    part.to_owned(),
                ));
            }
            key
        });
        self.tree.tree_row_bounds.lock().expect("tree bounds").clear();
        let active_collapsed = if self.tags.is_filtered() {
            &self.tree.tag_collapsed_folders
        } else {
            &self.tree.collapsed_folders
        };
        let mut rows = entries
            .into_iter()
            .filter(|(path, _)| {
                !query.is_empty()
                    || !path
                        .match_indices('/')
                        .any(|(index, _)| {
                            let ancestor = &path[..index];
                            active_collapsed.contains(ancestor) && !folds.contains_key(ancestor)
                        })
            })
            .peekable();
        let drag_palette = crate::theme::palette();
        let folder_selection = self.tree.folder_selection.clone();
        let file_selection = self.tree.file_selection.clone();
        let build_row = |path: &String, folder: &bool, interactive: bool| {
                let row_path = path.clone();
                let is_file = !*folder && self.projects.directory().is_some();
                let depth = if self.projects.directory().is_some() {
                    path.matches('/').count()
                } else {
                    0
                };
                let left_gutter = self.projects.directory().map(|_| {
                    let inner = if *folder { 6. } else { 8. };
                    px(f32::from(SPACING.inline) + inner + depth as f32 * 15.)
                });
                let row = (|| {
                if self.projects.directory().is_none() {
                    let key = path.clone();
                    let active = active_path == key;
                    let close = key.clone();
                    let rename_key = key.clone();
                    let rename_name = Path::new(path).file_name().unwrap().to_string_lossy().into_owned();
                    let rename_app = cx.entity();
                    let tags_app = rename_app.clone();
                    let tag_path = key.clone();
                    let is_open = self.documents.tabs().contains(&key);
                    let full = PathBuf::from(path);
                    let reveal = full.clone();
                    let copy = full.clone();
                    let preview_font = crate::ui::sans_font(&self.settings.interface_font);
                    let preview_font_size = self.settings.interface_font_size;
                    let trash_bounds = self.tree.trash_bounds.clone();
                    let dragging = self.tree.dragging_tree_item.clone();
                    let dragging_files = self.tree.dragging_tree_files.clone();
                    let can_split = self.tree.dragging_files_can_split.clone();
                    let work_area_bounds = self.tree.work_area_drop_bounds.clone();
                    let row_bounds = self.tree.tree_row_bounds.clone();
                    let close_id = SharedString::from(format!("close-default-file-{key}"));
                    let row_group = SharedString::from(format!("tree-standalone-{key}"));
                    let name = Path::new(path)
                        .file_name()
                        .expect("standalone file has a name")
                        .to_string_lossy()
                        .into_owned();
                    return div()
                        .id(SharedString::from(format!("default-file-{key}")))
                        .group(row_group.clone())
                        .on_drag(crate::terminal::DraggedPaths(vec![full], None), move |paths, offset, _, cx| {
                            dragging.store(true, Ordering::Relaxed);
                            dragging_files.store(true, Ordering::Relaxed);
                            can_split.store(
                                paths.0.iter().any(|p| files::is_relevant(p)),
                                Ordering::Relaxed,
                            );
                            cx.new(|_| crate::terminal::PathsPreview { paths: paths.0.clone(), offset, font: preview_font.clone(), font_size: preview_font_size, palette: drag_palette, trash_bounds: trash_bounds.clone(), source_folder: None, can_trash: false, row_bounds: row_bounds.clone(), work_area_bounds: work_area_bounds.clone() })
                        })
                        .flex()
                        .items_center()
                        .h(px(PROJECT_ROW_HEIGHT))
                        .mx(SPACING.inline)
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.chip)
                        .gap(SPACING.inline)
                        .cursor_pointer()
                        .when(active, |row| row.bg(gpui_kit::rgb(drag_palette.selection)).font_medium())
                        .hover(move |style| style.bg(gpui_kit::rgb(drag_palette.hover)))
                        .active(move |style| style.bg(gpui_kit::rgb(drag_palette.pressed)))
                        .child(crate::ui::file_icon(&key, false, false))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(name),
                        )
                        .children(self.render_file_tags(&key, depth, cx))
                        .when(is_open, |row| row.child(
                            crate::ui::control(close_id, IconName::Close)
                                .size(px(22.))
                                .opacity(0.)
                                .group_hover(row_group, |s| s.opacity(1.))
                                .on_click(cx.listener(
                                    move |app, _, window, cx| {
                                        cx.stop_propagation();
                                        app.close_tab(&close, window, cx);
                                    },
                                )),
                        ))
                        .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            app.trash.dismiss();
                            let key = key.clone();
                            let focus = event.click_count() >= 2;
                            app.queue_sidebar_selection(SidebarTarget::File(key.clone()), window, cx, move |app, window, cx| {
                                if app.documents.tabs().contains(&key) {
                                    app.select_tab_from_tree(&key, focus, window, cx);
                                } else if let Err(error) = app.open_standalone_file(Path::new(&key), window, cx) {
                                    app.report(error, cx);
                                }
                            });
                        }))
                        .folio_context_menu(move |menu, _, _| {
                            let app = rename_app.clone();
                            let path = rename_key.clone();
                            let name = rename_name.clone();
                            let reveal = reveal.clone();
                            let copy = copy.clone();
                            let content_path = copy.clone();
                            let tags_app = tags_app.clone();
                            let tag_path = tag_path.clone();
                            menu.min_w(px(176.))
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_REVEAL_IN_FILE_MANAGER.get())
                                        .icon(IconName::FolderOpen)
                                        .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                                )
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_COPY_FULL_PATH.get())
                                        .icon(IconName::Copy)
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string_lossy().into_owned()));
                                        }),
                                )
                                .when(files::document_kind(&content_path) == Some(files::FileKind::Image), |menu| {
                                    menu.item(crate::image::clipboard::CopyImage::File(content_path.clone()).menu_item())
                                })
                                .when(files::is_text(&content_path), |menu| {
                                    menu.item(copy_file_contents_item(app.clone(), content_path))
                                })
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_EDIT_TAGS.get())
                                        .icon(IconName::Tag)
                                        .on_click(move |_, window, cx| {
                                            tags_app.update(cx, |app, cx| app.edit_file_tags(vec![tag_path.clone()], window, cx));
                                        }),
                                )
                                .when(files::is_markdown(&path), |menu| {
                                    menu.separator().item(
                                        FolioMenuItem::new(crate::i18n::workspace::MENU_RENAME.get())
                                            .icon(IconName::PencilLine)
                                            .on_click(move |_, window, cx| {
                                                app.update(cx, |app, cx| app.start_name(NameAction::RenameFile(path.clone()), &name, window, cx));
                                            }),
                                    )
                                })
                        })
                        .into_any_element();
                }
                if *folder {
                    let toggled = path.clone();
                    let is_focused = self.tree.focused_folder.as_deref() == Some(path);
                    let full = self.projects.directory().expect("folder has project").root_path()
                        .join(path);
                    let deleted = path.clone();
                    let app = cx.entity();
                    let folder_drag = crate::terminal::DraggedFolder(
                        path.clone(),
                        self.projects.directory().expect("folder has project").id.clone(),
                        full.clone(),
                    );
                    let folder_font = crate::ui::sans_font(&self.settings.interface_font);
                    let folder_font_size = self.settings.interface_font_size;
                    let trash_bounds = self.tree.trash_bounds.clone();
                    let dragging = self.tree.dragging_tree_item.clone();
                    let dragging_files = self.tree.dragging_tree_files.clone();
                    let can_split = self.tree.dragging_files_can_split.clone();
                    let work_area_bounds = self.tree.work_area_drop_bounds.clone();
                    let dragged_folder = self.tree.dragged_folder.clone();
                    let row_bounds = self.tree.tree_row_bounds.clone();
                    return div()
                        .id(SharedString::from(format!("folder-{path}")))
                        // Clicking row content stops propagation; the blank left gutter lets
                        // presses bubble up to file-tree-scroll for marquee selection.
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_drag(folder_drag, move |dragged, offset, _, cx| {
                            dragging.store(true, Ordering::Relaxed);
                            dragging_files.store(false, Ordering::Relaxed);
                            can_split.store(false, Ordering::Relaxed);
                            dragged_folder.replace(Some(dragged.0.clone()));
                            cx.new(|_| crate::terminal::PathsPreview { paths: vec![dragged.2.clone()], offset, font: folder_font.clone(), font_size: folder_font_size, palette: drag_palette, trash_bounds: trash_bounds.clone(), source_folder: Some(dragged.0.clone()), can_trash: true, row_bounds: row_bounds.clone(), work_area_bounds: work_area_bounds.clone() })
                        })
                        .when(interactive, |row| self.tree_drop_target(row, path, false, drag_palette, cx))
                        .relative()
                        .flex()
                        .h(px(PROJECT_ROW_HEIGHT))
                        .mx(SPACING.inline)
                        .rounded(RADIUS.chip)
                        .items_center()
                        .gap(SPACING.inline)
                        .pl(px(6. + depth as f32 * 15.))
                        .pr(SPACING.inline)
                        .cursor_pointer()
                        .when(is_focused, |row| {
                            let selection = folder_selection.clone();
                            row.child(selection.marker())
                        })
                        .hover(move |style| style.bg(gpui_kit::rgb(drag_palette.hover)))
                        .active(move |style| style.bg(gpui_kit::rgb(drag_palette.pressed)))
                        .when(lifted_folder.as_ref() == Some(path), |row| row.opacity(0.45))
                        .when_some(
                            landing.as_ref().filter(|(landed, _)| landed == path),
                            |row, (_, strength)| row.child(div().absolute().inset_0()
                                .bg(gpui_kit::rgb(drag_palette.accent).opacity(0.24 * strength))),
                        )
                        .child(crate::ui::icon(if active_collapsed.contains(path) {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        }))
                        .child(crate::ui::icon(if active_collapsed.contains(path) {
                            IconName::Folder
                        } else {
                            IconName::FolderOpen
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(
                                Path::new(path)
                                    .file_name()
                                    .expect("folder has name")
                                    .to_string_lossy()
                                    .into_owned(),
                            ),
                        )
                        .on_click(cx.listener(move |app, _, window, cx| {
                            cx.stop_propagation();
                            app.trash.dismiss();
                            app.tree.focused_folder = Some(toggled.clone());
                            app.tree.focused_file = None;
                            let tag_filtered = app.tags.is_filtered();
                            let collapsed = if tag_filtered {
                                &mut app.tree.tag_collapsed_folders
                            } else {
                                &mut app.tree.collapsed_folders
                            };
                            let opening = collapsed.remove(&toggled);
                            if !opening {
                                collapsed.insert(toggled.clone());
                            }
                            if !app.tree.searching && !cx.reduce_motion() {
                                let now = Instant::now();
                                let from = app.tree.folder_folds.get(&toggled)
                                    .map_or(if opening { 0. } else { 1. }, |fold| fold.sample(now).0);
                                // A subtree has one moving clip. An overlapping fold settles
                                // to its logical state, while sibling transitions can continue.
                                app.tree.folder_folds.retain(|path, _| {
                                    !Path::new(path).starts_with(&toggled)
                                        && !Path::new(&toggled).starts_with(path)
                                });
                                app.tree.folder_folds.insert(toggled.clone(), FoldClip { from, opening, started: now });
                            }
                            if !tag_filtered {
                                let _ = app.remember_session();
                            }
                            app.tree.file_tree_focus.focus(window, cx);
                            cx.notify();
                        }))
                        .folio_context_menu(move |menu, _, _| {
                            let full = full.clone();
                            let deleted = deleted.clone();
                            let renamed_path = deleted.clone();
                            let renamed_name = Path::new(&deleted)
                                .file_name()
                                .expect("folder has name")
                                .to_string_lossy()
                                .into_owned();
                            let folder_prefix_dir = format!("{deleted}/");
                            let app = app.clone();
                            let rename_app = app.clone();
                            let create_folder_app = app.clone();
                            let paste_app = app.clone();
                            let paste_folder = deleted.clone();
                            let tag_folder = deleted.clone();
                            let tags_app = app.clone();
                            let db_folder = deleted.clone();
                            let db_app = app.clone();
                            let menu = CREATABLE_PRESETS.iter().fold(menu.min_w(px(184.)), |menu, preset| {
                                let preset_app = app.clone();
                                let preset_folder = deleted.clone();
                                let ext = preset.ext;
                                let sample_path = preset.sample_path;
                                menu.item(new_file_menu_item(preset.folder_label.get(), move || {
                                    crate::ui::file_icon(sample_path, ext == "drawio", false)
                                }).on_click(
                                    move |_, window, cx| {
                                        preset_app.update(cx, |app, cx| {
                                            app.tree.focused_folder = Some(preset_folder.clone());
                                            if let Err(error) = app.new_preset_in(
                                                ext,
                                                Some(&preset_folder),
                                                window,
                                                cx,
                                            ) {
                                                app.report(error, cx);
                                            }
                                        });
                                    },
                                ))
                            });
                            menu.item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_NEW_FOLDER.get())
                                    .icon(IconName::FolderPlus)
                                    .on_click(move |_, window, cx| {
                                        create_folder_app.update(cx, |app, cx| {
                                            app.start_name(
                                                NameAction::CreateFolder,
                                                &folder_prefix_dir,
                                                window,
                                                cx,
                                            )
                                        })
                                    }),
                                )
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_PASTE_IMAGE.get())
                                        .icon(IconName::Image)
                                        .on_click(move |_, window, cx| {
                                            paste_app.update(cx, |app, cx| {
                                                app.paste_into_folder(&paste_folder, false, window, cx)
                                            })
                                        }),
                                )
                                .separator()
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_REVEAL_IN_FILE_MANAGER.get())
                                        .icon(IconName::FolderOpen)
                                        .on_click(move |_, _, cx| cx.reveal_path(&full)),
                                )
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_BATCH_FOLDER_TAGS.get())
                                        .icon(IconName::Tag)
                                        .on_click(move |_, window, cx| {
                                            tags_app.update(cx, |app, cx| app.edit_folder_tags(&tag_folder, window, cx));
                                        }),
                                )
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_OPEN_FOLDER_DATABASE.get())
                                        .icon(IconName::Table2)
                                        .on_click(move |_, window, cx| {
                                            db_app.update(cx, |app, cx| {
                                                app.open_instant_folder_database(Some(&db_folder), window, cx);
                                            });
                                        }),
                                )
                                .separator()
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_RENAME.get())
                                        .icon(IconName::PencilLine)
                                        .on_click(move |_, window, cx| {
                                            rename_app.update(cx, |app, cx| {
                                                app.start_name(
                                                    NameAction::RenameFolder(renamed_path.clone()),
                                                    &renamed_name,
                                                    window,
                                                    cx,
                                                )
                                            })
                                        }),
                                )
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_DELETE_FOLDER.get())
                                        .icon(IconName::Trash)
                                        .danger()
                                        .on_click(move |_, window, cx| {
                                            app.update(cx, |app, cx| {
                                                app.delete_folder(&deleted, window, cx)
                                            })
                                        }),
                                )
                        })
                        .into_any_element();
                }
                let file = self.tree.files[*files_by_path
                    .get(path.as_str())
                    .expect("tree entry is a listed file")]
                    .clone();
                let open = file.clone();
                let rename = file.path.clone();
                let delete = file.path.clone();
                let full = self.projects.directory().expect("file has project").root_path()
                    .join(&file.path);
                let app = cx.entity();
                let split = file.clone();
                let row_split = file.clone();
                let selected_path = file.path.clone();
                let clicked_path = file.path.clone();
                let name = SharedString::from(
                    Path::new(&file.path)
                        .file_name()
                        .expect("file has name")
                        .to_string_lossy()
                        .into_owned(),
                );
                let tooltip_name = name.clone();
                let is_selected = self.tree.selected_files.contains(path);
                let batch_tags = is_selected && self.tree.selected_files.len() > 1;
                let dragged_paths = if is_selected {
                    self.tree.selected_files.iter().map(|path| self.document_path(path)).collect()
                } else {
                    vec![full.clone()]
                };
                let preview_font = crate::ui::sans_font(&self.settings.interface_font);
                let preview_font_size = self.settings.interface_font_size;
                let drag_project = self.projects.directory().expect("file has project").id.clone();
                let trash_bounds = self.tree.trash_bounds.clone();
                let dragging = self.tree.dragging_tree_item.clone();
                let dragging_files = self.tree.dragging_tree_files.clone();
                let can_split = self.tree.dragging_files_can_split.clone();
                let work_area_bounds = self.tree.work_area_drop_bounds.clone();
                let row_bounds = self.tree.tree_row_bounds.clone();
                let is_active = active_path == file.path;
                let any_selected = !self.tree.selected_files.is_empty();
                let row_group = SharedString::from(format!("tree-file-{}", file.path));
                let selected_row_bg = gpui_kit::rgb(drag_palette.accent).opacity(if drag_palette.is_dark() {
                    0.16
                } else {
                    0.10
                });
                let accent_hover_bg = gpui_kit::rgb(drag_palette.accent).opacity(0.12);
                let checkbox_border = drag_palette.card_border();
                div()
                    .id(SharedString::from(format!("file-{}", file.path)))
                    // Clicking row content stops propagation; the blank left gutter lets
                    // presses bubble up to file-tree-scroll for marquee selection.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .group(row_group.clone())
                    .on_drag(crate::terminal::DraggedPaths(dragged_paths, Some(drag_project)), move |paths, offset, _, cx| {
                        dragging.store(true, Ordering::Relaxed);
                        dragging_files.store(true, Ordering::Relaxed);
                        can_split.store(
                            paths.0.iter().any(|p| files::is_relevant(p)),
                            Ordering::Relaxed,
                        );
                        cx.new(|_| crate::terminal::PathsPreview { paths: paths.0.clone(), offset, font: preview_font.clone(), font_size: preview_font_size, palette: drag_palette, trash_bounds: trash_bounds.clone(), source_folder: None, can_trash: true, row_bounds: row_bounds.clone(), work_area_bounds: work_area_bounds.clone() })
                    })
                    .when(interactive, |row| self.tree_drop_target(row, path, true, drag_palette, cx))
                    .flex()
                    .items_center()
                    .h(px(PROJECT_ROW_HEIGHT))
                    .mx(SPACING.inline)
                    .rounded(RADIUS.chip)
                    .pl(px(8. + depth as f32 * 15.))
                    .pr(SPACING.inline)
                    .gap(SPACING.inline)
                    .cursor_pointer()
                    .when(is_selected, |row| row.bg(selected_row_bg))
                    .when(!is_selected && is_active, |row| {
                        let selection = file_selection.clone();
                        row.font_medium().relative().child(selection.marker())
                    })
                    .hover(move |style| style.bg(gpui_kit::rgb(drag_palette.hover)))
                    .active(move |style| style.bg(gpui_kit::rgb(drag_palette.pressed)))
                    .tooltip(move |window, cx| crate::ui::tooltip(tooltip_name.clone(), window, cx))
                    .child(
                        div()
                            .id(SharedString::from(format!("select-{path}")))
                            .w(px(14.))
                            .h(px(14.))
                            .rounded(RADIUS.chip)
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(!is_selected && !any_selected, |s| {
                                s.opacity(0.)
                                    .group_hover(row_group.clone(), |h| h.opacity(1.))
                            })
                            .when(is_selected, |s| {
                                s.bg(gpui_kit::rgb(drag_palette.accent))
                                    .border_1()
                                    .border_color(gpui_kit::rgb(drag_palette.accent))
                                    .text_color(gpui_kit::rgb(drag_palette.on_accent))
                                    .active(move |a| {
                                        a.bg(drag_palette.accent_active())
                                            .border_color(drag_palette.accent_active())
                                    })
                                    .child(crate::ui::icon(IconName::Check).w(px(10.)).h(px(10.)))
                            })
                            .when(!is_selected, |s| {
                                s.bg(gpui_kit::rgb(drag_palette.surface))
                                    .border_1()
                                    .border_color(checkbox_border)
                                    .hover(move |h| {
                                        h.border_color(gpui_kit::rgb(drag_palette.accent))
                                            .bg(accent_hover_bg)
                                    })
                                    .active(move |a| {
                                        a.border_color(drag_palette.accent_active())
                                            .bg(selected_row_bg)
                                    })
                            })
                            .on_click(cx.listener(move |app, _, window, cx| {
                                cx.stop_propagation();
                                if !app.tree.selected_files.remove(&selected_path) {
                                    app.tree.selected_files.insert(selected_path.clone());
                                }
                                app.tree.focused_folder = None;
                                app.tree.focused_file = Some(selected_path.clone());
                                app.tree.file_tree_focus.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(crate::ui::file_icon(
                        &file.path,
                        !file.kind.is_text(),
                        self.projects.directory()
                            .is_some_and(|project| project.main_file == file.path),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .when(
                                self.projects.directory()
                                    .is_some_and(|project| project.main_file == file.path),
                                |name| {
                                    name.text_color(rgb(crate::ui::MAIN_TEX_COLOR))
                                        .font_semibold()
                                },
                            )
                            .child(name.clone()),
                    )
                    .children(self.render_file_tags(path, depth, cx))
                    .when(
                        files::is_relevant(Path::new(&file.path)),
                        |row| {
                            row.child(
                                crate::ui::control(
                                    SharedString::from(format!("split-{path}")),
                                    IconName::Columns2,
                                )
                                .size(px(22.))
                                .opacity(0.)
                                .group_hover(row_group, |s| s.opacity(1.))
                                .on_click(cx.listener(
                                    move |app, _, window, cx| {
                                        cx.stop_propagation();
                                        app.open_reading_pane(&row_split, window, cx);
                                    },
                                )),
                            )
                        },
                    )
                    .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        app.trash.dismiss();
                        if event.modifiers().control {
                            app.tree.pending_selection = None;
                            if !app.tree.selected_files.remove(&clicked_path) {
                                app.tree.selected_files.insert(clicked_path.clone());
                            }
                            app.tree.focused_folder = None;
                            app.tree.focused_file = Some(clicked_path.clone());
                            app.tree.file_tree_focus.focus(window, cx);
                            cx.notify();
                            return;
                        }
                        app.tree.focused_folder = None;
                        app.tree.focused_file = Some(open.path.clone());
                        let focus = event.click_count() >= 2;
                        if !focus {
                            app.tree.file_tree_focus.focus(window, cx);
                        }
                        let open = open.clone();
                        app.queue_sidebar_selection(SidebarTarget::File(open.path.clone()), window, cx, move |app, window, cx| {
                            if let Err(error) = app.open_file_with_focus(&open, focus, window, cx) {
                                app.report(error, cx);
                            }
                        });
                    }))
                    .folio_context_menu(move |menu, _, _| {
                        let reveal = full.clone();
                        let copied = full.to_string_lossy().to_string();
                        let rename = rename.clone();
                        let name = name.clone();
                        let delete = delete.clone();
                        let rename_app = app.clone();
                        let delete_app = app.clone();
                        let main_app = app.clone();
                        let main = rename.clone();
                        let split = split.clone();
                        let split_app = app.clone();
                        let paste_app = app.clone();
                        let paste_folder = Self::file_parent_relative(&rename);
                        let tags_app = app.clone();
                        let batch_tags_app = app.clone();
                        let tag_path = rename.clone();
                        menu.min_w(px(184.))
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_REVEAL_IN_FILE_MANAGER.get())
                                    .icon(IconName::FolderOpen)
                                    .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                            )
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_COPY_FULL_PATH.get())
                                    .icon(IconName::Copy)
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
                                    }),
                            )
                            .when(file.kind == files::FileKind::Image, |menu| {
                                menu.item(crate::image::clipboard::CopyImage::File(full.clone()).menu_item())
                            })
                            .when(file.kind.is_text(), |menu| {
                                menu.item(copy_file_contents_item(app.clone(), full.clone()))
                            })
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_PASTE_IMAGE.get())
                                    .icon(IconName::Image)
                                    .on_click(move |_, window, cx| {
                                        paste_app.update(cx, |app, cx| {
                                            app.paste_into_folder(&paste_folder, false, window, cx)
                                        })
                                    }),
                            )
                            .when(batch_tags, |menu| {
                                menu.item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_BATCH_TAGS.get())
                                        .icon(IconName::Tag)
                                        .on_click(move |_, window, cx| {
                                            batch_tags_app.update(cx, |app, cx| {
                                                let paths = app.tree.selected_files.iter().cloned().collect();
                                                app.edit_file_tags(paths, window, cx);
                                            });
                                        }),
                                )
                            })
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_EDIT_FILE_TAGS.get())
                                    .icon(IconName::Tag)
                                    .on_click(move |_, window, cx| {
                                        tags_app.update(cx, |app, cx| app.edit_file_tags(vec![tag_path.clone()], window, cx));
                                    }),
                            )
                            .when(
                                files::is_relevant(Path::new(&split.path)),
                                |menu| {
                                    menu.item(
                                        FolioMenuItem::new(crate::i18n::workspace::MENU_OPEN_IN_SPLIT.get())
                                            .icon(IconName::Columns2)
                                            .on_click(move |_, window, cx| {
                                                split_app.update(cx, |app, cx| {
                                                    app.open_reading_pane(&split, window, cx);
                                                })
                                            }),
                                    )
                                },
                            )
                            .when(user_project && files::is_tex(Path::new(&main)), |menu| {
                                menu.item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_SET_MAIN_FILE.get())
                                        .icon(IconName::Sparkles)
                                        .on_click(move |_, _, cx| {
                                            main_app.update(cx, |app, cx| {
                                                app.set_main_file(&main, cx);
                                            })
                                        }),
                                )
                            })
                            .separator()
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_RENAME.get())
                                    .icon(IconName::PencilLine)
                                    .on_click(move |_, window, cx| {
                                        rename_app.update(cx, |app, cx| {
                                            app.start_name(
                                                NameAction::RenameFile(rename.clone()),
                                                &name,
                                                window,
                                                cx,
                                            )
                                        })
                                    }),
                            )
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_DELETE.get())
                                    .icon(IconName::Trash)
                                    .danger()
                                    .on_click(move |_, window, cx| {
                                        delete_app.update(cx, |app, cx| app.delete_file(&delete, window, cx))
                                    }),
                            )
                    })
                    .into_any_element()
                })();
                let bounds = self.tree.tree_row_bounds.clone();
                div().id(SharedString::from(format!("tree-row-{row_path}"))).relative().flex_shrink_0()
                    .child(row)
                    .when(interactive, |row| {
                        row.when_some(left_gutter, |row, gutter| {
                            // Cover the blank indent left of the checkbox/chevron so pressing
                            // there starts marquee selection instead of dragging or opening the row.
                            row.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .bottom_0()
                                    .w(gutter)
                                    .cursor_default(),
                            )
                        })
                        .child(
                            canvas(move |area, window, _| {
                                let area = area.intersect(&window.content_mask().bounds);
                                if area.size.height > px(0.) && area.size.width > px(0.) {
                                    bounds.lock().expect("tree bounds").insert(row_path, (is_file, area));
                                }
                            }, |_, _, _, _| {}).absolute().top_0().left_0().size_full(),
                        )
                    })
            };
        let mut tree_rows = Vec::new();
        while let Some((path, folder)) = rows.next() {
            tree_rows.push(build_row(path, folder, true).into_any_element());
            if let Some(&(progress, opening)) = folds.get(path) {
                let mut children = Vec::new();
                while let Some((child, folder)) = rows.next_if(|(child, _)| Path::new(child).starts_with(path)) {
                    children.push(build_row(child, folder, opening));
                }
                if !children.is_empty() {
                    // The rows keep their normal size behind the clip. Its height moves the
                    // following siblings and defines which part of each child can be hit.
                    let height = children.len() as f32 * PROJECT_ROW_HEIGHT * progress;
                    let drawer = div().relative().flex().flex_col().flex_shrink_0()
                        .h(px(height)).overflow_hidden()
                        .children(children.into_iter().enumerate().map(|(i, row)| {
                            let reveal = (height / PROJECT_ROW_HEIGHT - i as f32).clamp(0., 1.);
                            row.opacity(0.55 + 0.45 * reveal)
                        }))
                        // Closing rows remain visible for the transition after losing their hit targets.
                        .when(!opening, |clip| clip.child(div().absolute().inset_0().block_mouse_except_scroll()));
                    tree_rows.push(drawer.into_any_element());
                }
            }
        }
        let palette = self.settings.theme.palette;
        let trash_open = self.trash.is_open();
        let active_space = if let Some(SidebarTarget::Space(kind)) = self.tree.pending_selection.as_deref() {
            *kind
        } else if self.projects.active_id().is_some() {
            SidebarSpaceKind::Project
        } else if self.projects.is_default() {
            SidebarSpaceKind::DefaultSpace
        } else {
            SidebarSpaceKind::LooseFiles
        };
        let loose_count = if self.projects.directory().is_none() {
            self.documents.tabs().len()
        } else {
            self.projects.loose_tab_count()
        };
        let text = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let active_bg = gpui_kit::rgb(palette.selection);
        let accent = gpui_kit::rgb(palette.accent);
        let on_accent = gpui_kit::rgb(palette.on_accent);
        let seg_track_bg = if palette.is_dark() {
            let mut c = gpui_kit::rgb(palette.text);
            c.a = 0.06;
            c
        } else {
            let mut c = gpui_kit::rgb(palette.text);
            c.a = 0.045;
            c
        };
        let space_selection = self.tree.space_selection.clone();
        let mut space_selection_layer = self
            .tree
            .space_selection
            .layer(active_space, palette.paper_surface())
            .radius(RADIUS.chip)
            .border(px(1.), palette.paper_border());
        if !palette.is_dark() {
            space_selection_layer = space_selection_layer.shadow(
                BoxShadow::new(px(0.), px(1.), hsla(0., 0., 0., 0.06)).blur_radius(px(2.)),
            );
        }

        let space_seg_btn = |id: &'static str, kind: SidebarSpaceKind, icon: IconName| {
            let active = active_space == kind;
            let space_selection = space_selection.clone();
            div()
                .id(id)
                .relative()
                .w(px(26.))
                .h(px(22.))
                .rounded(RADIUS.chip)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(if active { text } else { muted })
                .when(active, |btn| btn.child(space_selection.marker()))
                .when(!active, |btn| {
                    btn.hover(move |s| s.text_color(text))
                })
                .child(crate::ui::icon(icon).size(px(13.5)))
        };

        let project_seg_tip: SharedString = self
            .active_project_name()
            .map(SharedString::from)
            .unwrap_or_else(|| crate::i18n::workspace::SPACE_PROJECT.get().into());
        let project_seg = space_seg_btn(
            "sidebar-space-project",
            SidebarSpaceKind::Project,
            IconName::Folder,
        )
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(project_seg_tip.clone()).build(window, cx)
        })
        .on_click(cx.listener(|app, _, window, cx| {
            app.trash.dismiss();
            app.tree.pending_selection = None;
            if app.projects.active_id().is_some() {
                cx.notify();
                return;
            }
            if let Some(recent_id) = app
                .projects
                .recent_projects(1)
                .first()
                .map(|project| project.id.clone())
            {
                app.queue_sidebar_selection(SidebarTarget::Space(SidebarSpaceKind::Project), window, cx, move |app, window, cx| {
                    if app.projects.registered().iter().any(|project| project.id == recent_id) {
                        app.switch_project(&recent_id, window, cx);
                    }
                });
            } else {
                app.toggle_project_menu(window, cx);
            }
        }));

        let default_seg = space_seg_btn(
            "sidebar-space-default",
            SidebarSpaceKind::DefaultSpace,
            IconName::NotebookPen,
        )
        .tooltip(|window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(crate::i18n::workspace::DEFAULT_SPACE.get())
                .build(window, cx)
        })
        .on_click(cx.listener(|app, _, window, cx| {
            app.trash.dismiss();
            if app.projects.is_default() {
                app.tree.pending_selection = None;
                cx.notify();
                return;
            }
            app.queue_sidebar_selection(SidebarTarget::Space(SidebarSpaceKind::DefaultSpace), window, cx, Self::switch_to_default);
        }))
        .folio_context_menu({
            let app = cx.entity();
            move |menu, _, _| {
                let app = app.clone();
                menu.min_w(px(164.)).item(
                    FolioMenuItem::new(crate::i18n::workspace::MENU_NEW_DEFAULT_MD.get())
                        .icon(IconName::NotebookPen)
                        .on_click(move |_, window, cx| {
                            app.update(cx, |app, cx| {
                                app.trash.dismiss();
                                if let Err(error) = app.new_default_markdown(window, cx) {
                                    app.report(error, cx);
                                }
                            });
                        }),
                )
            }
        });

        let loose_badge = if loose_count > 9 {
            "9+".to_owned()
        } else {
            loose_count.to_string()
        };
        let is_loose_active = active_space == SidebarSpaceKind::LooseFiles;
        let loose_seg = space_seg_btn(
            "sidebar-space-loose",
            SidebarSpaceKind::LooseFiles,
            IconName::Files,
        )
        .when(loose_count > 0, |btn| {
            btn.child(
                div()
                    .absolute()
                    .top(px(-2.))
                    .right(px(-2.))
                    .min_w(px(13.))
                    .h(px(13.))
                    .px(px(3.))
                    .rounded_full()
                    .bg(if is_loose_active {
                        accent
                    } else {
                        gpui_kit::rgb(palette.border)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(9.))
                    .line_height(relative(1.))
                    .text_color(if is_loose_active { on_accent } else { text })
                    .child(loose_badge),
            )
        })
        .tooltip(|window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(crate::i18n::workspace::LOOSE_FILES.get())
                .build(window, cx)
        })
        .on_click(cx.listener(|app, _, window, cx| {
            app.trash.dismiss();
            if app.projects.directory().is_none() {
                app.tree.pending_selection = None;
                cx.notify();
                return;
            }
            app.queue_sidebar_selection(SidebarTarget::Space(SidebarSpaceKind::LooseFiles), window, cx, Self::switch_to_loose_files);
        }));

        let space_switcher_seg = div()
            .relative()
            .flex_shrink_0()
            .flex()
            .items_center()
            .p(px(2.))
            .gap(px(2.))
            .rounded(RADIUS.control)
            .bg(seg_track_bg)
            .child(space_selection_layer)
            .child(project_seg)
            .child(default_seg)
            .child(loose_seg);

        let footer_btn = |id: &'static str, icon: IconName, active: bool| {
            div()
                .id(id)
                .size(px(26.))
                .rounded(RADIUS.chip)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(if active { text } else { muted })
                .when(active, |btn| btn.bg(active_bg))
                .hover(move |s| s.bg(hover_bg).text_color(text))
                .active(|s| s.bg(rgb(crate::ui::PRESSED_BG)))
                .child(crate::ui::icon(icon).size(px(15.)))
        };

        let trash_bounds = self.tree.trash_bounds.clone();
        let attach_trash_drop = |el: Stateful<Div>| {
            el.on_drop(cx.listener(
                |app, dragged: &crate::terminal::DraggedPaths, window, cx| {
                    if dragged.1.is_none() {
                        app.report(crate::i18n::workspace::ERR_LOOSE_FILE_NO_DELETE.get(), cx);
                        return;
                    }
                    let Some(project) = app.projects.directory() else {
                        return;
                    };
                    if Some(project.id.as_str()) != dragged.1.as_deref() {
                        app.report(
                            crate::i18n::workspace::ERR_SOURCE_PROJECT_CHANGED.get(),
                            cx,
                        );
                        return;
                    }
                    let root = project.root_path();
                    let paths: Vec<String> = dragged
                        .0
                        .iter()
                        .filter_map(|path| {
                            path.strip_prefix(&root)
                                .ok()
                                .map(|path| path.to_string_lossy().replace('\\', "/"))
                        })
                        .collect();
                    if paths.len() == dragged.0.len() {
                        app.confirm_trash(paths, None, window, cx);
                    }
                },
            ))
            .on_drop(cx.listener(
                |app, dragged: &crate::terminal::DraggedFolder, window, cx| {
                    if app
                        .projects
                        .directory()
                        .is_none_or(|project| project.id != dragged.1)
                    {
                        app.report(
                            crate::i18n::workspace::ERR_SOURCE_PROJECT_CHANGED.get(),
                            cx,
                        );
                        return;
                    }
                    app.delete_folder(&dragged.0, window, cx);
                },
            ))
        };

        let sidebar_footer: AnyElement = if dragging_tree_item {
            let drag_tint = palette.accent_alpha(if palette.is_dark() { 0.16 } else { 0.10 });
            let drag_over_tint = palette.accent_alpha(if palette.is_dark() { 0.28 } else { 0.18 });
            div()
                .flex_shrink_0()
                .border_t_1()
                .border_color(gpui_kit::rgb(palette.divider))
                .px(SPACING.inline)
                .py(SPACING.inline_tight)
                .child(
                    attach_trash_drop(
                        div()
                            .id("trash-entry")
                            .relative()
                            .w_full()
                            .h(px(32.))
                            .rounded(RADIUS.control)
                            .bg(drag_tint)
                            .border_1()
                            .border_color(accent)
                            .text_color(accent)
                            .text_xs()
                            .font_medium()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(SPACING.inline)
                            .drag_over::<crate::terminal::DraggedPaths>(move |style, _, _, _| {
                                style.bg(drag_over_tint)
                            })
                            .drag_over::<crate::terminal::DraggedFolder>(move |style, _, _, _| {
                                style.bg(drag_over_tint)
                            })
                            .child(crate::ui::icon(IconName::Trash).size(px(14.)))
                            .child(crate::i18n::workspace::TRASH_DROP_HINT.get())
                            .child(
                                canvas(
                                    move |area, _, _| {
                                        *trash_bounds.lock().expect("trash bounds") = Some(area);
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .size_full(),
                            ),
                    ),
                )
                .into_any_element()
        } else {
            let secondary_view_active = self.graph.is_open() || self.database.is_open();
            let more_bounds = self.tree.more_menu_bounds.clone();
            let more_app = cx.entity();
            let prefs_active = self.show_preferences;
            let prefs_btn = div()
                .id("preferences")
                .flex_1()
                .min_w_0()
                .h(px(26.))
                .px(SPACING.inline)
                .rounded(RADIUS.chip)
                .flex()
                .items_center()
                .cursor_pointer()
                .text_color(if prefs_active { text } else { muted })
                .when(prefs_active, |btn| btn.bg(active_bg))
                .hover(move |s| s.bg(hover_bg).text_color(text))
                .active(|s| s.bg(rgb(crate::ui::PRESSED_BG)))
                .tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(
                        crate::i18n::workspace::SETTINGS_LABEL.get(),
                    )
                    .build(window, cx)
                })
                .on_click(cx.listener(|app, _, window, cx| {
                    app.trash.dismiss();
                    app.open_preferences(false, window, cx);
                }))
                .child(crate::ui::icon(IconName::Settings).size(px(15.)));
            let trash_btn = attach_trash_drop(
                footer_btn("trash-entry", IconName::Trash, trash_open)
                    .relative()
                    .flex_shrink_0()
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(
                            crate::i18n::workspace::TRASH_LABEL.get(),
                        )
                        .build(window, cx)
                    })
                    .child(
                        canvas(
                            move |area, _, _| {
                                *trash_bounds.lock().expect("trash bounds") = Some(area);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.close_project_menu(cx);
                        if app.trash.is_open() {
                            app.close_trash(window, cx);
                        } else {
                            app.open_trash(window, cx);
                        }
                    })),
            );
            let more_btn = div()
                .relative()
                .size(px(26.))
                .flex_shrink_0()
                .child(
                    canvas(
                        move |area, _, _| {
                            *more_bounds.lock().expect("more menu bounds") = Some(area);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .child(
                    Button::new("sidebar-more-views")
                        .ghost()
                        .compact()
                        .with_size(px(15.))
                        .size(px(26.))
                        .rounded(RADIUS.chip)
                        .when(secondary_view_active, |btn| btn.bg(active_bg))
                        .icon(crate::ui::icon(IconName::LayoutGrid).size(px(15.)))
                        .tooltip(crate::i18n::workspace::SIDEBAR_MORE_VIEWS.get())
                        .folio_dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, cx| {
                            let graph_open = more_app.read(cx).graph.is_open();
                            let database_open = more_app.read(cx).database.is_open();
                            let graph_app = more_app.clone();
                            let db_app = more_app.clone();
                            menu.min_w(px(184.))
                                .item(
                                    FolioMenuItem::new(
                                        crate::i18n::workspace::MENU_GLOBAL_GRAPH.get(),
                                    )
                                    .icon(IconName::ChartNetwork)
                                    .checked(graph_open)
                                    .on_click(move |_, window, cx| {
                                        graph_app.update(cx, |app, cx| {
                                            app.trash.dismiss();
                                            app.dismiss_sidebar_peek(cx);
                                            app.toggle_graph(window, cx);
                                        });
                                    }),
                                )
                                .item(
                                    FolioMenuItem::new(
                                        crate::i18n::workspace::MENU_PROJECT_DATABASE.get(),
                                    )
                                    .icon(IconName::Table2)
                                    .checked(database_open)
                                    .on_click(move |_, window, cx| {
                                        db_app.update(cx, |app, cx| {
                                            app.trash.dismiss();
                                            app.dismiss_sidebar_peek(cx);
                                            app.toggle_project_database(window, cx);
                                        });
                                    }),
                                )
                        }),
                )
                .when(secondary_view_active, |wrap| {
                    wrap.child(
                        div()
                            .absolute()
                            .top(px(3.))
                            .right(px(3.))
                            .size(px(5.))
                            .rounded_full()
                            .bg(accent),
                    )
                });
            div()
                .flex_shrink_0()
                .h(px(34.))
                .px(SPACING.inline_tight)
                .border_t_1()
                .border_color(gpui_kit::rgb(palette.divider))
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .child(prefs_btn)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .child(trash_btn)
                        .child(more_btn),
                )
                .into_any_element()
        };

        // A row inside a folder that is mid-fold is clipped by its drawer, so the
        // pill would float over the neighbours: drop it until the fold settles.
        let inside_moving_fold = |path: &str| {
            path.match_indices('/')
                .any(|(index, _)| folds.contains_key(&path[..index]))
        };
        let pill_color = gpui_kit::rgb(drag_palette.selection);
        let folder_pill = self.tree.focused_folder.clone().map(|selected| {
            let enabled = !inside_moving_fold(&selected);
            self.tree
                .folder_selection
                .layer(selected, pill_color)
                .radius(RADIUS.chip)
                .animated(false)
                .enabled(enabled)
        });
        let file_pill = (!active_path.is_empty()).then(|| {
            let enabled = !inside_moving_fold(&active_path);
            self.tree
                .file_selection
                .layer(active_path, pill_color)
                .radius(RADIUS.chip)
                .animated(false)
                .enabled(enabled)
        });
        div()
            .w_full()
            .min_w_0()
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .font_family(crate::ui::sans_font(&self.settings.interface_font))
            .text_size(px(self.settings.interface_font_size as f32))
            .child(
                div()
                    .px(SPACING.inset)
                    .pt(SPACING.stack_tight)
                    .pb(SPACING.inline_tight)
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline_tight)
                    .min_w_0()
                    .child(self.render_space_switcher_button("sidebar-space-switcher", cx))
                    .child(space_switcher_seg),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(SPACING.inset)
                    .pt(SPACING.inline_tight)
                    .flex_shrink_0()
                    .pb(SPACING.stack_tight)
                    .gap(SPACING.inline_tight)
                    .text_color(rgb(MUTED))
                    .child(self.render_tag_toggle(cx))
                            .child(self.render_new_file_split_button(cx))
                            .when(self.projects.directory().is_none(), |header| header.child(button("open-file", crate::i18n::workspace::OPEN_FILE.get()).on_click(
                                cx.listener(|app, _, window, cx| app.open_file_dialog(window, cx)),
                            )))
                            .when(self.projects.directory().is_some(), |header| {
                                header.child(
                                    crate::ui::control("refresh-files", IconName::RotateCcw)
                                        .tooltip(|window, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(crate::i18n::workspace::REFRESH_FILES_TOOLTIP.get())
                                                .build(window, cx)
                                        })
                                        .on_click(cx.listener(|app, _, window, cx| {
                                            match app.refresh_all_files(window, cx) {
                                                Ok(()) => {
                                                    app.tree.selected_files.retain(|path| {
                                                        app.tree.files.iter().any(|file| &file.path == path)
                                                    });
                                                    app.report(crate::i18n::workspace::FILES_REFRESHED.get(), cx);
                                                }
                                                Err(error) => app.report(error, cx),
                                            }
                                        })),
                                )
                            })
                            .child(button("find-file", "⌕").on_click(cx.listener(
                                |app, _, window, cx| app.find_file(&FindFile, window, cx),
                            ))),
            )
            .when(
                {
                    let search_sample = crate::ui::sample_disclosure(
                        "file-tree-search-fold",
                        self.tree.searching,
                        window,
                        cx,
                    );
                    self.tree.searching || search_sample.open > 0.001
                },
                |sidebar| {
                    let search_sample = crate::ui::sample_disclosure(
                        "file-tree-search-fold",
                        self.tree.searching,
                        window,
                        cx,
                    );
                    let search_row = div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .px(SPACING.inset)
                        .pb(SPACING.stack_tight)
                        .child(
                            div().flex_1().min_w_0().child(
                                crate::ui::SearchField::new("file-tree-search", &self.tree.search_input)
                                    .surface_bg(),
                            ),
                        )
                        .child(
                            crate::ui::control("close-file-search", IconName::Close)
                                .size(px(22.))
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.tree.searching = false;
                                    cx.notify();
                                })),
                        );
                    sidebar.child(crate::ui::disclosure_body(
                        "file-tree-search-body",
                        self.tree.searching,
                        search_sample,
                        search_row,
                        window,
                        cx,
                    ))
                },
            )
            // The toolbar stays above this viewport, even as the project's tree grows.
            .child(div().relative().flex_1().min_h_0().overflow_hidden()
                .children(folder_pill)
                .children(file_pill)
                .child(
                div().id("sidebar-content-scroll").flex().flex_col().size_full().overflow_y_scroll().pr(px(16.))
                .track_scroll(&self.tree.file_scroll)
            .children(self.render_tag_filter(cx))
            .when(!self.tags.is_editing(), |sidebar| sidebar.children(self.render_tag_panel(window, cx)))
            .when(!self.tree.selected_files.is_empty(), |sidebar| {
                let sel_count = self.tree.selected_files.len();
                let action_icon = |id, icon, color, hover, active| {
                    div().id(id).size(px(24.)).flex_shrink_0().flex().items_center()
                        .justify_center().cursor_pointer().text_color(rgb(color))
                        .hover(move |style| style.text_color(rgb(hover)))
                        .active(move |style| style.text_color(rgb(active)))
                        .child(crate::ui::icon(icon))
                };
                sidebar.child(crate::ui::popover_enter(
                    div()
                        .mx(SPACING.inline)
                        .mb(SPACING.inline)
                        .px(SPACING.inset_compact)
                        .py(SPACING.inline)
                        .rounded(RADIUS.card)
                        .bg(rgb(0xf7f6f3))
                        .border_1()
                        .border_color(rgb(0xe8e7e3))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline)
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .flex_shrink_0()
                                .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0x787774))
                                    .child(sel_count.to_string()),
                            ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .child(action_icon("batch-tags", IconName::Tag, 0x7d838b, 0x343a40, 0x1f2328)
                                    .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new(crate::i18n::workspace::BATCH_EDIT_TAGS_TOOLTIP.get()).build(window, cx))
                                    .on_click(cx.listener(|app, _, window, cx| {
                                        app.edit_file_tags(app.tree.selected_files.iter().cloned().collect(), window, cx);
                                    })))
                                .child(
                                    action_icon("batch-compile", IconName::Play, 0x454b53, 0x343a40, 0x1f2328)
                                        .tooltip(|window, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(
                                                crate::i18n::workspace::TOOLTIP_BATCH_COMPILE.get(),
                                            )
                                            .build(window, cx)
                                        })
                                        .on_click(cx.listener(|app, _, window, cx| {
                                            app.compile_selected(window, cx)
                                        })),
                                )
                                .child(
                                    action_icon("batch-delete", IconName::Trash, 0xcf1322, 0xbf2f37, 0xa8071a)
                                        .tooltip(|window, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(
                                                crate::i18n::common::DELETE.get(),
                                            )
                                            .build(window, cx)
                                        })
                                        .on_click(cx.listener(|app, _, window, cx| {
                                            app.delete_selected(window, cx)
                                        })),
                                )
                                .child(
                                    action_icon("clear-selection", IconName::Close, 0x7d838b, 0x343a40, 0x1f2328)
                                        .tooltip(|window, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(
                                                crate::i18n::workspace::TOOLTIP_CLEAR_SELECTION.get(),
                                            )
                                            .build(window, cx)
                                        })
                                        .on_click(cx.listener(|app, _, _, cx| {
                                            app.tree.selected_files.clear();
                                            cx.notify();
                                        })),
                                ),
                        ),
                    "file-tree-batch-bar-enter",
                    crate::ui::PopoverDirection::Down,
                ))
            })
            .child(
                // Preserve the tree's content height for the outer scroll handle. A zero
                // flex basis hides overflowing rows from its measured scroll extent.
                div().relative().flex().flex_col().flex_grow(1.).flex_shrink_0().child(div()
                    .id("file-tree-scroll")
                    .flex().flex_col().w_full().flex_grow(1.).flex_shrink_0()
                    .key_context("FolioFileTree")
                    .track_focus(&self.tree.file_tree_focus)
                    .on_action(cx.listener(Self::copy_file_path))
                    .on_action(cx.listener(Self::paste_to_file_tree))
                    .on_action(cx.listener(Self::edit_tags_from_tree))
                    .on_action(cx.listener(Self::delete_file_tree_item))
                    .on_action(cx.listener(Self::undo_file_delete))
                    .on_mouse_down(MouseButton::Left, cx.listener(|app, event: &MouseDownEvent, _, cx| {
                        if app.projects.directory().is_none() {
                            return;
                        }
                        app.tree.tree_drag = Some(TreeSelectionDrag {
                            start: event.position,
                            current: event.position,
                            original: if event.modifiers.control { app.tree.selected_files.clone() } else { BTreeSet::new() },
                            moved: false,
                        });
                        cx.notify();
                    }))
                    .on_mouse_move(cx.listener(|app, event: &MouseMoveEvent, _, cx| {
                        if cx.has_active_drag() {
                            if app.tree.tree_drag.take().is_some() { cx.notify(); }
                            return;
                        }
                        let Some(drag) = app.tree.tree_drag.as_mut() else { return; };
                        if !event.dragging() { return; }
                        drag.current = event.position;
                        if (drag.current - drag.start).magnitude() > 3.0 { drag.moved = true; }
                        if drag.moved {
                            let selection = drag.bounds();
                            app.tree.selected_files = drag.original.clone();
                            // Bounds are measured in window coordinates, including the scroll offset.
                            for (path, (is_file, bounds)) in app.tree.tree_row_bounds.lock().expect("tree bounds").iter() {
                                if *is_file && selection.intersects(bounds) { app.tree.selected_files.insert(path.clone()); }
                            }
                        }
                        cx.notify();
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|app, _, _, cx| {
                        if let Some(drag) = app.tree.tree_drag.take() {
                            if !drag.moved {
                                app.tree.selected_files = drag.original;
                                app.tree.focused_folder = None;
                                app.tree.focused_file = None;
                            }
                            cx.notify();
                        }
                    }))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|app, _, _, cx| {
                        if app.tree.tree_drag.take().is_some() { cx.notify(); }
                    }))
                    .on_click(cx.listener(|app, _, window, cx| {
                        let changed = app.tree.focused_folder.take().is_some()
                            || app.tree.focused_file.take().is_some();
                        if changed {
                            cx.notify();
                        }
                        app.tree.file_tree_focus.focus(window, cx);
                    }))
                    .when(no_tag_results, |tree| {
                        tree.child(
                            div()
                                .px(SPACING.inset)
                                .py(SPACING.stack_tight)
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(crate::i18n::workspace::NO_MATCHING_FILES.get()),
                        )
                    })
                    .children(tree_rows)
                    .when(dragging_tree_item, |tree| {
                        let hover = self.tree.drop_hover.clone();
                        let rows = self.tree.tree_row_bounds.clone();
                        tree.child(canvas(|_, _, _| (), move |_, _, window, cx| {
                            let hover = hover.borrow();
                            // Paint after the rows resolve the active drop target. The
                            // existing clipped bounds keep the mask inside the visible subtree.
                            let Some(target) = hover.as_ref() else {
                                return;
                            };
                            let rows = rows.lock().expect("tree bounds");
                            let neutral = gpui_kit::rgb(drag_palette.text);
                            if !target.directory.is_empty() {
                                let directory = Path::new(&target.directory);
                                let scope = rows.iter()
                                    .filter(|(path, _)| Path::new(path.as_str()).starts_with(directory))
                                    .map(|(_, (_, bounds))| *bounds)
                                    .reduce(|scope, row| scope.union(&row));
                                if let Some(scope) = scope {
                                    let tint = neutral.opacity(0.055).into();
                                    window.paint_drop_shadows(scope, Corners::all(px(9.)), &[
                                        BoxShadow::new(px(0.), px(0.), tint).blur_radius(px(3.)),
                                    ]);
                                }
                            }
                            let inset = px(4.);
                            if let Some((_, row)) = rows.get(&target.row)
                                && row.size.height > inset * 2.
                                && row.size.width > inset * 2.
                            {
                                let progress = (target.started.elapsed().as_secs_f32() / 0.10).min(1.);
                                let strength = if cx.reduce_motion() { 1. } else { 1. - (1. - progress).powi(2) };
                                if strength < 1. {
                                    window.request_animation_frame();
                                }
                                // A blurred fill gives the inset highlight a soft edge
                                // without drawing a hard border or blurring row content.
                                let tint = neutral.opacity(0.055 + 0.03 * strength).into();
                                window.paint_drop_shadows(row.inset(inset), Corners::all(px(6.)), &[
                                    BoxShadow::new(px(0.), px(0.), tint).blur_radius(px(2.)),
                                ]);
                            }
                        }).absolute().inset_0())
                    })
                    .when(self.projects.directory().is_some(), |tree| {
                        let root_menu_app = cx.entity();
                        // Empty space belongs to the root; folder rows retain their own drop targets.
                        let root_target = self.tree_drop_target(div().id("project-root-drop"), "", false, drag_palette, cx);
                        tree.child(root_target.relative()
                            .flex_grow(1.).h(px(48.)).flex_shrink_0()
                            .on_click(cx.listener(|app, _, window, cx| {
                                // Selection updates (including preserving marquee drags and Ctrl+clicks)
                                // are finalized by file-tree-scroll's mouse_up handler.
                                cx.stop_propagation();
                                app.tree.file_tree_focus.focus(window, cx);
                            }))
                            .folio_context_menu(move |menu, _, _| {
                                let paste_app = root_menu_app.clone();
                                let db_app = root_menu_app.clone();
                                Self::populate_new_menu(menu, root_menu_app.clone(), None, true)
                                    .separator()
                                    .item(
                                        FolioMenuItem::new(crate::i18n::workspace::MENU_OPEN_PROJECT_DATABASE.get())
                                            .icon(IconName::Table2)
                                            .on_click(move |_, window, cx| {
                                                db_app.update(cx, |app, cx| {
                                                    app.open_instant_folder_database(None, window, cx);
                                                });
                                            }),
                                    )
                                    .item(
                                        FolioMenuItem::new(crate::i18n::workspace::MENU_PASTE_IMAGE.get())
                                            .icon(IconName::Image)
                                            .on_click(move |_, window, cx| {
                                                paste_app.update(cx, |app, cx| {
                                                    app.paste_into_folder("", false, window, cx)
                                                })
                                            }),
                                    )
                            }))
                    })
                    .when(self.projects.directory().is_none(), |tree| tree.child(div().h(px(48.)).flex_shrink_0())))
                    .when_some(self.tree.tree_drag.as_ref().filter(|drag| drag.moved).map(TreeSelectionDrag::bounds), |area, selection| {
                        area.child(canvas(|_, _, _| (), move |_, _, window, _| {
                            window.paint_quad(quad(
                                selection,
                                px(3.),
                                accent.opacity(0.12),
                                px(1.),
                                accent.opacity(0.55),
                                BorderStyle::default(),
                            ));
                        }).absolute().top_0().left_0().size_full())
                    }),
            ))
                .child(div().absolute().top(px(20.)).bottom(px(20.)).left_0().right_0().child(
                    crate::ui::scrollbar_vertical(&self.tree.file_scroll),
                )))
            .child(sidebar_footer)
            .into_any_element()
    }
}
