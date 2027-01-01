use folio_pdf::{edit::EditDocument, parse, rasterize_page_bgra, rasterize_region_bgra};

#[test]
fn restoring_a_letter_after_save_preserves_both_lines() {
    let original = parse(include_bytes!("fixtures/two-lines.pdf").to_vec().into()).unwrap();
    let blocks = EditDocument::open(&original).unwrap().blocks(0).unwrap();
    let first = &blocks[0];
    assert_eq!(
        first.text,
        "Folio keeps the page layout stable.\nShort line."
    );

    let deleted = first.rewrite(&first.text.replace("keeps", "keps")).unwrap();
    let reopened = parse(deleted.into()).unwrap();
    let shortened = EditDocument::open(&reopened).unwrap().blocks(0).unwrap();
    let restored = parse(shortened[0].rewrite(&first.text).unwrap().into()).unwrap();
    let before = rasterize_page_bgra(&original, 0, 2.0).unwrap();
    let after = rasterize_page_bgra(&restored, 0, 2.0).unwrap();
    assert!(
        before == after,
        "restoring the letter changed the page rendering"
    );
}

#[test]
fn preview_session_renders_cropped_patch_matching_saved_pdf() {
    let original = parse(include_bytes!("fixtures/two-lines.pdf").to_vec().into()).unwrap();
    let blocks = EditDocument::open(&original).unwrap().blocks(0).unwrap();
    let first = &blocks[0];
    let edited_text = first.text.replace("keeps", "keps");

    let (full_w, full_h, _) = rasterize_page_bgra(&original, 0, 2.0).unwrap();
    let mut session = first.open_preview().unwrap();
    let frame = session.render_preview(&edited_text, 2.0).unwrap();
    let (pw, ph, bgra) = frame.pixels;
    assert!(pw > 0 && ph > 0);
    assert!(pw <= full_w && ph < full_h, "preview should crop to paragraph");
    assert!(frame.layout.is_some(), "preview should return updated caret layout");

    // The cropped native preview must be pixel-identical to the saved PDF crop.
    let saved = parse(first.rewrite(&edited_text).unwrap().into()).unwrap();
    let (_, (sw, sh, saved_bgra)) = rasterize_region_bgra(&saved, 0, frame.patch_rect, 2.0).unwrap();
    assert_eq!((pw, ph), (sw, sh));
    assert_eq!(bgra, saved_bgra, "native preview patch must match saved PDF pixels");
}
