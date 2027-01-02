//! File tree CRUD, drag/drop move, external import, clipboard paste, trash, and name dialog.

use std::{
    collections::{BTreeSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    io,
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};

use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    prelude::FluentBuilder,
    *,
};

use super::{
    NameAction, SidebarTarget, TreeClipboard, TreeClipboardEntry, TreeClipboardMode, TreeDropHover,
};
use crate::{
    files,
    ui::{
        FolioDropdownMenuExt, FolioMenuItem, FolioTooltipExt, RADIUS, SPACING, with_folio_tooltip,
    },
    workspace::{
        CopyFilePath, CopyFileTreeItem, CutFileTreeItem, DeleteFileTreeItem, DuplicateFileTreeItem,
        FindFile, PasteToFileTree, RenameFileTreeItem, Workspace, button,
        dialogs::{Dialog, DialogButtons},
    },
};

#[derive(Clone, Copy)]
pub(super) struct CreatablePreset {
    pub(super) ext: &'static str,
    pub(super) sample_path: &'static str,
    pub(super) menu_label: &'static str,
    pub(super) submenu_label: crate::i18n::BiText,
}

pub(super) const CREATABLE_PRESETS: &[CreatablePreset] = &[
    CreatablePreset {
        ext: "md",
        sample_path: "untitled.md",
        menu_label: ".md",
        submenu_label: crate::i18n::workspace::MENU_NEW_NOTE,
    },
    CreatablePreset {
        ext: "canvas",
        sample_path: "untitled.canvas",
        menu_label: ".canvas",
        submenu_label: crate::i18n::workspace::MENU_NEW_SUB_CANVAS,
    },
    CreatablePreset {
        ext: "base",
        sample_path: "untitled.base",
        menu_label: ".base",
        submenu_label: crate::i18n::workspace::MENU_NEW_SUB_BASE,
    },
    CreatablePreset {
        ext: "tex",
        sample_path: "untitled.tex",
        menu_label: ".tex",
        submenu_label: crate::i18n::workspace::MENU_NEW_SUB_TEX,
    },
    CreatablePreset {
        ext: "drawio",
        sample_path: "untitled.drawio",
        menu_label: ".drawio",
        submenu_label: crate::i18n::workspace::MENU_NEW_SUB_DRAWIO,
    },
    CreatablePreset {
        ext: "bib",
        sample_path: "untitled.bib",
        menu_label: ".bib",
        submenu_label: crate::i18n::workspace::MENU_NEW_SUB_BIB,
    },
    CreatablePreset {
        ext: "txt",
        sample_path: "untitled.txt",
        menu_label: ".txt",
        submenu_label: crate::i18n::workspace::MENU_NEW_SUB_TXT,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PasteSourceKind {
    None,
    Internal,
    ExternalFiles,
    Image,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OsPasteKind {
    None,
    ExternalFiles,
    Image,
}

fn os_clipboard_fingerprint(item: &ClipboardItem) -> u64 {
    let mut hasher = DefaultHasher::new();
    for entry in item.entries() {
        match entry {
            ClipboardEntry::ExternalPaths(paths) => {
                1u8.hash(&mut hasher);
                paths.paths().hash(&mut hasher);
            }
            ClipboardEntry::Image(image) => {
                2u8.hash(&mut hasher);
                image.format.hash(&mut hasher);
                image.bytes.len().hash(&mut hasher);
                let sample = &image.bytes[..image.bytes.len().min(256)];
                sample.hash(&mut hasher);
            }
            ClipboardEntry::String(text) => {
                3u8.hash(&mut hasher);
                text.text.hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

fn os_clipboard_paste_kind(item: &ClipboardItem) -> OsPasteKind {
    let mut has_image = false;
    for entry in item.entries() {
        match entry {
            ClipboardEntry::ExternalPaths(paths) if !paths.paths().is_empty() => {
                return OsPasteKind::ExternalFiles;
            }
            ClipboardEntry::Image(_) => {
                has_image = true;
            }
            ClipboardEntry::String(text)
                if !has_image && crate::image::clipboard::extract_svg_text(&text.text).is_some() =>
            {
                has_image = true;
            }
            _ => {}
        }
    }
    if has_image {
        OsPasteKind::Image
    } else {
        OsPasteKind::None
    }
}

pub(super) fn effective_paste_source(
    project_id: &str,
    tree_clip: Option<&TreeClipboard>,
    os_clip: Option<&ClipboardItem>,
) -> PasteSourceKind {
    let os_kind = os_clip.map_or(OsPasteKind::None, os_clipboard_paste_kind);
    let os_fp = os_clip.map(os_clipboard_fingerprint);
    if let Some(clip) = tree_clip
        && clip.project_id == project_id
        && !clip.entries.is_empty()
    {
        // A newer OS screenshot or external file copy overrides an older internal copy.
        if os_kind != OsPasteKind::None && os_fp != clip.os_fingerprint {
            return match os_kind {
                OsPasteKind::ExternalFiles => PasteSourceKind::ExternalFiles,
                OsPasteKind::Image => PasteSourceKind::Image,
                OsPasteKind::None => PasteSourceKind::None,
            };
        }
        return PasteSourceKind::Internal;
    }
    match os_kind {
        OsPasteKind::ExternalFiles => PasteSourceKind::ExternalFiles,
        OsPasteKind::Image => PasteSourceKind::Image,
        OsPasteKind::None => PasteSourceKind::None,
    }
}

fn entry_display_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_owned())
}

pub(in crate::workspace) fn new_file_menu_item(label: &'static str, icon: impl Fn() -> AnyElement + 'static) -> FolioMenuItem {
    FolioMenuItem::new(label).custom_icon(move |_, _| icon())
}

pub(in crate::workspace) fn copy_file_contents_item(app: Entity<Workspace>, path: PathBuf) -> FolioMenuItem {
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
    pub(in crate::workspace) fn apply_tree_filter(&mut self, cx: &App) {
        self.tree.tree_drag = None;
        self.tree.focused_folder = None;
        self.tree.tag_collapsed_folders.clear();
        self.tree.folder_folds.clear();
        self.prune_tag_selection(cx);
    }

    pub(in crate::workspace) fn prune_tag_selection(&mut self, cx: &App) {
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

    pub(in crate::workspace) fn render_name_dialog(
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

    pub(in crate::workspace) fn start_rename_project(
        &mut self,
        id: String,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_name(NameAction::RenameProject(id), name, window, cx);
    }

    pub(in crate::workspace) fn start_rename_file(
        &mut self,
        path: String,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_name(NameAction::RenameFile(path), name, window, cx);
    }

    pub(super) fn start_name(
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

    pub(in crate::workspace) fn move_project_files(&mut self, relatives: &[String], folder: &str, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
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

    pub(super) fn move_tree_files(&mut self, dragged: &crate::terminal::DraggedPaths, folder: &str, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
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

    pub(super) fn move_tree_folder(&mut self, dragged: &crate::terminal::DraggedFolder, folder: &str, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        let project = self.projects.directory().ok_or_else(|| io::Error::other(crate::i18n::workspace::ERR_SELECT_SOURCE_PROJECT.get()))?;
        if dragged.1 != project.id {
            return Err(io::Error::other(crate::i18n::workspace::ERR_MOVE_SAME_PROJECT_FOLDER_ONLY.get()));
        }
        self.move_folder_into_folder(&dragged.0, folder, window, cx).map(|_| ())
    }

    pub(super) fn move_folder_into_folder(
        &mut self,
        source: &str,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<String> {
        let project = self.projects.directory().ok_or_else(|| {
            io::Error::other(crate::i18n::workspace::ERR_SELECT_SOURCE_PROJECT.get())
        })?;
        if self.build.is_busy() {
            return Err(io::Error::other(
                crate::i18n::workspace::ERR_WAIT_BUILD_MOVE_FOLDER.get(),
            ));
        }
        let root = project.root_path();
        let renamed = files::move_folder_into(&root, source, folder)?;
        if renamed == source {
            return Ok(renamed);
        }
        self.relocate_folder_state(source, &renamed, window, cx);
        self.tree.focused_folder = Some(renamed.clone());
        self.expand_ancestors(&renamed);
        // Folder-local .folio stores move with the directory.
        self.tree.apply_folder_relocate(source, &renamed);
        self.documents.record_local_tree_path(&root.join(source));
        self.documents.record_local_folder(&root, &renamed);
        let relocated = [(source.to_owned(), renamed.clone())];
        self.relocate_document_references(&relocated, true, window, cx);
        self.mark_cards_dirty(cx);
        self.mark_graph_dirty(cx);
        self.build.invalidate_compile_target();
        self.projects.save()?;
        self.remember_session()?;
        if !cx.reduce_motion() {
            self.tree.folder_landing = Some((renamed.clone(), Instant::now()));
        }
        self.tree.file_tree_focus.focus(window, cx);
        cx.notify();
        Ok(renamed)
    }

    /// Copy native file drops, clipboard files, and local file picker imports through the
    /// same project destination rules (auto-numbering collisions without overwriting).
    pub(super) fn import_external_files(
        &mut self,
        paths: &[PathBuf],
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        self.import_external_files_with_options(paths, folder, false, window, cx)
    }

    pub(in crate::workspace) fn import_local_files_dialog(
        &mut self,
        folder: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let retry_folder = folder.clone();
        match self.ensure_creatable_workspace(window, cx, move |app, window, cx| {
            app.import_local_files_dialog(retry_folder, window, cx);
        }) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                self.report(error, cx);
                return;
            }
        }
        let target_project_id = self.projects.directory().map(|p| p.id.clone());
        let target_folder = folder.unwrap_or_default();
        let supported = files::supported_dialog_extensions();
        let supported_refs: Vec<&str> = supported.iter().map(String::as_str).collect();
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_title(crate::i18n::workspace::DIALOG_IMPORT_LOCAL_TITLE.get())
            .add_filter(
                crate::i18n::workspace::DIALOG_SUPPORTED_FILES.get(),
                &supported_refs,
            );
        self.dialogs.set_native_open(true);
        cx.spawn_in(window, async move |this, cx| {
            let picked = dialog.pick_files().await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.dialogs.set_native_open(false);
                let Some(files_picked) = picked else {
                    return;
                };
                if files_picked.is_empty() {
                    return;
                }
                if app.projects.directory().map(|p| p.id.as_str()) != target_project_id.as_deref() {
                    app.report(crate::i18n::workspace::ERR_SOURCE_PROJECT_CHANGED.get(), cx);
                    return;
                }
                let paths: Vec<PathBuf> = files_picked
                    .into_iter()
                    .map(|handle| handle.path().to_path_buf())
                    .collect();
                if let Err(error) = app.import_external_files_with_options(
                    &paths,
                    &target_folder,
                    true,
                    window,
                    cx,
                ) {
                    app.report(error, cx);
                }
            });
        })
        .detach();
    }

    fn import_external_files_with_options(
        &mut self,
        paths: &[PathBuf],
        folder: &str,
        open_single: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let Some(project) = self.projects.directory() else {
            return Ok(());
        };
        let root = project.root_path();
        let destination = files::project_path(&root, if folder.is_empty() { "." } else { folder })?;
        // Validate every source before copying anything.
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
        }

        let mut count = 0;
        let mut visible = BTreeSet::new();
        let copied = paths.iter().try_for_each(|source| -> io::Result<()> {
            let name = source
                .file_name()
                .expect("absolute file has a name")
                .to_string_lossy()
                .into_owned();
            // Publish only a complete file, auto-numbering collisions without clobbering.
            let mut staged = tempfile::NamedTempFile::new_in(&destination)?;
            io::copy(&mut std::fs::File::open(source)?, staged.as_file_mut())?;
            let persisted_target = loop {
                let target = files::unique_import_file_target(&destination, &name)?;
                match staged.persist_noclobber(&target) {
                    Ok(_) => break target,
                    Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                        staged = error.file;
                    }
                    Err(error) => return Err(error.error),
                }
            };
            count += 1;
            let relative = Path::new(folder).join(
                persisted_target
                    .file_name()
                    .expect("import target has name"),
            );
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
        let single_rel = (open_single && visible.len() == 1)
            .then(|| visible.first().cloned())
            .flatten();
        self.tree.focused_file = visible.first().cloned();
        self.tree.focused_folder = None;
        self.tree.selected_files = visible;
        self.tree.file_tree_focus.focus(window, cx);
        cx.notify();
        copied?;
        refreshed?;
        if let Some(rel) = single_rel {
            let file = files::ProjectFile {
                kind: files::FileKind::for_open_path(Path::new(&rel)),
                path: rel,
            };
            self.open_file(&file, window, cx)?;
        }
        self.report(crate::i18n::workspace::report_imported_files(count), cx);
        Ok(())
    }

    /// A row's drop destination is the folder it represents or the parent of its file.
    pub(super) fn tree_drop_target(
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

    pub(in crate::workspace) fn expand_ancestors(&mut self, relative: &str) {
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

    pub(in crate::workspace) fn reveal_file_in_tree(&mut self, rel_path: &str, cx: &mut Context<Self>) {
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

    pub(in crate::workspace) fn new_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        let folder = self.tree.focused_folder.clone();
        self.new_preset_in("md", folder.as_deref(), window, cx)
    }

    pub(in crate::workspace) fn new_markdown_split(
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
        let (file, handle) = files::create_markdown_in(&root, None)?;
        let stamp = self.settings.recycle_unused_documents.then(|| files::NewFileStamp::read(&handle)).transpose()?;
        drop(handle);
        self.tree.insert_file(file.clone());
        if files::is_card_markdown_path(&file.path) {
            self.mark_cards_dirty(cx);
        }
        self.documents.record_local_tree_path(&root.join(&file.path));
        self.mark_graph_dirty(cx);
        self.mark_database_dirty(cx);
        self.schedule_rag_sync();
        self.expand_ancestors(&file.path);
        self.open_reading_pane_with_width(&file, initial_width, window, cx);
        self.documents.register_new_file(&file.path, stamp);
        Ok(())
    }

    pub(in crate::workspace) fn new_default_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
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

    pub(super) fn ensure_creatable_workspace(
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

    pub(super) fn new_preset_in(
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
        let mut stamp = None;
        let file = match ext {
            "md" | "txt" | "bib" | "tex" => {
                let (file, handle) = if ext == "md" {
                    files::create_markdown_in(&root, folder)?
                } else {
                    files::create_untitled_open(&root, folder, |n| crate::i18n::workspace::untitled_ext(ext, n))?
                };
                if self.settings.recycle_unused_documents {
                    stamp = Some(files::NewFileStamp::read(&handle)?);
                }
                file
            }
            "canvas" => crate::workspace::documents::create_canvas_in(
                &root, folder, crate::i18n::workspace::untitled_canvas,
            )?,
            "base" => crate::workspace::documents::create_base_in(
                &root, folder, crate::i18n::workspace::untitled_base,
            )?,
            "drawio" => files::create_drawio_in(&root, folder)?,
            _ => files::create_untitled_in(&root, folder, |n| {
                crate::i18n::workspace::untitled_ext(ext, n)
            })?,
        };
        self.tree.insert_file(file.clone());
        if files::is_card_markdown_path(&file.path) {
            self.mark_cards_dirty(cx);
        }
        self.documents.record_local_tree_path(&root.join(&file.path));
        self.expand_ancestors(&file.path);
        self.mark_graph_dirty(cx);
        self.mark_database_dirty(cx);
        if files::is_tex(Path::new(&file.path)) {
            self.build.invalidate_compile_target();
        }
        self.schedule_rag_sync();
        self.open_file(&file, window, cx)?;
        self.documents.register_new_file(&file.path, stamp);
        Ok(())
    }

    /// Both menus use the directory chosen by their trigger. No folder means the root,
    /// even when a child folder still has focus.
    pub(in crate::workspace) fn populate_new_menu(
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
        Self::append_import_menu_items(
            menu.separator()
                .label(crate::i18n::workspace::MENU_IMPORT_SECTION.get()),
            app,
            folder,
        )
    }

    fn append_import_menu_items(
        menu: crate::ui::FolioMenu,
        app: Entity<Self>,
        folder: Option<String>,
    ) -> crate::ui::FolioMenu {
        let local_app = app.clone();
        let local_folder = folder.clone();
        let url_app = app.clone();
        let url_folder = folder.clone();
        let scholar_app = app;
        let scholar_folder = folder;
        menu.item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_IMPORT_LOCAL.get())
                .icon(IconName::FolderOpen)
                .on_click(move |_, window, cx| {
                    local_app.update(cx, |app, cx| {
                        app.import_local_files_dialog(local_folder.clone(), window, cx);
                    });
                }),
        )
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_IMPORT_URL.get())
                .icon(IconName::Globe)
                .on_click(move |_, window, cx| {
                    url_app.update(cx, |app, cx| {
                        app.open_url_import_modal(url_folder.clone(), window, cx);
                    });
                }),
        )
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_IMPORT_SCHOLAR.get())
                .icon(IconName::BookOpenText)
                .on_click(move |_, window, cx| {
                    scholar_app.update(cx, |app, cx| {
                        app.open_scholar_import_modal(scholar_folder.clone(), window, cx);
                    });
                }),
        )
    }

    /// Context-menu create section shared by folders and the project root empty area:
    /// primary `.md` note, new folder, remaining formats under "New Other >",
    /// and import sources under "Import >".
    pub(super) fn populate_new_menu_grouped(
        menu: crate::ui::FolioMenu,
        app: Entity<Self>,
        folder: Option<String>,
    ) -> crate::ui::FolioMenu {
        let md_app = app.clone();
        let md_folder = folder.clone();
        let folder_app = app.clone();
        let folder_prefix = folder
            .as_ref()
            .map_or_else(String::new, |folder| format!("{folder}/"));
        let other_app = app.clone();
        let other_folder = folder.clone();
        let import_app = app;
        let import_folder = folder;
        menu.item(
            new_file_menu_item(crate::i18n::workspace::MENU_NEW_NOTE.get(), || {
                crate::ui::file_icon("untitled.md", false, false)
            })
            .on_click(move |_, window, cx| {
                md_app.update(cx, |app, cx| {
                    if let Some(dir) = &md_folder {
                        app.tree.focused_folder = Some(dir.clone());
                    }
                    if let Err(error) = app.new_preset_in("md", md_folder.as_deref(), window, cx) {
                        app.report(error, cx);
                    }
                });
            }),
        )
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_NEW_FOLDER.get())
                .icon(IconName::FolderPlus)
                .on_click(move |_, window, cx| {
                    folder_app.update(cx, |app, cx| {
                        app.start_name(NameAction::CreateFolder, &folder_prefix, window, cx)
                    });
                }),
        )
        .item(
            FolioMenuItem::submenu(
                crate::i18n::workspace::MENU_NEW_OTHER.get(),
                move |mut sub| {
                    sub = sub.min_w(px(184.));
                    for preset in CREATABLE_PRESETS.iter().skip(1) {
                        let preset_app = other_app.clone();
                        let preset_folder = other_folder.clone();
                        let ext = preset.ext;
                        let sample_path = preset.sample_path;
                        sub = sub.item(
                            new_file_menu_item(preset.submenu_label.get(), move || {
                                crate::ui::file_icon(sample_path, ext == "drawio", false)
                            })
                            .on_click(move |_, window, cx| {
                                preset_app.update(cx, |app, cx| {
                                    if let Some(dir) = &preset_folder {
                                        app.tree.focused_folder = Some(dir.clone());
                                    }
                                    if let Err(error) =
                                        app.new_preset_in(ext, preset_folder.as_deref(), window, cx)
                                    {
                                        app.report(error, cx);
                                    }
                                });
                            }),
                        );
                    }
                    sub
                },
            )
            .icon(IconName::Plus),
        )
        .item(
            FolioMenuItem::submenu(
                crate::i18n::workspace::MENU_IMPORT_SECTION.get(),
                move |sub| {
                    let local_app = import_app.clone();
                    let local_folder = import_folder.clone();
                    let url_app = import_app.clone();
                    let url_folder = import_folder.clone();
                    let scholar_app = import_app.clone();
                    let scholar_folder = import_folder.clone();
                    sub.min_w(px(196.))
                        .item(
                            FolioMenuItem::new(crate::i18n::workspace::MENU_IMPORT_LOCAL.get())
                                .icon(IconName::FolderOpen)
                                .on_click(move |_, window, cx| {
                                    local_app.update(cx, |app, cx| {
                                        app.import_local_files_dialog(
                                            local_folder.clone(),
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )
                        .item(
                            FolioMenuItem::new(crate::i18n::workspace::MENU_IMPORT_URL.get())
                                .icon(IconName::Globe)
                                .on_click(move |_, window, cx| {
                                    url_app.update(cx, |app, cx| {
                                        app.open_url_import_modal(
                                            url_folder.clone(),
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )
                        .item(
                            FolioMenuItem::new(crate::i18n::workspace::MENU_IMPORT_SCHOLAR.get())
                                .icon(IconName::BookOpenText)
                                .on_click(move |_, window, cx| {
                                    scholar_app.update(cx, |app, cx| {
                                        app.open_scholar_import_modal(
                                            scholar_folder.clone(),
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )
                },
            )
            .icon(IconName::Download),
        )
    }

    pub(super) fn paste_menu_item(
        app: Entity<Self>,
        target_folder: String,
        cx: &App,
    ) -> FolioMenuItem {
        let paste_kind = {
            let app_ref = app.read(cx);
            app_ref.projects.directory().map_or(PasteSourceKind::None, |project| {
                let os_clip = cx.read_from_clipboard();
                effective_paste_source(&project.id, app_ref.tree.clipboard.as_ref(), os_clip.as_ref())
            })
        };
        let (label, icon) = match paste_kind {
            PasteSourceKind::Image => (crate::i18n::workspace::MENU_PASTE_IMAGE.get(), IconName::Image),
            _ => (crate::i18n::workspace::MENU_PASTE.get(), IconName::ClipboardPaste),
        };
        FolioMenuItem::new(label)
            .icon(icon)
            .shortcut("Ctrl+V")
            .disabled(paste_kind == PasteSourceKind::None)
            .on_click(move |_, window, cx| {
                app.update(cx, |app, cx| {
                    app.paste_into_folder(&target_folder, window, cx)
                });
            })
    }

    pub(super) fn copy_path_submenu(
        app: Entity<Self>,
        full_path: PathBuf,
        relative_path: String,
        display_name: String,
        file_kind: Option<files::FileKind>,
    ) -> FolioMenuItem {
        let is_file = file_kind.is_some();
        let full_str = full_path.to_string_lossy().into_owned();
        let title = if is_file {
            crate::i18n::workspace::MENU_COPY_CONTENT_AND_PATH.get()
        } else {
            crate::i18n::workspace::MENU_COPY_PATH_SUBMENU.get()
        };
        let name_label = if is_file {
            crate::i18n::workspace::MENU_COPY_FILE_NAME.get()
        } else {
            crate::i18n::workspace::MENU_COPY_NAME.get()
        };
        FolioMenuItem::submenu(title, move |sub| {
            let full_for_copy = full_str.clone();
            let rel_for_copy = relative_path.clone();
            let name_for_copy = display_name.clone();
            let has_content_copy = file_kind
                .is_some_and(|kind| kind.is_text() || kind == files::FileKind::Image);
            sub.min_w(px(196.))
                .item(
                    FolioMenuItem::new(crate::i18n::workspace::MENU_COPY_FULL_PATH.get())
                        .shortcut("Shift+Alt+C")
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(full_for_copy.clone()));
                        }),
                )
                .item(
                    FolioMenuItem::new(crate::i18n::workspace::MENU_COPY_RELATIVE_PATH.get())
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(rel_for_copy.clone()));
                        }),
                )
                .item(
                    FolioMenuItem::new(name_label).on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(name_for_copy.clone()));
                    }),
                )
                .when(has_content_copy, |sub| sub.separator())
                .when(file_kind == Some(files::FileKind::Image), |sub| {
                    sub.item(crate::image::clipboard::CopyImage::File(full_path.clone()).menu_item())
                })
                .when(file_kind.is_some_and(files::FileKind::is_text), |sub| {
                    sub.item(copy_file_contents_item(app.clone(), full_path.clone()))
                })
        })
        .icon(IconName::Copy)
    }

    pub(super) fn render_new_file_split_button(&self, cx: &Context<Self>) -> AnyElement {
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
                    .folio_tooltip(
                        "file-tree-tools",
                        crate::i18n::workspace::MENU_NEW_MARKDOWN.get(),
                    )
                    .on_click(move |_, window, cx| {
                        md_app.update(cx, |app, cx| {
                            if let Err(error) = app.new_markdown(window, cx) {
                                app.report(error, cx);
                            }
                        });
                    }),
            )
            .child(div().w(px(1.)).h(px(14.)).bg(gpui_kit::rgb(crate::theme::palette().divider)))
            .child(with_folio_tooltip(
                "new-file-menu-tip",
                "file-tree-tools",
                crate::i18n::workspace::TOOLTIP_NEW_FILE_MENU.get(),
                Button::new("new-file-menu")
                    .ghost()
                    .compact()
                    .with_size(px(12.))
                    .w(px(20.))
                    .h(px(27.))
                    .rounded_l_none()
                    .icon(crate::ui::icon(IconName::ChevronDown).size(px(12.)))
                    .accessibility_label(crate::i18n::workspace::TOOLTIP_NEW_FILE_MENU.get())
                    .folio_dropdown_menu(move |menu, _, cx| {
                        let app = menu_app.read(cx);
                        Self::populate_new_menu(
                            menu,
                            menu_app.clone(),
                            app.tree.focused_folder.clone(),
                            app.projects.directory().is_some(),
                        )
                    }),
            ))
            .into_any_element()
    }

    pub(super) fn apply_name(&mut self, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        let name = self.tree.name_input.read(cx).value().trim().to_owned();
        match self.tree.name_action.clone().expect("modal has action") {
            NameAction::CreateFolder => {
                let root = self.projects.directory().expect("folder creation has a directory").root_path();
                files::create_folder(&root, &name)?;
                let created = name
                    .trim()
                    .trim_matches(['/', '\\'])
                    .replace('\\', "/");
                self.tree.insert_folder(&created);
                self.documents.record_local_folder(&root, &created);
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
                    self.tree.apply_folder_relocate(&folder_path, &renamed);
                    self.documents.record_local_tree_path(&root.join(&folder_path));
                    self.documents.record_local_folder(&root, &renamed);
                    let relocated = [(folder_path, renamed)];
                    self.relocate_document_references(&relocated, true, window, cx);
                    self.mark_graph_dirty(cx);
                    self.build.invalidate_compile_target();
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
    pub(in crate::workspace) fn delete_files(&mut self, paths: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_trash(paths, None, window, cx);
    }

    pub(in crate::workspace) fn delete_file(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_trash(vec![path.to_owned()], None, window, cx);
    }

    pub(super) fn delete_folder(&mut self, folder: &str, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(in crate::workspace) fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tree.selected_files.is_empty() || self.build.is_running() {
            return;
        }
        self.confirm_trash(self.tree.selected_files.iter().cloned().collect(), None, window, cx);
    }

    pub(super) fn confirm_trash(&mut self, paths: Vec<String>, folder: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(in crate::workspace) fn delete_paths(&mut self, paths: Vec<String>, folder: Option<&str>, window: &mut Window, cx: &mut Context<Self>) -> Vec<String> {
        for path in &paths {
            if self.documents.needs_save_before_removal(path) {
                match self.save_file(path, false, cx) {
                    Ok(true) => {}
                    Ok(false) => return Vec::new(),
                    Err(error) => {
                        self.report(error, cx);
                        return Vec::new();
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
            return deleted;
        }
        if let Some(folder) = folder {
            self.tree.prune_clipboard_folder(folder);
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
        deleted
    }

    pub(in crate::workspace) fn copy_file_path(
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

    pub(super) fn file_parent_relative(path: &str) -> String {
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

    fn focused_tree_entries(&self) -> Vec<TreeClipboardEntry> {
        if !self.tree.selected_files.is_empty() {
            return self
                .tree
                .selected_files
                .iter()
                .cloned()
                .map(TreeClipboardEntry::File)
                .collect();
        }
        if let Some(folder) = self.tree.focused_folder.clone() {
            return vec![TreeClipboardEntry::Folder(folder)];
        }
        if let Some(file) = self
            .tree
            .focused_file
            .as_ref()
            .filter(|path| self.tree.files.iter().any(|file| &file.path == *path))
            .cloned()
        {
            return vec![TreeClipboardEntry::File(file)];
        }
        if !self.documents.active().is_empty()
            && self
                .tree
                .files
                .iter()
                .any(|file| file.path == self.documents.active())
        {
            return vec![TreeClipboardEntry::File(self.documents.active().to_owned())];
        }
        Vec::new()
    }

    pub(super) fn set_tree_clipboard(
        &mut self,
        mode: TreeClipboardMode,
        entries: Vec<TreeClipboardEntry>,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.projects.directory() else {
            return;
        };
        if entries.is_empty() {
            return;
        }
        let count = entries.len();
        let single_name = (count == 1).then(|| entry_display_name(entries[0].path()));
        let os_fingerprint = cx.read_from_clipboard().as_ref().map(os_clipboard_fingerprint);
        self.tree.clipboard = Some(TreeClipboard {
            project_id: project.id.clone(),
            mode,
            entries,
            os_fingerprint,
        });
        let message = match mode {
            TreeClipboardMode::Copy => {
                crate::i18n::workspace::report_copied_tree_items(count, single_name.as_deref())
            }
            TreeClipboardMode::Cut => {
                crate::i18n::workspace::report_cut_tree_items(count, single_name.as_deref())
            }
        };
        self.report(message, cx);
        cx.notify();
    }

    pub(in crate::workspace) fn copy_file_tree_item(
        &mut self,
        _: &CopyFileTreeItem,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries = self.focused_tree_entries();
        self.set_tree_clipboard(TreeClipboardMode::Copy, entries, cx);
    }

    pub(in crate::workspace) fn cut_file_tree_item(
        &mut self,
        _: &CutFileTreeItem,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries = self.focused_tree_entries();
        self.set_tree_clipboard(TreeClipboardMode::Cut, entries, cx);
    }

    pub(in crate::workspace) fn duplicate_file_tree_item(
        &mut self,
        _: &DuplicateFileTreeItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries = self.focused_tree_entries();
        self.duplicate_entries(entries, window, cx);
    }

    pub(super) fn duplicate_entries(
        &mut self,
        entries: Vec<TreeClipboardEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.projects.directory() else {
            return;
        };
        if entries.is_empty() {
            return;
        }
        let root = project.root_path();
        let suffix = crate::i18n::workspace::COPY_NAME_SUFFIX.get();
        let mut created_files = Vec::new();
        let mut created_folders = Vec::new();
        for entry in entries {
            let target_folder = Self::file_parent_relative(entry.path());
            let result = match entry {
                TreeClipboardEntry::File(path) => {
                    files::copy_project_file(&root, &path, &target_folder, true, suffix)
                        .map(|created| created_files.push(created))
                }
                TreeClipboardEntry::Folder(path) => {
                    files::copy_project_folder(&root, &path, &target_folder, true, suffix)
                        .map(|created| created_folders.push(created))
                }
            };
            if let Err(error) = result {
                self.report(error, cx);
                break;
            }
        }
        let total = created_files.len() + created_folders.len();
        if total == 0 {
            return;
        }
        self.trash.dismiss();
        for rel in created_files.iter().chain(created_folders.iter()) {
            self.expand_ancestors(rel);
        }
        if let Err(error) = self.refresh_files(window, cx) {
            self.report(error, cx);
            return;
        }
        if !created_files.is_empty() {
            self.tree.selected_files = created_files.iter().cloned().collect();
            self.tree.focused_file = created_files.first().cloned();
            self.tree.focused_folder = None;
        } else if let Some(folder) = created_folders.first() {
            self.tree.selected_files.clear();
            self.tree.focused_file = None;
            self.tree.focused_folder = Some(folder.clone());
        }
        let single_name = if total == 1 {
            created_files
                .first()
                .or(created_folders.first())
                .map(|path| entry_display_name(path))
        } else {
            None
        };
        self.report(
            crate::i18n::workspace::report_duplicated_tree_items(total, single_name.as_deref()),
            cx,
        );
        cx.notify();
    }

    pub(in crate::workspace) fn rename_file_tree_item(
        &mut self,
        _: &RenameFileTreeItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects.directory().is_none() || self.tree.name_dialog_active {
            return;
        }
        if self.tree.selected_files.len() == 1
            && let Some(path) = self.tree.selected_files.iter().next().cloned()
        {
            let name = entry_display_name(&path);
            self.start_name(NameAction::RenameFile(path), &name, window, cx);
            return;
        }
        if self.tree.selected_files.len() > 1 {
            return;
        }
        if let Some(folder) = self.tree.focused_folder.clone() {
            let name = entry_display_name(&folder);
            self.start_name(NameAction::RenameFolder(folder), &name, window, cx);
            return;
        }
        if let Some(file) = self
            .tree
            .focused_file
            .as_ref()
            .filter(|path| self.tree.files.iter().any(|file| &file.path == *path))
            .cloned()
        {
            let name = entry_display_name(&file);
            self.start_name(NameAction::RenameFile(file), &name, window, cx);
            return;
        }
        if !self.documents.active().is_empty()
            && self
                .tree
                .files
                .iter()
                .any(|file| file.path == self.documents.active())
        {
            let path = self.documents.active().to_owned();
            let name = entry_display_name(&path);
            self.start_name(NameAction::RenameFile(path), &name, window, cx);
        }
    }

    pub(in crate::workspace) fn paste_to_file_tree(
        &mut self,
        _: &PasteToFileTree,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = self.paste_target_folder();
        self.paste_into_folder(&folder, window, cx);
    }

    pub(super) fn paste_into_folder(
        &mut self,
        folder_rel: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.projects.directory().cloned() else {
            return;
        };
        let os_item = cx.read_from_clipboard();
        let source = effective_paste_source(
            &project.id,
            self.tree.clipboard.as_ref(),
            os_item.as_ref(),
        );
        match source {
            PasteSourceKind::Internal => {
                let Some(clip) = self.tree.clipboard.clone() else {
                    return;
                };
                self.paste_internal_clipboard(clip, &project.root_path(), folder_rel, window, cx);
            }
            PasteSourceKind::ExternalFiles => {
                if self
                    .tree
                    .clipboard
                    .as_ref()
                    .is_some_and(|clip| clip.mode == TreeClipboardMode::Cut)
                {
                    self.tree.clipboard = None;
                }
                if let Some(item) = os_item
                    && let Some(paths) = item.entries().iter().find_map(|entry| match entry {
                        gpui_kit::ClipboardEntry::ExternalPaths(paths) if !paths.paths().is_empty() => {
                            Some(paths.paths())
                        }
                        _ => None,
                    })
                    && let Err(error) = self.import_external_files(paths, folder_rel, window, cx)
                {
                    self.report(error, cx);
                }
            }
            PasteSourceKind::Image => {
                if self
                    .tree
                    .clipboard
                    .as_ref()
                    .is_some_and(|clip| clip.mode == TreeClipboardMode::Cut)
                {
                    self.tree.clipboard = None;
                }
                let Some(item) = os_item else {
                    return;
                };
                self.paste_clipboard_images(&item, &project.root_path(), folder_rel, window, cx);
            }
            PasteSourceKind::None => {
                self.report(crate::i18n::workspace::REPORT_NOTHING_TO_PASTE.get(), cx);
            }
        }
    }

    fn paste_internal_clipboard(
        &mut self,
        clip: TreeClipboard,
        root: &Path,
        folder_rel: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match clip.mode {
            TreeClipboardMode::Cut => {
                if self.build.is_busy() {
                    self.report(crate::i18n::workspace::ERR_WAIT_BUILD_MOVE_FILE.get(), cx);
                    return;
                }
                let mut file_sources = Vec::new();
                let mut folder_sources = Vec::new();
                for entry in &clip.entries {
                    match entry {
                        TreeClipboardEntry::File(path) => file_sources.push(path.as_str()),
                        TreeClipboardEntry::Folder(path) => folder_sources.push(path.as_str()),
                    }
                }
                let mut moved_names = Vec::new();
                if !file_sources.is_empty() {
                    match self.move_project_document_files(
                        root,
                        file_sources.iter().copied(),
                        folder_rel,
                        window,
                        cx,
                    ) {
                        Ok(()) => {
                            for src in &file_sources {
                                moved_names.push(entry_display_name(src));
                            }
                        }
                        Err(error) => {
                            self.report(error, cx);
                            return;
                        }
                    }
                }
                for src_folder in folder_sources {
                    match self.move_folder_into_folder(src_folder, folder_rel, window, cx) {
                        Ok(renamed) => moved_names.push(entry_display_name(&renamed)),
                        Err(error) => {
                            self.report(error, cx);
                            return;
                        }
                    }
                }
                self.tree.clipboard = None;
                if !moved_names.is_empty() {
                    let single = (moved_names.len() == 1).then(|| moved_names[0].as_str());
                    self.report(
                        crate::i18n::workspace::report_moved_tree_items(moved_names.len(), single),
                        cx,
                    );
                }
                cx.notify();
            }
            TreeClipboardMode::Copy => {
                let suffix = crate::i18n::workspace::COPY_NAME_SUFFIX.get();
                let mut created_files = Vec::new();
                let mut created_folders = Vec::new();
                for entry in &clip.entries {
                    let result = match entry {
                        TreeClipboardEntry::File(path) => {
                            files::copy_project_file(root, path, folder_rel, false, suffix)
                                .map(|created| created_files.push(created))
                        }
                        TreeClipboardEntry::Folder(path) => {
                            files::copy_project_folder(root, path, folder_rel, false, suffix)
                                .map(|created| created_folders.push(created))
                        }
                    };
                    if let Err(error) = result {
                        self.report(error, cx);
                        break;
                    }
                }
                let total = created_files.len() + created_folders.len();
                if total == 0 {
                    return;
                }
                self.trash.dismiss();
                for rel in created_files.iter().chain(created_folders.iter()) {
                    self.expand_ancestors(rel);
                }
                if let Err(error) = self.refresh_files(window, cx) {
                    self.report(error, cx);
                    return;
                }
                if !created_files.is_empty() {
                    self.tree.selected_files = created_files.iter().cloned().collect();
                    self.tree.focused_file = created_files.first().cloned();
                    self.tree.focused_folder = None;
                } else if let Some(folder) = created_folders.first() {
                    self.tree.selected_files.clear();
                    self.tree.focused_file = None;
                    self.tree.focused_folder = Some(folder.clone());
                }
                let single = if total == 1 {
                    created_files
                        .first()
                        .or(created_folders.first())
                        .map(|path| entry_display_name(path))
                } else {
                    None
                };
                self.report(
                    crate::i18n::workspace::report_pasted_tree_items(total, single.as_deref()),
                    cx,
                );
                cx.notify();
            }
        }
    }

    fn paste_clipboard_images(
        &mut self,
        item: &ClipboardItem,
        root: &Path,
        folder_rel: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_dir = if folder_rel.is_empty() {
            root.to_path_buf()
        } else {
            match files::project_path(root, folder_rel) {
                Ok(path) => path,
                Err(error) => {
                    self.report(error, cx);
                    return;
                }
            }
        };

        let saved = match crate::image::save_clipboard_images_to_dir(item, &target_dir) {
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
            if let Ok(rel) = path.strip_prefix(root) {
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

    pub(in crate::workspace) fn delete_file_tree_item(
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

    pub(in crate::workspace) fn find_file(&mut self, _: &FindFile, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.sidebar_open = true;
        self.tree.searching = !self.tree.searching;
        if self.tree.searching {
            self.tree.search_input
                .update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn queue_sidebar_selection(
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn internal_clip(project_id: &str, os_fingerprint: Option<u64>) -> TreeClipboard {
        TreeClipboard {
            project_id: project_id.to_owned(),
            mode: TreeClipboardMode::Copy,
            entries: vec![TreeClipboardEntry::File("notes/a.md".to_owned())],
            os_fingerprint,
        }
    }

    #[::core::prelude::v1::test]
    fn paste_source_prefers_internal_clipboard_until_new_os_media_arrives() {
        let plain_text = ClipboardItem::new_string("just text".to_owned());
        let svg_a = ClipboardItem::new_string("<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>".to_owned());
        let svg_b = ClipboardItem::new_string("<svg xmlns=\"http://www.w3.org/2000/svg\"><rect/></svg>".to_owned());

        // Plain text alone is not pasteable into the file tree.
        assert_eq!(
            effective_paste_source("proj-1", None, Some(&plain_text)),
            PasteSourceKind::None
        );

        // Internal clipboard captured while svg_a was already on OS clipboard stays primary.
        let clip_with_svg_a = internal_clip("proj-1", Some(os_clipboard_fingerprint(&svg_a)));
        assert_eq!(
            effective_paste_source("proj-1", Some(&clip_with_svg_a), Some(&svg_a)),
            PasteSourceKind::Internal
        );

        // Copying plain text afterwards does not clobber the internal file clipboard.
        assert_eq!(
            effective_paste_source("proj-1", Some(&clip_with_svg_a), Some(&plain_text)),
            PasteSourceKind::Internal
        );

        // A new OS image/SVG supersedes the older internal file clipboard.
        assert_eq!(
            effective_paste_source("proj-1", Some(&clip_with_svg_a), Some(&svg_b)),
            PasteSourceKind::Image
        );

        // Internal clipboard from another project is ignored.
        assert_eq!(
            effective_paste_source("proj-2", Some(&clip_with_svg_a), Some(&plain_text)),
            PasteSourceKind::None
        );
    }
}
