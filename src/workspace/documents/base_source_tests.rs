use super::{BaseSourceError, DocumentBuffer, overwrite_base_at};
use crate::files::read_document_at;
use std::fs;

#[test]
fn base_overwrite_preserves_an_open_draft_and_the_saved_view() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.base");
    fs::write(&path, "saved view").unwrap();
    let mut buffer = DocumentBuffer::from_disk(read_document_at(&path).unwrap());
    buffer.set_text("local view".into());

    assert!(matches!(
        overwrite_base_at(
            &path,
            "tool view",
            &buffer.saved().revision.clone(),
            Some(&mut buffer)
        ),
        Err(BaseSourceError::OpenDraft)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "saved view");
    assert_eq!(buffer.text(), "local view");
    assert!(buffer.is_dirty());
}

#[test]
fn base_overwrite_uses_the_open_revision_and_commits_the_shared_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.base");
    fs::write(&path, "saved view").unwrap();
    let mut buffer = DocumentBuffer::from_disk(read_document_at(&path).unwrap());
    fs::write(&path, "external view").unwrap();

    assert!(matches!(
        overwrite_base_at(
            &path,
            "tool view",
            &buffer.saved().revision.clone(),
            Some(&mut buffer)
        ),
        Err(BaseSourceError::DiskChanged)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "external view");
    assert_eq!(buffer.text(), "saved view");

    buffer.observe_disk(Some(read_document_at(&path).unwrap()));
    let revision = buffer.saved().revision.clone();
    overwrite_base_at(&path, "tool view", &revision, Some(&mut buffer)).unwrap();
    let disk = read_document_at(&path).unwrap();
    assert_eq!(disk.text, "tool view");
    assert_eq!(buffer.text(), disk.text);
    assert_eq!(buffer.saved().revision, disk.revision);
    assert!(!buffer.is_dirty());
}

#[test]
fn closed_base_update_rejects_an_external_edit_after_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.base");
    fs::write(&path, "original").unwrap();
    let snapshot = read_document_at(&path).unwrap();
    fs::write(&path, "external").unwrap();
    assert!(matches!(
        overwrite_base_at(&path, "updated", &snapshot.revision, None),
        Err(BaseSourceError::DiskChanged)
    ));
    assert_eq!(fs::read_to_string(path).unwrap(), "external");
}
