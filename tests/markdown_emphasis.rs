//! Round-trip tests for emphasis marks adjacent to Unicode/CJK punctuation.
use gpui_kit::base::text::MarkdownExtensions;
use markdown_editor::{BlockEditorModel, EditOrigin, EditorCommand, MarkKind};

fn model(source: &str) -> BlockEditorModel {
    BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap()
}

#[test]
fn cjk_punctuation_emphasis_falls_back_to_html_and_round_trips() {
    // Trailing CJK punctuation directly before a CJK character cannot close
    // `**` in CommonMark, so the serializer falls back to `<strong>`.
    let mut m = model("");
    m.run(EditorCommand::ToggleMark(MarkKind::Bold)).unwrap();
    m.insert_text("定理：", EditOrigin::Typing).unwrap();
    m.run(EditorCommand::ToggleMark(MarkKind::Bold)).unwrap();
    m.insert_text("在无向图中", EditOrigin::Typing).unwrap();
    assert_eq!(m.source(), "<strong>定理：</strong>在无向图中");

    let reloaded = model(&m.source());
    assert_eq!(reloaded.source(), "<strong>定理：</strong>在无向图中");
    assert_eq!(
        reloaded.document().leaves().next().unwrap().text(),
        Some("定理：在无向图中")
    );

    // Leading CJK punctuation directly after a CJK character cannot open `**`.
    let mut leading = model("");
    leading.insert_text("在", EditOrigin::Typing).unwrap();
    leading.run(EditorCommand::ToggleMark(MarkKind::Bold)).unwrap();
    leading.insert_text("（定理）", EditOrigin::Typing).unwrap();
    assert_eq!(leading.source(), "在<strong>（定理）</strong>");
    assert_eq!(model(&leading.source()).source(), "在<strong>（定理）</strong>");

    // Italic and strikethrough follow the same CommonMark flanking rules.
    let mut italic = model("");
    italic.run(EditorCommand::ToggleMark(MarkKind::Italic)).unwrap();
    italic.insert_text("定理：", EditOrigin::Typing).unwrap();
    italic.run(EditorCommand::ToggleMark(MarkKind::Italic)).unwrap();
    italic.insert_text("在", EditOrigin::Typing).unwrap();
    assert_eq!(italic.source(), "<em>定理：</em>在");
    assert_eq!(model(&italic.source()).source(), "<em>定理：</em>在");

    let mut strike = model("");
    strike
        .run(EditorCommand::ToggleMark(MarkKind::Strikethrough))
        .unwrap();
    strike.insert_text("定理：", EditOrigin::Typing).unwrap();
    strike
        .run(EditorCommand::ToggleMark(MarkKind::Strikethrough))
        .unwrap();
    strike.insert_text("在", EditOrigin::Typing).unwrap();
    assert_eq!(strike.source(), "<s>定理：</s>在");
    assert_eq!(model(&strike.source()).source(), "<s>定理：</s>在");

    // Followed by whitespace or punctuation stays standard Markdown.
    assert_eq!(model("**定理：** 在无向图中").source(), "**定理：** 在无向图中");
    assert_eq!(model("**定理：**。").source(), "**定理：**。");
}
