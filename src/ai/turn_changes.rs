//! Per-turn edited-file summaries loaded asynchronously from `folio-history`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use folio_history::{History, Segment};
use similar::{DiffTag, TextDiff};

const MAX_STAT_DISK_BYTES: u64 = 4 * 1024 * 1024;
pub(super) const MAX_DIFF_CACHE_ENTRIES: usize = 512;

pub(super) type DiffCountsKey = (Option<String>, String);
pub(super) type DiffCountsCache = HashMap<DiffCountsKey, (usize, usize)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TurnFileStat {
    pub(super) path: String,
    pub(super) dir_prefix: String,
    pub(super) file_name: String,
    pub(super) created: bool,
    pub(super) conflict: bool,
    pub(super) added: usize,
    pub(super) removed: usize,
    pub(super) restored: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TurnChangeSummary {
    pub(super) files: Vec<TurnFileStat>,
    pub(super) all_restored: bool,
    pub(super) has_conflict: bool,
}

pub(super) fn split_dir_and_name(path: &str) -> (String, String) {
    let normalized = path.replace('\\', "/");
    match normalized.rfind('/') {
        Some(idx) => (
            normalized[..=idx].to_owned(),
            normalized[idx + 1..].to_owned(),
        ),
        None => (String::new(), normalized),
    }
}

fn segment_is_restored_on_disk(cwd: &Path, segment: &Segment) -> bool {
    if segment.conflict {
        return false;
    }
    let full = cwd.join(&segment.path);
    match &segment.before {
        None => matches!(full.try_exists(), Ok(false)),
        Some(before_hash) => {
            let Ok(meta) = fs::metadata(&full) else {
                return false;
            };
            if !meta.is_file() || meta.len() > MAX_STAT_DISK_BYTES {
                return false;
            }
            let Ok(bytes) = fs::read(&full) else {
                return false;
            };
            folio_history::sha256_hex(&bytes) == *before_hash
        }
    }
}

fn compute_diff_counts(
    db: &History,
    segment: &Segment,
    cache: &mut DiffCountsCache,
) -> (usize, usize) {
    let key = (segment.before.clone(), segment.after.clone());
    if let Some(&counts) = cache.get(&key) {
        return counts;
    }
    let old = segment
        .before
        .as_deref()
        .and_then(|hash| db.content_text(hash).ok())
        .unwrap_or_default();
    let new = db.content_text(&segment.after).unwrap_or_default();
    let lines = TextDiff::configure()
        .timeout(Duration::from_millis(150))
        .diff_lines(&old, &new);
    let (mut added, mut removed) = (0usize, 0usize);
    for op in lines.ops().iter().filter(|op| op.tag() != DiffTag::Equal) {
        removed += op.old_range().len();
        added += op.new_range().len();
    }
    let counts = (added, removed);
    cache.insert(key, counts);
    counts
}

pub(super) fn summarize_segments(
    cwd: &Path,
    db: &History,
    segments: &[Segment],
    cache: &mut DiffCountsCache,
) -> Option<TurnChangeSummary> {
    if segments.is_empty() {
        return None;
    }
    let mut files: Vec<TurnFileStat> = Vec::with_capacity(segments.len());
    for segment in segments {
        let (added, removed) = compute_diff_counts(db, segment, cache);
        let restored = segment_is_restored_on_disk(cwd, segment);
        if let Some(last) = files.last_mut().filter(|item| item.path == segment.path) {
            // Multiple segments for the same path indicate interleaved writes; keep one file row.
            last.added = last.added.saturating_add(added);
            last.removed = last.removed.saturating_add(removed);
            last.conflict |= segment.conflict;
            last.restored &= restored;
            continue;
        }
        let (dir_prefix, file_name) = split_dir_and_name(&segment.path);
        files.push(TurnFileStat {
            path: segment.path.clone(),
            dir_prefix,
            file_name,
            created: segment.before.is_none(),
            conflict: segment.conflict,
            added,
            removed,
            restored,
        });
    }
    let has_conflict = files.iter().any(|f| f.conflict);
    let all_restored = !files.is_empty() && !has_conflict && files.iter().all(|f| f.restored);
    Some(TurnChangeSummary {
        files,
        all_restored,
        has_conflict,
    })
}

/// Load turn change summaries for a whole session (when `only_turn` is `None`) or one turn.
/// Never creates an empty history database on disk when none exists.
pub(super) fn load_turn_changes(
    cwd: &Path,
    session: &str,
    only_turn: Option<&str>,
    cache: &mut DiffCountsCache,
) -> HashMap<String, TurnChangeSummary> {
    let Ok(database) = crate::storage::history_path_for_root(cwd) else {
        return HashMap::new();
    };
    let loaded = folio_history::with_history_if_exists(&database, |db| {
        let mut out = HashMap::new();
        if let Some(turn_id) = only_turn {
            let segments = db.segments(session, turn_id)?;
            if let Some(summary) = summarize_segments(cwd, db, &segments, cache) {
                out.insert(turn_id.to_owned(), summary);
            }
        } else {
            let grouped = db.session_segments(session)?;
            for (turn_id, segments) in grouped {
                if let Some(summary) = summarize_segments(cwd, db, &segments, cache) {
                    out.insert(turn_id, summary);
                }
            }
        }
        Ok(out)
    });
    match loaded {
        Ok(Some(map)) => map,
        Ok(None) | Err(_) => HashMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use folio_history::Turn;

    #[test]
    fn split_dir_and_name_handles_nested_and_root_paths() {
        assert_eq!(
            split_dir_and_name("src/workspace/documents/history.rs"),
            ("src/workspace/documents/".into(), "history.rs".into())
        );
        assert_eq!(
            split_dir_and_name(r"notes\chapter1.md"),
            ("notes/".into(), "chapter1.md".into())
        );
        assert_eq!(
            split_dir_and_name("README.md"),
            (String::new(), "README.md".into())
        );
    }

    #[test]
    fn summarize_segments_computes_net_counts_caches_and_detects_restored() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("proj");
        fs::create_dir_all(root.join("notes")).unwrap();
        let db_path = dir.path().join("history.sqlite3");
        let mut db = History::open(&db_path).unwrap();

        let turn = Turn {
            database: &db_path,
            session: "sess-1",
            entry: "turn-1",
            supports: |_| true,
        };
        let old_a = b"line 1\nline 2\nline 3\n";
        let new_a = b"line 1\nline 2 updated\nline 3\nline 4\n";
        let id1 = db.prepare_agent(&turn, "notes/a.md", Some(old_a), new_a).unwrap();
        db.finish(id1).unwrap();
        let new_b = b"first\nsecond\n";
        let id2 = db.prepare_agent(&turn, "notes/b.md", None, new_b).unwrap();
        db.finish(id2).unwrap();

        // Disk currently has the agent-written contents -> not yet restored.
        fs::write(root.join("notes/a.md"), new_a).unwrap();
        fs::write(root.join("notes/b.md"), new_b).unwrap();

        let segments = db.segments("sess-1", "turn-1").unwrap();
        let mut cache = DiffCountsCache::new();
        let summary = summarize_segments(&root, &db, &segments, &mut cache).unwrap();
        assert_eq!(summary.files.len(), 2);
        assert!(!summary.all_restored);
        assert!(!summary.has_conflict);
        assert_eq!(summary.files[0].dir_prefix, "notes/");
        assert_eq!(summary.files[0].file_name, "a.md");
        assert_eq!((summary.files[0].added, summary.files[0].removed), (2, 1));
        assert!(!summary.files[0].created);
        assert_eq!(summary.files[1].file_name, "b.md");
        assert_eq!((summary.files[1].added, summary.files[1].removed), (2, 0));
        assert!(summary.files[1].created);
        assert_eq!(cache.len(), 2);

        // Simulate undo on disk: a.md back to old_a, created b.md removed -> all_restored becomes true.
        fs::write(root.join("notes/a.md"), old_a).unwrap();
        fs::remove_file(root.join("notes/b.md")).unwrap();
        let restored = summarize_segments(&root, &db, &segments, &mut cache).unwrap();
        assert!(restored.all_restored);
        assert_eq!(cache.len(), 2);
    }
}
