//! Persistent file trash for Folio.
//!
//! Each item owns a UUID directory containing its copied payload and metadata.
//! A source file is removed only after both have been written durably, so an
//! interrupted put leaves either the original or a listed trash copy.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::storage::project_metadata_path;
use folio_rag::store::RagStore;

pub const RETENTION_SECS: u64 = 7 * 24 * 60 * 60;
const PAYLOAD_FILE: &str = "payload";
const METADATA_FILE: &str = "entry.json";
const METADATA_TEMP_FILE: &str = "entry.json.tmp";

/// A persisted file deletion and the information needed to restore it.
#[derive(Clone, Serialize, Deserialize)]
pub struct TrashEntry {
    pub id: String,
    pub batch: String,
    pub project_id: String,
    pub project_root: PathBuf,
    pub relative: String,
    pub deleted_at: u64,
    #[serde(default)]
    pub deleted_at_nanos: u32,
    pub was_main: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_id: Option<String>,
}

fn trash_directory() -> io::Result<PathBuf> {
    Ok(crate::storage::data_directory()?.join("trash"))
}

fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(path)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

fn sync_parent(path: &Path) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    sync_directory(parent)
}

fn entry_directory(id: &str) -> io::Result<PathBuf> {
    let parsed = Uuid::parse_str(id)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, crate::i18n::workspace::ERR_TRASH_INVALID_ID.get()))?;
    if parsed.to_string() != id {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::workspace::ERR_TRASH_INVALID_ID.get(),
        ));
    }
    Ok(trash_directory()?.join(id))
}

fn read_entry(directory: &Path) -> io::Result<TrashEntry> {
    let bytes = fs::read(directory.join(METADATA_FILE))?;
    let entry: TrashEntry = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    let directory_id = directory.file_name().and_then(|name| name.to_str());
    if directory_id != Some(entry.id.as_str()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::i18n::workspace::ERR_TRASH_MISMATCH_DIR.get(),
        ));
    }
    Ok(entry)
}

fn persist_entry(directory: &Path, entry: &TrashEntry) -> io::Result<()> {
    let bytes = serde_json::to_vec(entry).map_err(io::Error::other)?;
    let temporary = directory.join(METADATA_TEMP_FILE);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);

    // The final name appears atomically only after the complete JSON is durable.
    fs::rename(&temporary, directory.join(METADATA_FILE))?;
    sync_directory(directory)
}

/// Return every persisted trash item. Incomplete directories from an interrupted
/// put have no final metadata file and are ignored; malformed metadata is an error.
pub fn list() -> io::Result<Vec<TrashEntry>> {
    let root = trash_directory()?;
    let directories = match fs::read_dir(&root) {
        Ok(directories) => directories,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };

    let mut entries = Vec::new();
    for item in directories {
        let item = item?;
        if !item.file_type()?.is_dir() {
            continue;
        }
        let name = item.file_name();
        let Some(id) = name.to_str() else { continue };
        let Ok(parsed) = Uuid::parse_str(id) else {
            continue;
        };
        if parsed.to_string() != id {
            continue;
        }
        match read_entry(&item.path()) {
            Ok(entry) => entries.push(entry),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        }
    }
    entries.sort_by(|left, right| {
        left.deleted_at
            .cmp(&right.deleted_at)
            .then_with(|| left.deleted_at_nanos.cmp(&right.deleted_at_nanos))
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(entries)
}

/// Copy a project file into persistent trash, publish its metadata, then remove
/// the source. Any failure before the final removal leaves the source in place.
pub fn put(
    project_id: &str,
    root: &Path,
    relative: &str,
    batch: &str,
    was_main: bool,
) -> crate::tags::Result<TrashEntry> {
    let source = crate::files::project_path(root, relative)?;
    let file = File::open(&source)?;
    put_file(project_id, root, relative, batch, was_main, &source, file, |_| fs::remove_file(&source))
}

#[cfg(test)]
#[test]
#[ignore = "run with FOLIO_USER_DATA set to an isolated history-trash-probe"]
fn local_history_follows_folder_and_trash_identity() {
    use folio_history::{History, Source};
    let data = PathBuf::from(std::env::var_os("FOLIO_USER_DATA").unwrap());
    assert!(data.ends_with("history-trash-probe"));
    let root = tempfile::tempdir().unwrap();
    let project = Uuid::new_v4().to_string();
    let database = crate::storage::history_path(Some(&project)).unwrap();
    let mut history = History::open(&database).unwrap();
    let id = history.prepare("old/a.txt", Source::Save, b"first", b"second").unwrap();
    history.finish(id).unwrap();
    history.relocate(&[("old".into(), "new".into())], true).unwrap();
    fs::create_dir(root.path().join("new")).unwrap();
    let file = root.path().join("new/a.txt");
    fs::write(&file, "second").unwrap();
    let entry = put(&project, root.path(), "new/a.txt", "batch", false).unwrap();
    assert!(history.entries("new/a.txt").unwrap().is_empty());
    fs::write(&file, "unrelated").unwrap();
    let next = history.prepare("new/a.txt", Source::Save, b"", b"unrelated").unwrap();
    history.finish(next).unwrap();
    let target = root.path().join("restored.txt");
    restore(&entry, &target).unwrap();
    assert_eq!(fs::read(target).unwrap(), b"second");
    assert_eq!(history.entries("restored.txt").unwrap()[0].id, id);
    assert_eq!(history.entries("new/a.txt").unwrap()[0].id, next);
}

#[cfg(test)]
#[test]
fn unused_document_rejects_a_replacement_even_with_matching_length_and_time() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let original = crate::files::create_file(root, "new.md").unwrap();
    let stamp = crate::files::NewFileStamp::read(&original).unwrap();
    let modified = original.metadata().unwrap().modified().unwrap();
    drop(original);
    fs::rename(root.join("new.md"), root.join("old.md")).unwrap();
    crate::files::create_file(root, "new.md").unwrap().set_modified(modified).unwrap();
    assert!(put_unused("project", root, "new.md", "batch", &stamp).unwrap().is_none());
    assert!(root.join("new.md").exists());
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated FOLIO_USER_DATA directory"]
fn unused_document_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let data = std::env::var_os("FOLIO_USER_DATA").unwrap();
    assert!(Path::new(&data).ends_with("unused-document-probe"));
    let original = crate::files::create_file(root, "new.md").unwrap();
    let stamp = crate::files::NewFileStamp::read(&original).unwrap();
    drop(original);
    let entry = put_unused("project", root, "new.md", "batch", &stamp).unwrap().unwrap();
    assert!(!root.join("new.md").exists());
    restore(&entry, &root.join("new.md")).unwrap();
    assert_eq!(fs::read(root.join("new.md")).unwrap(), b"");
    fs::write(root.join("new.md"), "keep").unwrap();
    assert!(put_unused("project", root, "new.md", "batch", &stamp).unwrap().is_none());
    assert_eq!(fs::read(root.join("new.md")).unwrap(), b"keep");
}

pub(crate) fn put_unused(
    project_id: &str,
    root: &Path,
    relative: &str,
    batch: &str,
    original: &crate::files::NewFileStamp,
) -> crate::tags::Result<Option<TrashEntry>> {
    let source = crate::files::project_path(root, relative)?;
    if source != dunce::canonicalize(root)?.join(relative) {
        return Ok(None);
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{DELETE, FILE_GENERIC_READ, FILE_SHARE_READ};
        // Prevent writes and replacement until the durable trash copy is complete.
        options.access_mode(FILE_GENERIC_READ.0 | DELETE.0).share_mode(FILE_SHARE_READ.0);
    }
    let file = options.open(&source)?;
    if file.metadata()?.len() != 0 || &crate::files::NewFileStamp::read(&file)? != original {
        return Ok(None);
    }
    put_file(project_id, root, relative, batch, false, &source, file, |file| {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};
            let disposition = FILE_DISPOSITION_INFO { DeleteFile: true.into() };
            // Delete the verified handle itself, without reopening the path.
            unsafe {
                SetFileInformationByHandle(HANDLE(file.as_raw_handle()), FileDispositionInfo,
                    (&raw const disposition).cast(), size_of::<FILE_DISPOSITION_INFO>() as u32)
            }.map_err(io::Error::other)
        }
        #[cfg(unix)]
        {
            if file.metadata()?.len() != 0 || &crate::files::NewFileStamp::read(&File::open(&source)?)? != original {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
            fs::remove_file(&source)
        }
    }).map(Some)
}

fn put_file(
    project_id: &str, root: &Path, relative: &str, batch: &str, was_main: bool,
    source: &Path, mut source_file: File, remove: impl FnOnce(&File) -> io::Result<()>,
) -> crate::tags::Result<TrashEntry> {
    let tags = crate::tags::Store::project(root);
    let file_id = tags.tracked_id(relative)?;
    let source_metadata = source_file.metadata()?;
    if !source_metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::workspace::ERR_TRASH_FILES_ONLY.get(),
        ).into());
    }

    let trash_root = trash_directory()?;
    fs::create_dir_all(&trash_root)?;
    sync_parent(&trash_root)?;

    let id = Uuid::new_v4().to_string();
    let directory = trash_root.join(&id);
    fs::create_dir(&directory)?;
    sync_directory(&trash_root)?;

    let payload_path = directory.join(PAYLOAD_FILE);
    let mut payload = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&payload_path)?;
    io::copy(&mut source_file, &mut payload)?;
    payload.sync_all()?;
    drop(payload);
    sync_directory(&directory)?;

    let deleted_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let entry = TrashEntry {
        id,
        batch: batch.to_owned(),
        project_id: project_id.to_owned(),
        project_root: root.to_path_buf(),
        relative: relative.to_owned(),
        deleted_at: deleted_at.as_secs(),
        deleted_at_nanos: deleted_at.subsec_nanos(),
        was_main,
        file_id,
    };
    persist_entry(&directory, &entry)?;

    // The durable trash entry carries the UUID even if the process stops
    // between removing the source and committing the registry transaction.
    if let Some(file_id) = &entry.file_id {
        tags.trash_file(file_id, &entry.id, || remove(&source_file))?;
    } else {
        remove(&source_file)?;
    }
    drop(source_file);
    sync_parent(source)?;
    crate::storage::relocate_history(Some(project_id),
        &[(relative.to_owned(), format!(":trash/{}", entry.id))], false)?;
    if let Some(mut rag) = RagStore::open_existing(&RagStore::project_path(root))? {
        rag.trash_document(&entry.relative, &entry.id)?;
    }
    let meta_db = project_metadata_path(root);
    crate::database::store::trash_properties(&meta_db, &entry.relative, &entry.id)
        .map_err(io::Error::other)?;
    if crate::files::is_canvas(&entry.relative) {
        crate::canvas::index::trash_canvas_links(&meta_db, &entry.relative, &entry.id)?;
    } else if crate::files::is_markdown(&entry.relative) {
        crate::markdown::links::trash_markdown_links(&meta_db, &entry.relative, &entry.id)?;
    }
    Ok(entry)
}

/// Restore into a new target file. The target and its parent are synced before
/// removing the stored copy, so a failed or interrupted restore keeps recoverable data.
pub fn restore(entry: &TrashEntry, target: &Path) -> crate::tags::Result<()> {
    let directory = entry_directory(&entry.id)?;
    read_entry(&directory)?;

    let mut payload = File::open(directory.join(PAYLOAD_FILE))?;
    let mut destination = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)?;
    if let Err(error) =
        io::copy(&mut payload, &mut destination).and_then(|_| destination.sync_all())
    {
        drop(destination);
        fs::remove_file(target)?;
        return Err(error.into());
    }
    drop(destination);
    sync_parent(target)?;

    if let Some(file_id) = &entry.file_id {
        let relative = target.strip_prefix(&entry.project_root)?.to_string_lossy().replace('\\', "/");
        let tags = crate::tags::Store::project(&entry.project_root);
        if let Err(error) = tags.restore_file(file_id, &relative) {
            // This call created the target exclusively. Keep the durable
            // payload available so fixing the tag store allows a retry.
            fs::remove_file(target)?;
            return Err(error);
        }
    }

    fs::remove_file(directory.join(PAYLOAD_FILE))?;
    sync_directory(&directory)?;
    fs::remove_file(directory.join(METADATA_FILE))?;
    sync_directory(&directory)?;
    fs::remove_dir_all(&directory)?;
    sync_parent(&directory)?;

    let relative = target
        .strip_prefix(&entry.project_root)?
        .to_string_lossy()
        .replace('\\', "/");
    crate::storage::relocate_history(Some(&entry.project_id),
        &[(format!(":trash/{}", entry.id), relative.clone())], false)?;
    let meta_db = project_metadata_path(&entry.project_root);
    crate::database::store::restore_trashed_properties(&meta_db, &entry.id, &relative)
        .map_err(io::Error::other)?;
    if crate::files::is_canvas(&relative) {
        crate::canvas::index::restore_canvas_links(&meta_db, &entry.id, &relative, target)?;
    } else if crate::files::is_markdown(&relative) {
        crate::markdown::links::restore_markdown_links(&meta_db, &entry.id, &relative, target)?;
    }
    if let Some(mut rag) = RagStore::open_existing(&RagStore::project_path(&entry.project_root))? {
        let meta = fs::metadata(target)?;
        let file_size = meta.len() as i64;
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as i64);
        rag.restore_document(&entry.id, &relative, mtime_ns, file_size)?;
    }
    Ok(())
}

/// Permanently remove one persisted trash item.
pub fn purge(entry: &TrashEntry) -> crate::tags::Result<()> {
    let directory = entry_directory(&entry.id)?;
    read_entry(&directory)?;
    let remove = || fs::remove_dir_all(&directory).and_then(|_| sync_parent(&directory));
    if let Some(file_id) = &entry.file_id {
        crate::tags::Store::project(&entry.project_root).purge_file(file_id, &entry.id, remove)?;
    } else {
        remove()?;
    }
    let meta_db = project_metadata_path(&entry.project_root);
    crate::database::store::purge_trashed_properties(&meta_db, &entry.id)
        .map_err(io::Error::other)?;
    if crate::files::is_canvas(&entry.relative) {
        crate::canvas::index::purge_trashed_canvas_links(&meta_db, &entry.id)?;
    } else if crate::files::is_markdown(&entry.relative) {
        crate::markdown::links::purge_trashed_markdown_links(&meta_db, &entry.id)?;
    }
    if let Some(mut rag) = RagStore::open_existing(&RagStore::project_path(&entry.project_root))? {
        rag.purge_trashed_document(&entry.id)?;
    }
    Ok(())
}

/// Permanently remove entries whose recorded deletion time is more than seven days old.
pub fn cleanup() -> crate::tags::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    let cutoff = now.saturating_sub(RETENTION_SECS);
    for entry in list()? {
        if entry.deleted_at <= cutoff {
            purge(&entry)?;
        }
    }
    Ok(())
}
