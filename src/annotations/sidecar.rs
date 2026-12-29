//! Per-directory annotation records, shared by manual edits and tool writes.

use super::AnnotationItem;
use crate::storage::{read_json, write_json};
use serde::{Deserialize, Serialize};
use std::{io, path::{Path, PathBuf}};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct PdfBookmarkRecord {
    file: String,
    pages: Vec<usize>,
}

fn is_pdf_path(path: &Path) -> bool {
    crate::files::is_pdf(path)
}

pub fn pdf_bookmarks_store_path(target_file: &Path) -> PathBuf {
    target_file
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(".folio")
        .join("pdf-bookmarks.json")
}

fn normalize_bookmark_pages(pages: &[usize]) -> Vec<usize> {
    let mut normalized = pages.to_vec();
    normalized.sort_unstable();
    normalized.dedup();
    normalized
}

pub fn load_pdf_bookmarks(target_file: &Path) -> Vec<usize> {
    let store = pdf_bookmarks_store_path(target_file);
    let fname = target_file
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let all: Vec<PdfBookmarkRecord> = read_json(&store).unwrap_or_default();
    all.into_iter()
        .find(|item| item.file == fname)
        .map(|item| normalize_bookmark_pages(&item.pages))
        .unwrap_or_default()
}

pub fn save_pdf_bookmarks(target_file: &Path, pages: &[usize]) -> io::Result<()> {
    let store = pdf_bookmarks_store_path(target_file);
    let fname = target_file
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let normalized = normalize_bookmark_pages(pages);
    if normalized.is_empty() && !store.exists() {
        return Ok(());
    }
    let mut all: Vec<PdfBookmarkRecord> = read_json(&store)?;
    all.retain(|item| item.file != fname);
    if !normalized.is_empty() {
        all.push(PdfBookmarkRecord { file: fname, pages: normalized });
    }
    write_json(&store, &all)
}

fn relocate_pdf_bookmarks(source: &Path, target: &Path) -> io::Result<()> {
    if !is_pdf_path(source) {
        return Ok(());
    }
    let store = pdf_bookmarks_store_path(source);
    if !store.exists() {
        return Ok(());
    }
    let old = source.file_name().expect("source file name").to_string_lossy();
    let new = target.file_name().expect("target file name").to_string_lossy();
    let mut entries: Vec<PdfBookmarkRecord> = read_json(&store)?;
    if !entries.iter().any(|item| item.file == old) {
        return Ok(());
    }
    if store == pdf_bookmarks_store_path(target) {
        entries.retain(|item| item.file != new);
        for item in entries.iter_mut().filter(|item| item.file == old) {
            item.file = new.to_string();
        }
        write_json(&store, &entries)
    } else {
        let mut moved_pages = Vec::new();
        let mut remaining = Vec::with_capacity(entries.len());
        for entry in entries {
            if entry.file == old {
                moved_pages.extend(entry.pages);
            } else {
                remaining.push(entry);
            }
        }
        save_pdf_bookmarks(target, &moved_pages)?;
        write_json(&store, &remaining)
    }
}

pub fn annotations_store_path(target_file: &Path) -> PathBuf {
    // PDF marks have independent color and note lifecycles. Old PDF records
    // stay in the original sidecar, which Markdown continues to use.
    let filename = if is_pdf_path(target_file) {
        "pdf-marks.json"
    } else {
        "annotations.json"
    };
    target_file
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(".folio")
        .join(filename)
}

pub fn load_annotations(target_file: &Path) -> Vec<AnnotationItem> {
    try_load_annotations(target_file).unwrap_or_default()
}

/// Tool writes must distinguish an empty store from a damaged or unreadable existing store.
pub fn try_load_annotations(target_file: &Path) -> io::Result<Vec<AnnotationItem>> {
    let store = annotations_store_path(target_file);
    let fname = target_file
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let all: Vec<AnnotationItem> = read_json(&store)?;
    Ok(all.into_iter().filter(|item| item.file == fname).collect())
}

pub(crate) fn edit_pdf_marks(
    target_file: &Path,
    edit: impl FnOnce(&mut Vec<AnnotationItem>) -> Result<(), super::Failure>,
) -> Result<Vec<AnnotationItem>, super::Failure> {
    let store = annotations_store_path(target_file);
    let name = target_file.file_name().expect("PDF filename").to_string_lossy();
    let all: Vec<AnnotationItem> = read_json(&store)?;
    let (mut items, mut others): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|item| item.file == name);
    edit(&mut items)?;
    items.retain(|item| !item.color.is_empty() || item.has_note());
    for item in &mut items {
        item.file = name.to_string();
    }
    let split = others.len();
    others.append(&mut items);
    write_json(&store, &others)?;
    Ok(others.split_off(split))
}

pub fn save_annotations(target_file: &Path, items: &[AnnotationItem]) -> io::Result<()> {
    let store = annotations_store_path(target_file);
    let fname = target_file
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut all: Vec<AnnotationItem> = read_json(&store)?;
    all.retain(|item| item.file != fname);
    for item in items {
        let mut entry = item.clone();
        entry.file = fname.clone();
        all.push(entry);
    }
    write_json(&store, &all)
}

pub fn relocate_annotations(source: &Path, target: &Path) -> io::Result<()> {
    relocate_pdf_bookmarks(source, target)?;
    let store = annotations_store_path(source);
    let old = source.file_name().expect("source file name").to_string_lossy();
    let new = target.file_name().expect("target file name").to_string_lossy();
    let mut entries: Vec<AnnotationItem> = read_json(&store)?;
    if !entries.iter().any(|item| item.file == old) {
        return Ok(());
    }
    if store == annotations_store_path(target) {
        // A rename within a directory replaces the filename in one sidecar write.
        entries.retain(|item| item.file != new);
        for item in entries.iter_mut().filter(|item| item.file == old) {
            item.file = new.to_string();
        }
        write_json(&store, &entries)
    } else {
        let (moved, remaining): (Vec<_>, Vec<_>) =
            entries.into_iter().partition(|item| item.file == old);
        // Preserve the source records if the destination cannot be written.
        save_annotations(target, &moved)?;
        write_json(&store, &remaining)
    }
}
