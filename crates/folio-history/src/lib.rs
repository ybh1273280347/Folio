//! Durable per-space history of document writes.
mod checkpoint;
mod query;
#[cfg(test)]
mod tests;
mod timeline;

pub use checkpoint::{
    CheckpointDetail, CheckpointFile, CheckpointFileInput, CheckpointInput, CheckpointSummary,
};
pub use query::{
    BatchDetail, BatchEntry, BatchFilter, BatchSummary, ContentSlice, ResolvedRevision,
    RevisionRef, SearchMatch, SearchResult, SearchScope, TurnSummary,
};
pub use timeline::{Revision, RevisionKind, build_timeline};

use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, time::SystemTime};

const SCHEMA_VERSION: i64 = 2;
const MONTH: i64 = 30 * 86400;
const LIMIT: i64 = 512 * 1024 * 1024;
pub(crate) const MAX_CONTENT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<i64>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut out, "{byte:02x}").expect("writing to a String cannot fail");
    }
    out
}

pub(crate) fn store_content_in_tx(tx: &Connection, bytes: &[u8]) -> Result<String> {
    let hash = sha256_hex(bytes);
    if !tx
        .prepare_cached("SELECT 1 FROM contents WHERE hash=?")?
        .exists([&hash])?
    {
        let data = zstd::bulk::compress(bytes, 1)?;
        tx.execute(
            "INSERT INTO contents VALUES (?,?,?)",
            params![&hash, bytes.len() as i64, data],
        )?;
    }
    Ok(hash)
}

pub struct History(Connection);

pub static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub struct Turn<'a> {
    pub database: &'a Path,
    pub session: &'a str,
    pub entry: &'a str,
    pub supports: fn(&Path) -> bool,
}

pub struct Segment {
    pub path: String,
    pub before: Option<String>,
    pub after: String,
    pub conflict: bool,
}

#[derive(Debug)]
pub struct Entry {
    pub id: i64,
    pub started: i64,
    pub source: String,
    pub before: String,
    pub after: String,
    pub interrupted: bool,
}

pub enum Source<'a> {
    Auto(&'a str),
    Save,
    Restore,
    External,
    Agent {
        session: &'a str,
        turn: &'a str,
        created: bool,
    },
}

impl History {
    pub fn open(path: &Path) -> Result<Self> {
        fs::create_dir_all(path.parent().unwrap())?;
        let db = Connection::open(path)?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < SCHEMA_VERSION {
            db.execute_batch(include_str!("schema.sql"))?;
        } else {
            db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;
        }
        Ok(Self(db))
    }

    /// Call under the same writer lock as prepare and finish. Never infer a
    /// successful save from a missing file or an unreadable revision.
    pub fn reconcile(&mut self, path: &str, disk: &str) -> Result<()> {
        let pending = self
            .0
            .query_row(
                "SELECT id, CASE WHEN EXISTS(SELECT 1 FROM agent_files WHERE entry=entries.id AND created)
                    THEN '' ELSE before END, after FROM entries WHERE path=? AND state='pending'",
                [path],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        if let Some((id, before, after)) = pending {
            if disk == after {
                self.finish(id)?;
            } else if disk == before {
                self.cancel(id)?;
            } else {
                self.0
                    .execute("UPDATE entries SET state='interrupted' WHERE id=?", [id])?;
            }
        }
        Ok(())
    }

    pub fn observe(&mut self, path: &str, before: &[u8], disk: &[u8]) -> Result<()> {
        let revision = sha256_hex(disk);
        self.reconcile(path, &revision)?;
        let last = self
            .0
            .query_row(
                "SELECT after FROM entries WHERE path=? AND state='saved' ORDER BY id DESC LIMIT 1",
                [path],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        if last.as_ref() != Some(&revision) && before != disk {
            let id = self.prepare(path, Source::External, before, disk)?;
            self.finish(id)?;
        }
        Ok(())
    }

    pub fn reconcile_file(&mut self, key: &str, path: &Path) -> Result<()> {
        match fs::read(path) {
            Ok(bytes) => self.reconcile(key, &sha256_hex(&bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => self.reconcile(key, ""),
            Err(e) => Err(e.into()),
        }
    }

    pub fn prepare_agent(
        &mut self,
        turn: &Turn,
        path: &str,
        before: Option<&[u8]>,
        after: &[u8],
    ) -> Result<i64> {
        self.reconcile(path, &before.map(sha256_hex).unwrap_or_default())?;
        self.prepare(
            path,
            Source::Agent {
                session: turn.session,
                turn: turn.entry,
                created: before.is_none(),
            },
            before.unwrap_or_default(),
            after,
        )
    }

    pub fn prepare(
        &mut self,
        path: &str,
        source: Source,
        before: &[u8],
        after: &[u8],
    ) -> Result<i64> {
        let (kind, group) = match source {
            Source::Auto(token) => ("auto", Some(token)),
            Source::Save => ("save", None),
            Source::Restore => ("restore", None),
            Source::External => ("external", None),
            Source::Agent { .. } => ("agent", None),
        };
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_secs() as i64;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before_hash = store_content_in_tx(&tx, before)?;
        let after_hash = store_content_in_tx(&tx, after)?;
        let turn = match source {
            Source::Agent { session, turn, .. } => tx
                .query_row(
                    "SELECT batch FROM turns WHERE session=? AND turn=?",
                    [session, turn],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?,
            _ => None,
        };
        let batch = if let Some(batch) = turn {
            batch
        } else {
            tx.execute(
                "INSERT INTO batches(source,started,token) VALUES (?,?,?)",
                params![kind, now, group],
            )?;
            let batch = tx.last_insert_rowid();
            if let Source::Agent { session, turn, .. } = source {
                tx.execute(
                    "INSERT INTO turns VALUES(?,?,?)",
                    params![batch, session, turn],
                )?;
            }
            batch
        };
        tx.execute(
            "INSERT INTO entries(batch,path,before,after,state) VALUES (?,?,?,?,'pending')",
            params![batch, path, before_hash, after_hash],
        )?;
        let id = tx.last_insert_rowid();
        if let Source::Agent { created, .. } = source {
            tx.execute(
                "INSERT INTO agent_files VALUES(?,?,?)",
                params![id, path, created],
            )?;
        }
        tx.commit()?;
        Ok(id)
    }

    pub fn cancel(&mut self, id: i64) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let batch = tx.query_row(
            "DELETE FROM entries WHERE id=? AND state='pending' RETURNING batch",
            [id],
            |r| r.get::<_, i64>(0),
        )?;
        tx.execute(
            "DELETE FROM batches WHERE id=? AND NOT EXISTS(SELECT 1 FROM entries WHERE batch=?)",
            [batch, batch],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn finish(&mut self, id: i64) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (batch, now, previous) = tx.query_row(
            "SELECT b.id,b.started,(
                SELECT p.id FROM entries p JOIN batches pb ON pb.id=p.batch
                WHERE p.id=(SELECT max(id) FROM entries WHERE path=e.path AND id<e.id)
                  AND p.state='saved' AND p.after=e.before AND pb.token=b.token
                  AND b.started-pb.started BETWEEN 0 AND 299
             ) FROM entries e JOIN batches b ON e.batch=b.id WHERE e.id=? AND e.state='pending'",
            [id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            },
        )?;
        if let Some(previous) = previous {
            tx.execute(
                "UPDATE entries SET after=(SELECT after FROM entries WHERE id=?) WHERE id=?",
                [id, previous],
            )?;
            tx.execute("DELETE FROM batches WHERE id=?", [batch])?;
        } else {
            tx.execute("UPDATE entries SET state='saved' WHERE id=?", [id])?;
        }
        Self::prune(&tx, now, LIMIT)?;
        tx.commit()?;
        Ok(())
    }

    fn prune(db: &Connection, now: i64, limit: i64) -> Result<()> {
        db.execute(
            "DELETE FROM batches WHERE started<=? AND NOT EXISTS
            (SELECT 1 FROM entries WHERE batch=batches.id AND state='pending')",
            [now - MONTH],
        )?;
        db.execute(
            "DELETE FROM checkpoints WHERE pinned=0 AND created<=?",
            [now - MONTH],
        )?;
        while db.query_row("SELECT bytes FROM usage", [], |r| r.get::<_, i64>(0))? > limit {
            let removed_batch = db.execute(
                "DELETE FROM batches WHERE id=(SELECT id FROM batches WHERE NOT EXISTS
                (SELECT 1 FROM entries WHERE batch=batches.id AND state='pending')
                ORDER BY started,id LIMIT 1)",
                [],
            )?;
            if removed_batch > 0 {
                continue;
            }
            let removed_checkpoint = db.execute(
                "DELETE FROM checkpoints WHERE id=(SELECT id FROM checkpoints WHERE pinned=0
                ORDER BY created,id LIMIT 1)",
                [],
            )?;
            if removed_checkpoint == 0 {
                break;
            }
        }
        Ok(())
    }

    pub fn relocate(&mut self, moves: &[(String, String)], folder: bool) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (old, new) in moves {
            if folder {
                tx.execute(
                    "UPDATE entries SET path=?1 || substr(path,length(?2)+1)
                    WHERE substr(path,1,length(?2)+1)=?2 || '/'",
                    params![new, old],
                )?;
                tx.execute(
                    "UPDATE checkpoint_files SET path=?1 || substr(path,length(?2)+1)
                    WHERE substr(path,1,length(?2)+1)=?2 || '/'",
                    params![new, old],
                )?;
            } else {
                tx.execute("UPDATE entries SET path=? WHERE path=?", params![new, old])?;
                tx.execute(
                    "UPDATE checkpoint_files SET path=? WHERE path=?",
                    params![new, old],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn reconcile_turn(&mut self, session: &str, turn: &str, root: &Path) -> Result<()> {
        let paths = self
            .0
            .prepare(
                "SELECT path FROM entries JOIN turns ON entries.batch=turns.batch
            WHERE session=? AND turn=? AND state='pending'",
            )?
            .query_map([session, turn], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for path in paths {
            self.reconcile_file(&path, &root.join(&path))?;
        }
        Ok(())
    }

    pub fn segments(&self, session: &str, turn: &str) -> Result<Vec<Segment>> {
        let mut stmt = self.0.prepare(
            "SELECT e.path,e.before,e.after,f.created,
            e.path!=f.original_path OR e.state!='saved',e.id,
            (SELECT max(id) FROM entries WHERE path=e.path AND id<e.id)
            FROM turns t JOIN entries e ON t.batch=e.batch JOIN agent_files f ON f.entry=e.id
            WHERE t.session=? AND t.turn=? ORDER BY e.path,e.id",
        )?;
        let mut rows = stmt.query([session, turn])?;
        let mut result: Vec<Segment> = Vec::new();
        let mut previous = None;
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            let before = if row.get::<_, bool>(3)? {
                None
            } else {
                Some(row.get::<_, String>(1)?)
            };
            let after = row.get(2)?;
            let mut conflict = row.get(4)?;
            let adjacent = previous == row.get::<_, Option<i64>>(6)?;
            previous = Some(row.get::<_, i64>(5)?);
            if let Some(last) = result.last_mut().filter(|last| last.path == path) {
                if adjacent && before.as_ref() == Some(&last.after) {
                    last.after = after;
                    last.conflict |= conflict;
                    continue;
                }
                last.conflict = true;
                conflict = true;
            }
            result.push(Segment {
                path,
                before,
                after,
                conflict,
            });
        }
        result.retain(|s| s.conflict || s.before.as_ref() != Some(&s.after));
        Ok(result)
    }

    pub fn entries(&self, path: &str) -> Result<Vec<Entry>> {
        let mut stmt = self.0.prepare(
            "SELECT e.id,b.started,b.source,e.before,e.after,e.state='interrupted'
            FROM entries e JOIN batches b ON e.batch=b.id
            WHERE e.path=? AND e.state!='pending' ORDER BY e.id DESC",
        )?;
        Ok(stmt
            .query_map([path], |r| {
                Ok(Entry {
                    id: r.get(0)?,
                    started: r.get(1)?,
                    source: r.get(2)?,
                    before: r.get(3)?,
                    after: r.get(4)?,
                    interrupted: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn content(&self, hash: &str) -> Result<Vec<u8>> {
        let (len, data) =
            self.0
                .query_row("SELECT size,data FROM contents WHERE hash=?", [hash], |r| {
                    Ok((r.get::<_, u32>(0)? as usize, r.get::<_, Vec<u8>>(1)?))
                })?;
        ensure!(len <= MAX_CONTENT_BYTES, "历史版本大小异常");
        let bytes = zstd::bulk::decompress(&data, len)?;
        ensure!(
            bytes.len() == len && sha256_hex(&bytes) == hash,
            "历史版本校验失败"
        );
        Ok(bytes)
    }
}
