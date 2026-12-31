//! Persistent WAL-mode LRU connection pool for `History` databases.
use crate::History;
use anyhow::Result;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

const POOL_CAPACITY: usize = 4;
const POOL_IDLE_TTL: Duration = Duration::from_secs(60);

struct PooledHistory {
    path: PathBuf,
    history: History,
    last_used: Instant,
}

impl PooledHistory {
    fn close_cleanly(self) {
        self.history.close_cleanly();
    }
}

struct PoolEntry {
    key: PathBuf,
    slot: Arc<Mutex<Option<PooledHistory>>>,
    last_touched: Instant,
}

struct HistoryPool {
    capacity: usize,
    entries: Mutex<Vec<PoolEntry>>,
}

impl HistoryPool {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Mutex::new(Vec::new()),
        }
    }

    fn checkout(
        &self,
        db_path: &Path,
    ) -> (
        Arc<Mutex<Option<PooledHistory>>>,
        Vec<Arc<Mutex<Option<PooledHistory>>>>,
    ) {
        let key = normalize_db_key(db_path);
        let now = Instant::now();
        let mut pool = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = pool.iter().position(|e| e.key == key) {
            pool[pos].last_touched = now;
            let entry = pool.remove(pos);
            let slot = entry.slot.clone();
            pool.insert(0, entry);
            return (slot, Vec::new());
        }
        let slot = Arc::new(Mutex::new(None));
        pool.insert(
            0,
            PoolEntry {
                key,
                slot: slot.clone(),
                last_touched: now,
            },
        );
        let mut evicted = Vec::new();
        while pool.len() > self.capacity {
            if let Some(old) = pool.pop() {
                evicted.push(old.slot);
            }
        }
        (slot, evicted)
    }

    fn with_history<T>(
        &self,
        db_path: &Path,
        create: bool,
        op: impl FnOnce(&mut History) -> Result<T>,
    ) -> Result<Option<T>> {
        if !create && !db_path.exists() {
            self.close(db_path);
            return Ok(None);
        }
        let (slot, evicted) = self.checkout(db_path);
        for old in evicted {
            close_slot(&old);
        }
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        let needs_reopen = guard.as_ref().is_none_or(|cached| !cached.path.exists());
        if needs_reopen {
            if let Some(stale) = guard.take() {
                drop(stale);
            }
            if !create && !db_path.exists() {
                return Ok(None);
            }
            let history = History::open(db_path)?;
            *guard = Some(PooledHistory {
                path: db_path.to_path_buf(),
                history,
                last_used: Instant::now(),
            });
        }
        let entry = guard.as_mut().expect("history connection opened");
        entry.last_used = Instant::now();
        let result = op(&mut entry.history)?;
        entry.last_used = Instant::now();
        Ok(Some(result))
    }

    fn close(&self, db_path: &Path) {
        let key = normalize_db_key(db_path);
        let removed = {
            let mut pool = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            pool.iter()
                .position(|e| e.key == key)
                .map(|pos| pool.remove(pos).slot)
        };
        if let Some(slot) = removed {
            close_slot(&slot);
        }
    }

    fn reap_idle(&self) {
        let now = Instant::now();
        let stale: Vec<_> = {
            let mut pool = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let mut expired = Vec::new();
            let mut i = 0;
            while i < pool.len() {
                if now.duration_since(pool[i].last_touched) >= POOL_IDLE_TTL {
                    expired.push(pool.remove(i).slot);
                } else {
                    i += 1;
                }
            }
            expired
        };
        for slot in stale {
            close_slot(&slot);
        }
    }

    fn close_all(&self) {
        let slots: Vec<_> = {
            let mut pool = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            pool.drain(..).map(|e| e.slot).collect()
        };
        for slot in slots {
            close_slot(&slot);
        }
    }
}

static HISTORY_POOL: LazyLock<HistoryPool> = LazyLock::new(|| HistoryPool::new(POOL_CAPACITY));

fn normalize_db_key(path: &Path) -> PathBuf {
    let normalized = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        PathBuf::from(normalized.to_lowercase())
    } else {
        PathBuf::from(normalized)
    }
}

fn close_slot(slot: &Arc<Mutex<Option<PooledHistory>>>) {
    if let Ok(mut guard) = slot.lock()
        && let Some(pooled) = guard.take()
    {
        pooled.close_cleanly();
    }
}

/// Run `op` against a persistent WAL-mode pooled `History` connection, creating the DB if needed.
pub fn with_history<T>(db_path: &Path, op: impl FnOnce(&mut History) -> Result<T>) -> Result<T> {
    HISTORY_POOL
        .with_history(db_path, true, op)?
        .ok_or_else(|| anyhow::anyhow!("无法打开本地历史数据库"))
}

/// Run `op` against a pooled `History` connection only if `db_path` already exists.
pub fn with_history_if_exists<T>(
    db_path: &Path,
    op: impl FnOnce(&mut History) -> Result<T>,
) -> Result<Option<T>> {
    HISTORY_POOL.with_history(db_path, false, op)
}

/// Checkpoint WAL and close any pooled connection for `db_path`.
pub fn close_pooled(db_path: &Path) {
    HISTORY_POOL.close(db_path);
}

/// Reap pooled history connections idle longer than 60 seconds.
pub fn reap_idle() {
    HISTORY_POOL.reap_idle();
}

/// Checkpoint WAL and close all pooled history connections (call on window close / app quit).
pub fn close_all() {
    HISTORY_POOL.close_all();
}
