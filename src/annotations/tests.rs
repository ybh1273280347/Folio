//! Placement and storage contracts run without a GPU window or a live model gateway.

use crate::annotations::{self, AnnotationItem, Failure, Params};
use gpui_kit::base::text::MarkdownExtensions;

fn request(quote: &str) -> Params {
    Params { quote:Some(quote.into()), comment:Some("解释这一处".into()), page:None, occurrence:None }
}

fn prepare_markdown(source: &str, params: &Params, extensions: MarkdownExtensions) -> Result<(AnnotationItem, String), Failure> {
    let mut prepared = annotations::prepare_markdown(source, std::slice::from_ref(params), extensions, vec![])?;
    Ok((prepared.placements.pop().unwrap()?, prepared.markdown.unwrap().0))
}

fn prepare_pdf(bytes: Vec<u8>, params: &Params) -> Result<AnnotationItem, Failure> {
    annotations::prepare_pdf(bytes, std::slice::from_ref(params))?.placements.pop().unwrap()
}

#[test]
fn batch_preserves_order_and_marks_only_new_targets() {
    let mut conflict = request("first");
    conflict.comment = Some("different".into());
    let params = [request("first"), request("same"), request("second"), request("first"), conflict];
    let prepared = annotations::prepare_markdown("first same second same", &params, MarkdownExtensions::default(), vec![]).unwrap();
    assert_eq!(prepared.markdown.unwrap().0.trim(), "<mark>first</mark> same <mark>second</mark> same");
    let mut items = vec![];
    let (reply, changed) = annotations::merge_placements(&mut items, prepared.placements, std::path::Path::new("a.md"), true);
    assert!(changed);
    assert_eq!(items.len(), 2);
    assert_eq!(reply["status"], "partial");
    assert_eq!(reply["created"], 2);
    assert_eq!(reply["results"][1]["candidates"].as_array().unwrap().len(), 2);
    assert_eq!(reply["results"][2]["annotation"]["id"], 2);
    assert_eq!(reply["results"][3]["created"], false);
    assert_eq!(reply["results"][4]["error"]["code"], "already_annotated");
}

#[test]
fn annotation_markdown_requires_disambiguation_and_preserves_other_formatting() {
    let source = "# 标题\n\n第一次 target 和 **加粗**。\n\n第二次 target 和 [链接](https://example.com)。\n";
    let mut params = request("target");
    let error = prepare_markdown(source, &params, MarkdownExtensions::default()).err().unwrap();
    assert_eq!(error.0["error"]["code"], "ambiguous_match");
    assert_eq!(error.0["candidates"].as_array().unwrap().len(), 2);
    params.occurrence = Some(2);
    let prepared = prepare_markdown(source, &params, MarkdownExtensions::default()).unwrap();
    let (item, marked) = prepared;
    assert!(marked.contains("第一次 target 和 **加粗**。"));
    assert!(marked.contains("<mark"));
    assert!(marked.contains("[链接](https://example.com)"));
    assert_eq!(item.occurrence, 1);
}

#[test]
fn annotation_markdown_highlights_across_inline_code() {
    let source = "通过 `RemoteExecutionEnv` 访问\n";
    let prepared = prepare_markdown(
        source,
        &request("过 RemoteExecutionEnv"),
        MarkdownExtensions::default(),
    )
    .unwrap();
    let (_, marked) = prepared;
    assert_eq!(marked.trim_end(), "通<mark>过 `RemoteExecutionEnv`</mark> 访问");
}

#[test]
fn annotation_rejects_cross_block_and_code_targets() {
    let error = prepare_markdown("第一段\n\n第二段", &request("第一段\n第二段"), MarkdownExtensions::default()).err().unwrap();
    assert_eq!(error.0["error"]["code"], "quote_not_found");
    let code = prepare_markdown("```text\nonly in code\n```", &request("only in code"), MarkdownExtensions::default()).err().unwrap();
    assert_eq!(code.0["error"]["code"], "unsupported_target");
}

#[test]
fn deleting_markdown_annotation_keeps_other_highlights_and_formatting() {
    let source = "<mark>**tail**</mark>\n\n<mark>head</mark> and [link](https://example.com)\n\n<mark>keep</mark>\n";
    let (mut item, _) = prepare_markdown("target", &request("target"), MarkdownExtensions::default()).unwrap();
    item.quote = "**tail**\n\nhead".into();

    let updated = annotations::remove_markdown_highlights(source, std::slice::from_ref(&item), MarkdownExtensions::default())
        .unwrap().unwrap();

    assert!(updated.contains("**tail**\n\nhead and [link](https://example.com)"));
    assert!(updated.contains("<mark"));
    assert_eq!(updated.matches("</mark>").count(), 1);
    assert!(updated.contains(">keep</mark>"));
    assert!(annotations::remove_markdown_highlights(&updated, &[item], MarkdownExtensions::default())
        .unwrap().is_none());
}

#[test]
fn cross_paragraph_note_targets_both_marks_at_the_saved_occurrence() {
    use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection};

    let source = "First **tail**\n\nhead ends\n\nSecond <mark>**tail**</mark>\n\n<mark>`head`</mark> ends";
    let mut model = BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap();
    let quote = "**tail**\n\n`head`";
    let leaves: Vec<_> = model.document().leaves().map(|block| block.id()).collect();
    model.set_selection(BlockSelection::caret(BlockPosition::new(leaves[2], 8))).unwrap();
    assert!(model.saved_quote_contains_caret(quote, 1));
    assert!(!model.saved_quote_contains_caret(quote, 0));
    model.set_selection(BlockSelection::caret(BlockPosition::new(leaves[3], 2))).unwrap();
    assert!(model.saved_quote_contains_caret(quote, 1));
    assert_eq!(model.clear_saved_highlight(quote, 1).unwrap(), Some(true));
    assert_eq!(model.source(), "First **tail**\n\nhead ends\n\nSecond **tail**\n\n`head` ends");
}

#[test]
fn deleting_an_orphaned_note_does_not_rewrite_other_marks() {
    let (mut item, _) = prepare_markdown("target", &request("target"), MarkdownExtensions::default()).unwrap();
    item.quote = "gone\n\nmissing".into();
    assert_eq!(annotations::remove_markdown_highlights("<mark>keep</mark>", &[item], MarkdownExtensions::default()).unwrap(), None);
}

#[test]
fn deleting_a_callout_body_annotation_keeps_the_title_and_unselected_text() {
    let source = "> [!WARNING]+ 两个易错点\n>\n> 1. 参数 <mark>**必须是质数**</mark>\n> 2. <mark>地址算不出来</mark>，后续说明\n";
    let (mut item, _) = prepare_markdown("target", &request("target"), MarkdownExtensions::default()).unwrap();
    item.quote = "> [!WARNING]+\n> 1. <mark>**必须是质数**</mark>\n> 2. <mark>地址算不出来</mark>".into();

    let updated = annotations::remove_markdown_highlights(source, &[item], MarkdownExtensions::default())
        .unwrap().unwrap();

    assert_eq!(updated.trim_end(), "> [!WARNING]+ 两个易错点\n> 1. 参数 **必须是质数**\n> 2. 地址算不出来，后续说明");
}

#[test]
fn annotation_store_merges_files_and_preserves_existing_comments() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.md");
    let second = dir.path().join("second.md");
    let (prepared, _) = prepare_markdown("target", &request("target"), MarkdownExtensions::default()).unwrap();
    let mut manual = prepared.clone();
    manual.id = 7;
    manual.comment = "人工评论".into();
    annotations::save_annotations(&first, &[manual.clone()]).unwrap();
    annotations::save_annotations(&second, &[prepared.clone()]).unwrap();
    let loaded = annotations::try_load_annotations(&first).unwrap();
    assert_eq!(loaded[0].comment, "人工评论");
    assert_eq!(annotations::try_load_annotations(&second).unwrap().len(), 1);
    assert_eq!(annotations::existing(&loaded, &prepared, &first).unwrap_err().0["error"]["code"], "already_annotated");
    assert_eq!(annotations::existing(&loaded, &manual, &first).unwrap().unwrap()["created"], false);
}

#[test]
fn annotation_relocation_preserves_other_files_in_the_sidecar() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("old.md");
    let target = dir.path().join("new.md");
    let sibling = dir.path().join("sibling.md");
    let (note, _) = prepare_markdown("target", &request("target"), MarkdownExtensions::default()).unwrap();
    annotations::save_annotations(&source, std::slice::from_ref(&note)).unwrap();
    annotations::save_annotations(&sibling, std::slice::from_ref(&note)).unwrap();

    annotations::relocate_annotations(&source, &target).unwrap();

    assert!(annotations::try_load_annotations(&source).unwrap().is_empty());
    assert_eq!(annotations::load_annotations(&target)[0].comment, note.comment);
    assert_eq!(annotations::try_load_annotations(&sibling).unwrap().len(), 1);
}

#[test]
fn pdf_bookmarks_roundtrip_and_relocate_across_directories() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("archive");
    std::fs::create_dir_all(&sub).unwrap();
    let source = dir.path().join("paper.pdf");
    let renamed = dir.path().join("paper-v2.pdf");
    let moved = sub.join("paper-v2.pdf");
    let sibling = dir.path().join("other.pdf");

    annotations::save_pdf_bookmarks(&source, &[10, 2, 10, 0]).unwrap();
    annotations::save_pdf_bookmarks(&sibling, &[3]).unwrap();
    assert_eq!(annotations::load_pdf_bookmarks(&source), vec![0, 2, 10]);

    annotations::relocate_annotations(&source, &renamed).unwrap();
    assert!(annotations::load_pdf_bookmarks(&source).is_empty());
    assert_eq!(annotations::load_pdf_bookmarks(&renamed), vec![0, 2, 10]);
    assert_eq!(annotations::load_pdf_bookmarks(&sibling), vec![3]);

    annotations::relocate_annotations(&renamed, &moved).unwrap();
    assert!(annotations::load_pdf_bookmarks(&renamed).is_empty());
    assert_eq!(annotations::load_pdf_bookmarks(&moved), vec![0, 2, 10]);
    assert_eq!(annotations::load_pdf_bookmarks(&sibling), vec![3]);
}

#[test]
fn annotation_damaged_store_is_reported_without_overwriting_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("note.md");
    let store = dir.path().join(".folio/annotations.json");
    std::fs::create_dir_all(store.parent().unwrap()).unwrap();
    std::fs::write(&store, "damaged JSON").unwrap();
    assert!(annotations::list(&file).is_err());
    assert!(annotations::save_annotations(&file, &[]).is_err());
    assert_eq!(std::fs::read_to_string(store).unwrap(), "damaged JSON");
}

#[test]
fn annotation_pdf_uses_actual_page_text_and_rejects_scans() {
    let bytes = include_bytes!("../../tests/fixtures/annotations.pdf");
    let mut params = request("TARGET phrase");
    params.page = Some(1);
    let ambiguous = prepare_pdf(bytes.to_vec(), &params).err().unwrap();
    assert_eq!(ambiguous.0["error"]["code"], "ambiguous_match");
    params.occurrence = Some(2);
    let placed = prepare_pdf(bytes.to_vec(), &params).unwrap();
    assert_eq!(placed.page, 0);
    assert_eq!(placed.occurrence, 1);
    assert!(!placed.rects.is_empty());
    assert!(placed.rects[0].y > 0.3 && placed.rects[0].y < 0.5);
    params.page = Some(2);
    assert_eq!(prepare_pdf(bytes.to_vec(), &params).err().unwrap().0["error"]["code"], "no_text_layer");
    params.page = Some(3);
    assert_eq!(prepare_pdf(bytes.to_vec(), &params).err().unwrap().0["error"]["code"], "invalid_page");
}

#[test]
fn pdf_note_can_share_a_highlight_without_owning_its_color() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("paper.pdf");
    let bytes = include_bytes!("../../tests/fixtures/annotations.pdf");
    let mut params = request("TARGET phrase");
    params.page = Some(1);
    params.occurrence = Some(2);
    let note = prepare_pdf(bytes.to_vec(), &params).unwrap();
    assert_eq!(note.color, "yellow");
    assert!(note.has_note());

    let mut highlight = note.clone();
    highlight.id = 1;
    highlight.color = "green".into();
    highlight.comment.clear();
    highlight.is_note = false;
    let mut items = vec![highlight.clone()];
    assert!(annotations::existing(&items, &note, &path).unwrap().is_none());
    let (result, changed) = annotations::merge_placements(&mut items, vec![Ok(note)], &path, true);
    assert!(changed);
    assert_eq!(result["results"][0]["annotation"]["color"], "green");
    annotations::save_annotations(&path, &items).unwrap();
    assert_eq!(annotations::list(&path).unwrap()["annotations"][0]["id"], 1);

    let sibling = dir.path().join("sibling.pdf");
    annotations::save_annotations(&sibling, &items).unwrap();
    annotations::edit_pdf_marks(&path, |items| annotations::delete_pdf_note(items, 1)).unwrap();
    assert_eq!(annotations::try_load_annotations(&sibling).unwrap()[0].comment, items[0].comment);
    assert_eq!(annotations::try_load_annotations(&path).unwrap()[0].color, highlight.color);
    assert_eq!(annotations::list(&path).unwrap()["annotations"], serde_json::json!([]));
}

#[test]
fn annotation_paths_cannot_escape_the_project() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let inside = project.join("inside.md");
    let outside = dir.path().join("outside.md");
    std::fs::write(&inside, "inside").unwrap();
    std::fs::write(&outside, "outside").unwrap();
    assert_eq!(annotations::resolve_path(&project, "inside.md").unwrap(), dunce::canonicalize(inside).unwrap());
    assert_eq!(annotations::resolve_path(&project, outside.to_str().unwrap()).unwrap_err().0["error"]["code"], "outside_project");
    assert!(annotations::resolve_path(&project, "../outside.md").is_err());
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "outside");
}
