//! Lazy single-project in-memory f32 vector cache with multi-core dot-product scan
//! and bounded memory/idle lifetime.

use rusqlite::Connection;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

/// Cap resident cache memory at 256 MiB (~65,536 × 1024-dim f32 vectors).
/// Larger indexes fall back cleanly to sqlite-vec without unbounded RAM growth.
const MAX_CACHE_BYTES: usize = 256 * 1024 * 1024;
const IDLE_TTL: Duration = Duration::from_secs(300);
const PARALLEL_THRESHOLD: usize = 1024;

struct CachedVectorIndex {
    db_key: PathBuf,
    embed_dim: usize,
    vec_revision: String,
    chunk_ids: Vec<i64>,
    id_to_row: HashMap<i64, usize>,
    /// Row-major L2-normalized vectors: `chunk_ids.len() * embed_dim`.
    flat_vectors: Vec<f32>,
    last_used: Instant,
}

static ACTIVE_CACHE: OnceLock<Mutex<Option<CachedVectorIndex>>> = OnceLock::new();

fn cache_slot() -> &'static Mutex<Option<CachedVectorIndex>> {
    ACTIVE_CACHE.get_or_init(|| Mutex::new(None))
}

/// Drop the process-wide cached vector matrix immediately.
pub fn clear_vector_cache() {
    if let Ok(mut guard) = cache_slot().lock() {
        *guard = None;
    }
}

/// Drop the cached vector matrix if it belongs to `db_path`.
pub fn clear_vector_cache_for(db_path: &Path) {
    let key = normalize_db_key(db_path);
    if let Ok(mut guard) = cache_slot().lock()
        && guard.as_ref().is_some_and(|c| c.db_key == key)
    {
        *guard = None;
    }
}

/// Drop the cached vector matrix if it has exceeded the idle TTL.
pub fn evict_vector_cache_if_idle() {
    let now = Instant::now();
    if let Ok(mut guard) = cache_slot().lock()
        && guard
            .as_ref()
            .is_some_and(|c| now.saturating_duration_since(c.last_used) >= IDLE_TTL)
    {
        *guard = None;
    }
}

fn normalize_db_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Result of attempting a cached flat-vector top-k search:
/// - `Ok(Some(hits))`: `(chunk_id, cosine_score)` sorted by `score DESC, chunk_id ASC`.
/// - `Ok(None)`: index exceeds memory cap or lacks a revision; caller should fall back to sqlite-vec.
pub(crate) fn search_cached_top_k(
    conn: &Connection,
    db_path: &Path,
    embed_dim: usize,
    vec_revision: Option<&str>,
    query: &[f32],
    allowed_chunk_ids: Option<&HashSet<i64>>,
    limit: usize,
) -> Result<Option<Vec<(i64, f64)>>, String> {
    if limit == 0 || embed_dim == 0 || query.len() != embed_dim {
        return Ok(Some(Vec::new()));
    }
    let Some(revision) = vec_revision else {
        return Ok(None);
    };
    let db_key = normalize_db_key(db_path);
    let now = Instant::now();

    let mut guard = cache_slot()
        .lock()
        .map_err(|_| "向量缓存锁已损坏".to_owned())?;

    let needs_load = match guard.as_ref() {
        Some(cached)
            if cached.db_key == db_key
                && cached.embed_dim == embed_dim
                && cached.vec_revision == revision
                && now.saturating_duration_since(cached.last_used) < IDLE_TTL =>
        {
            false
        }
        _ => true,
    };

    if needs_load {
        // Release the previous project's matrix before loading the new one to avoid peak doubling.
        *guard = None;
        let Some(loaded) = load_active_vectors(conn, db_key, embed_dim, revision.to_owned(), now)?
        else {
            return Ok(None);
        };
        *guard = Some(loaded);
    }

    let cached = guard.as_mut().expect("vector cache populated");
    cached.last_used = now;
    if cached.chunk_ids.is_empty() {
        return Ok(Some(Vec::new()));
    }

    let Some(q_unit) = normalize_vec(query) else {
        return Ok(Some(Vec::new()));
    };
    let hits = scan_top_k(
        &cached.chunk_ids,
        &cached.flat_vectors,
        embed_dim,
        &q_unit,
        allowed_chunk_ids,
        limit,
    );
    Ok(Some(hits))
}

/// Fast path for MMR candidate vector lookup when the vector cache is already warm.
pub(crate) fn cached_candidate_vectors(
    db_path: &Path,
    embed_dim: usize,
    vec_revision: Option<&str>,
    chunk_ids: &[i64],
) -> Option<HashMap<i64, Vec<f32>>> {
    let revision = vec_revision?;
    let db_key = normalize_db_key(db_path);
    let now = Instant::now();
    let mut guard = cache_slot().lock().ok()?;
    let cached = guard.as_mut()?;
    if cached.db_key != db_key
        || cached.embed_dim != embed_dim
        || cached.vec_revision != revision
        || now.saturating_duration_since(cached.last_used) >= IDLE_TTL
    {
        return None;
    }
    cached.last_used = now;
    let mut out = HashMap::with_capacity(chunk_ids.len());
    for &id in chunk_ids {
        if let Some(&row) = cached.id_to_row.get(&id) {
            let start = row * embed_dim;
            out.insert(id, cached.flat_vectors[start..start + embed_dim].to_vec());
        }
    }
    Some(out)
}

fn load_active_vectors(
    conn: &Connection,
    db_key: PathBuf,
    embed_dim: usize,
    vec_revision: String,
    now: Instant,
) -> Result<Option<CachedVectorIndex>, String> {
    // Collect active vectorized chunk IDs using the covering index on `chunks(content_hash, has_vector)`.
    // Never join `chunks_vec` against `chunks`: sqlite-vec's point lookup is O(N) per row.
    let active_ids: HashSet<i64> = {
        let mut stmt = conn
            .prepare(
                "SELECT c.id FROM chunks c
                 WHERE c.has_vector = 1
                   AND EXISTS (SELECT 1 FROM documents d WHERE d.content_hash = c.content_hash AND d.active = 1)",
            )
            .map_err(|e| e.to_string())?;
        stmt.query_map([], |row| row.get::<_, i64>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<HashSet<_>, _>>()
            .map_err(|e| e.to_string())?
    };

    let count = active_ids.len();
    let needed_bytes = count
        .checked_mul(embed_dim)
        .and_then(|elems| elems.checked_mul(std::mem::size_of::<f32>()));
    if needed_bytes.is_none_or(|bytes| bytes > MAX_CACHE_BYTES) {
        return Ok(None);
    }

    let mut chunk_ids = Vec::with_capacity(count);
    let mut id_to_row = HashMap::with_capacity(count);
    let mut flat_vectors = Vec::with_capacity(count * embed_dim);

    if count > 0 {
        let loaded_from_shadow = try_load_from_shadow_chunks(
            conn,
            &active_ids,
            embed_dim,
            &mut chunk_ids,
            &mut id_to_row,
            &mut flat_vectors,
        )?;
        if !loaded_from_shadow {
            chunk_ids.clear();
            id_to_row.clear();
            flat_vectors.clear();
            load_from_vtab_scan(
                conn,
                &active_ids,
                embed_dim,
                &mut chunk_ids,
                &mut id_to_row,
                &mut flat_vectors,
            )?;
        }
    }

    Ok(Some(CachedVectorIndex {
        db_key,
        embed_dim,
        vec_revision,
        chunk_ids,
        id_to_row,
        flat_vectors,
        last_used: now,
    }))
}

fn push_normalized_vector(
    chunk_id: i64,
    bytes: &[u8],
    embed_dim: usize,
    chunk_ids: &mut Vec<i64>,
    id_to_row: &mut HashMap<i64, usize>,
    flat_vectors: &mut Vec<f32>,
) {
    let row_idx = chunk_ids.len();
    chunk_ids.push(chunk_id);
    id_to_row.insert(chunk_id, row_idx);

    let start = flat_vectors.len();
    let mut norm_sq = 0.0_f64;
    for chunk in bytes.chunks_exact(4) {
        let val = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        norm_sq += f64::from(val) * f64::from(val);
        flat_vectors.push(val);
    }
    let norm = norm_sq.sqrt();
    if norm > 1e-12 {
        let inv = (1.0 / norm) as f32;
        for x in &mut flat_vectors[start..start + embed_dim] {
            *x *= inv;
        }
    } else {
        flat_vectors[start..start + embed_dim].fill(0.0);
    }
}

/// Fast sequential read of sqlite-vec's packed shadow chunks (`chunks_vec_chunks` +
/// `chunks_vec_vector_chunks00`). Avoids sqlite-vec's per-row `sqlite3_blob_open` +
/// overflow-chain walk in `vec0_get_vector_data`, reading each 1024-vector slab once.
fn try_load_from_shadow_chunks(
    conn: &Connection,
    active_ids: &HashSet<i64>,
    embed_dim: usize,
    chunk_ids: &mut Vec<i64>,
    id_to_row: &mut HashMap<i64, usize>,
    flat_vectors: &mut Vec<f32>,
) -> Result<bool, String> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT c.size, c.validity, c.rowids, vc.vectors
         FROM chunks_vec_chunks c
         JOIN chunks_vec_vector_chunks00 vc ON vc.rowid = c.chunk_id",
    ) else {
        return Ok(false);
    };
    let mut rows = match stmt.query([]) {
        Ok(rows) => rows,
        Err(_) => return Ok(false),
    };
    let vec_bytes = embed_dim * 4;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let size: i64 = row.get(0).map_err(|e| e.to_string())?;
        let slots = usize::try_from(size).unwrap_or(0);
        if slots == 0 {
            continue;
        }
        let validity = row
            .get_ref(1)
            .map_err(|e| e.to_string())?
            .as_bytes()
            .map_err(|e| e.to_string())?;
        let rowids = row
            .get_ref(2)
            .map_err(|e| e.to_string())?
            .as_bytes()
            .map_err(|e| e.to_string())?;
        let vectors = row
            .get_ref(3)
            .map_err(|e| e.to_string())?
            .as_bytes()
            .map_err(|e| e.to_string())?;
        if validity.len() * 8 < slots
            || rowids.len() < slots * 8
            || vectors.len() < slots * vec_bytes
        {
            return Ok(false);
        }
        for slot in 0..slots {
            if (validity[slot >> 3] >> (slot & 7)) & 1 == 0 {
                continue;
            }
            let r = slot * 8;
            let chunk_id = i64::from_le_bytes([
                rowids[r],
                rowids[r + 1],
                rowids[r + 2],
                rowids[r + 3],
                rowids[r + 4],
                rowids[r + 5],
                rowids[r + 6],
                rowids[r + 7],
            ]);
            if !active_ids.contains(&chunk_id) {
                continue;
            }
            let v_start = slot * vec_bytes;
            push_normalized_vector(
                chunk_id,
                &vectors[v_start..v_start + vec_bytes],
                embed_dim,
                chunk_ids,
                id_to_row,
                flat_vectors,
            );
        }
    }
    Ok(true)
}

fn load_from_vtab_scan(
    conn: &Connection,
    active_ids: &HashSet<i64>,
    embed_dim: usize,
    chunk_ids: &mut Vec<i64>,
    id_to_row: &mut HashMap<i64, usize>,
    flat_vectors: &mut Vec<f32>,
) -> Result<(), String> {
    let mut stmt = conn
        .prepare("SELECT chunk_id, embedding FROM chunks_vec")
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let expected_bytes = embed_dim * 4;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let chunk_id: i64 = row.get(0).map_err(|e| e.to_string())?;
        if !active_ids.contains(&chunk_id) {
            continue;
        }
        let blob = row.get_ref(1).map_err(|e| e.to_string())?;
        let bytes = blob.as_bytes().map_err(|e| e.to_string())?;
        if bytes.len() != expected_bytes {
            continue;
        }
        push_normalized_vector(
            chunk_id,
            bytes,
            embed_dim,
            chunk_ids,
            id_to_row,
            flat_vectors,
        );
    }
    Ok(())
}

fn normalize_vec(v: &[f32]) -> Option<Vec<f32>> {
    let norm_sq: f64 = v.iter().map(|&x| f64::from(x) * f64::from(x)).sum();
    let norm = norm_sq.sqrt();
    if norm <= 1e-12 {
        return None;
    }
    let inv = (1.0 / norm) as f32;
    Some(v.iter().map(|&x| x * inv).collect())
}

#[inline]
fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), b.len());
    let mut acc = [0.0_f32; 8];
    let chunks_a = a.chunks_exact(8);
    let chunks_b = b.chunks_exact(8);
    let rem_a = chunks_a.remainder();
    let rem_b = chunks_b.remainder();
    for (ca, cb) in chunks_a.zip(chunks_b) {
        acc[0] += ca[0] * cb[0];
        acc[1] += ca[1] * cb[1];
        acc[2] += ca[2] * cb[2];
        acc[3] += ca[3] * cb[3];
        acc[4] += ca[4] * cb[4];
        acc[5] += ca[5] * cb[5];
        acc[6] += ca[6] * cb[6];
        acc[7] += ca[7] * cb[7];
    }
    let mut sum = (acc[0] + acc[1]) + (acc[2] + acc[3]) + (acc[4] + acc[5]) + (acc[6] + acc[7]);
    for (&x, &y) in rem_a.iter().zip(rem_b.iter()) {
        sum += x * y;
    }
    sum
}

#[inline]
fn cmp_scored(a: &(f32, i64), b: &(f32, i64)) -> Ordering {
    b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1))
}

fn scan_slice_top_k(
    ids: &[i64],
    vectors: &[f32],
    dim: usize,
    query: &[f32],
    allowed: Option<&HashSet<i64>>,
    limit: usize,
) -> Vec<(f32, i64)> {
    let mut top: Vec<(f32, i64)> = Vec::with_capacity(limit + 1);
    let mut min_score = f32::NEG_INFINITY;

    for (i, &chunk_id) in ids.iter().enumerate() {
        if let Some(allowed_set) = allowed
            && !allowed_set.contains(&chunk_id)
        {
            continue;
        }
        let start = i * dim;
        let score = dot_f32(query, &vectors[start..start + dim]);
        if top.len() < limit {
            top.push((score, chunk_id));
            if top.len() == limit {
                top.sort_by(cmp_scored);
                min_score = top.last().unwrap().0;
            }
        } else if score > min_score
            || (score.to_bits() == min_score.to_bits() && chunk_id < top.last().unwrap().1)
        {
            let pos = top
                .binary_search_by(|probe| cmp_scored(probe, &(score, chunk_id)))
                .unwrap_or_else(|p| p);
            if pos < limit {
                top.insert(pos, (score, chunk_id));
                top.truncate(limit);
                min_score = top.last().unwrap().0;
            }
        }
    }
    if top.len() < limit {
        top.sort_by(cmp_scored);
    }
    top
}

fn scan_top_k(
    ids: &[i64],
    flat_vectors: &[f32],
    dim: usize,
    query: &[f32],
    allowed: Option<&HashSet<i64>>,
    limit: usize,
) -> Vec<(i64, f64)> {
    let n = ids.len();
    let workers = if n >= PARALLEL_THRESHOLD {
        std::thread::available_parallelism()
            .map_or(1, |p| p.get())
            .clamp(1, 8)
            .min(n / 512)
            .max(1)
    } else {
        1
    };

    let merged = if workers <= 1 {
        scan_slice_top_k(ids, flat_vectors, dim, query, allowed, limit)
    } else {
        let rows_per_worker = n.div_ceil(workers);
        let mut partials = Vec::with_capacity(workers);
        std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(workers);
            for w in 0..workers {
                let start = w * rows_per_worker;
                if start >= n {
                    break;
                }
                let end = (start + rows_per_worker).min(n);
                let id_slice = &ids[start..end];
                let vec_slice = &flat_vectors[start * dim..end * dim];
                handles.push(scope.spawn(move || {
                    scan_slice_top_k(id_slice, vec_slice, dim, query, allowed, limit)
                }));
            }
            for h in handles {
                partials.push(h.join().expect("vector scan worker panicked"));
            }
        });
        let mut all: Vec<(f32, i64)> = partials.into_iter().flatten().collect();
        all.sort_by(cmp_scored);
        all.truncate(limit);
        all
    };

    merged
        .into_iter()
        .map(|(score, id)| (id, f64::from(score)))
        .collect()
}
