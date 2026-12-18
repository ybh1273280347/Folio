use super::{DocumentBuffer, SaveOutcome};
use crate::files::{self, DiskDocument};

#[test]
fn undo_before_pending_text_is_published_clears_dirty() {
    let mut buffer = DocumentBuffer::from_disk(DiskDocument {
        text: "saved".to_owned(),
        revision: "original".to_owned(),
    });
    buffer.mark_dirty_pending();
    assert!(buffer.is_dirty());
    assert!(!buffer.set_text("saved".to_owned()));
    assert!(!buffer.is_dirty());
}

#[test]
fn external_changes_and_deletion_preserve_the_unsaved_draft() {
    let mut buffer = DocumentBuffer::from_disk(DiskDocument {
        text: "saved".to_owned(),
        revision: "original".to_owned(),
    });
    buffer.set_text("local draft".to_owned());
    assert!(!buffer.observe_disk(Some(DiskDocument {
        text: "external edit".to_owned(),
        revision: "external".to_owned(),
    })));
    assert_eq!(buffer.conflict().unwrap().revision, "external");
    assert!(!buffer.observe_disk(None));
    assert!(buffer.is_deleted());
    assert!(buffer.is_dirty());
    assert_eq!(buffer.saved().revision, "original");
    assert_eq!(buffer.text(), "local draft");
}

#[test]
fn save_outcome_updates_revision_or_conflict_atomically() {
    let mut buffer = DocumentBuffer::from_disk(DiskDocument {
        text: "draft".to_owned(),
        revision: "r1".to_owned(),
    });
    buffer.set_text("changed".to_owned());
    assert!(!buffer.apply_save(SaveOutcome::Conflict(DiskDocument {
        text: "external".to_owned(),
        revision: "r2".to_owned(),
    })));
    assert_eq!(buffer.conflict().map(|disk| disk.revision.as_str()), Some("r2"));
    assert!(buffer.apply_save(SaveOutcome::Saved(DiskDocument {
        text: "changed".to_owned(),
        revision: "r3".to_owned(),
    })));
    assert_eq!(buffer.saved().revision, "r3");
    assert!(buffer.conflict().is_none());
    assert!(!buffer.is_dirty());
}

#[test]
fn query_overlay_uses_the_conflicted_draft_but_excludes_deleted_files() {
    let mut buffer = DocumentBuffer::from_disk(DiskDocument {
        text: "saved".into(),
        revision: "base".into(),
    });
    assert_eq!(buffer.live_draft_text(), None);
    buffer.set_text("draft".into());
    assert_eq!(buffer.live_draft_text(), Some("draft"));
    buffer.observe_disk(Some(DiskDocument { text: "external".into(), revision: "new".into() }));
    assert_eq!(buffer.live_draft_text(), Some("draft"));
    buffer.observe_disk(None);
    assert_eq!(buffer.live_draft_text(), None);
    assert!(buffer.is_dirty(), "the draft must still be offered when leaving the workspace");
}

#[test]
fn prepared_replacement_requires_the_current_draft_without_conflict() {
    let mut buffer = DocumentBuffer::from_disk(DiskDocument {
        text: "saved".into(),
        revision: "base".into(),
    });
    buffer.set_text("draft".into());
    assert_eq!(buffer.replacement_revision(Some("draft")), Some("base"));

    buffer.set_text("new draft".into());
    assert_eq!(buffer.replacement_revision(Some("draft")), None);
    assert_eq!(buffer.replacement_revision(Some("new draft")), Some("base"));

    buffer.observe_disk(Some(DiskDocument { text: "external".into(), revision: "new".into() }));
    assert_eq!(buffer.replacement_revision(Some("new draft")), None);
    assert_eq!(buffer.replacement_revision(None), None);

    let mut deleted = DocumentBuffer::from_disk(buffer.saved().clone());
    deleted.observe_disk(None);
    assert_eq!(deleted.replacement_revision(None), None);
}

#[test]
fn saved_replacement_becomes_the_shared_text_and_next_save_base() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.md");
    std::fs::write(&path, "original").unwrap();
    let mut buffer = DocumentBuffer::from_disk(files::read_document_at(&path).unwrap());
    buffer.set_text("draft".into());

    // An annotation can save a replacement derived from a draft rather than the draft itself.
    let saved = files::save_document_at(&path, "draft with mark", &buffer.saved().revision)
        .unwrap()
        .unwrap();
    assert!(buffer.apply_save(SaveOutcome::Saved(saved)));
    assert_eq!(buffer.text(), "draft with mark");
    assert_eq!(buffer.char_count(), 13);
    assert_eq!(buffer.saved().revision, files::read_document_at(&path).unwrap().revision);
    assert!(!buffer.is_dirty());

    // Another pane saving immediately must not write the stale pre-annotation text back.
    assert!(files::save_document_at(&path, buffer.text(), &buffer.saved().revision)
        .unwrap()
        .is_ok());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "draft with mark");
}
