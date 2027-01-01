use folio_pdf::{edit::EditDocument, parse, rasterize_page_bgra};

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
