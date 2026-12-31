use super::{DocumentBuffer, SaveOutcome};
use crate::files::{self, DiskDocument};

#[test]
fn local_history_draft_blocks_other_process_until_undo_move_save_or_close() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.md");
    std::fs::write(&path, "base").unwrap();
    let mut buffer = DocumentBuffer::from_disk(files::read_document_at(&path).unwrap());
    buffer.bind_history_path(&path);
    let draft = folio_history::Activity::draft(&path);
    assert!(!draft.active().unwrap());
    buffer.set_text("draft".into());
    let test = format!("{}::try_restore_with_remote_draft", module_path!().split_once("::").unwrap().1);
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &test, "--ignored"])
        .env("FOLIO_HISTORY_TEST_DIR", dir.path()).output().unwrap();
    assert!(child.status.success(), "{child:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "base");
    buffer.set_text("base".into());
    assert!(!draft.active().unwrap());
    buffer.set_text("draft".into());
    let renamed = dir.path().join("renamed.md");
    std::fs::rename(&path, &renamed).unwrap();
    buffer.bind_history_path(&renamed);
    assert!(!draft.active().unwrap());
    let moved = folio_history::Activity::draft(&renamed);
    assert!(moved.active().unwrap());
    let saved = files::save_document_at(&renamed, buffer.text(), &buffer.saved().revision).unwrap().unwrap();
    buffer.apply_save(SaveOutcome::Saved(saved));
    assert!(!moved.active().unwrap());
    buffer.set_text("next".into());
    drop(buffer);
    assert!(!moved.active().unwrap());
}

#[test]
#[ignore = "child process of local_history_draft_blocks_other_process_until_undo_move_save_or_close"]
fn try_restore_with_remote_draft() {
    let dir = std::path::PathBuf::from(std::env::var_os("FOLIO_HISTORY_TEST_DIR").unwrap());
    let path = dir.join("note.md");
    let error = files::write_document(&path, "old", &files::sha256_hex(b"base"), Some(files::HistoryWrite {
        database: &dir.join("history.sqlite3"), key: "note.md", source: folio_history::Source::Restore,
    })).err().unwrap();
    assert!(error.to_string().contains("未保存草稿"));
}

#[test]
fn local_history_survives_restart_and_restored_buffer_saves() {
    use folio_history::{History, Source};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.md");
    let database = dir.path().join("history.sqlite3");
    let original = "\u{feff}---\r\ntitle: 公式\r\n---\r\n$x^2$\r\n<table><tr><td>值</td></tr></table>\r\n";
    std::fs::write(&path, original).unwrap();
    let first = files::read_document_at(&path).unwrap();
    let save = |text: &str, revision: &str, source| {
        let write = files::write_document(&path, text, revision, Some(files::HistoryWrite {
            database: &database, key: "note.md", source,
        })).unwrap();
        assert_eq!(write.warning, None);
        write.outcome.unwrap()
    };
    let next = save("draft", &first.revision, Source::Auto("window"));
    let latest = save("final", &next.revision, Source::Auto("window"));
    let test = format!("{}::read_persisted_history", module_path!().split_once("::").unwrap().1);
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &test, "--ignored"])
        .env("FOLIO_HISTORY_TEST_DIR", dir.path()).output().unwrap();
    assert!(child.status.success(), "{child:?}");
    let mut buffer = DocumentBuffer::from_disk(files::read_document_at(&path).unwrap());
    let restored = std::fs::read_to_string(dir.path().join("restored.md")).unwrap();
    let saved = save(&restored, &latest.revision, Source::Restore);
    assert!(buffer.apply_save(SaveOutcome::Saved(saved)));
    save(buffer.text(), &buffer.saved().revision, Source::Save);
    assert_eq!(std::fs::read(&path).unwrap(), original.as_bytes());
    let history = History::open(&database).unwrap();
    let entries = history.entries("note.md").unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].source, "restore");
    assert_eq!(history.content(&entries[0].before).unwrap(), b"final");
    assert_eq!(entries[0].after, entries[1].before);
}

#[test]
#[ignore = "child process of local_history_survives_restart_and_restored_buffer_saves"]
fn read_persisted_history() {
    let dir = std::path::PathBuf::from(std::env::var_os("FOLIO_HISTORY_TEST_DIR").unwrap());
    let history = folio_history::History::open(&dir.join("history.sqlite3")).unwrap();
    let entries = history.entries("note.md").unwrap();
    assert_eq!(entries.len(), 1);
    std::fs::write(dir.join("restored.md"), history.content(&entries[0].before).unwrap()).unwrap();
}

#[test]
fn late_canvas_preparation_cannot_replace_newer_save_or_undo() {
    use crate::canvas::CanvasDraft;
    use folio_canvas::{SceneFile, Scene, Camera};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.canvas");
    let original = SceneFile::new(&Scene::new(), Camera::default(), false, None);
    std::fs::write(&path, original.to_json_pretty().unwrap()).unwrap();
    let mut buffer = DocumentBuffer::from_disk(files::read_document_at(&path).unwrap());
    let initial = buffer.canvas_draft();
    let old = CanvasDraft::new(SceneFile { show_grid: true, ..original.clone() });
    let next = CanvasDraft::new(SceneFile { background: Some(0x112233), ..original.clone() });
    buffer.set_canvas(old.clone(), gpui_kit::Task::ready(()));
    buffer.set_canvas(next.clone(), gpui_kit::Task::ready(()));
    assert!(buffer.is_dirty());
    assert_eq!(buffer.saved_canvas().text(), initial.text());
    assert_ne!(old.text(), buffer.text());
    let saved = files::save_document_at(&path, buffer.text(), &buffer.saved().revision).unwrap().unwrap();
    assert!(buffer.apply_save(SaveOutcome::Saved(saved)));
    assert_eq!(files::read_document_at(&path).unwrap().text, next.text());
    buffer.set_canvas(initial, gpui_kit::Task::ready(()));
    assert!(buffer.is_dirty());
    assert_eq!(buffer.saved_canvas().text(), next.text());
    buffer.set_canvas(next, gpui_kit::Task::ready(()));
    assert!(!buffer.is_dirty());
}

#[test]
fn visual_input_save_reopen_and_undo_preserve_the_original_markdown_bytes() {
    use markdown_editor::{BlockEditorModel, EditOrigin};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.md");
    let raw = "第一段 [1] 和 __强调__  \r\n第二行\r\n\r\n[abc]\r\n\r\n> [!Tip]- 标题\r\n> 内容 [2]\r\n\r\n\\[x^2\\]\r\n";
    std::fs::write(&path, raw).unwrap();
    let mut buffer = DocumentBuffer::from_disk(files::read_document_at(&path).unwrap());
    let mut model = BlockEditorModel::from_markdown(buffer.text(), Default::default()).unwrap();
    model.insert_text("甲", EditOrigin::Typing).unwrap();
    model.insert_text("乙", EditOrigin::Typing).unwrap();
    assert!(buffer.set_text(model.source_snapshot().text().clone()));
    let saved = files::save_document_at(&path, buffer.text(), &buffer.saved().revision).unwrap().unwrap();
    assert!(buffer.apply_save(SaveOutcome::Saved(saved)));
    let reopened = files::read_document_at(&path).unwrap();
    assert_eq!(reopened.text, format!("甲乙{raw}"));
    let other = BlockEditorModel::from_markdown(&reopened.text, Default::default()).unwrap();
    assert_eq!(other.source(), reopened.text);
    assert!(model.undo());
    assert!(buffer.set_text(model.source_snapshot().text().clone()));
    let restored = files::save_document_at(&path, buffer.text(), &buffer.saved().revision).unwrap().unwrap();
    assert!(buffer.apply_save(SaveOutcome::Saved(restored)));
    assert_eq!(std::fs::read(&path).unwrap(), raw.as_bytes());
    assert!(!buffer.is_dirty());
}

#[test]
fn unused_document_stays_protected_after_markdown_undo() {
    use markdown_editor::{BlockEditorModel, EditOrigin};
    let dir = tempfile::tempdir().unwrap();
    let (file, handle) = files::create_markdown_in(dir.path(), None).unwrap();
    let mut buffer = DocumentBuffer::from_disk(files::read_document(dir.path(), &file.path).unwrap());
    buffer.unused = Some(files::NewFileStamp::read(&handle).unwrap());
    let mut model = BlockEditorModel::from_markdown("", Default::default()).unwrap();
    model.insert_text("甲", EditOrigin::Typing).unwrap();
    assert!(buffer.set_snapshot(model.source_snapshot()));
    assert!(model.undo());
    assert!(buffer.set_snapshot(model.source_snapshot()));
    assert!(!buffer.is_dirty());
    assert!(buffer.unused.is_none());
}

#[test]
fn undo_to_saved_snapshot_clears_dirty() {
    let mut buffer = DocumentBuffer::from_disk(DiskDocument {
        text: "saved".to_owned(),
        revision: "original".to_owned(),
    });
    assert!(buffer.set_text("changed".into()));
    assert!(buffer.is_dirty());
    assert!(buffer.set_text("saved".into()));
    assert!(!buffer.is_dirty());
}

#[test]
fn external_changes_and_deletion_preserve_the_unsaved_draft() {
    let mut buffer = DocumentBuffer::from_disk(DiskDocument {
        text: "saved".to_owned(),
        revision: "original".to_owned(),
    });
    buffer.set_text("local draft".into());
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
    buffer.set_text("changed".into());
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

#[test]
fn rope_snapshot_updates_buffer_dirty_count_and_frontmatter_without_corruption() {
    use markdown_editor::{BlockEditorModel, EditOrigin};
    let raw = "---\ntitle: Demo\n---\n\n正文 [1]\n";
    let mut buffer = DocumentBuffer::from_disk(DiskDocument {
        text: raw.to_owned(),
        revision: "r1".to_owned(),
    });
    let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
    model.insert_text("甲", EditOrigin::Typing).unwrap();
    let snap1 = model.source_snapshot();
    assert!(buffer.set_snapshot(snap1.clone()));
    assert!(buffer.is_dirty());
    assert_eq!(buffer.char_count(), snap1.nonspace_chars());
    assert_eq!(buffer.frontmatter_yaml().as_deref(), Some("title: Demo"));
    assert!(!buffer.set_snapshot(snap1.clone()));

    model.insert_text("乙", EditOrigin::Typing).unwrap();
    let snap2 = model.source_snapshot();
    assert!(buffer.set_snapshot(snap2.clone()));
    assert_eq!(snap1.text().as_str(), "---\ntitle: Demo\n---\n\n甲正文 [1]\n");
    assert_eq!(buffer.text(), "---\ntitle: Demo\n---\n\n甲乙正文 [1]\n");

    assert!(model.undo());
    let restored = model.source_snapshot();
    assert!(buffer.set_snapshot(restored));
    assert!(!buffer.is_dirty());
    assert_eq!(buffer.text(), raw);
}
