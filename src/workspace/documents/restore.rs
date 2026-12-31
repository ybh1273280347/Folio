//! Headless, two-phase document restoration shared by history drawer, turn review, and future callers.
use super::{SaveMode, Workspace};
use crate::{files, storage};
use gpui_kit::{Context, Window};
use std::{io, path::{Path, PathBuf}};

pub(crate) enum RestoreTarget {
    Content(String),
    TrashCreated,
}

impl RestoreTarget {
    pub(crate) fn revision(&self) -> Option<String> {
        match self {
            Self::Content(text) => Some(files::sha256_hex(text.as_bytes())),
            Self::TrashCreated => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RestoreGuard<'a> {
    /// Require clean open buffer (if open) and an exact match on the current disk revision.
    StrictDisk { expected_disk_revision: &'a str },
    /// Require an open, clean buffer whose current text still equals `expected_draft`.
    OpenDraft { expected_draft: &'a str },
}

pub(crate) struct RestoreRequest<'a> {
    pub(crate) path: &'a str,
    pub(crate) database: &'a Path,
    pub(crate) target: RestoreTarget,
    pub(crate) guard: RestoreGuard<'a>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RestoreBlockReason {
    ProjectSwitched,
    UnsupportedFile,
    Deleted,
    Conflict,
    UnsavedDraft,
    DraftChanged,
    EditorUnsynced,
    DiskChanged,
    Io(String),
}

impl RestoreBlockReason {
    pub(crate) fn message(&self) -> String {
        match self {
            Self::ProjectSwitched => "项目已切换".into(),
            Self::UnsupportedFile => "该文件类型不支持本地历史恢复".into(),
            Self::Deleted => "原文件已被删除，无法直接恢复".into(),
            Self::Conflict => "文件存在外部冲突，请先处理冲突后再恢复".into(),
            Self::UnsavedDraft => "当前有未保存草稿，请先保存后再恢复".into(),
            Self::DraftChanged => "当前内容已发生变化，请关闭弹窗重新选择版本".into(),
            Self::EditorUnsynced => "编辑器尚未同步".into(),
            Self::DiskChanged => "磁盘内容已变化，未覆盖文件".into(),
            Self::Io(message) => message.clone(),
        }
    }

    pub(crate) fn short_status(&self) -> String {
        match self {
            Self::ProjectSwitched => "项目已切换".into(),
            Self::UnsupportedFile => "不支持历史恢复".into(),
            Self::Deleted | Self::Conflict | Self::UnsavedDraft => "存在草稿或冲突".into(),
            Self::DraftChanged => "当前内容已变化".into(),
            Self::EditorUnsynced => "编辑器尚未同步".into(),
            Self::DiskChanged => "有后续修改".into(),
            Self::Io(message) => message.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RestorePreflight {
    Ready { is_open: bool },
    AlreadyMatches,
    Blocked(RestoreBlockReason),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RestoreOutcome {
    Restored,
    AlreadyMatches,
    Blocked(RestoreBlockReason),
}

struct OpenBufferSnapshot<'a> {
    dirty: bool,
    deleted: bool,
    conflict: bool,
    text: &'a str,
    saved_revision: &'a str,
}

enum DiskProbe {
    Present { revision: String },
    Missing,
    Error(String),
}

fn evaluate_restore_guard(
    open: Option<OpenBufferSnapshot<'_>>,
    disk: Option<DiskProbe>,
    target_revision: Option<&str>,
    guard: RestoreGuard<'_>,
) -> RestorePreflight {
    if let Some(buffer) = &open {
        if buffer.dirty {
            return RestorePreflight::Blocked(RestoreBlockReason::UnsavedDraft);
        }
        if buffer.deleted {
            return RestorePreflight::Blocked(RestoreBlockReason::Deleted);
        }
        if buffer.conflict {
            return RestorePreflight::Blocked(RestoreBlockReason::Conflict);
        }
    }

    match guard {
        RestoreGuard::OpenDraft { expected_draft } => {
            let Some(buffer) = open else {
                return RestorePreflight::Blocked(RestoreBlockReason::DraftChanged);
            };
            if buffer.text != expected_draft {
                return RestorePreflight::Blocked(RestoreBlockReason::DraftChanged);
            }
            RestorePreflight::Ready { is_open: true }
        }
        RestoreGuard::StrictDisk {
            expected_disk_revision,
        } => {
            let disk = match disk {
                Some(DiskProbe::Present { revision }) => revision,
                Some(DiskProbe::Missing) => {
                    return if target_revision.is_none() {
                        RestorePreflight::AlreadyMatches
                    } else {
                        RestorePreflight::Blocked(RestoreBlockReason::Deleted)
                    };
                }
                Some(DiskProbe::Error(message)) => {
                    return RestorePreflight::Blocked(RestoreBlockReason::Io(message));
                }
                None => {
                    return RestorePreflight::Blocked(RestoreBlockReason::Io(
                        "无法读取磁盘文件状态".into(),
                    ));
                }
            };
            if let Some(buffer) = &open
                && buffer.saved_revision != disk
            {
                return RestorePreflight::Blocked(RestoreBlockReason::EditorUnsynced);
            }
            if target_revision == Some(disk.as_str()) {
                return RestorePreflight::AlreadyMatches;
            }
            if disk != expected_disk_revision {
                return RestorePreflight::Blocked(RestoreBlockReason::DiskChanged);
            }
            RestorePreflight::Ready {
                is_open: open.is_some(),
            }
        }
    }
}

impl Workspace {
    pub(crate) fn preflight_restore(
        &self,
        path: &str,
        database: &Path,
        target_revision: Option<&str>,
        guard: RestoreGuard<'_>,
    ) -> RestorePreflight {
        let active_db = match storage::history_path(self.projects.directory().map(|p| p.id.as_str()))
        {
            Ok(db) => db,
            Err(error) => return RestorePreflight::Blocked(RestoreBlockReason::Io(error.to_string())),
        };
        if active_db != database {
            return RestorePreflight::Blocked(RestoreBlockReason::ProjectSwitched);
        }
        let check_path = self.document_path(path);
        if !files::supports_history(&check_path) {
            return RestorePreflight::Blocked(RestoreBlockReason::UnsupportedFile);
        }

        let open = self.documents.open_buffer(path).map(|buffer| OpenBufferSnapshot {
            dirty: buffer.is_dirty(),
            deleted: buffer.is_deleted(),
            conflict: buffer.conflict().is_some(),
            text: buffer.text(),
            saved_revision: &buffer.saved().revision,
        });

        let disk = match guard {
            RestoreGuard::OpenDraft { .. } => None,
            RestoreGuard::StrictDisk { .. } => Some(match self.read_workspace_document(path) {
                Ok(doc) => DiskProbe::Present {
                    revision: doc.revision,
                },
                Err(error) if error.kind() == io::ErrorKind::NotFound => DiskProbe::Missing,
                Err(error) => DiskProbe::Error(error.to_string()),
            }),
        };

        evaluate_restore_guard(open, disk, target_revision, guard)
    }

    pub(crate) fn apply_restore(
        &mut self,
        request: RestoreRequest<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<RestoreOutcome> {
        let target_revision = request.target.revision();
        let is_open = match self.preflight_restore(
            request.path,
            request.database,
            target_revision.as_deref(),
            request.guard,
        ) {
            RestorePreflight::Ready { is_open } => is_open,
            RestorePreflight::AlreadyMatches => return Ok(RestoreOutcome::AlreadyMatches),
            RestorePreflight::Blocked(reason) => return Ok(RestoreOutcome::Blocked(reason)),
        };

        let path = request.path;
        match request.target {
            RestoreTarget::TrashCreated => {
                if self
                    .delete_paths(vec![path.to_owned()], None, window, cx)
                    .is_empty()
                {
                    return Err(io::Error::other("移入回收站失败"));
                }
                Ok(RestoreOutcome::Restored)
            }
            RestoreTarget::Content(text) => {
                if is_open {
                    if !self.save_with_mode(path, SaveMode::Restore(&text), cx)? {
                        return Ok(RestoreOutcome::Blocked(RestoreBlockReason::DiskChanged));
                    }
                    let document = &self.documents.open[path];
                    if !files::is_markdown(path) {
                        document.reload_editors(
                            self.documents.reading_editors.get(path),
                            window,
                            cx,
                        );
                    }
                    self.documents.source_changed(path);
                    self.sync_markdown_panes(path, window, cx);
                    Ok(RestoreOutcome::Restored)
                } else {
                    let expected_revision = match request.guard {
                        RestoreGuard::StrictDisk {
                            expected_disk_revision,
                        } => expected_disk_revision,
                        RestoreGuard::OpenDraft { .. } => {
                            return Ok(RestoreOutcome::Blocked(RestoreBlockReason::DraftChanged));
                        }
                    };
                    let full = if let Some(project) = self.projects.directory() {
                        files::project_path(&project.root_path(), path)?
                    } else {
                        PathBuf::from(path)
                    };
                    let write = files::write_document(
                        &full,
                        &text,
                        expected_revision,
                        Some(files::HistoryWrite {
                            database: request.database,
                            key: path,
                            source: folio_history::Source::Restore,
                        }),
                    )?;
                    if write.outcome.is_err() {
                        return Ok(RestoreOutcome::Blocked(RestoreBlockReason::DiskChanged));
                    }
                    if let Some(warning) = write.warning {
                        self.report(warning, cx);
                    }
                    self.documents.record_local_write(&full);
                    if files::is_markdown(path) {
                        self.sync_markdown_links_from_text(path, &text, cx);
                        self.sync_tags_from_markdown_text(path, &text, cx);
                        self.refresh_active_markdown_backlinks(cx);
                    }
                    self.mark_database_file_dirty(path, cx);
                    self.schedule_rag_sync();
                    Ok(RestoreOutcome::Restored)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean_open<'a>(text: &'a str, saved_revision: &'a str) -> OpenBufferSnapshot<'a> {
        OpenBufferSnapshot {
            dirty: false,
            deleted: false,
            conflict: false,
            text,
            saved_revision,
        }
    }

    #[test]
    fn guard_blocks_dirty_deleted_conflict_and_draft_drift() {
        let dirty = OpenBufferSnapshot {
            dirty: true,
            ..clean_open("a", "h1")
        };
        assert_eq!(
            evaluate_restore_guard(
                Some(dirty),
                None,
                Some("h0"),
                RestoreGuard::OpenDraft {
                    expected_draft: "a"
                }
            ),
            RestorePreflight::Blocked(RestoreBlockReason::UnsavedDraft)
        );

        let deleted = OpenBufferSnapshot {
            deleted: true,
            ..clean_open("a", "h1")
        };
        assert_eq!(
            evaluate_restore_guard(
                Some(deleted),
                None,
                Some("h0"),
                RestoreGuard::OpenDraft {
                    expected_draft: "a"
                }
            ),
            RestorePreflight::Blocked(RestoreBlockReason::Deleted)
        );

        let conflict = OpenBufferSnapshot {
            conflict: true,
            ..clean_open("a", "h1")
        };
        assert_eq!(
            evaluate_restore_guard(
                Some(conflict),
                None,
                Some("h0"),
                RestoreGuard::OpenDraft {
                    expected_draft: "a"
                }
            ),
            RestorePreflight::Blocked(RestoreBlockReason::Conflict)
        );

        assert_eq!(
            evaluate_restore_guard(
                Some(clean_open("changed", "h1")),
                None,
                Some("h0"),
                RestoreGuard::OpenDraft {
                    expected_draft: "a"
                }
            ),
            RestorePreflight::Blocked(RestoreBlockReason::DraftChanged)
        );
    }

    #[test]
    fn strict_disk_guard_checks_sync_matches_and_expected_revision() {
        let guard = RestoreGuard::StrictDisk {
            expected_disk_revision: "h2",
        };
        assert_eq!(
            evaluate_restore_guard(
                Some(clean_open("cur", "h1")),
                Some(DiskProbe::Present {
                    revision: "h2".into()
                }),
                Some("h0"),
                guard
            ),
            RestorePreflight::Blocked(RestoreBlockReason::EditorUnsynced)
        );
        assert_eq!(
            evaluate_restore_guard(
                None,
                Some(DiskProbe::Present {
                    revision: "h0".into()
                }),
                Some("h0"),
                guard
            ),
            RestorePreflight::AlreadyMatches
        );
        assert_eq!(
            evaluate_restore_guard(
                None,
                Some(DiskProbe::Present {
                    revision: "h3".into()
                }),
                Some("h0"),
                guard
            ),
            RestorePreflight::Blocked(RestoreBlockReason::DiskChanged)
        );
        assert_eq!(
            evaluate_restore_guard(
                None,
                Some(DiskProbe::Present {
                    revision: "h2".into()
                }),
                Some("h0"),
                guard
            ),
            RestorePreflight::Ready { is_open: false }
        );
        assert_eq!(
            evaluate_restore_guard(None, Some(DiskProbe::Missing), None, guard),
            RestorePreflight::AlreadyMatches
        );
        assert_eq!(
            evaluate_restore_guard(None, Some(DiskProbe::Missing), Some("h0"), guard),
            RestorePreflight::Blocked(RestoreBlockReason::Deleted)
        );
    }
}
