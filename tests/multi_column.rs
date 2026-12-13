//! Tests for multi-column block model, Pandoc fenced-div import/serialization,
//! and structural normalization invariants.
use gpui_kit::base::text::MarkdownExtensions;
use markdown_editor::{BlockEditorModel, BlockKind};

fn model(source: &str) -> BlockEditorModel {
    BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap()
}

#[test]
fn pandoc_columns_round_trip_with_mixed_blocks_and_widths() {
    let source = "\
:::: {.columns}

::: {.column width=\"40%\"}

左栏标题段落

- 列表项 1
- 列表项 2

:::

::: {.column width=\"60%\"}

```bookmark
url: https://example.com
title: 示例书签
```

![示意图](demo.png \"图 1：栏内带标题图片\")

:::

::::";

    let m = model(source);
    let doc = m.document();
    let root_children: Vec<_> = doc.root().children().collect();
    assert_eq!(root_children.len(), 1);
    assert_eq!(root_children[0].kind(), BlockKind::Columns);

    let cols: Vec<_> = root_children[0].children().collect();
    assert_eq!(cols.len(), 2);
    assert_eq!(cols[0].kind(), BlockKind::Column);
    assert_eq!(cols[1].kind(), BlockKind::Column);

    let serialized = m.source();
    assert_eq!(serialized, source, "canonical Pandoc columns should round-trip verbatim");
}

#[test]
fn three_columns_without_explicit_widths_normalize_to_100_percent() {
    let source = "\
:::: {.columns}
::: {.column}
A
:::
::: {.column}
B
:::
::: {.column}
C
:::
::::";

    let m = model(source);
    let out = m.source();
    assert!(out.contains("width=\"33.4%\""), "got:\n{out}");
    assert!(out.contains("width=\"33.3%\""), "got:\n{out}");

    // Re-importing the serialized form must be a fixpoint.
    let m2 = model(&out);
    assert_eq!(m2.source(), out);
}

#[test]
fn columns_inside_fenced_code_block_are_ignored() {
    let source = "\
```markdown
:::: {.columns}
::: {.column width=\"50%\"}
Literal code
:::
::: {.column width=\"50%\"}
Not parsed
:::
::::
```";

    let m = model(source);
    let root_children: Vec<_> = m.document().root().children().collect();
    assert_eq!(root_children.len(), 1);
    assert_eq!(root_children[0].kind(), BlockKind::CodeBlock);
    assert_eq!(m.source(), source);
}

#[test]
fn overflow_columns_beyond_four_merge_into_fourth_column() {
    let source = "\
:::: {.columns}
::: {.column}
C1
:::
::: {.column}
C2
:::
::: {.column}
C3
:::
::: {.column}
C4
:::
::: {.column}
C5
:::
::::";

    let m = model(source);
    let root_children: Vec<_> = m.document().root().children().collect();
    assert_eq!(root_children.len(), 1);
    assert_eq!(root_children[0].kind(), BlockKind::Columns);
    let cols: Vec<_> = root_children[0].children().collect();
    assert_eq!(cols.len(), 4, "must cap at 4 columns");
    let out = m.source();
    assert!(out.contains("C4") && out.contains("C5"), "C5 content must be preserved: {out}");
}

#[test]
fn single_column_container_unwraps_to_regular_blocks() {
    let source = "\
:::: {.columns}
::: {.column width=\"100%\"}
Only one column
:::
::::";

    let m = model(source);
    let root_children: Vec<_> = m.document().root().children().collect();
    assert_eq!(root_children.len(), 1);
    assert_eq!(root_children[0].kind(), BlockKind::Paragraph);
    assert_eq!(m.source(), "Only one column");
}

#[test]
fn insert_resize_equalize_and_unwrap_columns_with_undo_redo() {
    let mut m = model("");
    assert!(m.insert_columns(2).unwrap());
    let cols_id = m.document().root().children().next().unwrap().id();
    let cols: Vec<_> = m.document().block(cols_id).unwrap().children().map(|b| b.id()).collect();
    assert_eq!(cols.len(), 2);
    assert!(m.source().contains("width=\"50%\""));

    // Resize columns to 35% / 65%.
    assert!(m.set_column_widths(cols_id, &[(cols[0], 350), (cols[1], 650)]).unwrap());
    let resized = m.source();
    assert!(resized.contains("width=\"35%\""), "got:\n{resized}");
    assert!(resized.contains("width=\"65%\""), "got:\n{resized}");

    // Equalize restores 50% / 50%.
    assert!(m.equalize_columns(cols_id).unwrap());
    assert!(m.source().contains("width=\"50%\""));

    // Undo equalize -> back to 35/65.
    assert!(m.undo());
    assert!(m.source().contains("width=\"35%\""));

    // Unwrap dissolves columns into regular paragraphs.
    assert!(m.unwrap_columns(cols_id).unwrap());
    assert!(m.document().root().children().all(|b| b.kind() == BlockKind::Paragraph));

    // Undo unwrap -> restores Columns.
    assert!(m.undo());
    assert_eq!(m.document().root().children().next().unwrap().kind(), BlockKind::Columns);
}

#[test]
fn move_block_out_of_two_column_row_unwraps_and_undo_restores() {
    let source = "\
:::: {.columns}

::: {.column width=\"50%\"}

Left

:::

::: {.column width=\"50%\"}

Right

:::

::::";
    let mut m = model(source);
    let cols_id = m.document().root().children().next().unwrap().id();
    let left_col = m.document().block(cols_id).unwrap().children().next().unwrap().id();
    let left_para = m.document().block(left_col).unwrap().children().next().unwrap().id();

    assert!(m.move_block_out_of_column(left_para).unwrap());
    let out = m.source();
    assert!(!out.contains(":::"), "should unwrap remaining single column:\n{out}");
    assert!(out.contains("Right") && out.contains("Left"), "got:\n{out}");

    assert!(m.undo());
    assert_eq!(m.source(), source);
}

#[test]
fn backspace_on_sole_empty_column_removes_column_and_unwraps() {
    let source = "\
:::: {.columns}

::: {.column width=\"50%\"}

Keep me

:::

::: {.column width=\"50%\"}

:::

::::";
    let mut m = model(source);
    let leaves: Vec<_> = m.document().leaves().map(|b| b.id()).collect();
    assert_eq!(leaves.len(), 2);
    // Place caret in the empty right column and press Backspace.
    m.set_selection(markdown_editor::BlockSelection::caret(
        markdown_editor::BlockPosition::new(leaves[1], 0),
    ))
    .unwrap();
    m.delete(false).unwrap();
    assert_eq!(m.source(), "Keep me");

    // Undo restores the 2-column layout.
    assert!(m.undo());
    assert_eq!(m.document().root().children().next().unwrap().kind(), BlockKind::Columns);
}

#[test]
fn backspace_at_start_of_non_empty_second_column_does_not_merge_into_first_column() {
    let source = "\
:::: {.columns}

::: {.column width=\"50%\"}

Left text

:::

::: {.column width=\"50%\"}

Right text

:::

::::";
    let mut m = model(source);
    let leaves: Vec<_> = m.document().leaves().map(|b| b.id()).collect();
    assert_eq!(leaves.len(), 2);
    m.set_selection(markdown_editor::BlockSelection::caret(
        markdown_editor::BlockPosition::new(leaves[1], 0),
    ))
    .unwrap();
    m.delete(false).unwrap();
    assert_eq!(m.source(), source, "Backspace at start of non-empty column must not merge across columns");
}
