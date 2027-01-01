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
fn backdrop_crops_and_erases_only_target_paragraph() {
    let original = parse(include_bytes!("fixtures/two-lines.pdf").to_vec().into()).unwrap();
    let blocks = EditDocument::open(&original).unwrap().blocks(0).unwrap();
    let first = &blocks[0];
    assert!(first.font_size > 0.0);
    assert!(first.line_height >= first.font_size);
    assert!(!first.is_single_line);

    let (full_w, full_h, _) = rasterize_page_bgra(&original, 0, 2.0).unwrap();
    let (patch_rect, (pw, ph, bgra)) = first.backdrop(2.0).unwrap();
    assert!(pw > 0 && ph > 0);
    assert!(pw <= full_w && ph < full_h, "backdrop should crop to paragraph");
    assert!(patch_rect.x <= first.rect.x + 1e-4);
    assert!(patch_rect.y <= first.rect.y + 1e-4);
    assert!(patch_rect.right() >= first.rect.right() - 1e-4);
    assert!(patch_rect.bottom() >= first.rect.bottom() - 1e-4);

    // The unedited crop contains dark ink pixels; the cleared backdrop erases them.
    let (_, (_, _, raw_bgra)) = rasterize_region_bgra(&original, 0, patch_rect, 2.0).unwrap();
    assert_ne!(bgra, raw_bgra, "backdrop must erase the active paragraph's glyphs");
    assert!(
        bgra.chunks_exact(4).all(|px| px[0] == 255 && px[1] == 255 && px[2] == 255),
        "cleared backdrop on white fixture should have no residual ink"
    );
}
