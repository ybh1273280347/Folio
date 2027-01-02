//! Sidebar file tree, space switcher, folder disclosure animations, and marquee selection rendering.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::Ordering,
    time::Instant,
};

use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{
        Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
    },
    prelude::FluentBuilder,
    *,
};

use super::{
    CachedTreeEntry, FOLDER_LANDING, NameAction, PROJECT_ROW_HEIGHT, SidebarSpaceKind,
    SidebarTarget, SortedTreeCache, SortedTreeCacheKey, TreeClipboardEntry, TreeClipboardMode,
    TreeSelectionDrag, operations::copy_file_contents_item,
};
use crate::{
    files,
    theme::color as rgb,
    ui::{
        FolioContextMenuExt, FolioDropdownMenuExt, FolioMenuItem, FolioTooltipExt, FoldClip,
        RADIUS, SPACING, with_folio_tooltip,
    },
    workspace::{FindFile, MUTED, Workspace, button},
};

impl Workspace {
    pub(in crate::workspace) fn render_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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
        let is_directory = self.projects.directory().is_some();
        let cache_key = SortedTreeCacheKey {
            is_directory,
            project_id: self.projects.active_id().map(str::to_owned),
            listing_revision: self.tree.listing_revision,
            loose_files: (!is_directory).then(|| self.projects.loose_files.clone()),
            tag_revision: self.tags.revision(),
            query: query.clone(),
        };
        let entries: Rc<Vec<CachedTreeEntry>> = match &self.tree.sorted_cache {
            Some(cached) if cached.key == cache_key => cached.entries.clone(),
            _ => {
                let mut map = BTreeMap::new();
                let mut files_by_path: HashMap<&str, usize> = HashMap::new();
                if !is_directory {
                    let mut paths: BTreeSet<_> = self.projects.loose_files.iter().collect();
                    if self.tags.is_filtered() {
                        paths.extend(self.tags.snapshot().assigned.keys());
                    }
                    for path in paths {
                        if self.tags.matches(path)
                            && (query.is_empty() || path.to_lowercase().contains(&query))
                        {
                            map.insert(path.clone(), false);
                        }
                    }
                } else {
                    files_by_path.reserve(self.tree.files.len());
                    for (index, file) in self.tree.files.iter().enumerate() {
                        files_by_path.insert(file.path.as_str(), index);
                    }
                    if !self.tags.is_filtered() {
                        for folder in self.tree.folders.iter().filter(|folder| {
                            query.is_empty() || folder.to_lowercase().contains(&query)
                        }) {
                            for (idx, _) in folder.match_indices('/') {
                                map.entry(folder[..idx].to_owned()).or_insert(true);
                            }
                            map.insert(folder.clone(), true);
                        }
                    }
                    for file in self.tree.files.iter().filter(|file| {
                        self.tags.matches(&file.path)
                            && (query.is_empty() || file.path.to_lowercase().contains(&query))
                    }) {
                        for (idx, _) in file.path.match_indices('/') {
                            map.entry(file.path[..idx].to_owned()).or_insert(true);
                        }
                        map.insert(file.path.clone(), false);
                    }
                }
                let mut sorted: Vec<CachedTreeEntry> = map
                    .into_iter()
                    .map(|(path, folder)| {
                        let file_index = if !folder && is_directory {
                            files_by_path.get(path.as_str()).copied()
                        } else {
                            None
                        };
                        CachedTreeEntry {
                            path,
                            folder,
                            file_index,
                        }
                    })
                    .collect();
                // Group sibling files as PDF, Markdown, TeX sources/support, then other
                // extensions. Component-wise keys keep folders first and children together.
                sorted.sort_by_cached_key(|entry| {
                    let mut parts = entry.path.split('/').peekable();
                    let mut key = Vec::new();
                    while let Some(part) = parts.next() {
                        let name = part.to_lowercase();
                        let extension = Path::new(&name)
                            .extension()
                            .and_then(|extension| extension.to_str())
                            .unwrap_or_default();
                        let group = if parts.peek().is_some() || entry.folder {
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
                let entries = Rc::new(sorted);
                self.tree.sorted_cache = Some(SortedTreeCache {
                    key: cache_key,
                    entries: entries.clone(),
                });
                entries
            }
        };
        let no_tag_results = self.tags.is_filtered() && entries.is_empty();
        self.tree.tree_row_bounds.lock().expect("tree bounds").clear();
        let active_collapsed = if self.tags.is_filtered() {
            &self.tree.tag_collapsed_folders
        } else {
            &self.tree.collapsed_folders
        };
        let mut rows = entries
            .iter()
            .filter(|entry| {
                !query.is_empty()
                    || !entry
                        .path
                        .match_indices('/')
                        .any(|(index, _)| {
                            let ancestor = &entry.path[..index];
                            active_collapsed.contains(ancestor) && !folds.contains_key(ancestor)
                        })
            })
            .peekable();
        let drag_palette = crate::theme::palette();
        let folder_selection = self.tree.folder_selection.clone();
        let file_selection = self.tree.file_selection.clone();
        let build_row = |entry: &CachedTreeEntry, interactive: bool| {
                let path = &entry.path;
                let folder = &entry.folder;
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
                    let is_listed = self.projects.loose_files.contains(&key);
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
                    let name_truncated = crate::ui::TruncationProbe::new();
                    return div()
                        .id(SharedString::from(format!("default-file-{key}")))
                        .group(row_group.clone())
                        .on_drag(crate::files::DraggedPaths(vec![full], None), move |paths, offset, _, cx| {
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
                        .folio_tooltip_when("file-tree", name.clone(), name_truncated.clone())
                        .child(file_icon_with_tag_badge(
                            SharedString::from(format!("default-file-icon-{key}")),
                            crate::ui::file_icon(&key, false, false),
                            self.file_tag_icon_badge(&key, &name, depth),
                            drag_palette.surface,
                        ))
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(name.clone())
                                .child(crate::ui::measure_text_truncation(
                                    name.clone(),
                                    name_truncated,
                                )),
                        )
                        .children(self.render_file_tags(&key, &name, depth, cx))
                        .when(is_listed, |row| row.child(
                            crate::ui::control(close_id, IconName::Close)
                                .size(px(22.))
                                .opacity(0.)
                                .group_hover(row_group, |s| s.opacity(1.))
                                .on_click(cx.listener(
                                    move |app, _, window, cx| {
                                        cx.stop_propagation();
                                        app.remove_loose_file(&close, window, cx);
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
                            let history_app = app.clone();
                            let history_key = path.clone();
                            menu.min_w(px(176.))
                                .when(files::supports_history(&content_path), |menu| {
                                    menu.item(FolioMenuItem::new("历史版本").icon(IconName::Clock)
                                        .on_click(move |_, window, cx| history_app.update(cx, |app, cx| {
                                            match app.prepare_standalone_file(Path::new(&history_key)) {
                                                Ok(file) => app.open_history(&file, window, cx),
                                                Err(error) => app.report(error,cx),
                                            }
                                        })))
                                })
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
                                    menu.item(copy_file_contents_item(app.clone(), content_path.clone()))
                                })
                                .when(files::is_pdf(&content_path), |menu| {
                                    menu.separator().item(
                                        crate::workspace::pdf_tools::pdf_tools_submenu(
                                            app.clone(),
                                            content_path.clone(),
                                        ),
                                    )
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
                    let folder_drag = crate::files::DraggedFolder(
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
                    let is_cut = self
                        .projects
                        .directory()
                        .is_some_and(|project| self.tree.is_cut_folder(&project.id, path));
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
                        .when(lifted_folder.as_ref() == Some(path) || is_cut, |row| row.opacity(0.45))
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
                        .map(|row| {
                            let folder_name = Path::new(path)
                                .file_name()
                                .expect("folder has name")
                                .to_string_lossy()
                                .into_owned();
                            let folder_truncated = crate::ui::TruncationProbe::new();
                            row.folio_tooltip_when(
                                "file-tree",
                                folder_name.clone(),
                                folder_truncated.clone(),
                            )
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(folder_name.clone())
                                    .child(crate::ui::measure_text_truncation(
                                        folder_name,
                                        folder_truncated,
                                    )),
                            )
                        })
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
                        .folio_context_menu(move |menu, _, cx| {
                            // Windows Shell requires native separators for project paths stored with '/'.
                            let reveal: PathBuf = full.components().collect();
                            let deleted = deleted.clone();
                            let renamed_path = deleted.clone();
                            let renamed_name = Path::new(&deleted)
                                .file_name()
                                .expect("folder has name")
                                .to_string_lossy()
                                .into_owned();
                            let build_running = app.read(cx).build.is_running();
                            let cut_app = app.clone();
                            let cut_path = deleted.clone();
                            let copy_app = app.clone();
                            let copy_path = deleted.clone();
                            let dup_app = app.clone();
                            let dup_path = deleted.clone();
                            let paste_app = app.clone();
                            let paste_folder = deleted.clone();
                            let tag_folder = deleted.clone();
                            let tags_app = app.clone();
                            let db_folder = deleted.clone();
                            let db_app = app.clone();
                            let copy_path_app = app.clone();
                            let rename_app = app.clone();
                            let delete_app = app.clone();
                            let rel_path = deleted.clone();
                            let folder_name = renamed_name.clone();
                            Self::populate_new_menu_grouped(
                                menu.min_w(px(216.)),
                                app.clone(),
                                Some(deleted.clone()),
                            )
                            .separator()
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_CUT.get())
                                    .icon(IconName::Scissors)
                                    .shortcut("Ctrl+X")
                                    .on_click(move |_, _, cx| {
                                        cut_app.update(cx, |app, cx| {
                                            app.set_tree_clipboard(
                                                TreeClipboardMode::Cut,
                                                vec![TreeClipboardEntry::Folder(cut_path.clone())],
                                                cx,
                                            );
                                        });
                                    }),
                            )
                            .item(
                                FolioMenuItem::new(crate::i18n::common::COPY.get())
                                    .icon(IconName::Copy)
                                    .shortcut("Ctrl+C")
                                    .on_click(move |_, _, cx| {
                                        copy_app.update(cx, |app, cx| {
                                            app.set_tree_clipboard(
                                                TreeClipboardMode::Copy,
                                                vec![TreeClipboardEntry::Folder(copy_path.clone())],
                                                cx,
                                            );
                                        });
                                    }),
                            )
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_DUPLICATE.get())
                                    .icon(IconName::Files)
                                    .shortcut("Ctrl+D")
                                    .on_click(move |_, window, cx| {
                                        dup_app.update(cx, |app, cx| {
                                            app.duplicate_entries(
                                                vec![TreeClipboardEntry::Folder(dup_path.clone())],
                                                window,
                                                cx,
                                            );
                                        });
                                    }),
                            )
                            .item(Self::paste_menu_item(paste_app, paste_folder, cx))
                            .separator()
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_OPEN_FOLDER_DATABASE.get())
                                    .icon(IconName::Table2)
                                    .on_click(move |_, window, cx| {
                                        db_app.update(cx, |app, cx| {
                                            app.open_instant_folder_database(Some(&db_folder), window, cx);
                                        });
                                    }),
                            )
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_BATCH_TAGS.get())
                                    .icon(IconName::Tag)
                                    .shortcut("Alt+T")
                                    .on_click(move |_, window, cx| {
                                        tags_app.update(cx, |app, cx| app.edit_folder_tags(&tag_folder, window, cx));
                                    }),
                            )
                            .separator()
                            .item(Self::copy_path_submenu(
                                copy_path_app,
                                reveal.clone(),
                                rel_path,
                                folder_name,
                                None,
                            ))
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_REVEAL_IN_FILE_MANAGER.get())
                                    .icon(IconName::FolderOpen)
                                    .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                            )
                            .separator()
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_RENAME.get())
                                    .icon(IconName::PencilLine)
                                    .shortcut("F2")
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
                                    .shortcut("Delete")
                                    .danger()
                                    .disabled(build_running)
                                    .on_click(move |_, window, cx| {
                                        delete_app.update(cx, |app, cx| {
                                            app.delete_folder(&deleted, window, cx)
                                        })
                                    }),
                            )
                        })
                        .into_any_element();
                }
                let file = self.tree.files[entry
                    .file_index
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
                let is_cut = self
                    .projects
                    .directory()
                    .is_some_and(|project| self.tree.is_cut_file(&project.id, &file.path));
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
                    .on_drag(crate::files::DraggedPaths(dragged_paths, Some(drag_project)), move |paths, offset, _, cx| {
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
                    .when(is_cut, |row| row.opacity(0.45))
                    .map(|row| {
                        let name_truncated = crate::ui::TruncationProbe::new();
                        row.folio_tooltip_when(
                            "file-tree",
                            tooltip_name.clone(),
                            name_truncated.clone(),
                        )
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
                        .child(file_icon_with_tag_badge(
                            SharedString::from(format!("project-file-icon-{path}")),
                            crate::ui::file_icon(
                                &file.path,
                                !file.kind.is_text(),
                                self.projects
                                    .directory()
                                    .is_some_and(|project| project.main_file == file.path),
                            ),
                            self.file_tag_icon_badge(path, &name, depth),
                            drag_palette.surface,
                        ))
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .when(
                                    self.projects
                                        .directory()
                                        .is_some_and(|project| project.main_file == file.path),
                                    |name| {
                                        name.text_color(rgb(crate::ui::MAIN_TEX_COLOR))
                                            .font_semibold()
                                    },
                                )
                                .child(name.clone())
                                .child(crate::ui::measure_text_truncation(
                                    name.clone(),
                                    name_truncated,
                                )),
                        )
                    })
                    .children(self.render_file_tags(path, &name, depth, cx))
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
                    .folio_context_menu(move |menu, _, cx| {
                        let reveal: PathBuf = full.components().collect();
                        let rename = rename.clone();
                        let name = name.clone();
                        let delete = delete.clone();
                        let (batch_selected, selected_count, has_selected_tex, selected_pdfs, selected_non_base, manual_bases, build_busy, build_running) = {
                            let app_ref = app.read(cx);
                            let count = app_ref.tree.selected_files.len();
                            let is_sel = app_ref.tree.selected_files.contains(&rename);
                            let has_tex = app_ref
                                .tree
                                .selected_files
                                .iter()
                                .any(|path| files::is_tex(Path::new(path)));
                            let non_base: Vec<String> = app_ref
                                .tree
                                .selected_files
                                .iter()
                                .filter(|path| !files::is_base(path))
                                .cloned()
                                .collect();
                            let pdfs: Vec<PathBuf> = app_ref
                                .projects
                                .directory()
                                .map(|proj| {
                                    let root = proj.root_path();
                                    app_ref
                                        .tree
                                        .selected_files
                                        .iter()
                                        .filter(|path| files::is_pdf(Path::new(path)))
                                        .map(|rel| root.join(rel))
                                        .collect()
                                })
                                .unwrap_or_default();
                            let manual_bases = app_ref.projects.directory().map(|project| {
                                (project.id.clone(), app_ref.manual_base_files_in_project())
                            });
                            (
                                is_sel && count > 1,
                                count,
                                has_tex,
                                pdfs,
                                non_base,
                                manual_bases,
                                app_ref.build.is_busy(),
                                app_ref.build.is_running(),
                            )
                        };
                        if batch_selected {
                            let cut_app = app.clone();
                            let copy_app = app.clone();
                            let dup_app = app.clone();
                            let batch_tags_app = app.clone();
                            let batch_compile_app = app.clone();
                            let batch_merge_app = app.clone();
                            let selected_pdf_count = selected_pdfs.len();
                            let batch_paths_app = app.clone();
                            let batch_clear_app = app.clone();
                            let batch_delete_app = app.clone();
                            return menu
                                .min_w(px(216.))
                                .label(crate::i18n::workspace::menu_selected_count(selected_count))
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::menu_cut_items(
                                        selected_count,
                                    ))
                                    .icon(IconName::Scissors)
                                    .shortcut("Ctrl+X")
                                    .on_click(move |_, _, cx| {
                                        cut_app.update(cx, |app, cx| {
                                            let entries = app
                                                .tree
                                                .selected_files
                                                .iter()
                                                .cloned()
                                                .map(TreeClipboardEntry::File)
                                                .collect();
                                            app.set_tree_clipboard(TreeClipboardMode::Cut, entries, cx);
                                        });
                                    }),
                                )
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::menu_copy_items(
                                        selected_count,
                                    ))
                                    .icon(IconName::Copy)
                                    .shortcut("Ctrl+C")
                                    .on_click(move |_, _, cx| {
                                        copy_app.update(cx, |app, cx| {
                                            let entries = app
                                                .tree
                                                .selected_files
                                                .iter()
                                                .cloned()
                                                .map(TreeClipboardEntry::File)
                                                .collect();
                                            app.set_tree_clipboard(TreeClipboardMode::Copy, entries, cx);
                                        });
                                    }),
                                )
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_DUPLICATE.get())
                                        .icon(IconName::Files)
                                        .shortcut("Ctrl+D")
                                        .on_click(move |_, window, cx| {
                                            dup_app.update(cx, |app, cx| {
                                                let entries = app
                                                    .tree
                                                    .selected_files
                                                    .iter()
                                                    .cloned()
                                                    .map(TreeClipboardEntry::File)
                                                    .collect();
                                                app.duplicate_entries(entries, window, cx);
                                            });
                                        }),
                                )
                                .separator()
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_BATCH_TAGS.get())
                                        .icon(IconName::Tag)
                                        .shortcut("Alt+T")
                                        .on_click(move |_, window, cx| {
                                            batch_tags_app.update(cx, |app, cx| {
                                                let paths = app
                                                    .tree
                                                    .selected_files
                                                    .iter()
                                                    .cloned()
                                                    .collect();
                                                app.edit_file_tags(paths, window, cx);
                                            });
                                        }),
                                )
                                .when_some(manual_bases.clone().filter(|_| !selected_non_base.is_empty()), |menu, (project_id, bases)| {
                                    menu.item(Workspace::add_to_database_submenu(
                                        app.clone(),
                                        project_id,
                                        selected_non_base.clone(),
                                        bases,
                                    ))
                                })
                                .when(has_selected_tex, |menu| {
                                    menu.item(
                                        FolioMenuItem::new(
                                            crate::i18n::workspace::MENU_BATCH_COMPILE.get(),
                                        )
                                        .icon(IconName::Play)
                                        .disabled(build_busy)
                                        .on_click(move |_, window, cx| {
                                            batch_compile_app.update(cx, |app, cx| {
                                                app.compile_selected(window, cx);
                                            });
                                        }),
                                    )
                                })
                                .when(selected_pdf_count >= 2, |menu| {
                                    let merge_paths = selected_pdfs.clone();
                                    menu.item(
                                        FolioMenuItem::new(
                                            crate::i18n::media::pdf_merge_selected(selected_pdf_count),
                                        )
                                        .icon(IconName::Files)
                                        .on_click(move |_, window, cx| {
                                            batch_merge_app.update(cx, |app, cx| {
                                                app.open_pdf_tool(
                                                    crate::workspace::pdf_tools::PdfToolKind::Merge,
                                                    merge_paths.clone(),
                                                    window,
                                                    cx,
                                                );
                                            });
                                        }),
                                    )
                                })
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_COPY_ALL_PATHS.get())
                                        .icon(IconName::Copy)
                                        .shortcut("Shift+Alt+C")
                                        .on_click(move |_, window, cx| {
                                            batch_paths_app.update(cx, |app, cx| {
                                                app.copy_file_path(
                                                    &crate::workspace::CopyFilePath,
                                                    window,
                                                    cx,
                                                );
                                            });
                                        }),
                                )
                                .separator()
                                .item(
                                    FolioMenuItem::new(
                                        crate::i18n::workspace::MENU_CLEAR_SELECTION.get(),
                                    )
                                    .icon(IconName::Close)
                                    .on_click(move |_, _, cx| {
                                        batch_clear_app.update(cx, |app, cx| {
                                            app.tree.selected_files.clear();
                                            cx.notify();
                                        });
                                    }),
                                )
                                .item(
                                    FolioMenuItem::new(crate::i18n::workspace::menu_delete_items(
                                        selected_count,
                                    ))
                                    .icon(IconName::Trash)
                                    .shortcut("Delete")
                                    .danger()
                                    .disabled(build_running)
                                    .on_click(move |_, window, cx| {
                                        batch_delete_app.update(cx, |app, cx| {
                                            app.delete_selected(window, cx);
                                        });
                                    }),
                                );
                        }

                        let split = split.clone();
                        let split_app = app.clone();
                        let open_ext_app = app.clone();
                        let open_ext_path = reveal.clone();
                        let main_app = app.clone();
                        let main = rename.clone();
                        let cut_app = app.clone();
                        let cut_path = rename.clone();
                        let copy_app = app.clone();
                        let copy_path = rename.clone();
                        let dup_app = app.clone();
                        let dup_path = rename.clone();
                        let paste_app = app.clone();
                        let paste_folder = Self::file_parent_relative(&rename);
                        let tags_app = app.clone();
                        let tag_path = rename.clone();
                        let copy_sub_app = app.clone();
                        let rename_app = app.clone();
                        let delete_app = app.clone();
                        let rel_path = rename.clone();
                        let display_name = name.to_string();
                        let history_file = split.clone();
                        let history_app = app.clone();
                        let card_convert_app = app.clone();
                        let card_convert_path = rename.clone();
                        let bib_add_app = app.clone();
                        let bib_add_path = rename.clone();
                        let is_bib_file = Path::new(&rename)
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("bib"));
                        let is_card_file = files::is_card_markdown_path(&rename);
                        let is_plain_md_file = files::is_markdown(&rename) && !is_card_file;
                        let menu = menu.min_w(px(216.))
                            .when(is_bib_file, |menu| {
                                let bib_app = bib_add_app.clone();
                                let bib_target = bib_add_path.clone();
                                menu.item(
                                    FolioMenuItem::new(
                                        crate::i18n::media::LATEX_MENU_ADD_BIB_BY_ID.get(),
                                    )
                                    .icon(IconName::Library)
                                    .on_click(move |_, window, cx| {
                                        bib_app.update(cx, |app, cx| {
                                            app.open_latex_bib_add_dialog(
                                                Some(bib_target.clone()),
                                                None,
                                                window,
                                                cx,
                                            );
                                        });
                                    }),
                                )
                            })
                            .when(matches!(history_file.kind, files::FileKind::Markdown | files::FileKind::Text), |menu| {
                                menu.item(FolioMenuItem::new("历史版本").icon(IconName::Clock)
                                    .on_click(move |_, window, cx| history_app.update(cx, |app, cx| {
                                        app.open_history(&history_file, window, cx);
                                    })))
                            })
                            .when(is_card_file, |menu| {
                                let convert_app = card_convert_app.clone();
                                let convert_path = card_convert_path.clone();
                                menu.item(
                                    FolioMenuItem::new(crate::i18n::cards::ACTION_CONVERT_TO_MD.get())
                                        .icon(IconName::FileText)
                                        .on_click(move |_, window, cx| {
                                            convert_app.update(cx, |app, cx| {
                                                if let Err(error) = app.convert_card_to_markdown(&convert_path, window, cx) {
                                                    app.report(error, cx);
                                                }
                                            });
                                        }),
                                )
                            })
                            .when(is_plain_md_file, |menu| {
                                let convert_app = card_convert_app.clone();
                                let convert_path = card_convert_path.clone();
                                menu.item(
                                    FolioMenuItem::new(crate::i18n::cards::ACTION_CONVERT_TO_CARD.get())
                                        .icon(IconName::StickyNote)
                                        .on_click(move |_, window, cx| {
                                            convert_app.update(cx, |app, cx| {
                                                if let Err(error) = app.convert_markdown_to_card(&convert_path, window, cx) {
                                                    app.report(error, cx);
                                                }
                                            });
                                        }),
                                )
                            })
                            .when(files::is_relevant(Path::new(&split.path)), |menu| {
                                menu.item(
                                    FolioMenuItem::new(crate::i18n::workspace::MENU_OPEN_IN_SPLIT.get())
                                        .icon(IconName::Columns2)
                                        .on_click(move |_, window, cx| {
                                            split_app.update(cx, |app, cx| {
                                                app.open_reading_pane(&split, window, cx);
                                            })
                                        }),
                                )
                            })
                            .when_some(manual_bases.filter(|_| !files::is_base(&rename)), |menu, (project_id, bases)| {
                                menu.item(Workspace::add_to_database_submenu(
                                    app.clone(),
                                    project_id,
                                    vec![rename.clone()],
                                    bases,
                                ))
                            })
                            .item(
                                FolioMenuItem::new(
                                    crate::i18n::workspace::MENU_OPEN_WITH_DEFAULT_APP.get(),
                                )
                                .icon(IconName::ExternalLink)
                                .on_click(move |_, _, cx| {
                                    open_ext_app.update(cx, |app, cx| {
                                        app.open_local_externally(&open_ext_path, None, cx);
                                    });
                                }),
                            );
                        #[cfg(windows)]
                        let menu = menu.item(super::open_with::submenu(app.clone(), reveal.clone()));
                        menu.when(user_project && files::is_tex(Path::new(&main)), |menu| {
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
                            .when(files::is_pdf(&reveal), |menu| {
                                menu.separator().item(
                                    crate::workspace::pdf_tools::pdf_tools_submenu(
                                        app.clone(),
                                        reveal.clone(),
                                    ),
                                )
                            })
                            .separator()
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_CUT.get())
                                    .icon(IconName::Scissors)
                                    .shortcut("Ctrl+X")
                                    .on_click(move |_, _, cx| {
                                        cut_app.update(cx, |app, cx| {
                                            app.set_tree_clipboard(
                                                TreeClipboardMode::Cut,
                                                vec![TreeClipboardEntry::File(cut_path.clone())],
                                                cx,
                                            );
                                        });
                                    }),
                            )
                            .item(
                                FolioMenuItem::new(crate::i18n::common::COPY.get())
                                    .icon(IconName::Copy)
                                    .shortcut("Ctrl+C")
                                    .on_click(move |_, _, cx| {
                                        copy_app.update(cx, |app, cx| {
                                            app.set_tree_clipboard(
                                                TreeClipboardMode::Copy,
                                                vec![TreeClipboardEntry::File(copy_path.clone())],
                                                cx,
                                            );
                                        });
                                    }),
                            )
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_DUPLICATE.get())
                                    .icon(IconName::Files)
                                    .shortcut("Ctrl+D")
                                    .on_click(move |_, window, cx| {
                                        dup_app.update(cx, |app, cx| {
                                            app.duplicate_entries(
                                                vec![TreeClipboardEntry::File(dup_path.clone())],
                                                window,
                                                cx,
                                            );
                                        });
                                    }),
                            )
                            .item(Self::paste_menu_item(paste_app, paste_folder, cx))
                            .separator()
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_EDIT_TAGS.get())
                                    .icon(IconName::Tag)
                                    .shortcut("Alt+T")
                                    .on_click(move |_, window, cx| {
                                        tags_app.update(cx, |app, cx| {
                                            app.edit_file_tags(vec![tag_path.clone()], window, cx)
                                        });
                                    }),
                            )
                            .separator()
                            .item(Self::copy_path_submenu(
                                copy_sub_app,
                                reveal.clone(),
                                rel_path,
                                display_name,
                                Some(file.kind),
                            ))
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_REVEAL_IN_FILE_MANAGER.get())
                                    .icon(IconName::FolderOpen)
                                    .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                            )
                            .separator()
                            .item(
                                FolioMenuItem::new(crate::i18n::workspace::MENU_RENAME.get())
                                    .icon(IconName::PencilLine)
                                    .shortcut("F2")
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
                                    .shortcut("Delete")
                                    .danger()
                                    .disabled(build_running)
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
        let tree_scroll_y = f32::from(-self.tree.file_scroll.offset().y).max(0.0);
        let tree_viewport_h = f32::from(self.tree.file_scroll.bounds().size.height).max(600.0);
        // Overscan above covers the optional tag filter / tag panel sitting above
        // `#file-tree-scroll` inside `#sidebar-content-scroll`.
        let tree_overscan_top = if self.tags.is_open() || self.tags.is_filtered() {
            420.0
        } else {
            8.0 * PROJECT_ROW_HEIGHT
        };
        let tree_overscan_bottom = 8.0 * PROJECT_ROW_HEIGHT;
        let tree_viewport_top = (tree_scroll_y - tree_overscan_top).max(0.0);
        let tree_viewport_bottom = tree_scroll_y + tree_viewport_h + tree_overscan_bottom;

        let mut tree_rows: Vec<AnyElement> = Vec::new();
        let mut layout_y = 0.0_f32;
        let mut skipped_height = 0.0_f32;
        let flush_spacer = |rows_out: &mut Vec<AnyElement>, skipped: &mut f32| {
            if *skipped > 0.0 {
                rows_out.push(div().h(px(*skipped)).flex_shrink_0().into_any_element());
                *skipped = 0.0;
            }
        };
        while let Some(entry) = rows.next() {
            let row_top = layout_y;
            layout_y += PROJECT_ROW_HEIGHT;
            if layout_y <= tree_viewport_top || row_top >= tree_viewport_bottom {
                skipped_height += PROJECT_ROW_HEIGHT;
            } else {
                flush_spacer(&mut tree_rows, &mut skipped_height);
                tree_rows.push(build_row(entry, true).into_any_element());
            }
            if let Some(&(progress, opening)) = folds.get(&entry.path) {
                let mut child_entries = Vec::new();
                while let Some(child) =
                    rows.next_if(|child| Path::new(&child.path).starts_with(&entry.path))
                {
                    child_entries.push(child);
                }
                if !child_entries.is_empty() {
                    // The rows keep their normal size behind the clip. Its height moves the
                    // following siblings and defines which part of each child can be hit.
                    let drawer_top = layout_y;
                    let height = child_entries.len() as f32 * PROJECT_ROW_HEIGHT * progress;
                    layout_y += height;
                    if layout_y <= tree_viewport_top || drawer_top >= tree_viewport_bottom {
                        skipped_height += height;
                    } else {
                        flush_spacer(&mut tree_rows, &mut skipped_height);
                        let local_top = (tree_viewport_top - drawer_top).max(0.0);
                        let local_bottom = (tree_viewport_bottom - drawer_top).min(height);
                        let start_idx =
                            (local_top / PROJECT_ROW_HEIGHT).floor().max(0.0) as usize;
                        let end_idx = ((local_bottom / PROJECT_ROW_HEIGHT).ceil().max(0.0) as usize)
                            .min(child_entries.len());
                        let mut drawer_children: Vec<AnyElement> = Vec::new();
                        if start_idx > 0 {
                            drawer_children.push(
                                div()
                                    .h(px(start_idx as f32 * PROJECT_ROW_HEIGHT))
                                    .flex_shrink_0()
                                    .into_any_element(),
                            );
                        }
                        for (i, child) in child_entries[start_idx..end_idx]
                            .iter()
                            .enumerate()
                            .map(|(offset, child)| (start_idx + offset, *child))
                        {
                            let reveal = (height / PROJECT_ROW_HEIGHT - i as f32).clamp(0., 1.);
                            drawer_children.push(
                                build_row(child, opening)
                                    .opacity(0.55 + 0.45 * reveal)
                                    .into_any_element(),
                            );
                        }
                        if end_idx < child_entries.len() {
                            drawer_children.push(
                                div()
                                    .h(px((child_entries.len() - end_idx) as f32 * PROJECT_ROW_HEIGHT))
                                    .flex_shrink_0()
                                    .into_any_element(),
                            );
                        }
                        let drawer = div()
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_shrink_0()
                            .h(px(height))
                            .overflow_hidden()
                            .children(drawer_children)
                            // Closing rows remain visible for the transition after losing their hit targets.
                            .when(!opening, |clip| {
                                clip.child(div().absolute().inset_0().block_mouse_except_scroll())
                            });
                        tree_rows.push(drawer.into_any_element());
                    }
                }
            }
        }
        flush_spacer(&mut tree_rows, &mut skipped_height);
        let palette = self.settings.theme.palette;
        let trash_open = self.trash.is_open();
        let active_space = if let Some(SidebarTarget::Space(kind)) = self.tree.pending_selection.as_deref() {
            *kind
        } else if let Some(target) = self.projects.pending_location()
            && !self.documents.has_unsaved_drafts()
        {
            // Keep the indicator on its target while the previous session is still active.
            match target {
                crate::model::WorkspaceLocation::Default => SidebarSpaceKind::DefaultSpace,
                crate::model::WorkspaceLocation::Project(_) => SidebarSpaceKind::Project,
                crate::model::WorkspaceLocation::LooseFiles => SidebarSpaceKind::LooseFiles,
            }
        } else if self.projects.active_id().is_some() {
            SidebarSpaceKind::Project
        } else if self.projects.is_default() {
            SidebarSpaceKind::DefaultSpace
        } else {
            SidebarSpaceKind::LooseFiles
        };
        let loose_count = self.projects.loose_files.len();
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
        .folio_tooltip("file-tree-tabs", project_seg_tip.clone())
        .on_click(cx.listener(|app, _, window, cx| {
            app.projects.cancel_switch();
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
        .folio_tooltip("file-tree-tabs", crate::i18n::workspace::DEFAULT_SPACE.get())
        .on_click(cx.listener(|app, _, window, cx| {
            app.projects.cancel_switch();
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
        .folio_tooltip("file-tree-tabs", crate::i18n::workspace::LOOSE_FILES.get())
        .on_click(cx.listener(|app, _, window, cx| {
            app.projects.cancel_switch();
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
                |app, dragged: &crate::files::DraggedPaths, window, cx| {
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
                |app, dragged: &crate::files::DraggedFolder, window, cx| {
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
                            .drag_over::<crate::files::DraggedPaths>(move |style, _, _, _| {
                                style.bg(drag_over_tint)
                            })
                            .drag_over::<crate::files::DraggedFolder>(move |style, _, _, _| {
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
            let cards_open = self.cards.is_open();
            let secondary_view_active =
                self.graph.is_open() || self.database.is_open() || self.scholar.is_open();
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
                .folio_tooltip("file-tree-footer", crate::i18n::workspace::SETTINGS_LABEL.get())
                .on_click(cx.listener(|app, _, window, cx| {
                    app.trash.dismiss();
                    app.open_preferences(false, window, cx);
                }))
                .child(crate::ui::icon(IconName::Settings).size(px(15.)));
            let trash_btn = attach_trash_drop(
                footer_btn("trash-entry", IconName::Trash, trash_open)
                    .relative()
                    .flex_shrink_0()
                    .folio_tooltip("file-tree-footer", crate::i18n::workspace::TRASH_LABEL.get())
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
            let more_variant = ButtonCustomVariant::new(cx)
                .foreground(if secondary_view_active { text } else { muted }.into())
                .hover_foreground(text.into())
                .hover(hover_bg.into())
                .active(rgb(crate::ui::PRESSED_BG).into());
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
                .child(with_folio_tooltip(
                    "sidebar-more-views-tip",
                    "file-tree-footer",
                    crate::i18n::workspace::SIDEBAR_MORE_VIEWS.get(),
                    Button::new("sidebar-more-views")
                        .custom(more_variant)
                        .compact()
                        .with_size(px(15.))
                        .size(px(26.))
                        .rounded(RADIUS.chip)
                        .cursor_pointer()
                        .when(secondary_view_active, |btn| btn.bg(active_bg))
                        .icon(crate::ui::icon(IconName::LayoutGrid).size(px(15.)))
                        .accessibility_label(crate::i18n::workspace::SIDEBAR_MORE_VIEWS.get())
                        .folio_dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, cx| {
                            let cards_open = more_app.read(cx).cards.is_open();
                            let graph_open = more_app.read(cx).graph.is_open();
                            let database_open = more_app.read(cx).database.is_open();
                            let scholar_open = more_app.read(cx).scholar.is_open();
                            let cards_app = more_app.clone();
                            let graph_app = more_app.clone();
                            let db_app = more_app.clone();
                            let scholar_app = more_app.clone();
                            menu.min_w(px(184.))
                                .item(
                                    FolioMenuItem::new(
                                        crate::i18n::cards::NAV_TOOLTIP.get(),
                                    )
                                    .icon(IconName::StickyNotes)
                                    .checked(cards_open)
                                    .on_click(move |_, window, cx| {
                                        cards_app.update(cx, |app, cx| {
                                            app.trash.dismiss();
                                            app.dismiss_sidebar_peek(cx);
                                            app.toggle_cards(window, cx);
                                        });
                                    }),
                                )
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
                                .item(
                                    FolioMenuItem::new(
                                        crate::i18n::scholar::MENU_SCHOLAR.get(),
                                    )
                                    .icon(IconName::BookOpenText)
                                    .checked(scholar_open)
                                    .on_click(move |_, window, cx| {
                                        scholar_app.update(cx, |app, cx| {
                                            app.trash.dismiss();
                                            app.dismiss_sidebar_peek(cx);
                                            app.toggle_scholar(window, cx);
                                        });
                                    }),
                                )
                        }),
                ))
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
            let cards_btn = footer_btn("sidebar-cards-wall", IconName::StickyNotes, cards_open)
                .flex_shrink_0()
                .folio_tooltip("file-tree-footer", crate::i18n::cards::NAV_TOOLTIP.get())
                .on_click(cx.listener(|app, _, window, cx| {
                    app.trash.dismiss();
                    app.dismiss_sidebar_peek(cx);
                    app.toggle_cards(window, cx);
                }));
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
                        .child(cards_btn)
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
                                header
                                    .child(
                                        crate::ui::control("refresh-files", IconName::RotateCcw)
                                            .folio_tooltip(
                                                "file-tree-tools",
                                                crate::i18n::workspace::REFRESH_FILES_TOOLTIP.get(),
                                            )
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
                                    .child(
                                        crate::ui::control("collapse-all-folders", IconName::ChevronsDownUp)
                                            .folio_tooltip(
                                                "file-tree-tools",
                                                crate::i18n::workspace::COLLAPSE_ALL_FOLDERS_TOOLTIP.get(),
                                            )
                                            .on_click(cx.listener(|app, _, _, cx| {
                                                app.trash.dismiss();
                                                let tag_filtered = app.tags.is_filtered();
                                                if app.tree.collapse_all_folders(tag_filtered) {
                                                    if !tag_filtered {
                                                        let _ = app.remember_session();
                                                    }
                                                    cx.notify();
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
                .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                .child({
                    let scroll = self.tree.file_scroll.clone();
                    let entity = cx.entity().downgrade();
                    canvas(
                        move |_, window, _| {
                            let current_y = f32::from(-scroll.offset().y).max(0.0);
                            if (current_y - tree_scroll_y).abs() > 1.0 {
                                let entity = entity.clone();
                                window.on_next_frame(move |_, cx| {
                                    let _ = entity.update(cx, |_, cx| cx.notify());
                                });
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .h_0()
                    .w_0()
                    .flex_shrink_0()
                })
            .children(self.render_tag_filter(cx))
            .when(self.tags.sidebar_open(), |sidebar| sidebar.children(self.render_tag_panel(window, cx)))
            .child(
                // Preserve the tree's content height for the outer scroll handle. A zero
                // flex basis hides overflowing rows from its measured scroll extent.
                div().relative().flex().flex_col().flex_grow(1.).flex_shrink_0().child(div()
                    .id("file-tree-scroll")
                    .flex().flex_col().w_full().flex_grow(1.).flex_shrink_0()
                    .key_context("FolioFileTree")
                    .track_focus(&self.tree.file_tree_focus)
                    .on_action(cx.listener(Self::copy_file_tree_item))
                    .on_action(cx.listener(Self::cut_file_tree_item))
                    .on_action(cx.listener(Self::duplicate_file_tree_item))
                    .on_action(cx.listener(Self::rename_file_tree_item))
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
                            .folio_context_menu(move |menu, _, cx| {
                                let paste_app = root_menu_app.clone();
                                let db_app = root_menu_app.clone();
                                let reveal_root = root_menu_app
                                    .read(cx)
                                    .projects
                                    .directory()
                                    .map(|project| project.root_path().components().collect::<PathBuf>());
                                Self::populate_new_menu_grouped(
                                    menu.min_w(px(216.)),
                                    root_menu_app.clone(),
                                    None,
                                )
                                .separator()
                                .item(Self::paste_menu_item(paste_app, String::new(), cx))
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
                                .when_some(reveal_root, |menu, reveal| {
                                    menu.item(
                                        FolioMenuItem::new(
                                            crate::i18n::workspace::MENU_REVEAL_IN_FILE_MANAGER.get(),
                                        )
                                        .icon(IconName::FolderOpen)
                                        .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                                    )
                                })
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

fn file_icon_with_tag_badge(
    id: SharedString,
    icon: impl IntoElement,
    badge: Option<(u32, SharedString)>,
    surface_bg: u32,
) -> AnyElement {
    let Some((color, tooltip)) = badge else {
        return icon.into_any_element();
    };
    div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .folio_tooltip("tags-bar", tooltip)
        .child(icon)
        .child(
            div()
                .absolute()
                .right(px(-2.))
                .bottom(px(-2.))
                .size(px(7.))
                .rounded_full()
                .bg(gpui_kit::rgb(color))
                .border_1()
                .border_color(gpui_kit::rgb(surface_bg)),
        )
        .into_any_element()
}
