//! Short-lived tracker for local filesystem writes and file-tree mutations.
//! Filters confirmed `notify` self-echo batches using exact `(mtime_ns, size)` /
//! existence verification without missing concurrent external modifications.

use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, UNIX_EPOCH},
};

const SELF_ECHO_TTL: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileStamp {
    mtime_ns: i64,
    size: i64,
}

#[derive(Clone, Copy, Debug)]
struct TreeEchoEntry {
    recorded_at: Instant,
    expected_exists: bool,
    stamp: Option<FileStamp>,
}

fn normalize_key(path: &Path) -> String {
    let simplified = dunce::simplified(path);
    let mut s = simplified.to_string_lossy().replace('\\', "/");
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

fn read_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let size = meta.len() as i64;
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as i64);
    Some(FileStamp { mtime_ns, size })
}

#[derive(Default)]
pub(crate) struct SelfEchoTracker {
    writes: HashMap<String, (FileStamp, Instant)>,
    tree_ops: HashMap<String, TreeEchoEntry>,
}

impl SelfEchoTracker {
    /// Record a content write performed by Folio so its 200ms watcher echo can be verified and skipped.
    pub(crate) fn record_write(&mut self, path: &Path) {
        if let Some(stamp) = read_stamp(path) {
            self.writes
                .insert(normalize_key(path), (stamp, Instant::now()));
        }
    }

    /// Record a local file-tree mutation path (created/moved/renamed/removed file or folder).
    pub(crate) fn record_tree_path(&mut self, path: &Path) {
        let now = Instant::now();
        let entry = match fs::metadata(path) {
            Ok(meta) => TreeEchoEntry {
                recorded_at: now,
                expected_exists: true,
                stamp: if meta.is_file() {
                    let size = meta.len() as i64;
                    let mtime_ns = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_nanos() as i64);
                    Some(FileStamp { mtime_ns, size })
                } else {
                    None
                },
            },
            Err(_) => TreeEchoEntry {
                recorded_at: now,
                expected_exists: false,
                stamp: None,
            },
        };
        self.tree_ops.insert(normalize_key(path), entry);
    }

    /// Record a newly created relative folder and any ancestor prefixes under `root`.
    pub(crate) fn record_folder_and_ancestors(&mut self, root: &Path, rel_folder: &str) {
        let clean = rel_folder.trim().trim_matches(['/', '\\']).replace('\\', "/");
        if clean.is_empty() {
            return;
        }
        let mut prefix = String::new();
        for part in clean.split('/').filter(|p| !p.is_empty()) {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            self.record_tree_path(&root.join(&prefix));
        }
    }

    /// Remove confirmed local self-echoes from `paths`.
    /// Returns `true` when `paths` was non-empty and every notified path was confirmed as a self-echo.
    pub(crate) fn filter_confirmed_echoes(&mut self, paths: &mut BTreeSet<PathBuf>) -> bool {
        if paths.is_empty() {
            return false;
        }
        let now = Instant::now();
        self.writes
            .retain(|_, (_, at)| now.duration_since(*at) <= SELF_ECHO_TTL);
        self.tree_ops
            .retain(|_, entry| now.duration_since(entry.recorded_at) <= SELF_ECHO_TTL);
        if self.writes.is_empty() && self.tree_ops.is_empty() {
            return false;
        }
        paths.retain(|path| !self.is_confirmed_echo(path));
        paths.is_empty()
    }

    fn is_confirmed_echo(&self, path: &Path) -> bool {
        let key = normalize_key(path);
        if let Some(entry) = self.tree_ops.get(&key) {
            if !entry.expected_exists {
                if !path.exists() {
                    return true;
                }
            } else if let Some(expected_stamp) = entry.stamp {
                if let Some(current) = read_stamp(path)
                    && (current == expected_stamp
                        || self
                            .writes
                            .get(&key)
                            .is_some_and(|(write_stamp, _)| *write_stamp == current))
                {
                    return true;
                }
            } else if path.is_dir() {
                return true;
            }
        }
        if let Some((expected_stamp, _)) = self.writes.get(&key)
            && let Some(current) = read_stamp(path)
            && current == *expected_stamp
        {
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn filters_matching_local_write_echo_but_preserves_external_edits() {
        let temp = tempdir().unwrap();
        let file = temp.path().join("note.md");
        fs::write(&file, "saved by folio").unwrap();

        let mut tracker = SelfEchoTracker::default();
        tracker.record_write(&file);

        // Unchanged file matches exact (mtime_ns, size) -> swallowed as self-echo.
        let mut batch = BTreeSet::from([file.clone()]);
        assert!(tracker.filter_confirmed_echoes(&mut batch));
        assert!(batch.is_empty());

        // External edit changes file size/mtime -> MUST NOT be swallowed.
        fs::write(&file, "externally modified with different length").unwrap();
        let mut batch = BTreeSet::from([file.clone()]);
        assert!(!tracker.filter_confirmed_echoes(&mut batch));
        assert!(batch.contains(&file));
    }

    #[test]
    fn filters_local_rename_and_folder_creation_echoes_and_keeps_unrelated_paths() {
        let temp = tempdir().unwrap();
        let old_file = temp.path().join("old.md");
        let new_file = temp.path().join("new.md");
        let external = temp.path().join("external.md");
        let folder = temp.path().join("sub/nested");
        fs::write(&new_file, "# New").unwrap();
        fs::write(&external, "# Ext").unwrap();
        fs::create_dir_all(&folder).unwrap();

        let mut tracker = SelfEchoTracker::default();
        tracker.record_tree_path(&old_file);
        tracker.record_tree_path(&new_file);
        tracker.record_folder_and_ancestors(temp.path(), "sub/nested");

        let mut local_only = BTreeSet::from([
            old_file.clone(),
            new_file.clone(),
            temp.path().join("sub"),
            folder.clone(),
        ]);
        assert!(tracker.filter_confirmed_echoes(&mut local_only));
        assert!(local_only.is_empty());

        // Mixed batch keeps only the genuine external file.
        let mut mixed = BTreeSet::from([new_file.clone(), external.clone()]);
        assert!(!tracker.filter_confirmed_echoes(&mut mixed));
        assert_eq!(mixed, BTreeSet::from([external]));

        // If an external process recreates old_file at the vacated path, don't swallow it.
        fs::write(&old_file, "recreated externally").unwrap();
        let mut recreated = BTreeSet::from([old_file.clone()]);
        assert!(!tracker.filter_confirmed_echoes(&mut recreated));
        assert!(recreated.contains(&old_file));
    }
}
