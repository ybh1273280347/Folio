//! File tree CRUD, drag/drop move, external import, clipboard paste, trash, and name dialog.

use std::{
    collections::BTreeSet,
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

use super::{NameAction, SidebarTarget, TreeDropHover};
use crate::{
    files,
    ui::{
        FolioDropdownMenuExt, FolioMenuItem, FolioTooltipExt, RADIUS, SPACING, with_folio_tooltip,
    },
    workspace::{
        CopyFilePath, DeleteFileTreeItem, FindFile, PasteToFileTree, Workspace, button,
        dialogs::{Dialog, DialogButtons},
    },
};

#[derive(Clone, Copy)]
pub(super) struct CreatablePreset {
    pub(super) ext: &'static str,
    pub(super) sample_path: &'static str,
    pub(super) menu_label: &'static str,
    pub(super) folder_label: crate::i18n::BiText,
}

pub(super) const CREATABLE_PRESETS: &[CreatablePreset] = &[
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
        self.tree.reload_watched_listing(&root)?;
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
    pub(super) fn import_external_files(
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
        self.tree.reload_files(&root)?;
        self.mark_graph_dirty(cx);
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
            "canvas" => files::create_canvas_in(&root, folder)?,
            "base" => files::create_base_in(&root, folder)?,
            "drawio" => files::create_drawio_in(&root, folder)?,
            _ => files::create_untitled_in(&root, folder, |n| {
                crate::i18n::workspace::untitled_ext(ext, n)
            })?,
        };
        self.tree.reload_files(&root)?;
        self.expand_ancestors(&file.path);
        self.mark_graph_dirty(cx);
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
        menu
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
                self.tree.reload_watched_listing(&root)?;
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
                    self.tree.reload_watched_listing(&root)?;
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

    pub(in crate::workspace) fn paste_to_file_tree(
        &mut self,
        _: &PasteToFileTree,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = self.paste_target_folder();
        self.paste_into_folder(&folder, true, window, cx);
    }

    pub(super) fn paste_into_folder(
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
