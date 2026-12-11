//! Folio Markdown layout benchmark.
//!
//! Run with `cargo run --release --locked --example markdown_layout_bench`.

use std::time::Instant;

use gpui_kit::{div, prelude::*, *};
use markdown_editor::{BlockEditor, BlockEditorState};

struct BenchView(Entity<BlockEditorState>);

impl Render for BenchView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(BlockEditor::new(&self.0))
    }
}

fn source() -> String {
    (0..2000)
        .map(|ix| format!("- item {ix} with enough text to wrap in a narrow editor\n"))
        .collect()
}

fn draw_frame(window: AnyWindowHandle, cx: &mut AsyncApp) -> std::time::Duration {
    window
        .update(cx, |_, window, cx| {
            let started = Instant::now();
            window.refresh();
            window.draw(cx).clear(cx);
            started.elapsed()
        })
        .expect("draw benchmark frame")
}

fn print_sample(
    label: &str,
    before: markdown_editor::BlockEditorPerfStats,
    after: markdown_editor::BlockEditorPerfStats,
    frames: &[std::time::Duration],
) {
    let mut sorted = frames.to_vec();
    sorted.sort_unstable();
    let p95 = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
    let p99 = sorted[(sorted.len() * 99 / 100).min(sorted.len() - 1)];
    println!(
        "{label}: changed_blocks=1 structure_changed={} projection_nodes={} rendered_units={} layout_leaves={} frame_p95={p95:?} frame_p99={p99:?}",
        before.structure_revision != after.structure_revision,
        after.projected_nodes.saturating_sub(before.projected_nodes),
        after.rendered_units,
        after.layout_leaves,
    );
}

fn main() {
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        markdown_editor::init(cx);
        let text = source();
        let (window, root) = gpui_kit::open_window(
            WindowOptions {
                show: false,
                focus: false,
                ..Default::default()
            },
            cx,
            move |window, cx| {
                let editor = cx.new(|cx| BlockEditorState::new(window, cx).with_source(&text));
                cx.new(|_| BenchView(editor))
            },
        )
        .expect("open benchmark window");

        cx.spawn(async move |cx| {
            let editor = cx.read_entity(&root, |root, _| root.0.clone());
            for _ in 0..3 {
                draw_frame(window, cx);
            }

            let baseline = editor.read_with(cx, |editor, _| editor.perf_stats());

            let mut frames = Vec::with_capacity(8);
            for _ in 0..8 {
                editor.update(cx, |editor, cx| {
                    editor.replace_search_occurrence(
                        "item 1000",
                        "item 1000 changed",
                        0,
                        true,
                        false,
                        cx,
                    );
                });
                frames.push(draw_frame(window, cx));
            }
            let after_text = editor.read_with(cx, |editor, _| editor.perf_stats());
            print_sample("local text edit", baseline, after_text, &frames);

            let mut frames = Vec::with_capacity(8);
            let before_insert = editor.read_with(cx, |editor, _| editor.perf_stats());
            for _ in 0..8 {
                editor.update(cx, |editor, cx| {
                    editor.replace_search_occurrence(
                        "item 1000",
                        "item 1000\n- inserted",
                        0,
                        true,
                        false,
                        cx,
                    );
                });
                frames.push(draw_frame(window, cx));
            }
            let after_insert = editor.read_with(cx, |editor, _| editor.perf_stats());
            print_sample("local structural insert", before_insert, after_insert, &frames);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
