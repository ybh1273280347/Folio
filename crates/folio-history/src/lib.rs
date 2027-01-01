//! Durable per-space history of document writes (Schema v3: WAL, Zstd raw-prefix deltas, compact integer keys).
mod activity;
mod checkpoint;
mod codec;
mod pool;
mod query;
#[cfg(test)]
mod tests;
mod timeline;

pub use activity::{Activity, Lease};
pub use checkpoint::{
    CheckpointDetail, CheckpointFile, CheckpointFileInput, CheckpointInput, CheckpointSummary,
    FileCheckpoint,
};
pub use codec::{hash32_to_hex, sha256_bytes, sha256_hex};
pub use pool::{close_all, close_pooled, reap_idle, with_history, with_history_if_exists};
pub use query::{
    BatchDetail, BatchEntry, BatchFilter, BatchSummary, ContentSlice, ResolvedRevision,
    RevisionRef, SearchMatch, SearchResult, SearchScope, TurnSummary,
};
pub use timeline::{Revision, RevisionKind, build_timeline};

use anyhow::{Result, anyhow, ensure};
use codec::{
    Codec, ContentCache, ENCODING_DELTA, ENCODING_STANDALONE, MAX_CHAIN_DEPTH_HARD,
    MIN_DELTA_BYTES, hex_to_hash32, max_chain_depth_for_size,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{
    cell::RefCell,
    collections::HashMap,
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime},
};

const SCHEMA_VERSION: i64 = 3;
const MONTH: i64 = 30 * 86400;
const LIMIT: i64 = 512 * 1024 * 1024;
const PRUNE_INTERVAL_SECS: i64 = 300;
const INCREMENTAL_VACUUM_PAGES: i64 = 64;
pub(crate) const MAX_CONTENT_BYTES: usize = 4 * 1024 * 1024;

pub(crate) const STATE_INTERRUPTED: i64 = 2;

pub(crate) const SOURCE_AUTO: i64 = 0;
pub(crate) const SOURCE_SAVE: i64 = 1;
pub(crate) const SOURCE_RESTORE: i64 = 2;
pub(crate) const SOURCE_EXTERNAL: i64 = 3;
pub(crate) const SOURCE_AGENT: i64 = 4;

pub(crate) fn source_name(code: i64) -> &'static str {
    match code {
        SOURCE_AUTO => "auto",
        SOURCE_SAVE => "save",
        SOURCE_RESTORE => "restore",
        SOURCE_EXTERNAL => "external",
        SOURCE_AGENT => "agent",
        _ => "save",
    }
}

pub(crate) fn source_code(name: &str) -> Option<i64> {
    match name {
        "auto" => Some(SOURCE_AUTO),
        "save" => Some(SOURCE_SAVE),
        "restore" => Some(SOURCE_RESTORE),
        "external" => Some(SOURCE_EXTERNAL),
        "agent" => Some(SOURCE_AGENT),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<i64>,
}

pub(crate) struct DeltaBase<'a> {
    pub id: i64,
    pub depth: i64,
    pub stored_size: usize,
    pub bytes: &'a [u8],
}

pub(crate) fn intern_path_in_tx(tx: &Connection, path: &str) -> Result<i64> {
    if let Some(id) = tx
        .prepare_cached("SELECT id FROM paths WHERE path = ?1")?
        .query_row([path], |r| r.get::<_, i64>(0))
        .optional()?
    {
        return Ok(id);
    }
    tx.prepare_cached("INSERT INTO paths(path) VALUES (?1)")?
        .execute([path])?;
    Ok(tx.last_insert_rowid())
}

pub(crate) fn lookup_path_id(conn: &Connection, path: &str) -> Result<Option<i64>> {
    Ok(conn
        .prepare_cached("SELECT id FROM paths WHERE path = ?1")?
        .query_row([path], |r| r.get::<_, i64>(0))
        .optional()?)
}

pub(crate) fn store_content_in_tx(
    tx: &Connection,
    codec: &mut Codec,
    bytes: &[u8],
    hash: &[u8; 32],
    delta_base: Option<DeltaBase<'_>>,
) -> Result<(i64, i64, usize)> {
    ensure!(bytes.len() <= MAX_CONTENT_BYTES, "历史版本超过 4 MiB 限制");
    if let Some(existing) = tx
        .prepare_cached("SELECT id, depth, stored_size FROM contents WHERE hash = ?1")?
        .query_row([hash.as_slice()], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)? as usize,
            ))
        })
        .optional()?
    {
        return Ok(existing);
    }

    let max_depth = max_chain_depth_for_size(bytes.len());
    let (encoding, depth, base_id, data) = if let Some(base) = delta_base
        && bytes.len() >= MIN_DELTA_BYTES
        && base.bytes.len() >= MIN_DELTA_BYTES
        && base.depth < max_depth
        && !base.bytes.starts_with(&[0x37, 0xA4, 0x30, 0xEC])
    {
        let delta = codec.compress_delta(base.bytes, bytes)?;
        let good_ratio = delta.len() * 100 <= base.stored_size.max(256) * 45
            && delta.len() * 2 < bytes.len();
        if good_ratio {
            (ENCODING_DELTA, base.depth + 1, Some(base.id), delta)
        } else {
            let standalone = codec.compress_standalone(bytes)?;
            if delta.len() * 100 < standalone.len() * 70 {
                (ENCODING_DELTA, base.depth + 1, Some(base.id), delta)
            } else {
                (ENCODING_STANDALONE, 0, None, standalone)
            }
        }
    } else {
        let standalone = codec.compress_standalone(bytes)?;
        (ENCODING_STANDALONE, 0, None, standalone)
    };

    let stored_size = data.len();
    tx.prepare_cached(
        "INSERT INTO contents(hash, raw_size, stored_size, encoding, depth, base_id, data)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        hash.as_slice(),
        bytes.len() as i64,
        stored_size as i64,
        encoding,
        depth,
        base_id,
        data
    ])?;
    Ok((tx.last_insert_rowid(), depth, stored_size))
}

pub struct History {
    pub(crate) conn: Connection,
    pub(crate) codec: RefCell<Codec>,
    pub(crate) cache: RefCell<ContentCache>,
}

/// Hold from disk inspection through confirmation. SQLite transactions do not
/// span the filesystem write, and separate Folio windows can be separate processes.
/// Always acquire before checking out a pooled connection.
pub fn lock_writer(database: &Path) -> std::io::Result<fs::File> {
    if let Some(parent) = database.parent() {
        fs::create_dir_all(parent)?;
    }
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(database.with_added_extension("lock"))?;
    lock.lock()?;
    Ok(lock)
}

pub struct Turn<'a> {
    pub database: &'a Path,
    pub session: &'a str,
    pub entry: &'a str,
    pub supports: fn(&Path) -> bool,
}

pub struct AgentWriteItem<'a> {
    pub path: &'a str,
    pub before: Option<&'a [u8]>,
    pub after: &'a [u8],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub path: String,
    /// Keep the trash identity in path. The original name is for display only.
    trashed_from: Option<String>,
    pub before: Option<String>,
    pub after: String,
    pub conflict: bool,
}

impl Segment {
    pub fn display_path(&self) -> &str {
        self.trashed_from.as_deref().unwrap_or(&self.path)
    }

    pub fn creation_trashed(&self) -> bool {
        self.trashed_from.is_some() && self.before.is_none()
    }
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

fn configure_connection(db: &Connection) -> Result<()> {
    db.busy_timeout(Duration::from_millis(5000))?;
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA recursive_triggers = ON;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -16000;",
    )?;
    Ok(())
}

impl History {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let mut db = Connection::open(path)?;
        db.busy_timeout(Duration::from_millis(5000))?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(version <= SCHEMA_VERSION, "本地历史数据库版本过高");
        if version == 0 {
            db.execute_batch("PRAGMA auto_vacuum = INCREMENTAL;")?;
        }
        configure_connection(&db)?;
        let database = path.to_owned();
        db.create_scalar_function(
            "turn_active",
            2,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_DIRECTONLY,
            move |args| {
                Activity::turn(&database, args.get_raw(0).as_str()?, args.get_raw(1).as_str()?)
                    .active()
                    .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))
            },
        )?;
        if version < SCHEMA_VERSION {
            // Another opener may have initialized this space while we waited.
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            ensure!(current <= SCHEMA_VERSION, "本地历史数据库版本过高");
            if current < SCHEMA_VERSION {
                tx.execute_batch(include_str!("schema.sql"))?;
            }
            tx.commit()?;
            if db.query_row("PRAGMA auto_vacuum", [], |r| r.get::<_, i64>(0))? != 2 {
                db.execute_batch("PRAGMA auto_vacuum = INCREMENTAL; VACUUM;")?;
            }
        }
        Ok(Self {
            conn: db,
            codec: RefCell::new(Codec::new()),
            cache: RefCell::new(ContentCache::new()),
        })
    }

    pub(crate) fn close_cleanly(self) {
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        drop(self.conn);
    }

    /// Reconstruct bytes for `content_id`. When `strict_verify` is true, always reads the leaf
    /// row from SQLite and verifies SHA-256 against `contents.hash` (protecting against DB tampering).
    /// When `strict_verify` is false (read-only search), uses in-memory cache + Zstd xxHash64 frame checksum.
    pub(crate) fn reconstruct_by_id(
        &self,
        content_id: i64,
        strict_verify: bool,
    ) -> Result<Arc<[u8]>> {
        Self::reconstruct_by_id_on(
            &self.conn,
            &mut self.codec.borrow_mut(),
            &mut self.cache.borrow_mut(),
            content_id,
            strict_verify,
        )
    }

    pub(crate) fn reconstruct_by_id_on(
        conn: &Connection,
        codec: &mut Codec,
        cache: &mut ContentCache,
        content_id: i64,
        strict_verify: bool,
    ) -> Result<Arc<[u8]>> {
        struct Step {
            hash: [u8; 32],
            raw_size: usize,
            encoding: i64,
            data: Vec<u8>,
        }

        let mut chain: Vec<Step> = Vec::new();
        let mut cursor = content_id;
        let mut base_bytes: Option<Arc<[u8]>> = None;

        for hop in 0..=(MAX_CHAIN_DEPTH_HARD as usize + 2) {
            if hop > 0 || !strict_verify {
                let meta = conn
                    .prepare_cached(
                        "SELECT hash, raw_size, encoding, base_id FROM contents WHERE id = ?1",
                    )?
                    .query_row([cursor], |r| {
                        Ok((
                            r.get::<_, Vec<u8>>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, Option<i64>>(3)?,
                        ))
                    })?;
                ensure!(meta.0.len() == 32, "历史版本哈希损坏");
                let mut hash = [0u8; 32];
                hash.copy_from_slice(&meta.0);
                if let Some(cached) = cache.get(&hash) {
                    if chain.is_empty() {
                        return Ok(cached);
                    }
                    base_bytes = Some(cached);
                    break;
                }
            }

            let (hash_vec, raw_size, encoding, base_id, data) = conn
                .prepare_cached(
                    "SELECT hash, raw_size, encoding, base_id, data FROM contents WHERE id = ?1",
                )?
                .query_row([cursor], |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, Vec<u8>>(4)?,
                    ))
                })?;
            ensure!(hash_vec.len() == 32, "历史版本哈希损坏");
            ensure!(
                raw_size >= 0 && (raw_size as usize) <= MAX_CONTENT_BYTES,
                "历史版本大小异常"
            );
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&hash_vec);
            chain.push(Step {
                hash,
                raw_size: raw_size as usize,
                encoding,
                data,
            });
            if encoding == ENCODING_STANDALONE {
                break;
            }
            let Some(parent) = base_id else {
                anyhow::bail!("历史增量版本缺少基座记录");
            };
            cursor = parent;
        }

        ensure!(!chain.is_empty(), "历史版本记录不存在");
        let mut current = match base_bytes {
            Some(bytes) => bytes,
            None => {
                let root = chain.pop().unwrap();
                ensure!(
                    root.encoding == ENCODING_STANDALONE,
                    "历史版本增量链超出最大深度"
                );
                let decoded = codec.decompress_standalone(&root.data, root.raw_size)?;
                if strict_verify && chain.is_empty() {
                    ensure!(
                        decoded.len() == root.raw_size && sha256_bytes(&decoded) == root.hash,
                        "历史版本校验失败"
                    );
                }
                let arc: Arc<[u8]> = Arc::from(decoded);
                cache.insert(root.hash, arc.clone());
                arc
            }
        };

        while let Some(step) = chain.pop() {
            ensure!(step.encoding == ENCODING_DELTA, "历史版本编码异常");
            let decoded = codec.decompress_delta(&current, &step.data, step.raw_size)?;
            if strict_verify && chain.is_empty() {
                ensure!(
                    decoded.len() == step.raw_size && sha256_bytes(&decoded) == step.hash,
                    "历史版本校验失败"
                );
            }
            let arc: Arc<[u8]> = Arc::from(decoded);
            cache.insert(step.hash, arc.clone());
            current = arc;
        }

        Ok(current)
    }

    /// Call under the same writer lock as prepare and finish. Never infer a
    /// successful save from a missing file or an unreadable revision.
    pub fn reconcile(&mut self, path: &str, disk: &str) -> Result<()> {
        let Some(path_id) = lookup_path_id(&self.conn, path)? else {
            return Ok(());
        };
        let pending = self
            .conn
            .prepare_cached(
                "SELECT e.id, cb.hash, ca.hash, COALESCE(af.created, 0)
                 FROM entries e
                 JOIN contents cb ON cb.id = e.before_id
                 JOIN contents ca ON ca.id = e.after_id
                 LEFT JOIN agent_files af ON af.entry = e.id
                 WHERE e.path_id = ?1 AND e.state = 0",
            )?
            .query_row([path_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, bool>(3)?,
                ))
            })
            .optional()?;
        if let Some((id, before, after, created)) = pending {
            let disk_hash = hex_to_hash32(disk);
            let disk_slice = disk_hash.as_ref().map(|h| h.as_slice());
            if disk_slice == Some(after.as_slice()) {
                self.finish(id)?;
            } else if (created && disk.is_empty())
                || (!created && disk_slice == Some(before.as_slice()))
            {
                self.cancel(id)?;
            } else {
                self.conn
                    .prepare_cached("UPDATE entries SET state = ?1 WHERE id = ?2")?
                    .execute(params![STATE_INTERRUPTED, id])?;
            }
        }
        Ok(())
    }

    pub fn observe(&mut self, path: &str, before: &[u8], disk: &[u8]) -> Result<()> {
        let disk_hash = sha256_bytes(disk);
        let disk_hex = hash32_to_hex(&disk_hash);
        self.reconcile(path, &disk_hex)?;
        let last: Option<Vec<u8>> = if let Some(path_id) = lookup_path_id(&self.conn, path)? {
            self.conn
                .prepare_cached(
                    "SELECT ca.hash
                     FROM entries e JOIN contents ca ON ca.id = e.after_id
                     WHERE e.path_id = ?1 AND e.state = 1
                     ORDER BY e.id DESC LIMIT 1",
                )?
                .query_row([path_id], |row| row.get(0))
                .optional()?
        } else {
            None
        };
        if last.as_deref() != Some(disk_hash.as_slice()) && before != disk {
            let before_hash = sha256_bytes(before);
            let id = self.prepare_hashed(
                path,
                Source::External,
                before,
                &before_hash,
                disk,
                &disk_hash,
            )?;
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
        let before_bytes = before.unwrap_or_default();
        let before_hash = sha256_bytes(before_bytes);
        let disk_hex = if before.is_some() {
            hash32_to_hex(&before_hash)
        } else {
            String::new()
        };
        self.reconcile(path, &disk_hex)?;
        let after_hash = sha256_bytes(after);
        self.prepare_hashed(
            path,
            Source::Agent {
                session: turn.session,
                turn: turn.entry,
                created: before.is_none(),
            },
            before_bytes,
            &before_hash,
            after,
            &after_hash,
        )
    }

    /// Reconcile and prepare an entire batch of agent file writes in ONE SQLite transaction.
    pub fn prepare_agent_batch(
        &mut self,
        turn: &Turn,
        items: &[AgentWriteItem<'_>],
    ) -> Result<Vec<i64>> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        // Compute hashes before opening the write transaction to minimize lock duration.
        let hashed: Vec<(&str, Option<[u8; 32]>, [u8; 32], &[u8], &[u8], bool)> = items
            .iter()
            .map(|item| {
                let before_bytes = item.before.unwrap_or_default();
                let before_hash = sha256_bytes(before_bytes);
                let after_hash = sha256_bytes(item.after);
                (
                    item.path,
                    item.before.map(|_| before_hash),
                    after_hash,
                    before_bytes,
                    item.after,
                    item.before.is_none(),
                )
            })
            .collect();

        // Reconcile any lingering pending entries for these paths first.
        for &(path, before_opt, _, _, _, _) in &hashed {
            let disk_hex = before_opt
                .as_ref()
                .map(|h| hash32_to_hex(h))
                .unwrap_or_default();
            self.reconcile(path, &disk_hex)?;
        }

        let now = unix_now()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut codec = self.codec.borrow_mut();

        let batch = if let Some(existing) = tx
            .prepare_cached("SELECT batch FROM turns WHERE session = ?1 AND turn = ?2")?
            .query_row([turn.session, turn.entry], |r| r.get::<_, i64>(0))
            .optional()?
        {
            existing
        } else {
            tx.prepare_cached("INSERT INTO batches(source, started, token) VALUES (?1, ?2, NULL)")?
                .execute(params![SOURCE_AGENT, now])?;
            let batch = tx.last_insert_rowid();
            tx.prepare_cached("INSERT INTO turns(batch, session, turn) VALUES (?1, ?2, ?3)")?
                .execute(params![batch, turn.session, turn.entry])?;
            batch
        };

        let mut ids = Vec::with_capacity(hashed.len());
        for (path, before_opt, after_hash, before_bytes, after_bytes, created) in hashed {
            let path_id = intern_path_in_tx(&tx, path)?;
            let before_hash = before_opt.unwrap_or_else(|| sha256_bytes(b""));
            let (before_id, before_depth, before_stored) =
                store_content_in_tx(&tx, &mut codec, before_bytes, &before_hash, None)?;
            let delta_base = (!created).then_some(DeltaBase {
                id: before_id,
                depth: before_depth,
                stored_size: before_stored,
                bytes: before_bytes,
            });
            let (after_id, _, _) =
                store_content_in_tx(&tx, &mut codec, after_bytes, &after_hash, delta_base)?;
            tx.prepare_cached(
                "INSERT INTO entries(batch, path_id, before_id, after_id, state)
                 VALUES (?1, ?2, ?3, ?4, 0)",
            )?
            .execute(params![batch, path_id, before_id, after_id])?;
            let id = tx.last_insert_rowid();
            tx.prepare_cached(
                "INSERT INTO agent_files(entry, original_path, created) VALUES (?1, ?2, ?3)",
            )?
            .execute(params![id, path, created])?;
            ids.push(id);
        }

        drop(codec);
        tx.commit()?;
        Ok(ids)
    }

    pub fn prepare(
        &mut self,
        path: &str,
        source: Source,
        before: &[u8],
        after: &[u8],
    ) -> Result<i64> {
        let before_hash = sha256_bytes(before);
        let after_hash = sha256_bytes(after);
        self.prepare_hashed(path, source, before, &before_hash, after, &after_hash)
    }

    /// Prepare a write using caller-supplied SHA-256 digests to avoid redundant hashing.
    pub fn prepare_hashed(
        &mut self,
        path: &str,
        source: Source,
        before: &[u8],
        before_hash: &[u8; 32],
        after: &[u8],
        after_hash: &[u8; 32],
    ) -> Result<i64> {
        let (kind, group) = match source {
            Source::Auto(token) => (SOURCE_AUTO, Some(token)),
            Source::Save => (SOURCE_SAVE, None),
            Source::Restore => (SOURCE_RESTORE, None),
            Source::External => (SOURCE_EXTERNAL, None),
            Source::Agent { .. } => (SOURCE_AGENT, None),
        };
        let now = unix_now()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut codec = self.codec.borrow_mut();
        let mut cache = self.cache.borrow_mut();

        let path_id = intern_path_in_tx(&tx, path)?;
        let (before_id, before_depth, before_stored) =
            store_content_in_tx(&tx, &mut codec, before, before_hash, None)?;

        // For an active Auto-save merge window, delta `after` against the window's initial
        // `before_id` rather than the transient intermediate `before` that `finish()` will merge away.
        // This guarantees the transient intermediate blob has 0 dependents and is immediately collected.
        let mut window_base_buf: Option<Arc<[u8]>> = None;
        let mut window_base_meta: Option<(i64, i64, usize)> = None;
        if let Some(token) = group {
            let prev = tx
                .prepare_cached(
                    "SELECT p.before_id, cb.depth, cb.stored_size
                     FROM entries p
                     JOIN batches pb ON pb.id = p.batch
                     JOIN contents cb ON cb.id = p.before_id
                     WHERE p.id = (SELECT max(id) FROM entries WHERE path_id = ?1)
                       AND p.state = 1
                       AND p.after_id = ?2
                       AND pb.token = ?3
                       AND (?4 - pb.started) BETWEEN 0 AND 299",
                )?
                .query_row(params![path_id, before_id, token, now], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)? as usize,
                    ))
                })
                .optional()?;
            if let Some((win_id, win_depth, win_stored)) = prev {
                window_base_buf = Some(Self::reconstruct_by_id_on(
                    &tx, &mut codec, &mut cache, win_id, false,
                )?);
                window_base_meta = Some((win_id, win_depth, win_stored));
            }
        }

        let delta_base = if let (Some(buf), Some((id, depth, stored))) =
            (&window_base_buf, window_base_meta)
        {
            Some(DeltaBase {
                id,
                depth,
                stored_size: stored,
                bytes: buf,
            })
        } else if !matches!(source, Source::Agent { created: true, .. }) {
            Some(DeltaBase {
                id: before_id,
                depth: before_depth,
                stored_size: before_stored,
                bytes: before,
            })
        } else {
            None
        };

        let (after_id, _, _) =
            store_content_in_tx(&tx, &mut codec, after, after_hash, delta_base)?;

        let turn = match source {
            Source::Agent { session, turn, .. } => tx
                .prepare_cached("SELECT batch FROM turns WHERE session = ?1 AND turn = ?2")?
                .query_row([session, turn], |r| r.get::<_, i64>(0))
                .optional()?,
            _ => None,
        };
        let batch = if let Some(batch) = turn {
            batch
        } else {
            tx.prepare_cached("INSERT INTO batches(source, started, token) VALUES (?1, ?2, ?3)")?
                .execute(params![kind, now, group])?;
            let batch = tx.last_insert_rowid();
            if let Source::Agent { session, turn, .. } = source {
                tx.prepare_cached("INSERT INTO turns(batch, session, turn) VALUES (?1, ?2, ?3)")?
                    .execute(params![batch, session, turn])?;
            }
            batch
        };
        tx.prepare_cached(
            "INSERT INTO entries(batch, path_id, before_id, after_id, state)
             VALUES (?1, ?2, ?3, ?4, 0)",
        )?
        .execute(params![batch, path_id, before_id, after_id])?;
        let id = tx.last_insert_rowid();
        if let Source::Agent { created, .. } = source {
            tx.prepare_cached(
                "INSERT INTO agent_files(entry, original_path, created) VALUES (?1, ?2, ?3)",
            )?
            .execute(params![id, path, created])?;
        }
        drop(cache);
        drop(codec);
        tx.commit()?;
        Ok(id)
    }

    pub fn cancel(&mut self, id: i64) -> Result<()> {
        self.cancel_batch(&[id])
    }

    pub fn cancel_batch(&mut self, ids: &[i64]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for &id in ids {
            let batch = tx
                .prepare_cached(
                    "DELETE FROM entries WHERE id = ?1 AND state = 0 RETURNING batch",
                )?
                .query_row([id], |r| r.get::<_, i64>(0))?;
            tx.prepare_cached(
                "DELETE FROM batches
                 WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM entries WHERE batch = ?1)",
            )?
            .execute([batch])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn finish(&mut self, id: i64) -> Result<()> {
        self.finish_batch(&[id])
    }

    /// Confirm one or more pending entries in ONE SQLite transaction and run throttled GC once.
    pub fn finish_batch(&mut self, ids: &[i64]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut latest_now = 0i64;
        for &id in ids {
            let (batch, now, previous) = tx
                .prepare_cached(
                    "SELECT b.id, b.started, (
                        SELECT p.id FROM entries p JOIN batches pb ON pb.id = p.batch
                        WHERE p.id = (SELECT max(id) FROM entries WHERE path_id = e.path_id AND id < e.id)
                          AND p.state = 1
                          AND p.after_id = e.before_id
                          AND pb.token = b.token
                          AND b.started - pb.started BETWEEN 0 AND 299
                     )
                     FROM entries e JOIN batches b ON e.batch = b.id
                     WHERE e.id = ?1 AND e.state = 0",
                )?
                .query_row([id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                    ))
                })?;
            latest_now = latest_now.max(now);
            if let Some(previous) = previous {
                tx.prepare_cached(
                    "UPDATE entries
                     SET after_id = (SELECT after_id FROM entries WHERE id = ?1)
                     WHERE id = ?2",
                )?
                .execute([id, previous])?;
                tx.prepare_cached("DELETE FROM batches WHERE id = ?1")?
                    .execute([batch])?;
            } else {
                tx.prepare_cached("UPDATE entries SET state = 1 WHERE id = ?1")?
                    .execute([id])?;
            }
        }
        let pruned = Self::maybe_prune(&tx, latest_now, LIMIT)?;
        tx.commit()?;
        if pruned {
            let _ = self
                .conn
                .execute_batch(&format!("PRAGMA incremental_vacuum({INCREMENTAL_VACUUM_PAGES});"));
        }
        Ok(())
    }

    fn maybe_prune(db: &Connection, now: i64, limit: i64) -> Result<bool> {
        let (bytes, last_prune): (i64, i64) = db
            .prepare_cached("SELECT bytes, last_prune FROM usage")?
            .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        if bytes <= limit && now.saturating_sub(last_prune) < PRUNE_INTERVAL_SECS {
            return Ok(false);
        }
        let removed = Self::prune(db, now, limit)?;
        db.prepare_cached("UPDATE usage SET last_prune = ?1")?
            .execute([now])?;
        Ok(removed)
    }

    pub(crate) fn prune(db: &Connection, now: i64, limit: i64) -> Result<bool> {
        let mut removed_any = false;
        let expired_batches = db
            .prepare_cached(
                "DELETE FROM batches WHERE started <= ?1 AND NOT EXISTS
                 (SELECT 1 FROM entries WHERE batch = batches.id AND state = 0)
                 AND NOT EXISTS (SELECT 1 FROM turns WHERE batch = batches.id
                                 AND turn_active(session, turn))",
            )?
            .execute([now - MONTH])?;
        let expired_cps = db
            .prepare_cached("DELETE FROM checkpoints WHERE pinned = 0 AND created <= ?1")?
            .execute([now - MONTH])?;
        removed_any |= expired_batches > 0 || expired_cps > 0;

        while db
            .prepare_cached("SELECT bytes FROM usage")?
            .query_row([], |r| r.get::<_, i64>(0))?
            > limit
        {
            let removed_batch = db
                .prepare_cached(
                    "DELETE FROM batches WHERE id = (
                        SELECT id FROM batches
                        WHERE NOT EXISTS (SELECT 1 FROM entries WHERE batch = batches.id AND state = 0)
                          AND NOT EXISTS (SELECT 1 FROM turns WHERE batch = batches.id
                                          AND turn_active(session, turn))
                        ORDER BY started, id LIMIT 1
                    )",
                )?
                .execute([])?;
            if removed_batch > 0 {
                removed_any = true;
                continue;
            }
            let removed_checkpoint = db
                .prepare_cached(
                    "DELETE FROM checkpoints WHERE id = (
                        SELECT id FROM checkpoints WHERE pinned = 0
                        ORDER BY created, id LIMIT 1
                    )",
                )?
                .execute([])?;
            if removed_checkpoint == 0 {
                break;
            }
            removed_any = true;
        }
        Ok(removed_any)
    }

    pub fn relocate(&mut self, moves: &[(String, String)], folder: bool) -> Result<()> {
        if moves.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (old, new) in moves {
            if old == new {
                continue;
            }
            if folder {
                let prefix_low = format!("{old}/");
                let prefix_high = format!("{old}0");
                let matched: Vec<(i64, String)> = {
                    let mut stmt = tx.prepare_cached(
                        "SELECT id, path FROM paths WHERE path >= ?1 AND path < ?2",
                    )?;
                    stmt.query_map(params![&prefix_low, &prefix_high], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })?
                    .collect::<rusqlite::Result<_>>()?
                };
                for (old_id, old_path) in matched {
                    let suffix = &old_path[old.len()..];
                    let new_path = format!("{new}{suffix}");
                    rename_or_merge_path_in_tx(&tx, old_id, &new_path)?;
                }
            } else if let Some(old_id) = lookup_path_id(&tx, old)? {
                rename_or_merge_path_in_tx(&tx, old_id, new)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn reconcile_turn(&mut self, session: &str, turn: &str, root: &Path) -> Result<()> {
        let paths = self
            .conn
            .prepare_cached(
                "SELECT p.path
                 FROM entries e
                 JOIN turns t ON e.batch = t.batch
                 JOIN paths p ON p.id = e.path_id
                 WHERE t.session = ?1 AND t.turn = ?2 AND e.state = 0",
            )?
            .query_map([session, turn], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for path in paths {
            self.reconcile_file(&path, &root.join(&path))?;
        }
        Ok(())
    }

    /// Keep segment metadata and subsequent content lookups on one WAL snapshot.
    pub fn read_snapshot<T>(&self, read: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        let tx = self.conn.unchecked_transaction()?;
        let result = read(self)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn segments(&self, session: &str, turn: &str) -> Result<Vec<Segment>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT p.path, cb.hash, ca.hash, f.created,
                    p.path != f.original_path OR e.state != 1, e.id,
                    (SELECT max(id) FROM entries WHERE path_id = e.path_id AND id < e.id),
                    CASE WHEN p.path GLOB ':trash/*' AND e.state = 1 THEN f.original_path END
             FROM turns t
             JOIN entries e ON t.batch = e.batch
             JOIN paths p ON p.id = e.path_id
             JOIN contents cb ON cb.id = e.before_id
             JOIN contents ca ON ca.id = e.after_id
             JOIN agent_files f ON f.entry = e.id
             WHERE t.session = ?1 AND t.turn = ?2
             ORDER BY p.path, e.id",
        )?;
        let mut rows = stmt.query([session, turn])?;
        let mut result: Vec<Segment> = Vec::new();
        let mut previous = None;
        while let Some(row) = rows.next()? {
            push_segment_row(
                &mut result,
                &mut previous,
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
            );
        }
        result.retain(|s| s.conflict || s.before.as_ref() != Some(&s.after));
        Ok(result)
    }

    /// Return net-effective segments grouped by turn ID for an entire AI session in one query.
    /// Turns whose net edits cancel out (without conflict) are omitted.
    pub fn session_segments(&self, session: &str) -> Result<HashMap<String, Vec<Segment>>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT t.turn, p.path, cb.hash, ca.hash, f.created,
                    p.path != f.original_path OR e.state != 1, e.id,
                    (SELECT max(id) FROM entries WHERE path_id = e.path_id AND id < e.id),
                    CASE WHEN p.path GLOB ':trash/*' AND e.state = 1 THEN f.original_path END
             FROM turns t
             JOIN entries e ON t.batch = e.batch
             JOIN paths p ON p.id = e.path_id
             JOIN contents cb ON cb.id = e.before_id
             JOIN contents ca ON ca.id = e.after_id
             JOIN agent_files f ON f.entry = e.id
             WHERE t.session = ?1
             ORDER BY t.turn, p.path, e.id",
        )?;
        let mut rows = stmt.query([session])?;
        let mut by_turn: HashMap<String, Vec<Segment>> = HashMap::new();
        let mut current_turn: Option<String> = None;
        let mut current_segments: Vec<Segment> = Vec::new();
        let mut previous: Option<i64> = None;

        while let Some(row) = rows.next()? {
            let turn: String = row.get(0)?;
            if current_turn.as_deref() != Some(turn.as_str()) {
                if let Some(finished_turn) = current_turn.replace(turn) {
                    current_segments.retain(|s| s.conflict || s.before.as_ref() != Some(&s.after));
                    if !current_segments.is_empty() {
                        by_turn.insert(finished_turn, std::mem::take(&mut current_segments));
                    }
                }
                previous = None;
            }
            push_segment_row(
                &mut current_segments,
                &mut previous,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
            );
        }
        if let Some(finished_turn) = current_turn {
            current_segments.retain(|s| s.conflict || s.before.as_ref() != Some(&s.after));
            if !current_segments.is_empty() {
                by_turn.insert(finished_turn, current_segments);
            }
        }
        Ok(by_turn)
    }

    pub fn entries(&self, path: &str) -> Result<Vec<Entry>> {
        let Some(path_id) = lookup_path_id(&self.conn, path)? else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.id, b.started, b.source, cb.hash, ca.hash, e.state = 2
             FROM entries e
             JOIN batches b ON e.batch = b.id
             JOIN contents cb ON cb.id = e.before_id
             JOIN contents ca ON ca.id = e.after_id
             WHERE e.path_id = ?1 AND e.state != 0
             ORDER BY e.id DESC",
        )?;
        Ok(stmt
            .query_map([path_id], |r| {
                let before_blob: Vec<u8> = r.get(3)?;
                let after_blob: Vec<u8> = r.get(4)?;
                Ok(Entry {
                    id: r.get(0)?,
                    started: r.get(1)?,
                    source: source_name(r.get::<_, i64>(2)?).to_owned(),
                    before: hash32_to_hex(&before_blob),
                    after: hash32_to_hex(&after_blob),
                    interrupted: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn content(&self, hash: &str) -> Result<Vec<u8>> {
        let hash32 = hex_to_hash32(hash).ok_or_else(|| anyhow!("历史版本哈希格式无效"))?;
        let id: i64 = self
            .conn
            .prepare_cached("SELECT id FROM contents WHERE hash = ?1")?
            .query_row([hash32.as_slice()], |r| r.get(0))?;
        let arc = self.reconstruct_by_id(id, true)?;
        Ok(arc.to_vec())
    }
}

#[allow(clippy::too_many_arguments)]
fn push_segment_row(
    result: &mut Vec<Segment>,
    previous: &mut Option<i64>,
    path: String,
    before_blob: Vec<u8>,
    after_blob: Vec<u8>,
    created: bool,
    mut conflict: bool,
    entry_id: i64,
    prev_entry_id: Option<i64>,
    mut trashed_from: Option<String>,
) {
    let before = if created {
        None
    } else {
        Some(hash32_to_hex(&before_blob))
    };
    let after = hash32_to_hex(&after_blob);
    let adjacent = *previous == prev_entry_id;
    *previous = Some(entry_id);
    if let Some(last) = result.last_mut().filter(|last| last.path == path) {
        if adjacent && before.as_ref() == Some(&last.after) {
            last.after = after;
            last.conflict |= conflict;
            if last.trashed_from != trashed_from {
                last.trashed_from = None;
            }
            return;
        }
        last.conflict = true;
        last.trashed_from = None;
        trashed_from = None;
        conflict = true;
    }
    result.push(Segment {
        path,
        trashed_from,
        before,
        after,
        conflict,
    });
}

fn rename_or_merge_path_in_tx(tx: &Connection, old_id: i64, new_path: &str) -> Result<()> {
    if let Some(existing_id) = lookup_path_id(tx, new_path)? {
        if existing_id == old_id {
            return Ok(());
        }
        tx.prepare_cached("UPDATE entries SET path_id = ?1 WHERE path_id = ?2")?
            .execute([existing_id, old_id])?;
        tx.prepare_cached(
            "DELETE FROM checkpoint_files
             WHERE path_id = ?2
               AND EXISTS (
                   SELECT 1 FROM checkpoint_files cf2
                   WHERE cf2.checkpoint = checkpoint_files.checkpoint AND cf2.path_id = ?1
               )",
        )?
        .execute([existing_id, old_id])?;
        tx.prepare_cached("UPDATE checkpoint_files SET path_id = ?1 WHERE path_id = ?2")?
            .execute([existing_id, old_id])?;
        tx.prepare_cached("DELETE FROM paths WHERE id = ?1")?
            .execute([old_id])?;
    } else {
        tx.prepare_cached("UPDATE paths SET path = ?1 WHERE id = ?2")?
            .execute(params![new_path, old_id])?;
    }
    Ok(())
}

pub(crate) fn unix_now() -> Result<i64> {
    Ok(SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_secs() as i64)
}
