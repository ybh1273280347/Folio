use std::{collections::HashSet, path::Path};

use serde::{Deserialize, Serialize};

use super::{DocumentRow, default_true, file_kind_key};

/// Whether a `.base` pulls files dynamically via rules or tracks an explicit file list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BaseSourceMode {
    #[default]
    Auto,
    Manual,
}

impl BaseSourceMode {
    pub fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }

    pub fn is_manual(&self) -> bool {
        matches!(self, Self::Manual)
    }
}

/// Scope defining which workspace files belong to a `.base` or instant database view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseSource {
    #[serde(default, skip_serializing_if = "BaseSourceMode::is_auto")]
    pub mode: BaseSourceMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default = "default_true")]
    pub include_subfolders: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_kinds: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

impl Default for BaseSource {
    fn default() -> Self {
        Self {
            mode: BaseSourceMode::Auto,
            folder: None,
            include_subfolders: true,
            tags: Vec::new(),
            file_kinds: Vec::new(),
            files: Vec::new(),
        }
    }
}

impl BaseSource {
    pub fn normalize_tracked_path(raw: &str) -> Option<String> {
        let path = raw.replace('\\', "/");
        if path.starts_with('/') || path.as_bytes().get(1) == Some(&b':') {
            return None;
        }
        let mut parts = Vec::new();
        for part in path.split('/') {
            match part {
                "" | "." => continue,
                ".." => return None,
                _ => parts.push(part),
            }
        }
        (!parts.is_empty()).then(|| parts.join("/"))
    }

    pub fn is_manual(&self) -> bool {
        self.mode.is_manual()
    }

    fn file_keys(&self) -> HashSet<String> {
        self.files.iter().map(|p| normalize_match_key(p)).collect()
    }

    pub fn membership_delta(&self, previous: &Self) -> (usize, usize) {
        let before = previous.file_keys();
        let after = self.file_keys();
        (
            after.difference(&before).count(),
            before.difference(&after).count(),
        )
    }

    /// Source edits must preserve unrecognized fields and untouched view definitions.
    pub fn patch_json(&self, raw: &str, previous: &Self) -> Result<String, String> {
        let mut doc: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        let next = serde_json::to_value(self).map_err(|e| e.to_string())?;
        let before = serde_json::to_value(previous).map_err(|e| e.to_string())?;
        for (key, value) in next.as_object().unwrap() {
            if before.get(key) != Some(value) {
                doc["source"][key] = value.clone();
            }
        }
        if let Some(source) = doc["source"].as_object_mut() {
            for key in before.as_object().unwrap().keys() {
                if next.get(key).is_none() {
                    source.remove(key);
                }
            }
        }
        let mut json = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
        json.push('\n');
        Ok(json)
    }

    pub fn add_files<I, S>(&mut self, paths: I) -> usize
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut keys = self.file_keys();
        let mut added = 0;
        for raw in paths {
            let Some(norm) = Self::normalize_tracked_path(raw.as_ref()) else {
                continue;
            };
            if is_base_path(&norm) {
                continue;
            }
            if keys.insert(normalize_match_key(&norm)) {
                self.files.push(norm);
                added += 1;
            }
        }
        added
    }

    pub fn remove_files<I, S>(&mut self, paths: I) -> usize
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let targets: HashSet<String> = paths
            .into_iter()
            .filter_map(|p| Self::normalize_tracked_path(p.as_ref()))
            .map(|p| normalize_match_key(&p))
            .collect();
        if targets.is_empty() {
            return 0;
        }
        let before = self.files.len();
        self.files
            .retain(|p| !targets.contains(&normalize_match_key(p)));
        before.saturating_sub(self.files.len())
    }

    pub fn set_files<I, S>(&mut self, paths: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.files.clear();
        self.add_files(paths);
    }

    pub fn normalize_files(&mut self) {
        let prev = std::mem::take(&mut self.files);
        self.add_files(prev);
    }

    pub fn missing_files(&self, rows: &[DocumentRow]) -> Vec<String> {
        if !self.is_manual() {
            return Vec::new();
        }
        let existing: HashSet<String> = rows
            .iter()
            .filter_map(|r| Self::normalize_tracked_path(&r.path))
            .map(|p| normalize_match_key(&p))
            .collect();
        self.files
            .iter()
            .filter(|p| !existing.contains(&normalize_match_key(p)))
            .cloned()
            .collect()
    }

    pub fn relocate_paths(&mut self, moves: &[(String, String)], is_folder: bool) -> bool {
        if moves.is_empty() {
            return false;
        }
        let mut changed = false;
        if is_folder && let Some(folder) = self.folder.clone() {
            let norm = folder.trim().trim_matches(['/', '\\']).replace('\\', "/");
            if let Some(next) = remap_path_by(
                &norm,
                moves.iter().map(|(old, new)| (old.as_str(), new.as_str())),
                true,
                path_segment_eq,
            ) && next != norm
            {
                let next_clean = next.trim_matches('/').to_owned();
                self.folder = (!next_clean.is_empty()).then_some(next_clean);
                changed = true;
            }
        }
        if !self.files.is_empty() {
            let mut next_files = Vec::with_capacity(self.files.len());
            let mut seen = HashSet::new();
            for path in &self.files {
                let relocated = remap_path_by(
                    path,
                    moves.iter().map(|(old, new)| (old.as_str(), new.as_str())),
                    is_folder,
                    path_segment_eq,
                )
                .and_then(|p| Self::normalize_tracked_path(&p));
                let candidate = match relocated {
                    Some(next) if next != *path => {
                        changed = true;
                        next
                    }
                    _ => path.clone(),
                };
                if !is_base_path(&candidate)
                    && seen.insert(normalize_match_key(&candidate))
                {
                    next_files.push(candidate);
                } else {
                    changed = true;
                }
            }
            if changed {
                self.files = next_files;
            }
        }
        changed
    }
}

/// Pre-normalized [`BaseSource`] predicate hoisted out of row loops.
pub struct PreparedSource {
    mode: BaseSourceMode,
    folder: Option<String>,
    include_subfolders: bool,
    file_kinds: Vec<String>,
    tags_lower: Vec<String>,
    file_keys: HashSet<String>,
}

impl PreparedSource {
    pub fn new(source: &BaseSource) -> Self {
        let folder = source
            .folder
            .as_deref()
            .map(|f| f.trim().trim_matches(['/', '\\']).replace('\\', "/"))
            .filter(|f| !f.is_empty());
        let file_kinds = source
            .file_kinds
            .iter()
            .map(|k| k.trim().to_owned())
            .collect();
        let tags_lower = source
            .tags
            .iter()
            .map(|t| t.trim().to_lowercase())
            .collect();
        let file_keys = if source.mode.is_manual() {
            source.file_keys()
        } else {
            HashSet::new()
        };
        Self {
            mode: source.mode,
            folder,
            include_subfolders: source.include_subfolders,
            file_kinds,
            tags_lower,
            file_keys,
        }
    }

    pub fn matches(&self, row: &DocumentRow) -> bool {
        if self.mode.is_manual() {
            let Some(norm) = BaseSource::normalize_tracked_path(&row.path) else {
                return false;
            };
            return self.file_keys.contains(&normalize_match_key(&norm));
        }

        if let Some(folder) = self.folder.as_deref() {
            if self.include_subfolders {
                let matches_exact = path_segment_eq(&row.folder, folder);
                let matches_child = row.folder.len() > folder.len()
                    && row.folder.as_bytes().get(folder.len()) == Some(&b'/')
                    && path_segment_eq(&row.folder[..folder.len()], folder);
                if !matches_exact && !matches_child {
                    return false;
                }
            } else if !path_segment_eq(&row.folder, folder) {
                return false;
            }
        }

        if !self.file_kinds.is_empty() {
            let kind_key = file_kind_key(row.kind);
            if !self
                .file_kinds
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(kind_key))
            {
                return false;
            }
        }

        if !self.tags_lower.is_empty() {
            if !self.tags_lower.iter().all(|required| {
                row.tags.iter().any(|t| {
                    if t.is_ascii() && required.is_ascii() {
                        t.eq_ignore_ascii_case(required)
                    } else {
                        t.to_lowercase() == *required
                    }
                })
            }) {
                return false;
            }
        }

        true
    }
}

fn is_base_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("base"))
}

/// Remap the first matching file or directory on complete path component boundaries,
/// preserving the original spelling of the descendant suffix.
fn remap_path_by<'a>(
    path: &str,
    moves: impl Iterator<Item = (&'a str, &'a str)>,
    is_folder: bool,
    matches: impl Fn(&str, &str) -> bool,
) -> Option<String> {
    let path = path.replace('\\', "/");
    for (from, to) in moves {
        let from = from.replace('\\', "/");
        let Some((prefix, suffix)) = path.split_at_checked(from.len()) else {
            continue;
        };
        if (suffix.is_empty() || (is_folder && suffix.starts_with('/'))) && matches(prefix, &from) {
            let mut relocated = to.replace('\\', "/");
            relocated.push_str(suffix);
            return Some(relocated);
        }
    }
    None
}

fn path_segment_eq(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn normalize_match_key(path: &str) -> String {
    if cfg!(windows) {
        path.to_ascii_lowercase()
    } else {
        path.to_owned()
    }
}
