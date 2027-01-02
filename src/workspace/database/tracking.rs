//! Coordinate project file moves and file-tree actions with manual databases.

use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};

use gpui_kit::*;

use crate::{
    database::{
        DatabasePane,
        model::{BaseDocument, BaseSource, title_from_rel_path},
    },
    files::{self, FileKind},
    workspace::Workspace,
};

impl Workspace {
    pub(super) fn relocate_base_files(
        &mut self,
        moves: &[(String, String)],
        is_folder: bool,
        cx: &mut Context<Self>,
    ) {
        if moves.is_empty() || self.projects.directory().is_none() {
            return;
        }
        let paths: BTreeSet<_> = self
            .tree
            .files()
            .iter()
            .filter(|file| file.kind == FileKind::Base)
            .map(|file| file.path.clone())
            .chain(
                self.documents
                    .open_buffers()
                    .filter(|(path, _)| files::is_base(path))
                    .map(|(path, _)| path.to_owned()),
            )
            .collect();
        let mut errors = Vec::new();
        for path in paths {
            if self.documents.is_document_deleted(&path) {
                continue;
            }
            if let Err(error) = self.mutate_base_file_source(
                &path,
                |source| {
                    source.relocate_paths(moves, is_folder);
                    Ok(())
                },
                cx,
            ) {
                errors.push(format!("{path}：{error}"));
            }
        }
        if !errors.is_empty() {
            self.report(
                format!(
                    "文件已移动，以下数据库未能同步路径：\n{}",
                    errors.join("\n")
                ),
                cx,
            );
        }
    }

    fn mutate_base_file_source(
        &mut self,
        path: &str,
        mutate: impl FnOnce(&mut BaseSource) -> Result<(), String>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (text, revision) = if let Some(buffer) = self.documents.open_buffer(path) {
            if buffer.is_deleted() || buffer.conflict().is_some() {
                return Err("请先处理已打开 .base 文件的删除或冲突。".to_owned());
            }
            (buffer.text().to_owned(), None)
        } else {
            let disk = self
                .read_workspace_document(path)
                .map_err(|e| e.to_string())?;
            (disk.text, Some(disk.revision))
        };
        let previous = BaseDocument::from_json(&text)?.source;
        let mut source = previous.clone();
        mutate(&mut source)?;
        if source == previous {
            return Ok(());
        }
        let json = source.patch_json(&text, &previous)?;
        if let Some(revision) = revision {
            self.save_workspace_document(path, &json, &revision, cx)
                .map_err(|e| e.to_string())?
                .map_err(|_| "磁盘文件已变化，请重新读取后再试。".to_owned())?;
        } else {
            self.edit_base_document(path, json, cx);
        }
        Ok(())
    }

    fn add_files_to_base_file(
        &mut self,
        base_rel: &str,
        file_paths: &[String],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.mutate_base_file_source(
            base_rel,
            |source| {
                if !source.is_manual() {
                    return Err("该数据库已切换为自动模式，请重新选择。".to_owned());
                }
                source.add_files(file_paths);
                Ok(())
            },
            cx,
        )
    }

    fn create_manual_base_with_files(
        &mut self,
        folder: Option<&str>,
        suggested_name: &str,
        file_paths: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let Some(project) = self.projects.directory() else {
            return Err(io::Error::other(
                crate::i18n::workspace::ERR_SELECT_PROJECT_FOLDER.get(),
            ));
        };
        let doc = BaseDocument::default_manual(file_paths);
        let json = doc.to_json().map_err(io::Error::other)?;
        let root = project.root_path();
        let file = files::create_unique_base_in(&root, folder, suggested_name, &json)?;
        self.tree.insert_file(file.clone());
        self.documents
            .record_local_tree_path(&root.join(&file.path));
        self.expand_ancestors(&file.path);
        self.mark_database_dirty(cx);
        self.schedule_rag_sync();
        self.open_file(&file, window, cx)
    }

    pub(in crate::workspace) fn has_visible_manual_base_pane(&self, cx: &App) -> bool {
        if let Some(pane) = self.documents.active_base_pane()
            && pane.read(cx).document().source.is_manual()
        {
            return true;
        }
        self.documents.reading_panes().iter().any(|path| {
            self.documents
                .reading_base_pane(path)
                .is_some_and(|pane| pane.read(cx).document().source.is_manual())
        })
    }

    pub(super) fn drop_paths_into_database_pane(
        &mut self,
        pane: &Entity<DatabasePane>,
        paths: &[PathBuf],
        source_project: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if !pane.read(cx).document().source.is_manual() {
            return;
        }
        let Some(project) = self.projects.directory() else {
            self.report(crate::i18n::workspace::ERR_SELECT_PROJECT_FOLDER.get(), cx);
            return;
        };
        if let Some(src) = source_project
            && project.id != src
        {
            self.report(crate::i18n::workspace::ERR_SOURCE_PROJECT_CHANGED.get(), cx);
            return;
        }
        let root = project.root_path();
        let mut rel_paths = Vec::new();
        for path in paths {
            let Ok(relative) = path.strip_prefix(&root) else {
                self.report(crate::i18n::workspace::ERR_SOURCE_NOT_IN_PROJECT.get(), cx);
                continue;
            };
            if !path.is_file() {
                continue;
            }
            let rel = relative.to_string_lossy().replace('\\', "/");
            if !files::is_base(&rel) {
                rel_paths.push(rel);
            }
        }
        if !rel_paths.is_empty() {
            pane.update(cx, |pane, cx| {
                pane.add_tracked_files(rel_paths, cx);
            });
        }
    }

    pub(super) fn drop_folder_into_database_pane(
        &mut self,
        pane: &Entity<DatabasePane>,
        folder: &str,
        source_project: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.projects.directory() else {
            self.report(crate::i18n::workspace::ERR_SELECT_PROJECT_FOLDER.get(), cx);
            return;
        };
        if project.id != source_project {
            self.report(crate::i18n::workspace::ERR_SOURCE_PROJECT_CHANGED.get(), cx);
            return;
        }
        let norm_folder = folder.trim().trim_matches(['/', '\\']).replace('\\', "/");
        if pane.read(cx).document().source.is_manual() {
            let prefix = format!("{norm_folder}/");
            let matching: Vec<String> = self
                .tree
                .files()
                .iter()
                .filter(|f| f.kind != FileKind::Base)
                .map(|f| f.path.replace('\\', "/"))
                .filter(|rel| {
                    if norm_folder.is_empty() {
                        true
                    } else if cfg!(windows) {
                        rel.len() > prefix.len()
                            && rel
                                .get(..prefix.len())
                                .is_some_and(|head| head.eq_ignore_ascii_case(&prefix))
                    } else {
                        rel.starts_with(&prefix)
                    }
                })
                .collect();
            if !matching.is_empty() {
                pane.update(cx, |pane, cx| {
                    pane.add_tracked_files(matching, cx);
                });
            }
        } else {
            pane.update(cx, |pane, cx| {
                pane.set_source_folder((!norm_folder.is_empty()).then_some(norm_folder), cx);
            });
        }
    }

    pub(in crate::workspace) fn manual_base_files_in_project(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for file in self
            .tree
            .files()
            .iter()
            .filter(|f| f.kind == FileKind::Base)
        {
            let json = match self.documents.open_buffer(&file.path) {
                Some(buffer) if buffer.is_deleted() || buffer.conflict().is_some() => continue,
                Some(buffer) => buffer.text().to_owned(),
                None => match self.read_workspace_document(&file.path) {
                    Ok(disk) => disk.text,
                    Err(_) => continue,
                },
            };
            let Ok(doc) = BaseDocument::from_json(&json) else {
                continue;
            };
            if doc.source.is_manual() {
                let label = title_from_rel_path(&file.path);
                out.push((file.path.clone(), label));
            }
        }
        out
    }

    pub(in crate::workspace) fn add_to_database_submenu(
        app: Entity<Self>,
        project_id: String,
        target_paths: Vec<String>,
        manual_bases: Vec<(String, String)>,
    ) -> crate::ui::FolioMenuItem {
        use crate::i18n::database as i18n_db;
        use crate::ui::FolioMenuItem;
        use gpui_kit::assets::IconName;

        FolioMenuItem::submenu(i18n_db::MENU_ADD_TO_DATABASE.get(), move |mut sub| {
            sub = sub.min_w(px(212.));
            let has_existing = !manual_bases.is_empty();
            for (base_rel, base_title) in &manual_bases {
                let add_app = app.clone();
                let project_id = project_id.clone();
                let base_rel = base_rel.clone();
                let paths = target_paths.clone();
                sub = sub.item(
                    FolioMenuItem::new(base_title.clone())
                        .icon(IconName::Table2)
                        .on_click(move |_, _, cx| {
                            add_app.update(cx, |app, cx| {
                                if app.projects.active_id() != Some(project_id.as_str()) {
                                    app.report(
                                        crate::i18n::workspace::ERR_SOURCE_PROJECT_CHANGED.get(),
                                        cx,
                                    );
                                    return;
                                }
                                if let Err(error) =
                                    app.add_files_to_base_file(&base_rel, &paths, cx)
                                {
                                    app.report(error, cx);
                                }
                            });
                        }),
                );
            }
            if has_existing {
                sub = sub.separator();
            }
            let create_app = app.clone();
            let project_id = project_id.clone();
            let create_paths = target_paths.clone();
            sub.item(
                FolioMenuItem::new(i18n_db::MENU_NEW_MANUAL_BASE.get())
                    .icon(IconName::Plus)
                    .on_click(move |_, window, cx| {
                        create_app.update(cx, |app, cx| {
                            if app.projects.active_id() != Some(project_id.as_str()) {
                                app.report(
                                    crate::i18n::workspace::ERR_SOURCE_PROJECT_CHANGED.get(),
                                    cx,
                                );
                                return;
                            }
                            let folder = create_paths
                                .first()
                                .and_then(|p| Path::new(p).parent())
                                .map(|p| p.to_string_lossy().replace('\\', "/"))
                                .filter(|s| !s.is_empty());
                            if let Err(error) = app.create_manual_base_with_files(
                                folder.as_deref(),
                                i18n_db::DEFAULT_MANUAL_BASE_NAME.get(),
                                &create_paths,
                                window,
                                cx,
                            ) {
                                app.report(error, cx);
                            }
                        });
                    }),
            )
        })
        .icon(IconName::Table2)
    }
}
