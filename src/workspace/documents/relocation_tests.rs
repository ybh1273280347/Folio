use super::DocumentBuffer;
use crate::{files, markdown::links::rewrite_markdown_links};
use std::fs;

#[test]
fn moved_markdown_keeps_unsaved_edits_and_rewrites_draft_links_before_save() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("archive")).unwrap();
    fs::write(root.join("note.md"), "Saved [reference](reference.md).\n").unwrap();
    fs::write(root.join("reference.md"), "Reference.\n").unwrap();
    let mut buffer = DocumentBuffer::from_disk(files::read_document(root, "note.md").unwrap());
    buffer.set_text("Unsaved edit: [reference](reference.md).\n".into());

    let mut plan = files::plan_project_file_moves(root, ["note.md"], "archive").unwrap();
    let item = plan.pop().unwrap();
    item.apply().unwrap();
    let moves = [(item.old_key, item.new_key)];
    let (old, moved) = &moves[0];
    let (text, _) = rewrite_markdown_links(buffer.text(), old, moved, &moves, false).unwrap();
    buffer.set_text(text.into());

    assert!(!root.join(old).exists());
    assert_eq!(files::read_document(root, moved).unwrap().text, "Saved [reference](reference.md).\n");
    assert!(buffer.is_dirty());
    files::save_document(root, moved, buffer.text(), &buffer.saved().revision).unwrap().unwrap();
    assert_eq!(fs::read_to_string(root.join(moved)).unwrap(), "Unsaved edit: [reference](../reference.md).\n");
}
