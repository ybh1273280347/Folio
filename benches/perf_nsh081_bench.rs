//! Comprehensive performance benchmark for nsh v0.8.1-inspired optimizations:
//! 1. Long Markdown parsing (0.25 MB and 0.95 MB mixed Markdown).
//! 2. Long Markdown typing, structural Enter/Backspace, and frame draw (~10k blocks).
//! 3. Mouse wheel smooth scroll latency (Frame-1 displacement + 40-frame glide timing).
//!
//! Run with `cargo run --release --locked --example perf_nsh081_bench`.

use std::time::{Duration, Instant};

use gpui_kit::{
    base::text::MarkdownExtensions,
    div, point, prelude::*, px, AnyWindowHandle, AsyncApp, Entity, EntityInputHandler,
    ScrollHandle, Window, WindowOptions,
};
use markdown_editor::{BlockEditor, BlockEditorModel, BlockEditorState};

struct ScrollBenchView {
    editor: Entity<BlockEditorState>,
    scroll: ScrollHandle,
}

impl Render for ScrollBenchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.editor.read(cx).advance_scroll_glide(!cx.reduce_motion()) {
            window.request_animation_frame();
        }
        div()
            .size_full()
            .child(
                div()
                    .id("bench-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(BlockEditor::new(&self.editor)),
            )
    }
}

fn generate_mixed_markdown(sections: usize) -> String {
    let mut out = String::with_capacity(sections * 560);
    for i in 0..sections {
        out.push_str(&format!("## Section {i}: Performance & Layout Study\n\n"));
        out.push_str(&format!(
            "Paragraph {i} contains **bold text**, *italic emphasis*, `inline_code()`, and a [link](https://example.com/{i}) with enough prose to wrap across lines in a typical desktop editor column.\n\n"
        ));
        out.push_str(&format!(
            "- Bullet item {i}.1 discussing incremental layout\n- Bullet item {i}.2 discussing viewport culling\n- Bullet item {i}.3 discussing smooth wheel motion\n\n"
        ));
        if i % 4 == 0 {
            out.push_str(&format!(
                "> Quoted note for section {i} verifying container normalization and nested text leaves.\n\n"
            ));
        }
        if i % 6 == 0 {
            out.push_str(&format!(
                "```rust\nfn section_{i}(x: usize) -> usize {{\n    x.wrapping_mul(31) + {i}\n}}\n```\n\n"
            ));
        }
        if i % 10 == 0 {
            out.push_str("| Metric | Baseline | Target |\n| --- | ---: | ---: |\n| Parse | 400ms | 80ms |\n| Key | 3ms | 0.5ms |\n\n");
        }
    }
    out
}

fn percentile(samples: &[Duration], p: usize) -> Duration {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let idx = (sorted.len() * p / 100).min(sorted.len().saturating_sub(1));
    sorted[idx]
}

fn draw_frame(window: AnyWindowHandle, cx: &mut AsyncApp) -> Duration {
    window
        .update(cx, |_, window, cx| {
            let started = Instant::now();
            window.refresh();
            window.draw(cx).clear(cx);
            started.elapsed()
        })
        .expect("draw benchmark frame")
}

fn bench_parse() {
    println!("=== 1. Long Markdown Parsing ===");
    for (label, sections) in [("medium (~0.25 MB)", 500usize), ("large (~0.95 MB)", 2000usize)] {
        let md = generate_mixed_markdown(sections);
        let mb = md.len() as f64 / (1024.0 * 1024.0);
        // Warmup once for medium; measure 3 runs.
        let mut times = Vec::with_capacity(3);
        let mut top_blocks = 0usize;
        for _ in 0..3 {
            let start = Instant::now();
            let model = BlockEditorModel::from_markdown(&md, MarkdownExtensions::default())
                .expect("parse markdown");
            times.push(start.elapsed());
            top_blocks = model.document().root().children().count();
        }
        println!(
            "parse {label}: bytes={} ({mb:.2} MB) top_blocks={top_blocks} p50={:?} min={:?}",
            md.len(),
            percentile(&times, 50),
            times.iter().min().copied().unwrap_or_default(),
        );
    }
}

fn main() {
    bench_parse();

    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        markdown_editor::init(cx);

        // ~10,000 top-level blocks (2000 sections x ~4.6 top-level blocks/section).
        let text = generate_mixed_markdown(2000);
        let opening = gpui_kit::open_window(
            WindowOptions {
                show: false,
                focus: true,
                window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds::new(
                    point(px(0.), px(0.)),
                    gpui_kit::size(px(1100.), px(800.)),
                ))),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                let scroll = ScrollHandle::new();
                let editor = cx.new(|cx| {
                    let mut state = BlockEditorState::new(window, cx).with_source(&text);
                    state.set_scroll_handle(scroll.clone());
                    state
                });
                cx.new(|_| ScrollBenchView { editor, scroll })
            },
        );

        cx.spawn(async move |cx| {
            let (window, root) = opening.await.expect("open benchmark window");
            let (editor, scroll) = cx.read_entity(&root, |root, _| {
                (root.editor.clone(), root.scroll.clone())
            });

            // Warmup layout & initial culling.
            for _ in 0..4 {
                draw_frame(window, cx);
            }

            let top_blocks = editor.read_with(cx, |ed, _| {
                ed.model().document().root().children().count()
            });
            println!("\n=== 2. Long Markdown Editing (top_blocks={top_blocks}) ===");

            // 2A. Pure text typing (20 keystrokes at start of document).
            let mut type_edit = Vec::with_capacity(20);
            let mut type_frame = Vec::with_capacity(20);
            for _ in 0..20 {
                let t0 = Instant::now();
                window
                    .update(cx, |_, window, cx| {
                        editor.update(cx, |ed, cx| {
                            ed.replace_text_in_range(None, "a", window, cx);
                        });
                    })
                    .unwrap();
                type_edit.push(t0.elapsed());
                type_frame.push(draw_frame(window, cx));
            }
            println!(
                "typing (20 keys): edit p50={:?} p95={:?} | frame p50={:?} p95={:?}",
                percentile(&type_edit, 50),
                percentile(&type_edit, 95),
                percentile(&type_frame, 50),
                percentile(&type_frame, 95),
            );

            // 2B. Structural Enter (split paragraph) x 20.
            let mut enter_edit = Vec::with_capacity(20);
            let mut enter_frame = Vec::with_capacity(20);
            for _ in 0..20 {
                let t0 = Instant::now();
                editor.update(cx, |ed, cx| {
                    ed.replace_search_occurrence(
                        "Section 1:",
                        "Section 1:\n\nInserted paragraph",
                        0,
                        true,
                        false,
                        cx,
                    );
                });
                enter_edit.push(t0.elapsed());
                enter_frame.push(draw_frame(window, cx));
            }
            println!(
                "structural split/insert (20x): edit p50={:?} p95={:?} | frame p50={:?} p95={:?}",
                percentile(&enter_edit, 50),
                percentile(&enter_edit, 95),
                percentile(&enter_frame, 50),
                percentile(&enter_frame, 95),
            );

            // 2C. Pure Enter key (paragraph split via replace_text_in_range "\n") x 20.
            let mut pure_enter_edit = Vec::with_capacity(20);
            let mut pure_enter_frame = Vec::with_capacity(20);
            for _ in 0..20 {
                let t0 = Instant::now();
                window
                    .update(cx, |_, window, cx| {
                        editor.update(cx, |ed, cx| {
                            ed.replace_text_in_range(None, "\n", window, cx);
                        });
                    })
                    .unwrap();
                pure_enter_edit.push(t0.elapsed());
                pure_enter_frame.push(draw_frame(window, cx));
            }
            println!(
                "pure Enter split (20x): edit p50={:?} p95={:?} | frame p50={:?} p95={:?}",
                percentile(&pure_enter_edit, 50),
                percentile(&pure_enter_edit, 95),
                percentile(&pure_enter_frame, 50),
                percentile(&pure_enter_frame, 95),
            );

            // 3. Smooth Mouse Wheel Scroll latency & throughput.
            println!("\n=== 3. Smooth Mouse Wheel Scroll ===");
            let y_before = scroll.offset().y;
            editor.update(cx, |ed, cx| {
                ed.smooth_wheel_scroll(px(-120.), cx);
            });
            // Measure scroll offset right before Frame 1 layout vs after Frame 1 draw.
            let y_pre_frame1 = scroll.offset().y;
            let frame1_dur = draw_frame(window, cx);
            let y_post_frame1 = scroll.offset().y;
            println!(
                "wheel notch Frame 1: before={y_before:?} pre_frame1={y_pre_frame1:?} post_frame1={y_post_frame1:?} (frame1_dur={frame1_dur:?})"
            );

            // 40 frames of continuous wheel scrolling (new wheel notch every 3 frames).
            let mut wheel_frames = Vec::with_capacity(40);
            for i in 0..40 {
                if i % 3 == 0 {
                    editor.update(cx, |ed, cx| {
                        ed.smooth_wheel_scroll(px(-120.), cx);
                    });
                }
                std::thread::sleep(Duration::from_millis(8));
                wheel_frames.push(draw_frame(window, cx));
            }
            let y_after_40 = scroll.offset().y;
            println!(
                "wheel glide (40 frames): frame p50={:?} p95={:?} max={:?} final_y={y_after_40:?}",
                percentile(&wheel_frames, 50),
                percentile(&wheel_frames, 95),
                wheel_frames.iter().max().copied().unwrap_or_default(),
            );

            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
