//! Tests for image caption persistence (Markdown `title` attribute), undo/redo,
//! and width-proportional caption font-size scaling.
use gpui_kit::base::text::MarkdownExtensions;
use gpui_kit::px;
use markdown_editor::{BlockEditorModel, BlockPosition, image_caption_font_size};

fn model(source: &str) -> BlockEditorModel {
    BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap()
}

#[test]
fn image_caption_round_trips_and_supports_single_step_undo() {
    let mut m = model("![架构图](<arch.png>)");
    let block = m.document().leaves().next().unwrap().id();
    let pos = BlockPosition::new(block, 0);

    // Add caption (newlines normalize to spaces and surrounding whitespace is trimmed).
    assert!(m.set_image_caption(pos, Some("  图 1：系统\n整体架构  ")));
    let after_add = m.source();
    assert!(
        after_add.contains("\"图 1：系统 整体架构\""),
        "expected caption in markdown title, got: {after_add}"
    );

    // Setting the same normalized caption is a no-op.
    assert!(!m.set_image_caption(pos, Some("图 1：系统 整体架构")));

    // Clear caption with whitespace-only string.
    assert!(m.set_image_caption(pos, Some("   ")));
    assert!(!m.source().contains("图 1：系统 整体架构"));

    // Undo restores the caption in one step; second undo removes it.
    assert!(m.undo());
    assert!(m.source().contains("\"图 1：系统 整体架构\""));
    assert!(m.undo());
    assert!(!m.source().contains("图 1：系统 整体架构"));
    assert!(m.redo());
    assert!(m.source().contains("\"图 1：系统 整体架构\""));
}

#[test]
fn resized_html_image_preserves_width_height_and_caption_title() {
    let mut m = model(r#"<img src="shot.png" alt="截图" width="320" height="180" />"#);
    let block = m.document().leaves().next().unwrap().id();
    let pos = BlockPosition::new(block, 0);

    assert!(m.set_image_caption(pos, Some("图 2：缩放后带标题")));
    let src = m.source();
    assert!(src.contains(r#"width="320px""#), "got: {src}");
    assert!(src.contains(r#"height="180px""#), "got: {src}");
    assert!(src.contains(r#"title="图 2：缩放后带标题""#), "got: {src}");

    // Reload from serialized Markdown and verify caption persists.
    let reloaded = model(&src);
    assert!(reloaded.source().contains(r#"title="图 2：缩放后带标题""#));
}

#[test]
fn image_caption_font_size_scales_monotonically_with_image_width_and_clamps() {
    let body = px(16.0);
    let content_w = px(720.0);

    let tiny = image_caption_font_size(px(30.0), content_w, body);
    let small = image_caption_font_size(px(180.0), content_w, body);
    let medium = image_caption_font_size(px(360.0), content_w, body);
    let full = image_caption_font_size(px(720.0), content_w, body);
    let oversized = image_caption_font_size(px(1400.0), content_w, body);

    assert!(tiny >= px(10.0), "floor violated: {tiny:?}");
    assert!(tiny < small && small < medium && medium < full);
    assert_eq!(full, oversized, "ratio clamps at 100% content width");
    assert!(full <= body * 0.92, "ceiling violated: {full:?}");
}
