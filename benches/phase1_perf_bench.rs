//! Phase 1 performance benchmark (Workspace / folio-ui / Markdown kernel).
//!
//! Run with:
//! `cargo run --release --locked --example phase1_perf_bench`

use std::time::{Duration, Instant};

use gpui_kit::{EntityInputHandler, div, prelude::*, px, *};
use markdown_editor::{BlockEditor, BlockEditorModel, BlockEditorState, SearchOptions};

struct EditorBenchView(Entity<BlockEditorState>);

impl Render for EditorBenchView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(BlockEditor::new(&self.0))
    }
}

struct TruncationBenchView {
    rows: Vec<SharedString>,
    virtualized: bool,
    scroll: ScrollHandle,
}

impl Render for TruncationBenchView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        const ROW_H: f32 = 28.0;
        let mut children: Vec<AnyElement> = Vec::new();
        if self.virtualized {
            let scroll_y = f32::from(-self.scroll.offset().y).max(0.0);
            let viewport_h = f32::from(self.scroll.bounds().size.height).max(480.0);
            let overscan = 8.0 * ROW_H;
            let top_y = (scroll_y - overscan).max(0.0);
            let bot_y = scroll_y + viewport_h + overscan;
            let start = (top_y / ROW_H).floor() as usize;
            let end = ((bot_y / ROW_H).ceil() as usize).min(self.rows.len());
            if start > 0 {
                children.push(div().h(px(start as f32 * ROW_H)).flex_shrink_0().into_any_element());
            }
            for (ix, title) in self.rows[start..end].iter().enumerate().map(|(o, t)| (start + o, t)) {
                let probe = folio_ui::TruncationProbe::new();
                children.push(
                    div()
                        .id(("trunc-vrow", ix))
                        .h(px(ROW_H))
                        .w_full()
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(title.clone())
                                .child(folio_ui::measure_text_truncation(title.clone(), probe)),
                        )
                        .into_any_element(),
                );
            }
            if end < self.rows.len() {
                children.push(
                    div()
                        .h(px((self.rows.len() - end) as f32 * ROW_H))
                        .flex_shrink_0()
                        .into_any_element(),
                );
            }
        } else {
            for (ix, title) in self.rows.iter().enumerate() {
                let probe = folio_ui::TruncationProbe::new();
                children.push(
                    div()
                        .id(("trunc-row", ix))
                        .h(px(ROW_H))
                        .w_full()
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(title.clone())
                                .child(folio_ui::measure_text_truncation(title.clone(), probe)),
                        )
                        .into_any_element(),
                );
            }
        }
        div().size_full().child(
            div()
                .id("truncation-bench-scroll")
                .w(px(220.))
                .h(px(480.))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .flex()
                .flex_col()
                .children(children),
        )
    }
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

fn bench_footnotes_headless() {
    let mut doc = String::with_capacity(500_000);
    for i in 0..5000 {
        if i < 50 {
            doc.push_str(&format!(
                "Paragraph {i} cites footnote [^{i}] with ordinary prose.\n\n"
            ));
        } else {
            doc.push_str(&format!(
                "Paragraph {i} contains ordinary technical prose for footnote scaling.\n\n"
            ));
        }
    }
    for i in 0..50 {
        doc.push_str(&format!("[^{i}]: Footnote definition number {i}.\n"));
    }
    let model = BlockEditorModel::from_markdown(&doc, Default::default()).unwrap();
    let ids: Vec<String> = (0..50).map(|i| i.to_string()).collect();
    // Simulate 60 frames rendering 50 footnotes each.
    let started = Instant::now();
    let mut checksum = 0usize;
    for _ in 0..60 {
        for id in &ids {
            checksum += model.footnote_number(id).unwrap_or(0);
        }
    }
    let elapsed = started.elapsed();
    assert_eq!(checksum, 60 * (50 * 51 / 2));
    println!(
        "[bench] footnote_number (5000 blocks x 50 footnotes x 60 frames): total={elapsed:?} per_frame={:?}",
        elapsed / 60
    );
}

fn bench_compile_root_uncached() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut candidates = Vec::with_capacity(200);
    for i in 0..200 {
        let rel = format!("chapters/ch_{i:03}.tex");
        let full = dir.path().join(&rel);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        let body = if i == 199 {
            "\\documentclass{article}\n\\begin{document}\nhello\n\\end{document}\n"
        } else {
            "% chapter file\n\\section{Test}\nSome prose without documentclass.\n"
        };
        std::fs::write(&full, body).unwrap();
        candidates.push(rel);
    }
    let started = Instant::now();
    let mut resolved = None;
    for _ in 0..60 {
        resolved = folio_latex_core::root::resolve_compile_root(
            dir.path(),
            None,
            None,
            &candidates,
        );
    }
    let elapsed = started.elapsed();
    assert_eq!(resolved.as_deref(), Some("chapters/ch_199.tex"));
    println!(
        "[bench] resolve_compile_root uncached (200 tex files x 60 frames): total={elapsed:?} per_frame={:?}",
        elapsed / 60
    );
}

fn main() {
    bench_footnotes_headless();
    bench_compile_root_uncached();

    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        markdown_editor::init(cx);

        // 1. Replace All (2,000 matches across 2,000 paragraphs) + Undo + Redo
        let replace_doc: String = (0..2000)
            .map(|i| format!("Paragraph {i} contains target_token and **bold** text.\n\n"))
            .collect();
        // 2. Multiline math rule on typing '(' in a 5,000-paragraph prose document
        let prose_doc: String = (0..5000)
            .map(|i| format!("Paragraph {i} has ordinary prose without display math delimiters.\n\n"))
            .collect();
        // 3. Truncation probe across 2,000 rows in a scrollable sidebar
        let rows: Vec<SharedString> = (0..2000)
            .map(|i| {
                SharedString::from(format!(
                    "chapter_{i:04}_very_long_academic_manuscript_section_title.md"
                ))
            })
            .collect();

        let open_replace = gpui_kit::open_window(
            WindowOptions {
                show: false,
                focus: false,
                ..Default::default()
            },
            cx,
            move |window, cx| {
                let editor =
                    cx.new(|cx| BlockEditorState::new(window, cx).with_source(&replace_doc));
                cx.new(|_| EditorBenchView(editor))
            },
        );
        let open_prose = gpui_kit::open_window(
            WindowOptions {
                show: false,
                focus: false,
                ..Default::default()
            },
            cx,
            move |window, cx| {
                let editor = cx.new(|cx| BlockEditorState::new(window, cx).with_source(&prose_doc));
                cx.new(|_| EditorBenchView(editor))
            },
        );
        let rows_virtual = rows.clone();
        let open_trunc = gpui_kit::open_window(
            WindowOptions {
                show: false,
                focus: false,
                ..Default::default()
            },
            cx,
            move |_, cx| {
                cx.new(|_| TruncationBenchView {
                    rows,
                    virtualized: false,
                    scroll: ScrollHandle::new(),
                })
            },
        );
        let open_trunc_v = gpui_kit::open_window(
            WindowOptions {
                show: false,
                focus: false,
                ..Default::default()
            },
            cx,
            move |_, cx| {
                cx.new(|_| TruncationBenchView {
                    rows: rows_virtual,
                    virtualized: true,
                    scroll: ScrollHandle::new(),
                })
            },
        );

        cx.spawn(async move |cx| {
            // --- Replace All benchmark ---
            let (win_r, root_r) = open_replace.await.expect("open replace window");
            let ed_r = cx.read_entity(&root_r, |r, _| r.0.clone());
            draw_frame(win_r, cx);
            let started = Instant::now();
            let count = ed_r.update(cx, |ed, cx| {
                ed.replace_all_search_occurrences_with_options(
                    "target_token",
                    "replaced_token",
                    SearchOptions::default(),
                    cx,
                )
                .0
            });
            let replace_elapsed = started.elapsed();
            assert_eq!(count, 2000);
            let undo_started = Instant::now();
            ed_r.update(cx, |ed, cx| ed.undo(cx));
            let undo_elapsed = undo_started.elapsed();
            assert!(ed_r.read_with(cx, |ed, _| ed.source().contains("target_token")));
            let redo_started = Instant::now();
            ed_r.update(cx, |ed, cx| ed.redo(cx));
            let redo_elapsed = redo_started.elapsed();
            assert!(ed_r.read_with(cx, |ed, _| ed.source().contains("replaced_token")));
            println!(
                "[bench] visual replace_all (2000 matches in 2000 paras): replace={replace_elapsed:?} undo={undo_elapsed:?} redo={redo_elapsed:?}"
            );

            // --- Multiline math rule typing '(' benchmark ---
            let (win_p, root_p) = open_prose.await.expect("open prose window");
            let ed_p = cx.read_entity(&root_p, |r, _| r.0.clone());
            draw_frame(win_p, cx);
            let mut paren_times = Vec::with_capacity(40);
            for _ in 0..40 {
                let elapsed = win_p
                    .update(cx, |_, window, cx| {
                        let t0 = Instant::now();
                        ed_p.update(cx, |ed, cx| {
                            ed.replace_text_in_range(None, "(", window, cx);
                        });
                        t0.elapsed()
                    })
                    .unwrap();
                paren_times.push(elapsed);
            }
            paren_times.sort_unstable();
            let total_paren: Duration = paren_times.iter().copied().sum();
            println!(
                "[bench] typing '(' in 5000-para prose (40 keystrokes): total={total_paren:?} p50={:?} p95={:?}",
                paren_times[20], paren_times[38]
            );

            // --- Truncation probe 2,000 rows benchmark (unvirtualized vs virtualized) ---
            let (win_t, _root_t) = open_trunc.await.expect("open trunc window");
            draw_frame(win_t, cx); // warmup
            let mut trunc_frames = Vec::with_capacity(10);
            for _ in 0..10 {
                trunc_frames.push(draw_frame(win_t, cx));
            }
            trunc_frames.sort_unstable();
            let total_trunc: Duration = trunc_frames.iter().copied().sum();
            println!(
                "[bench] measure_text_truncation unvirtualized (2000 rows x 10 frames): total={total_trunc:?} p50={:?} p95={:?}",
                trunc_frames[5], trunc_frames[9]
            );

            let (win_tv, _root_tv) = open_trunc_v.await.expect("open virtualized trunc window");
            draw_frame(win_tv, cx); // warmup
            let mut vtrunc_frames = Vec::with_capacity(10);
            for _ in 0..10 {
                vtrunc_frames.push(draw_frame(win_tv, cx));
            }
            vtrunc_frames.sort_unstable();
            let total_vtrunc: Duration = vtrunc_frames.iter().copied().sum();
            println!(
                "[bench] measure_text_truncation virtualized (2000 rows x 10 frames): total={total_vtrunc:?} p50={:?} p95={:?}",
                vtrunc_frames[5], vtrunc_frames[9]
            );

            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
