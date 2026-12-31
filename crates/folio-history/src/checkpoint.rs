//! Named checkpoints (milestones) with optional GC protection.
use crate::{History, MAX_CONTENT_BYTES, Page, store_content_in_tx};
use anyhow::{Result, bail, ensure};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::{collections::HashSet, time::SystemTime};

pub(crate) const PINNED_COUNT_LIMIT: i64 = 200;
pub(crate) const PINNED_BYTES_LIMIT: i64 = 256 * 1024 * 1024;
const MAX_CHECKPOINT_NAME_CHARS: usize = 120;
const MAX_CHECKPOINT_NOTE_CHARS: usize = 2000;

#[derive(Clone, Debug)]
pub struct CheckpointFileInput<'a> {
    pub path: &'a str,
    pub content: &'a [u8],
}

#[derive(Clone, Debug)]
pub struct CheckpointInput<'a> {
    pub name: &'a str,
    pub note: &'a str,
    pub source: &'a str,
    pub pinned: bool,
    pub files: Vec<CheckpointFileInput<'a>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointFile {
    pub path: String,
    pub hash: String,
    pub size: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointSummary {
    pub id: i64,
    pub name: String,
    pub note: String,
    pub created: i64,
    pub source: String,
    pub pinned: bool,
    pub file_count: usize,
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointDetail {
    pub id: i64,
    pub name: String,
    pub note: String,
    pub created: i64,
    pub source: String,
    pub pinned: bool,
    pub files: Vec<CheckpointFile>,
}

fn validate_checkpoint_name(name: &str) -> Result<&str> {
    let trimmed = name.trim();
    ensure!(!trimmed.is_empty(), "检查点名称不能为空");
    ensure!(
        trimmed.chars().count() <= MAX_CHECKPOINT_NAME_CHARS,
        "检查点名称不能超过 {MAX_CHECKPOINT_NAME_CHARS} 个字符"
    );
    ensure!(
        !trimmed.chars().any(|ch| ch.is_control()),
        "检查点名称不能包含控制字符或换行"
    );
    Ok(trimmed)
}

fn normalize_checkpoint_path(path: &str) -> Result<String> {
    let normalized = path.trim().replace('\\', "/");
    let normalized = normalized.strip_prefix("./").unwrap_or(&normalized);
    ensure!(
        !normalized.is_empty() && !normalized.starts_with('/') && !normalized.ends_with('/'),
        "检查点文件路径无效：{path}"
    );
    Ok(normalized.to_owned())
}

impl History {
    /// Create a named checkpoint capturing exact snapshots for one or more files.
    pub fn create_checkpoint(&mut self, input: &CheckpointInput<'_>) -> Result<CheckpointDetail> {
        let name = validate_checkpoint_name(input.name)?;
        let note = input.note.trim();
        ensure!(
            note.chars().count() <= MAX_CHECKPOINT_NOTE_CHARS,
            "检查点备注不能超过 {MAX_CHECKPOINT_NOTE_CHARS} 个字符"
        );
        let source = if input.source.trim().is_empty() {
            "user"
        } else {
            input.source.trim()
        };
        ensure!(!input.files.is_empty(), "检查点至少需要包含一个文件");

        let mut seen = HashSet::with_capacity(input.files.len());
        let mut normalized_files = Vec::with_capacity(input.files.len());
        for file in &input.files {
            let path = normalize_checkpoint_path(file.path)?;
            ensure!(seen.insert(path.clone()), "检查点包含重复文件路径：{path}");
            ensure!(
                file.content.len() <= MAX_CONTENT_BYTES,
                "检查点文件大小超出上限（4 MiB）：{path}"
            );
            normalized_files.push((path, file.content));
        }

        let created = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_secs() as i64;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        let exists = tx
            .query_row("SELECT 1 FROM checkpoints WHERE name=?", [name], |_| Ok(()))
            .optional()?
            .is_some();
        if exists {
            bail!("检查点名称已存在：{name}");
        }

        if input.pinned {
            Self::ensure_pinned_quota(&tx, 1)?;
        }

        tx.execute(
            "INSERT INTO checkpoints(name,note,created,source,pinned) VALUES (?,?,?,?,?)",
            params![name, note, created, source, input.pinned],
        )?;
        let id = tx.last_insert_rowid();

        let mut files = Vec::with_capacity(normalized_files.len());
        for (path, bytes) in normalized_files {
            let hash = store_content_in_tx(&tx, bytes)?;
            tx.execute(
                "INSERT INTO checkpoint_files(checkpoint,path,hash) VALUES (?,?,?)",
                params![id, path, hash],
            )?;
            files.push(CheckpointFile {
                path,
                hash,
                size: bytes.len(),
            });
        }

        if input.pinned {
            Self::ensure_pinned_bytes_quota(&tx)?;
        }

        tx.commit()?;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(CheckpointDetail {
            id,
            name: name.to_owned(),
            note: note.to_owned(),
            created,
            source: source.to_owned(),
            pinned: input.pinned,
            files,
        })
    }

    fn ensure_pinned_quota(tx: &rusqlite::Connection, adding: i64) -> Result<()> {
        let count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM checkpoints WHERE pinned=1",
            [],
            |r| r.get(0),
        )?;
        ensure!(
            count + adding <= PINNED_COUNT_LIMIT,
            "已固定的检查点数量已达上限（{PINNED_COUNT_LIMIT}），请取消固定或删除旧检查点"
        );
        Ok(())
    }

    fn ensure_pinned_bytes_quota(tx: &rusqlite::Connection) -> Result<()> {
        let bytes: i64 = tx.query_row(
            "SELECT COALESCE(SUM(length(c.data)), 0)
             FROM contents c
             WHERE EXISTS (
                 SELECT 1 FROM checkpoint_files cf
                 JOIN checkpoints cp ON cp.id = cf.checkpoint
                 WHERE cp.pinned = 1 AND cf.hash = c.hash
             )",
            [],
            |r| r.get(0),
        )?;
        ensure!(
            bytes <= PINNED_BYTES_LIMIT,
            "已固定检查点占用的历史空间已达上限（256 MiB），请取消固定或删除旧检查点"
        );
        Ok(())
    }

    /// List checkpoints newest first, optionally filtered to checkpoints containing `path`.
    pub fn list_checkpoints(
        &self,
        path: Option<&str>,
        limit: usize,
        before_id: Option<i64>,
    ) -> Result<Page<CheckpointSummary>> {
        let limit = limit.clamp(1, 200);
        let fetch = (limit + 1) as i64;
        let path_filter = path.map(|p| p.trim().replace('\\', "/"));

        let mut rows_meta: Vec<(i64, String, String, i64, String, bool)> = Vec::new();
        if let Some(path) = path_filter.as_deref() {
            let mut stmt = self.0.prepare(
                "SELECT cp.id, cp.name, cp.note, cp.created, cp.source, cp.pinned
                 FROM checkpoints cp
                 WHERE EXISTS (SELECT 1 FROM checkpoint_files cf WHERE cf.checkpoint = cp.id AND cf.path = ?1)
                   AND (?2 IS NULL OR cp.id < ?2)
                 ORDER BY cp.id DESC
                 LIMIT ?3",
            )?;
            let mut rows = stmt.query(params![path, before_id, fetch])?;
            while let Some(r) = rows.next()? {
                rows_meta.push((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ));
            }
        } else {
            let mut stmt = self.0.prepare(
                "SELECT id, name, note, created, source, pinned
                 FROM checkpoints
                 WHERE (?1 IS NULL OR id < ?1)
                 ORDER BY id DESC
                 LIMIT ?2",
            )?;
            let mut rows = stmt.query(params![before_id, fetch])?;
            while let Some(r) = rows.next()? {
                rows_meta.push((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ));
            }
        }

        let has_more = rows_meta.len() > limit;
        if has_more {
            rows_meta.truncate(limit);
        }
        let next_cursor = has_more.then(|| rows_meta.last().map(|r| r.0)).flatten();

        let mut path_stmt = self.0.prepare(
            "SELECT path FROM checkpoint_files WHERE checkpoint=? ORDER BY path ASC",
        )?;
        let mut items = Vec::with_capacity(rows_meta.len());
        for (id, name, note, created, source, pinned) in rows_meta {
            let paths: Vec<String> = path_stmt
                .query_map([id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let file_count = paths.len();
            items.push(CheckpointSummary {
                id,
                name,
                note,
                created,
                source,
                pinned,
                file_count,
                paths,
            });
        }

        Ok(Page { items, next_cursor })
    }

    /// Look up a checkpoint by exact name, or by numeric ID (accepting optional `#` prefix).
    pub fn checkpoint(&self, name_or_id: &str) -> Result<Option<CheckpointDetail>> {
        let trimmed = name_or_id.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let row = self
            .0
            .query_row(
                "SELECT id, name, note, created, source, pinned FROM checkpoints WHERE name=?",
                [trimmed],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, bool>(5)?,
                    ))
                },
            )
            .optional()?;
        let row = match row {
            Some(found) => Some(found),
            None => {
                let numeric = trimmed.strip_prefix('#').unwrap_or(trimmed);
                if let Ok(id) = numeric.parse::<i64>() {
                    self.0
                        .query_row(
                            "SELECT id, name, note, created, source, pinned FROM checkpoints WHERE id=?",
                            [id],
                            |r| {
                                Ok((
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, String>(2)?,
                                    r.get::<_, i64>(3)?,
                                    r.get::<_, String>(4)?,
                                    r.get::<_, bool>(5)?,
                                ))
                            },
                        )
                        .optional()?
                } else {
                    None
                }
            }
        };
        let Some((id, name, note, created, source, pinned)) = row else {
            return Ok(None);
        };
        let mut stmt = self.0.prepare(
            "SELECT cf.path, cf.hash, c.size
             FROM checkpoint_files cf
             JOIN contents c ON c.hash = cf.hash
             WHERE cf.checkpoint=?
             ORDER BY cf.path ASC",
        )?;
        let files = stmt
            .query_map([id], |r| {
                Ok(CheckpointFile {
                    path: r.get(0)?,
                    hash: r.get(1)?,
                    size: r.get::<_, u32>(2)? as usize,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(CheckpointDetail {
            id,
            name,
            note,
            created,
            source,
            pinned,
            files,
        }))
    }

    /// Update a checkpoint's name, note, and pinned state without altering its captured files.
    pub fn update_checkpoint(
        &mut self,
        id: i64,
        name: &str,
        note: &str,
        pinned: bool,
    ) -> Result<CheckpointDetail> {
        let name = validate_checkpoint_name(name)?;
        let note = note.trim();
        ensure!(
            note.chars().count() <= MAX_CHECKPOINT_NOTE_CHARS,
            "检查点备注不能超过 {MAX_CHECKPOINT_NOTE_CHARS} 个字符"
        );
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = tx
            .query_row(
                "SELECT created, source, pinned FROM checkpoints WHERE id=?",
                [id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?)),
            )
            .optional()?;
        let Some((created, source, was_pinned)) = current else {
            bail!("未找到要编辑的检查点");
        };
        let duplicate = tx
            .query_row(
                "SELECT 1 FROM checkpoints WHERE name=?1 AND id!=?2",
                params![name, id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if duplicate {
            bail!("检查点名称已存在：{name}");
        }
        if pinned && !was_pinned {
            Self::ensure_pinned_quota(&tx, 1)?;
        }
        tx.execute(
            "UPDATE checkpoints SET name=?1, note=?2, pinned=?3 WHERE id=?4",
            params![name, note, pinned, id],
        )?;
        if pinned && !was_pinned {
            Self::ensure_pinned_bytes_quota(&tx)?;
        }
        let mut stmt = tx.prepare(
            "SELECT cf.path, cf.hash, c.size
             FROM checkpoint_files cf
             JOIN contents c ON c.hash = cf.hash
             WHERE cf.checkpoint=?
             ORDER BY cf.path ASC",
        )?;
        let files = stmt
            .query_map([id], |r| {
                Ok(CheckpointFile {
                    path: r.get(0)?,
                    hash: r.get(1)?,
                    size: r.get::<_, u32>(2)? as usize,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        drop(stmt);
        tx.commit()?;
        Ok(CheckpointDetail {
            id,
            name: name.to_owned(),
            note: note.to_owned(),
            created,
            source,
            pinned,
            files,
        })
    }

    /// Toggle whether a checkpoint is protected from automatic time/size pruning.
    pub fn set_checkpoint_pinned(&mut self, id: i64, pinned: bool) -> Result<bool> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<bool> = tx
            .query_row("SELECT pinned FROM checkpoints WHERE id=?", [id], |r| r.get(0))
            .optional()?;
        let Some(current) = current else {
            return Ok(false);
        };
        if current == pinned {
            return Ok(true);
        }
        if pinned {
            Self::ensure_pinned_quota(&tx, 1)?;
        }
        tx.execute(
            "UPDATE checkpoints SET pinned=? WHERE id=?",
            params![pinned, id],
        )?;
        if pinned {
            Self::ensure_pinned_bytes_quota(&tx)?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Delete a checkpoint and release any content blobs no longer referenced elsewhere.
    pub fn delete_checkpoint(&mut self, id: i64) -> Result<bool> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let deleted = tx.execute("DELETE FROM checkpoints WHERE id=?", [id])?;
        tx.commit()?;
        Ok(deleted > 0)
    }
}
