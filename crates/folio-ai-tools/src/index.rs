//! Fast parallel filesystem walker and freshness-verified project directory index.
//!
//! Design invariants:
//! - Filesystem truth is always authoritative (hidden files, non-editor files, DEFAULT_IGNORE_DIRS).
//! - Cold walk runs parallel `read_dir` using `rayon` and Windows cached `DirEntry::metadata()` mtime.
//! - Warm index uses a `notify` filesystem watcher plus directory-mtime freshness check so external
//!   creates/deletes/renames are observed immediately even before async OS watcher delivery.
//! - While a background index build is incomplete (`Building`), queries never read partial snapshots;
//!   they execute a direct parallel walk to preserve 100% completeness.

use crate::shared::{is_ignored_dir_name, to_posix_path};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use rayon::prelude::*;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const MAX_WALK_DIRS: usize = 15_000;
pub const MAX_WALK_FILES: usize = 50_000;
pub const WALK_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub rel: String,
    pub abs: PathBuf,
    pub mtime_ns: u128,
    pub size: u64,
}

#[derive(Debug, Clone)]
pub struct WalkResult {
    pub files: Arc<Vec<FileEntry>>,
    pub truncated: bool,
    pub source: WalkSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkSource {
    ColdWalk,
    WarmIndex,
    IncrementalRefresh,
    DirectFallbackIncompleteIndex,
    DirectSubtree,
}

#[derive(Debug, Clone)]
struct DirBucket {
    rel: String,
    abs: PathBuf,
    dir_mtime_ns: u128,
    files: Vec<FileEntry>,
    child_dirs: Vec<String>,
}

struct CachedIndex {
    generation: u64,
    buckets: HashMap<String, DirBucket>,
    flat: Arc<Vec<FileEntry>>,
    truncated: bool,
}

enum IndexState {
    Empty,
    Building,
    Ready(CachedIndex),
}

struct ProjectIndex {
    root: PathBuf,
    generation: Arc<AtomicU64>,
    dirty_dirs: Arc<Mutex<HashSet<PathBuf>>>,
    force_full_rescan: Arc<AtomicBool>,
    state: Mutex<IndexState>,
    _watcher: Option<RecommendedWatcher>,
}

impl ProjectIndex {
    fn new(root: PathBuf) -> Self {
        let generation = Arc::new(AtomicU64::new(1));
        let dirty_dirs = Arc::new(Mutex::new(HashSet::new()));
        let force_full_rescan = Arc::new(AtomicBool::new(false));

        let gen_cb = Arc::clone(&generation);
        let dirty_cb = Arc::clone(&dirty_dirs);
        let rescan_cb = Arc::clone(&force_full_rescan);
        let root_cb = root.clone();

        let watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            gen_cb.fetch_add(1, Ordering::AcqRel);
            match res {
                Ok(event) => {
                    let mut dirty = dirty_cb.lock().expect("dirty_dirs lock");
                    if event.paths.is_empty() || event.need_rescan() {
                        rescan_cb.store(true, Ordering::Release);
                    } else {
                        for p in event.paths {
                            if let Some(parent) = p.parent() {
                                if parent.starts_with(&root_cb) {
                                    dirty.insert(parent.to_path_buf());
                                } else {
                                    dirty.insert(root_cb.clone());
                                }
                            } else {
                                rescan_cb.store(true, Ordering::Release);
                            }
                            if p.starts_with(&root_cb) && p.is_dir() {
                                dirty.insert(p);
                            }
                        }
                    }
                }
                Err(_) => {
                    rescan_cb.store(true, Ordering::Release);
                }
            }
        })
        .and_then(|mut w| {
            w.watch(&root, RecursiveMode::Recursive)?;
            Ok(w)
        })
        .ok();

        Self {
            root,
            generation,
            dirty_dirs,
            force_full_rescan,
            state: Mutex::new(IndexState::Empty),
            _watcher: watcher,
        }
    }

    fn mark_dirty_path(&self, abs_path: &Path) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        let mut dirty = self.dirty_dirs.lock().expect("dirty_dirs lock");
        if let Some(parent) = abs_path.parent() {
            dirty.insert(parent.to_path_buf());
        }
        if abs_path.is_dir() {
            dirty.insert(abs_path.to_path_buf());
        }
    }
}

#[derive(Default)]
pub struct ProjectIndexStore {
    projects: Mutex<HashMap<PathBuf, Arc<ProjectIndex>>>,
}

impl ProjectIndexStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn get_or_create(&self, canonical_root: &Path) -> Arc<ProjectIndex> {
        let mut guard = self.projects.lock().expect("index store lock");
        guard
            .entry(canonical_root.to_path_buf())
            .or_insert_with(|| Arc::new(ProjectIndex::new(canonical_root.to_path_buf())))
            .clone()
    }

    /// Notify the index that an owned tool mutated a file/dir under `canonical_root`.
    pub fn notify_mutation(&self, canonical_root: &Path, abs_path: &Path) {
        let guard = self.projects.lock().expect("index store lock");
        if let Some(entry) = guard.get(canonical_root) {
            entry.mark_dirty_path(abs_path);
        }
    }

    /// Mark an index as building (useful for background indexing and incomplete-index testing).
    pub fn set_building_for_test(&self, canonical_root: &Path) {
        let entry = self.get_or_create(canonical_root);
        *entry.state.lock().expect("index state lock") = IndexState::Building;
    }

    /// Trigger an asynchronous background build if the index is currently empty.
    pub fn start_background_build(&self, canonical_root: &Path) {
        let entry = self.get_or_create(canonical_root);
        {
            let mut state = entry.state.lock().expect("index state lock");
            if !matches!(*state, IndexState::Empty) {
                return;
            }
            *state = IndexState::Building;
        }
        std::thread::spawn(move || {
            let gen_before = entry.generation.load(Ordering::Acquire);
            let cancel = AtomicBool::new(false);
            if let Ok((buckets, flat, truncated)) = walk_tree_buckets(&entry.root, &cancel) {
                let mut state = entry.state.lock().expect("index state lock");
                if entry.generation.load(Ordering::Acquire) == gen_before {
                    *state = IndexState::Ready(CachedIndex {
                        generation: gen_before,
                        buckets,
                        flat: Arc::new(flat),
                        truncated,
                    });
                } else {
                    *state = IndexState::Empty;
                }
            } else {
                let mut state = entry.state.lock().expect("index state lock");
                *state = IndexState::Empty;
            }
        });
    }

    /// Clear cached index state for a project root (e.g., cold benchmark runs).
    pub fn clear_project(&self, canonical_root: &Path) {
        self.projects
            .lock()
            .expect("index store lock")
            .remove(canonical_root);
    }

    /// Return all non-ignored files under `target_dir` (which is inside `canonical_root`).
    pub fn list_files(
        &self,
        canonical_root: &Path,
        target_dir: &Path,
        include_mtime: bool,
        cancel: &AtomicBool,
    ) -> Result<WalkResult, WalkError> {
        if cancel.load(Ordering::Acquire) {
            return Err(WalkError::Cancelled);
        }

        // Subtree scoped queries walk the subtree directly when not querying the whole root,
        // or filter from a warm root index if already ready and clean.
        let is_root = target_dir == canonical_root;
        if !is_root {
            let (files, truncated) = walk_files_direct(target_dir, include_mtime, cancel)?;
            return Ok(WalkResult {
                files: Arc::new(files),
                truncated,
                source: WalkSource::DirectSubtree,
            });
        }

        let entry = self.get_or_create(canonical_root);

        // Fast check of current state without holding mutex during I/O.
        enum Action {
            UseWarm(Arc<Vec<FileEntry>>, bool),
            VerifyWarm(u64),
            DirectFallback,
            ColdBuild,
        }

        let current_gen = entry.generation.load(Ordering::Acquire);
        let action = {
            let state = entry.state.lock().expect("index state lock");
            match &*state {
                IndexState::Empty => Action::ColdBuild,
                IndexState::Building => Action::DirectFallback,
                IndexState::Ready(cached) => {
                    if entry._watcher.is_some()
                        && !entry.force_full_rescan.load(Ordering::Acquire)
                    {
                        Action::VerifyWarm(cached.generation)
                    } else if cached.generation == current_gen && entry._watcher.is_some() {
                        Action::UseWarm(Arc::clone(&cached.flat), cached.truncated)
                    } else {
                        Action::ColdBuild
                    }
                }
            }
        };

        match action {
            Action::UseWarm(files, truncated) => Ok(WalkResult {
                files,
                truncated,
                source: WalkSource::WarmIndex,
            }),
            Action::DirectFallback => {
                let (files, truncated) = walk_files_direct(target_dir, include_mtime, cancel)?;
                Ok(WalkResult {
                    files: Arc::new(files),
                    truncated,
                    source: WalkSource::DirectFallbackIncompleteIndex,
                })
            }
            Action::VerifyWarm(cached_gen) => {
                self.verify_or_refresh_warm(&entry, cached_gen, include_mtime, cancel)
            }
            Action::ColdBuild => {
                // Mark as Building only if currently Empty so concurrent queries fall back cleanly.
                let gen_before = entry.generation.load(Ordering::Acquire);
                let _ = entry.dirty_dirs.lock().expect("dirty_dirs lock").drain().count();
                entry.force_full_rescan.store(false, Ordering::Release);

                let (buckets, flat, truncated) = walk_tree_buckets(&entry.root, cancel)?;
                let flat_arc = Arc::new(flat);
                // Commit snapshot only if no watcher event arrived while walking.
                if entry.generation.load(Ordering::Acquire) == gen_before {
                    let mut state = entry.state.lock().expect("index state lock");
                    *state = IndexState::Ready(CachedIndex {
                        generation: gen_before,
                        buckets,
                        flat: Arc::clone(&flat_arc),
                        truncated,
                    });
                }
                Ok(WalkResult {
                    files: flat_arc,
                    truncated,
                    source: WalkSource::ColdWalk,
                })
            }
        }
    }

    fn verify_or_refresh_warm(
        &self,
        entry: &Arc<ProjectIndex>,
        _cached_gen: u64,
        _include_mtime: bool,
        cancel: &AtomicBool,
    ) -> Result<WalkResult, WalkError> {
        // Snapshot directory list and check folder mtimes in parallel.
        // On NTFS, external file create/delete/rename updates the parent directory's mtime
        // synchronously, closing the async watcher delivery window completely.
        let dir_checks: Vec<(String, PathBuf, u128)> = {
            let state = entry.state.lock().expect("index state lock");
            let IndexState::Ready(cached) = &*state else {
                drop(state);
                let (files, truncated) = walk_files_direct(&entry.root, true, cancel)?;
                return Ok(WalkResult {
                    files: Arc::new(files),
                    truncated,
                    source: WalkSource::DirectFallbackIncompleteIndex,
                });
            };
            cached
                .buckets
                .values()
                .map(|b| (b.rel.clone(), b.abs.clone(), b.dir_mtime_ns))
                .collect()
        };

        let watcher_dirty: Vec<PathBuf> = {
            let mut d = entry.dirty_dirs.lock().expect("dirty_dirs lock");
            d.drain().collect()
        };
        let force_rescan = entry.force_full_rescan.swap(false, Ordering::AcqRel);

        if force_rescan {
            return self.rebuild_index(entry, cancel);
        }

        let changed_dirs: Vec<(String, PathBuf)> = dir_checks
            .par_iter()
            .filter_map(|(rel, abs, prev_mtime)| {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let cur_mtime = dir_mtime_ns(abs);
                if cur_mtime != *prev_mtime {
                    Some((rel.clone(), abs.clone()))
                } else {
                    None
                }
            })
            .collect();

        if cancel.load(Ordering::Acquire) {
            return Err(WalkError::Cancelled);
        }

        if changed_dirs.is_empty() && watcher_dirty.is_empty() {
            let state = entry.state.lock().expect("index state lock");
            if let IndexState::Ready(cached) = &*state {
                return Ok(WalkResult {
                    files: Arc::clone(&cached.flat),
                    truncated: cached.truncated,
                    source: WalkSource::WarmIndex,
                });
            }
        }

        // Collect all dirty directory paths (relative to root).
        let mut dirty_rels: HashSet<String> = HashSet::new();
        for (rel, _) in changed_dirs {
            dirty_rels.insert(rel);
        }
        for abs in watcher_dirty {
            if let Ok(rel) = abs.strip_prefix(&entry.root) {
                dirty_rels.insert(to_posix_path(&rel.to_string_lossy()));
            } else if abs == entry.root {
                dirty_rels.insert(String::new());
            }
        }

        // If too many directories changed, do a clean full rebuild.
        if dirty_rels.len() > 64 {
            return self.rebuild_index(entry, cancel);
        }

        // Incrementally refresh only the dirty directories (and any newly created child subtrees).
        let mut state = entry.state.lock().expect("index state lock");
        let IndexState::Ready(cached) = &mut *state else {
            drop(state);
            return self.rebuild_index(entry, cancel);
        };

        let gen_now = entry.generation.load(Ordering::Acquire);
        let mut to_visit: Vec<(String, PathBuf)> = dirty_rels
            .into_iter()
            // Watchers also report ignored directories. Only scan new children discovered
            // by scan_single_dir so incremental refresh follows the same rules as a cold walk.
            .filter(|rel| cached.buckets.contains_key(rel))
            .map(|rel| {
                let abs = if rel.is_empty() {
                    entry.root.clone()
                } else {
                    entry.root.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR))
                };
                (rel, abs)
            })
            .collect();

        let mut visited = HashSet::new();
        while let Some((rel, abs)) = to_visit.pop() {
            if cancel.load(Ordering::Acquire) {
                return Err(WalkError::Cancelled);
            }
            if !visited.insert(rel.clone()) {
                continue;
            }
            if !abs.is_dir() || !dunce::canonicalize(&abs).is_ok_and(|path| path == abs) {
                // A removed directory or one replaced by a link is no longer in the tree.
                let prefix = if rel.is_empty() {
                    String::new()
                } else {
                    format!("{rel}/")
                };
                cached
                    .buckets
                    .retain(|k, _| k != &rel && (prefix.is_empty() || !k.starts_with(&prefix)));
                continue;
            }
            let prev_children: HashSet<String> = cached
                .buckets
                .get(&rel)
                .map(|b| b.child_dirs.iter().cloned().collect())
                .unwrap_or_default();
            if let Ok(bucket) = scan_single_dir(&abs, &rel) {
                let next_children: HashSet<String> = bucket.child_dirs.iter().cloned().collect();
                // Any removed child directory -> prune subtree.
                for removed in prev_children.difference(&next_children) {
                    let prefix = format!("{removed}/");
                    cached
                        .buckets
                        .retain(|k, _| k != removed && !k.starts_with(&prefix));
                }
                // Any newly appeared child directory -> scan recursively.
                for added in next_children.difference(&prev_children) {
                    let child_abs = entry.root.join(added.replace('/', std::path::MAIN_SEPARATOR_STR));
                    to_visit.push((added.clone(), child_abs));
                }
                cached.buckets.insert(rel, bucket);
            }
        }

        // Rebuild flat snapshot from updated buckets.
        let total: usize = cached.buckets.values().map(|b| b.files.len()).sum();
        let mut flat = Vec::with_capacity(total.min(MAX_WALK_FILES));
        let mut truncated = false;
        for bucket in cached.buckets.values() {
            for f in &bucket.files {
                if flat.len() >= MAX_WALK_FILES {
                    truncated = true;
                    break;
                }
                flat.push(f.clone());
            }
            if truncated {
                break;
            }
        }
        let flat_arc = Arc::new(flat);
        cached.flat = Arc::clone(&flat_arc);
        cached.generation = gen_now;
        cached.truncated = truncated;

        Ok(WalkResult {
            files: flat_arc,
            truncated,
            source: WalkSource::IncrementalRefresh,
        })
    }

    fn rebuild_index(
        &self,
        entry: &Arc<ProjectIndex>,
        cancel: &AtomicBool,
    ) -> Result<WalkResult, WalkError> {
        let gen_before = entry.generation.load(Ordering::Acquire);
        let (buckets, flat, truncated) = walk_tree_buckets(&entry.root, cancel)?;
        let flat_arc = Arc::new(flat);
        if entry.generation.load(Ordering::Acquire) == gen_before {
            let mut state = entry.state.lock().expect("index state lock");
            *state = IndexState::Ready(CachedIndex {
                generation: gen_before,
                buckets,
                flat: Arc::clone(&flat_arc),
                truncated,
            });
        }
        Ok(WalkResult {
            files: flat_arc,
            truncated,
            source: WalkSource::ColdWalk,
        })
    }
}

#[derive(Debug)]
pub enum WalkError {
    Cancelled,
}

fn system_time_to_ns(time: SystemTime) -> u128 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn dir_mtime_ns(path: &Path) -> u128 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .map(system_time_to_ns)
        .unwrap_or(0)
}

fn scan_single_dir(abs_dir: &Path, rel_dir: &str) -> std::io::Result<DirBucket> {
    let dir_mtime = dir_mtime_ns(abs_dir);
    let mut files = Vec::new();
    let mut child_dirs = Vec::new();
    for entry in fs::read_dir(abs_dir)? {
        let Ok(entry) = entry else { continue };
        let Ok(ft) = entry.file_type() else { continue };
        let name_os = entry.file_name();
        let name = name_os.to_string_lossy();
        let rel = if rel_dir.is_empty() {
            name.into_owned()
        } else {
            format!("{rel_dir}/{name}")
        };
        if ft.is_dir() {
            if is_ignored_dir_name(&entry.file_name().to_string_lossy()) {
                continue;
            }
            child_dirs.push(rel);
        } else if ft.is_file() {
            // On Windows, DirEntry::metadata() reads cached WIN32_FIND_DATAW with zero extra syscall!
            let (mtime_ns, size) = entry
                .metadata()
                .map(|m| {
                    let mt = m.modified().map(system_time_to_ns).unwrap_or(0);
                    (mt, m.len())
                })
                .unwrap_or((0, 0));
            files.push(FileEntry {
                rel,
                abs: entry.path(),
                mtime_ns,
                size,
            });
        }
    }
    Ok(DirBucket {
        rel: rel_dir.to_owned(),
        abs: abs_dir.to_path_buf(),
        dir_mtime_ns: dir_mtime,
        files,
        child_dirs,
    })
}

/// Parallel level-by-level walk returning per-directory buckets and flat file list.
fn walk_tree_buckets(
    root: &Path,
    cancel: &AtomicBool,
) -> Result<(HashMap<String, DirBucket>, Vec<FileEntry>, bool), WalkError> {
    let deadline = Instant::now() + WALK_TIMEOUT;
    let mut frontier: Vec<(String, PathBuf)> = vec![(String::new(), root.to_path_buf())];
    let mut buckets: HashMap<String, DirBucket> = HashMap::new();
    let mut flat: Vec<FileEntry> = Vec::new();
    let mut dirs_visited = 0usize;
    let mut truncated = false;

    while !frontier.is_empty() {
        if cancel.load(Ordering::Acquire) {
            return Err(WalkError::Cancelled);
        }
        if Instant::now() > deadline || dirs_visited >= MAX_WALK_DIRS || flat.len() >= MAX_WALK_FILES
        {
            truncated = true;
            break;
        }
        let budget = MAX_WALK_DIRS.saturating_sub(dirs_visited);
        if frontier.len() > budget {
            frontier.truncate(budget);
            truncated = true;
        }
        dirs_visited += frontier.len();

        let scanned: Vec<Option<DirBucket>> = frontier
            .par_iter()
            .map(|(rel, abs)| {
                if cancel.load(Ordering::Relaxed) || Instant::now() > deadline {
                    return None;
                }
                scan_single_dir(abs, rel).ok()
            })
            .collect();

        if cancel.load(Ordering::Acquire) {
            return Err(WalkError::Cancelled);
        }

        let mut next_frontier = Vec::new();
        for bucket_opt in scanned {
            let Some(bucket) = bucket_opt else { continue };
            for child_rel in &bucket.child_dirs {
                let child_abs = root.join(child_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                next_frontier.push((child_rel.clone(), child_abs));
            }
            for f in &bucket.files {
                if flat.len() >= MAX_WALK_FILES {
                    truncated = true;
                    break;
                }
                flat.push(f.clone());
            }
            buckets.insert(bucket.rel.clone(), bucket);
            if flat.len() >= MAX_WALK_FILES {
                truncated = true;
                break;
            }
        }
        frontier = next_frontier;
    }

    Ok((buckets, flat, truncated))
}

/// Direct parallel walk without touching the cache (used for subtrees & incomplete-index fallback).
pub fn walk_files_direct(
    root: &Path,
    _include_mtime: bool,
    cancel: &AtomicBool,
) -> Result<(Vec<FileEntry>, bool), WalkError> {
    let deadline = Instant::now() + WALK_TIMEOUT;
    let mut frontier: Vec<(String, PathBuf)> = vec![(String::new(), root.to_path_buf())];
    let mut flat: Vec<FileEntry> = Vec::new();
    let dirs_visited = AtomicUsize::new(0);
    let mut truncated = false;

    while !frontier.is_empty() {
        if cancel.load(Ordering::Acquire) {
            return Err(WalkError::Cancelled);
        }
        if Instant::now() > deadline
            || dirs_visited.load(Ordering::Relaxed) >= MAX_WALK_DIRS
            || flat.len() >= MAX_WALK_FILES
        {
            truncated = true;
            break;
        }
        let prev_dirs = dirs_visited.fetch_add(frontier.len(), Ordering::Relaxed);
        if prev_dirs + frontier.len() > MAX_WALK_DIRS {
            frontier.truncate(MAX_WALK_DIRS.saturating_sub(prev_dirs));
            truncated = true;
        }

        let scanned: Vec<Option<DirBucket>> = frontier
            .par_iter()
            .map(|(rel, abs)| {
                if cancel.load(Ordering::Relaxed) || Instant::now() > deadline {
                    return None;
                }
                scan_single_dir(abs, rel).ok()
            })
            .collect();

        if cancel.load(Ordering::Acquire) {
            return Err(WalkError::Cancelled);
        }

        let mut next_frontier = Vec::new();
        for bucket_opt in scanned {
            let Some(bucket) = bucket_opt else { continue };
            for child_rel in bucket.child_dirs {
                let child_abs = root.join(child_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                next_frontier.push((child_rel, child_abs));
            }
            for f in bucket.files {
                if flat.len() >= MAX_WALK_FILES {
                    truncated = true;
                    break;
                }
                flat.push(f);
            }
            if flat.len() >= MAX_WALK_FILES {
                truncated = true;
                break;
            }
        }
        frontier = next_frontier;
    }

    Ok((flat, truncated))
}
