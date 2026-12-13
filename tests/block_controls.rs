//! Tests for Notion-style block controls: list-item Backspace/Shift+Tab unwrapping,
//! unified `TurnInto` conversions, and single-item duplicate/delete.
use gpui_kit::base::text::MarkdownExtensions;
use markdown_editor::{
    BlockDropTarget, BlockEditorModel, BlockPosition, BlockSelection, BlockTurnTarget,
    EditorCommand,
};

fn model(source: &str) -> BlockEditorModel {
    BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap()
}

fn leaf_id(m: &BlockEditorModel, index: usize) -> markdown_editor::BlockId {
    m.document().leaves().nth(index).unwrap().id()
}

fn caret_in(m: &mut BlockEditorModel, leaf_ix: usize, offset: usize) {
    let id = leaf_id(m, leaf_ix);
    m.set_selection(BlockSelection::caret(BlockPosition::new(id, offset)))
        .unwrap();
}

#[test]
fn backspace_at_list_item_start_strips_marker_without_losing_text() {
    // Task list: Backspace at offset 0 of middle item unwraps only that item.
    let mut m = model("- [ ] first\n- [ ] second\n- [ ] third");
    caret_in(&mut m, 1, 0);
    m.delete(false).unwrap();
    assert_eq!(m.source(), "- [ ] first\n\nsecond\n\n- [ ] third");
    assert!(m.undo());
    assert_eq!(m.source(), "- [ ] first\n- [ ] second\n- [ ] third");

    // Bullet list: first Backspace unwraps to paragraph, second Backspace joins previous.
    let mut b = model("intro\n\n- item");
    caret_in(&mut b, 1, 0);
    b.delete(false).unwrap();
    assert_eq!(b.source(), "intro\n\nitem");
    b.delete(false).unwrap();
    assert_eq!(b.source(), "introitem");

    // Nested list item: first Backspace outdents one level, second unwraps to paragraph.
    let mut nested = model("- parent\n  - child");
    caret_in(&mut nested, 1, 0);
    nested.delete(false).unwrap();
    assert_eq!(nested.source(), "- parent\n- child");
    nested.delete(false).unwrap();
    assert_eq!(nested.source(), "- parent\n\nchild");
}

#[test]
fn shift_tab_unwraps_top_level_list_item() {
    let mut m = model("- [ ] alpha\n- [ ] beta");
    caret_in(&mut m, 1, 2);
    assert!(m.can_outdent());
    assert!(m.run(EditorCommand::Outdent).unwrap());
    assert_eq!(m.source(), "- [ ] alpha\n\nbeta");
    assert!(m.undo());
    assert_eq!(m.source(), "- [ ] alpha\n- [ ] beta");
}

#[test]
fn turn_into_handles_all_list_and_block_transitions_losslessly() {
    // Task -> Bullet keeps the item in the list instead of turning into plain text!
    let mut m = model("- [ ] alpha\n- [ ] beta");
    caret_in(&mut m, 0, 0);
    assert!(m.run(EditorCommand::TurnInto(BlockTurnTarget::BulletList)).unwrap());
    assert_eq!(m.source(), "- alpha\n- [ ] beta");

    // Bullet -> Task restores checkbox on only that item.
    assert!(m.run(EditorCommand::TurnInto(BlockTurnTarget::TaskList)).unwrap());
    assert_eq!(m.source(), "- [ ] alpha\n- [ ] beta");

    // Single task item -> Ordered list splits only that item out.
    assert!(m.run(EditorCommand::TurnInto(BlockTurnTarget::OrderedList)).unwrap());
    assert_eq!(m.source(), "1. alpha\n\n- [ ] beta");

    // Single ordered item -> Heading 2 unwraps out of the list cleanly.
    assert!(m.run(EditorCommand::TurnInto(BlockTurnTarget::Heading { level: 2 })).unwrap());
    assert_eq!(m.source(), "## alpha\n\n- [ ] beta");

    // Heading -> Paragraph -> Task merges back into the adjacent bullet/task list!
    assert!(m.run(EditorCommand::TurnInto(BlockTurnTarget::Paragraph)).unwrap());
    assert_eq!(m.source(), "alpha\n\n- [ ] beta");
    assert!(m.run(EditorCommand::TurnInto(BlockTurnTarget::TaskList)).unwrap());
    assert_eq!(m.source(), "- [ ] alpha\n- [ ] beta");

    // Single task item -> Paragraph unwraps cleanly.
    caret_in(&mut m, 1, 0);
    assert!(m.run(EditorCommand::TurnInto(BlockTurnTarget::Paragraph)).unwrap());
    assert_eq!(m.source(), "- [ ] alpha\n\nbeta");

    // Paragraph -> Blockquote -> CodeBlock -> Paragraph round-trip.
    assert!(m.run(EditorCommand::TurnInto(BlockTurnTarget::Blockquote)).unwrap());
    assert_eq!(m.source(), "- [ ] alpha\n\n> beta");
    assert!(m.run(EditorCommand::TurnInto(BlockTurnTarget::CodeBlock)).unwrap());
    assert_eq!(m.source(), "- [ ] alpha\n\n```\nbeta\n```");
    assert!(m.run(EditorCommand::TurnInto(BlockTurnTarget::Paragraph)).unwrap());
    assert_eq!(m.source(), "- [ ] alpha\n\nbeta");
}

#[test]
fn turn_into_supports_multi_block_selection() {
    let mut m = model("one\n\ntwo\n\nthree");
    let first = leaf_id(&m, 0);
    let last = leaf_id(&m, 2);
    m.set_selection(BlockSelection::Blocks {
        anchor: first,
        head: last,
    })
    .unwrap();
    assert!(m.run(EditorCommand::TurnInto(BlockTurnTarget::TaskList)).unwrap());
    assert_eq!(m.source(), "- [ ] one\n- [ ] two\n- [ ] three");
    assert!(m.undo());
    assert_eq!(m.source(), "one\n\ntwo\n\nthree");
}

#[test]
fn duplicate_and_delete_single_list_item_only_affect_that_item() {
    let mut m = model("- [ ] one\n- [ ] two");
    let first_leaf = leaf_id(&m, 0);
    let first_item = m.document().block(first_leaf).unwrap().parent().unwrap().id();
    assert!(m.duplicate_block(first_item).unwrap());
    assert_eq!(m.source(), "- [ ] one\n- [ ] one\n- [ ] two");

    // Delete only the duplicated item.
    let second_leaf = leaf_id(&m, 1);
    let second_item = m.document().block(second_leaf).unwrap().parent().unwrap().id();
    assert!(m.delete_block_target(second_item).unwrap());
    assert_eq!(m.source(), "- [ ] one\n- [ ] two");

    // Deleting the sole item of a list removes the empty list container cleanly.
    let mut single = model("before\n\n- [ ] solo\n\nafter");
    let solo_leaf = leaf_id(&single, 1);
    let solo_item = single.document().block(solo_leaf).unwrap().parent().unwrap().id();
    assert!(single.delete_block_target(solo_item).unwrap());
    assert_eq!(single.source(), "before\n\nafter");
}

#[test]
fn move_list_item_reorders_within_list_across_lists_and_to_top_level() {
    // Reorder inside the same list (one undo step).
    let mut m = model("- [ ] a\n- [ ] b\n- [ ] c");
    let leaf_c = leaf_id(&m, 2);
    let item_c = m.document().block(leaf_c).unwrap().parent().unwrap().id();
    let list = m.document().block(item_c).unwrap().parent().unwrap().id();
    assert!(
        m.move_list_item_to(item_c, BlockDropTarget::ListGap { list, index: 0 })
            .unwrap()
    );
    assert_eq!(m.source(), "- [ ] c\n- [ ] a\n- [ ] b");
    assert!(m.undo());
    assert_eq!(m.source(), "- [ ] a\n- [ ] b\n- [ ] c");

    // Drag a single item out of a list to a top-level gap after a paragraph.
    let mut split = model("- [ ] one\n- [ ] two\n\npara");
    let leaf_one = leaf_id(&split, 0);
    let item_one = split.document().block(leaf_one).unwrap().parent().unwrap().id();
    assert!(split.move_list_item_to(item_one, BlockDropTarget::TopGap(2)).unwrap());
    assert_eq!(split.source(), "- [ ] two\n\npara\n\n- [ ] one");

    // Drag a task item into an ordered list strips the checkbox cleanly.
    let mut cross = model("- [ ] task\n\n1. first\n2. second");
    let task_leaf = leaf_id(&cross, 0);
    let task_item = cross.document().block(task_leaf).unwrap().parent().unwrap().id();
    let ord_leaf = leaf_id(&cross, 1);
    let ord_item = cross.document().block(ord_leaf).unwrap().parent().unwrap().id();
    let ord_list = cross.document().block(ord_item).unwrap().parent().unwrap().id();
    assert!(
        cross
            .move_list_item_to(
                task_item,
                BlockDropTarget::ListGap {
                    list: ord_list,
                    index: 1,
                }
            )
            .unwrap()
    );
    assert_eq!(cross.source(), "1. first\n2. task\n3. second");

    // Refuse dropping a parent list item into its own nested sublist.
    let mut nested = model("- parent\n  - child");
    let parent_leaf = leaf_id(&nested, 0);
    let parent_item = nested.document().block(parent_leaf).unwrap().parent().unwrap().id();
    let child_leaf = leaf_id(&nested, 1);
    let child_item = nested.document().block(child_leaf).unwrap().parent().unwrap().id();
    let child_list = nested.document().block(child_item).unwrap().parent().unwrap().id();
    assert!(
        !nested
            .move_list_item_to(
                parent_item,
                BlockDropTarget::ListGap {
                    list: child_list,
                    index: 0,
                }
            )
            .unwrap()
    );
    assert_eq!(nested.source(), "- parent\n  - child");
}

#[test]
fn cross_parent_block_selection_preserves_unselected_list_items() {
    // Selecting a top-level paragraph plus only the first 2 items of a 4-item list
    // stays a BlockSelection::Blocks and leaves items 3-4 untouched on delete / turn_into.
    let mut m = model("intro\n\n- [ ] one\n- [ ] two\n- [ ] three\n- [ ] four");
    let intro = leaf_id(&m, 0);
    let item_two_leaf = leaf_id(&m, 2);
    let item_two = m
        .document()
        .block(item_two_leaf)
        .unwrap()
        .parent()
        .unwrap()
        .id();
    m.set_selection(BlockSelection::Blocks {
        anchor: intro,
        head: item_two,
    })
    .unwrap();
    let targets = m.selected_block_targets().unwrap();
    assert_eq!(targets.len(), 3, "intro + item one + item two");

    // Delete only the selected 3 targets; items 3 and 4 survive intact.
    assert!(m.run(EditorCommand::DeleteSelection).unwrap());
    assert_eq!(m.source(), "- [ ] three\n- [ ] four");
    assert!(m.undo());
    assert_eq!(
        m.source(),
        "intro\n\n- [ ] one\n- [ ] two\n- [ ] three\n- [ ] four"
    );

    // Re-select the same cross-parent range and convert to unordered list.
    let intro = leaf_id(&m, 0);
    let item_two_leaf = leaf_id(&m, 2);
    let item_two = m
        .document()
        .block(item_two_leaf)
        .unwrap()
        .parent()
        .unwrap()
        .id();
    m.set_selection(BlockSelection::Blocks {
        anchor: intro,
        head: item_two,
    })
    .unwrap();
    assert!(m.run(EditorCommand::TurnInto(BlockTurnTarget::BulletList)).unwrap());
    assert_eq!(m.source(), "- intro\n- one\n- two\n- [ ] three\n- [ ] four");

    // Selecting a parent list item + first nested sub-item and deleting preserves the second sub-item.
    let mut nested = model("- parent\n  - sub1\n  - sub2\n- after");
    let parent_item = nested
        .document()
        .block(leaf_id(&nested, 0))
        .unwrap()
        .parent()
        .unwrap()
        .id();
    let sub1_item = nested
        .document()
        .block(leaf_id(&nested, 1))
        .unwrap()
        .parent()
        .unwrap()
        .id();
    nested
        .set_selection(BlockSelection::Blocks {
            anchor: parent_item,
            head: sub1_item,
        })
        .unwrap();
    assert!(nested.run(EditorCommand::DeleteSelection).unwrap());
    assert_eq!(nested.source(), "- sub2\n- after");
}

fn first_table_id(m: &BlockEditorModel) -> markdown_editor::BlockId {
    let cell = leaf_id(m, 0);
    let row = m.document().block(cell).unwrap().parent().unwrap();
    row.parent().unwrap().id()
}

#[test]
fn table_insert_at_and_undo() {
    let mut m = model("| A | B |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |");
    let table = first_table_id(&m);

    // Insert between body rows (slot 2 -> between row 1 and row 2).
    assert!(m.insert_table_row_at(table, 2).unwrap());
    assert_eq!(
        m.source(),
        "| A | B |\n| --- | --- |\n| 1 | 2 |\n|  |  |\n| 3 | 4 |"
    );
    assert!(m.undo());
    assert_eq!(
        m.source(),
        "| A | B |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |"
    );

    // Insert column between A and B (slot 1).
    assert!(m.insert_table_column_at(table, 1).unwrap());
    assert_eq!(
        m.source(),
        "| A |  | B |\n| --- | --- | --- |\n| 1 |  | 2 |\n| 3 |  | 4 |"
    );
    assert!(m.undo());
    assert_eq!(
        m.source(),
        "| A | B |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |"
    );
}

#[test]
fn table_reorder_rows_and_columns_preserves_alignments() {
    let mut m = model("| L | C | R |\n| :--- | :---: | ---: |\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |");
    let table = first_table_id(&m);

    // No-op drops adjacent to source index do not mutate.
    assert!(!m.move_table_row(table, 1, 1).unwrap());
    assert!(!m.move_table_row(table, 1, 2).unwrap());

    // Move row 1 ("1 | 2 | 3") to the bottom (slot 3).
    assert!(m.move_table_row(table, 1, 3).unwrap());
    assert_eq!(
        m.source(),
        "| L | C | R |\n| :--- | :---: | ---: |\n| 4 | 5 | 6 |\n| 1 | 2 | 3 |"
    );
    assert!(m.undo());

    // Move rightmost column (col 2, right-aligned) before col 0 (slot 0).
    assert!(m.move_table_column(table, 2, 0).unwrap());
    assert_eq!(
        m.source(),
        "| R | L | C |\n| ---: | :--- | :---: |\n| 3 | 1 | 2 |\n| 6 | 4 | 5 |"
    );
    assert!(m.undo());
    assert_eq!(
        m.source(),
        "| L | C | R |\n| :--- | :---: | ---: |\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |"
    );
}

#[test]
fn table_direct_align_and_delete_preserve_unrelated_selection() {
    let mut m = model("intro\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |");
    let table_cell = leaf_id(&m, 1);
    let table = m
        .document()
        .block(table_cell)
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .id();
    // Place caret outside the table; table pill actions must not select cells.
    caret_in(&mut m, 0, 2);
    let original_sel = m.selection().clone();

    assert!(m
        .set_table_column_align(table, 1, markdown_editor::ColumnAlign::Center)
        .unwrap());
    assert_eq!(m.selection(), &original_sel);
    assert_eq!(
        m.source(),
        "intro\n\n| A | B |\n| --- | :---: |\n| 1 | 2 |\n| 3 | 4 |"
    );

    // Header row 0 cannot be deleted; body row 1 deletes cleanly without touching caret.
    assert!(!m.remove_table_row(table, 0).unwrap());
    assert!(m.remove_table_row(table, 1).unwrap());
    assert_eq!(m.selection(), &original_sel);
    assert_eq!(
        m.source(),
        "intro\n\n| A | B |\n| --- | :---: |\n| 3 | 4 |"
    );

    // Delete column 0 directly, then undo step by step.
    assert!(m.remove_table_column(table, 0).unwrap());
    assert_eq!(m.selection(), &original_sel);
    assert_eq!(m.source(), "intro\n\n| B |\n| :---: |\n| 4 |");
    assert!(m.undo());
    assert_eq!(
        m.source(),
        "intro\n\n| A | B |\n| --- | :---: |\n| 3 | 4 |"
    );
}

#[test]
fn long_markdown_with_multibyte_lt_prefix_parses_without_panic() {
    // >16 KiB triggers `split_markdown_chunks` -> `starts_persistent_html`; a line
    // starting with `<` followed by multi-byte UTF-8 around byte index 9 must not panic.
    let mut src = String::from("<ab完成，数学归纳法>\n\n");
    for i in 0..400 {
        src.push_str(&format!("Paragraph {i}: padding text for chunked markdown parsing.\n\n"));
    }
    assert!(src.len() > 16 * 1024);
    let m = model(&src);
    assert!(m.document().leaves().count() > 10);
}
