use super::{Policy, SaveOpenBuffersError, prepare};
use crate::{files, workspace::documents::buffer::DocumentBuffer};

#[test]
fn preflight_rejects_a_clean_deleted_document_before_writing_any_draft() {
    let dir = tempfile::tempdir().unwrap();
    let draft_path = dir.path().join("draft.md");
    std::fs::write(&draft_path, "original").unwrap();
    let mut draft = DocumentBuffer::from_disk(files::read_document_at(&draft_path).unwrap());
    draft.set_text("local draft".into());
    let mut deleted = DocumentBuffer::from_disk(draft.saved().clone());
    deleted.observe_disk(None);
    let result = prepare(
        [("draft.md", &draft), ("removed.md", &deleted)],
        Policy::Preflight,
    )
    .and_then(|batch| {
        batch.save_with(|_| {
            files::save_document_at(&draft_path, draft.text(), &draft.saved().revision)
                .map(|outcome| outcome.is_ok())
        })
    });

    assert!(matches!(result, Err(SaveOpenBuffersError::Blocked(path)) if path == "removed.md"));
    assert_eq!(std::fs::read_to_string(draft_path).unwrap(), "original");
}

#[test]
fn saving_in_order_keeps_earlier_writes_and_stops_on_disk_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let names = ["first.md", "conflicted.md", "last.md"];
    let drafts = names.map(|name| {
        let path = dir.path().join(name);
        std::fs::write(&path, "original").unwrap();
        let mut buffer = DocumentBuffer::from_disk(files::read_document_at(&path).unwrap());
        buffer.set_text("local draft".into());
        buffer
    });
    std::fs::write(dir.path().join("conflicted.md"), "external edit").unwrap();

    let result = prepare(names.into_iter().zip(&drafts), Policy::InOrder)
        .unwrap()
        .save_with(|name| {
            let buffer = &drafts[names
                .iter()
                .position(|&candidate| candidate == name)
                .unwrap()];
            files::save_document_at(
                &dir.path().join(name),
                buffer.text(),
                &buffer.saved().revision,
            )
            .map(|outcome| outcome.is_ok())
        });

    assert!(matches!(result, Err(SaveOpenBuffersError::Conflict(path)) if path == "conflicted.md"));
    let read = |name| std::fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(read("first.md"), "local draft");
    assert_eq!(read("conflicted.md"), "external edit");
    assert_eq!(read("last.md"), "original");
}
