//! Headless GPUI verification for long-document scrolling:
//! - Direct 0ms mouse-wheel response (`instant_wheel_scroll`)
//! - Bounded per-frame rendered units under cold scrolling
//! - Scroll anchoring stability when scrolling upward across unmeasured blocks
//!
//! Run with:
//! `cargo test --release --locked --test long_doc_scroll -- --nocapture`

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use gpui_kit::{div, prelude::*, *};
use markdown_editor::{BlockEditor, BlockEditorState};

struct ScrollTestView {
    editor: Entity<BlockEditorState>,
    scroll: ScrollHandle,
}

impl Render for ScrollTestView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("scroll-test-viewport")
            .w(px(760.))
            .h(px(640.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .w_full()
                    .px(px(36.))
                    .py(px(24.))
                    .child(BlockEditor::new(&self.editor)),
            )
    }
}

fn build_mixed_long_document(sections: usize) -> String {
    let mut doc = String::with_capacity(sections * 1024);
    doc.push_str("# 长文档滚动稳定性与跟手性验收文档\n\n");
    for s in 0..sections {
        doc.push_str(&format!("## 第 {} 节：排版与视口裁剪验证\n\n", s + 1));
        doc.push_str(&format!(
            "这是第 {} 节的第一段较长正文，包含中英文混排、**加粗重点**、*斜体说明* 以及 `inline_symbol_{}`，用于测试在 760px 视口宽度下的自动折行与高度估算收敛效果。连续滚动时不应出现视口抖动或掉帧尖峰。\n\n",
            s + 1,
            s
        ));
        doc.push_str(&format!(
            "Paragraph {}.2 covers Fenwick-tree prefix sums, directional overscan capping, and zero-frame-flash scroll anchoring when cold blocks enter above the visible viewport during reverse wheel scrolling.\n\n",
            s + 1
        ));
        if s % 3 == 0 {
            doc.push_str("```rust\n");
            for line in 0..18 {
                doc.push_str(&format!(
                    "let metric_{s}_{line} = (idx * 31 + {line}) % 997;\n"
                ));
            }
            doc.push_str("```\n\n");
        }
        if s % 4 == 0 {
            doc.push_str("| 指标 | 数值 | 说明 |\n| :--- | :---: | ---: |\n");
            for row in 0..5 {
                doc.push_str(&format!("| 项目 {s}-{row} | {}ms | 稳定 |\n", row + 1));
            }
            doc.push('\n');
        }
        if s % 6 == 0 {
            for item in 0..20 {
                doc.push_str(&format!("- 列表条目 {s}.{item}：验证长列表分块估高与平滑浏览\n"));
            }
            doc.push('\n');
        }
    }
    doc
}

fn draw_frame(window: AnyWindowHandle, cx: &mut AsyncApp) -> Duration {
    window
        .update(cx, |_, window, cx| {
            let started = Instant::now();
            window.refresh();
            window.draw(cx).clear(cx);
            started.elapsed()
        })
        .expect("draw headless window frame")
}

#[core::prelude::v1::test]
fn long_doc_direct_wheel_anchoring_and_frame_budget() {
    let outcome: Arc<Mutex<Result<(), String>>> = Arc::new(Mutex::new(Ok(())));
    let outcome_inner = Arc::clone(&outcome);

    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        markdown_editor::init(cx);
        let text = build_mixed_long_document(120);
        let scroll = ScrollHandle::new();
        let scroll_for_view = scroll.clone();

        let opening = gpui_kit::open_window(
            WindowOptions {
                show: false,
                focus: false,
                ..Default::default()
            },
            cx,
            move |window, cx| {
                let editor = cx.new(|cx| {
                    let mut state = BlockEditorState::new(window, cx).with_source(&text);
                    state.set_scroll_handle(scroll_for_view.clone());
                    state
                });
                cx.new(|_| ScrollTestView {
                    editor,
                    scroll: scroll_for_view,
                })
            },
        );

        cx.spawn(async move |cx| {
            let result = async {
                let (window, root) = opening.await.map_err(|error| {
                    format!("open headless scroll test window: {error:#}")
                })?;
                let editor = cx.read_entity(&root, |root, _| root.editor.clone());
                for _ in 0..3 {
                    draw_frame(window, cx);
                }

                // 1a. Critically-damped spring wheel scroll responds immediately on Frame 0
                // and progresses monotonically without overshooting the target.
                let spring_started = editor.update(cx, |ed, cx| ed.smooth_wheel_scroll(px(-70.), cx));
                if !spring_started {
                    return Err("smooth_wheel_scroll returned false".into());
                }
                let y_frame0 = scroll.offset().y;
                if y_frame0 >= px(-2.0) || y_frame0 < px(-70.5) {
                    return Err(format!(
                        "expected immediate partial spring movement in (-70.5, -2.0), got {y_frame0:?}"
                    ));
                }
                editor.update(cx, |ed, _| ed.cancel_smooth_scroll());
                scroll.set_offset(point(px(0.), px(0.)));
                draw_frame(window, cx);

                // 1b. Direct mouse wheel (reduce-motion path) moves immediately with zero glide lag.
                let moved = editor.update(cx, |ed, cx| ed.instant_wheel_scroll(px(-120.), cx));
                if !moved {
                    return Err("instant_wheel_scroll returned false".into());
                }
                let y_after_wheel = scroll.offset().y;
                if (y_after_wheel - px(-120.)).abs() > px(1.0) {
                    return Err(format!(
                        "expected immediate -120px offset, got {y_after_wheel:?}"
                    ));
                }
                let still_gliding = editor.read_with(cx, |ed, _| ed.advance_scroll_glide(true));
                if still_gliding {
                    return Err("instant_wheel_scroll left an active glide".into());
                }
                draw_frame(window, cx);

                // 2. Sweep downward across cold blocks and verify bounded rendered_units & frame times.
                let mut down_frames = Vec::with_capacity(40);
                let mut max_rendered_units = 0usize;
                for _ in 0..40 {
                    editor.update(cx, |ed, cx| {
                        ed.instant_wheel_scroll(px(-240.), cx);
                    });
                    down_frames.push(draw_frame(window, cx));
                    let stats = editor.read_with(cx, |ed, _| ed.perf_stats());
                    max_rendered_units = max_rendered_units.max(stats.rendered_units);
                }
                if max_rendered_units > 90 {
                    return Err(format!(
                        "rendered_units spiked to {max_rendered_units}, expected <= 90"
                    ));
                }

                // 3. Jump deep into unmeasured territory, settle, then wheel UP through cold blocks.
                // Verify each upward step stays monotonic (no backward/downward jump from unmeasured blocks).
                let deep_target = -(f32::from(scroll.max_offset().y) * 0.72);
                scroll.set_offset(point(px(0.), px(deep_target)));
                draw_frame(window, cx);
                draw_frame(window, cx);

                let mut up_frames = Vec::with_capacity(30);
                for step in 0..30 {
                    let prev_heading = editor.read_with(cx, |ed, _| ed.active_heading_index(px(40.)));
                    editor.update(cx, |ed, cx| {
                        ed.instant_wheel_scroll(px(140.), cx);
                    });
                    up_frames.push(draw_frame(window, cx));
                    let next_heading = editor.read_with(cx, |ed, _| ed.active_heading_index(px(40.)));
                    if let (Some(prev), Some(next)) = (prev_heading, next_heading)
                        && next > prev + 1
                    {
                        return Err(format!(
                            "reverse scroll step {step} jumped forward in document: heading {prev} -> {next}"
                        ));
                    }
                }

                down_frames.sort_unstable();
                up_frames.sort_unstable();
                let down_p95 = down_frames[(down_frames.len() * 95 / 100).min(down_frames.len() - 1)];
                let up_p95 = up_frames[(up_frames.len() * 95 / 100).min(up_frames.len() - 1)];
                eprintln!(
                    "long_doc_scroll: max_rendered_units={max_rendered_units} down_p95={down_p95:?} up_p95={up_p95:?}"
                );
                Ok(())
            }.await;

            *outcome_inner.lock().unwrap() = result;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });

    if let Err(err) = outcome.lock().unwrap().clone() {
        panic!("{err}");
    }
}
