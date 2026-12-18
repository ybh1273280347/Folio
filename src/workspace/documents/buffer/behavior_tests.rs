use super::{DocumentBuffer, SaveOutcome};
use crate::files::DiskDocument;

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
