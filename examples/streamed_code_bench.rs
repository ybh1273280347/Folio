//! Run with `cargo run --release --locked --example streamed_code_bench`.
//! Measures CPU time for a native GPUI draw after each parsed append.

use std::{
    cell::{Cell, RefCell},
    fmt::Write as _,
    future::poll_fn,
    rc::Rc,
    task::{Poll, Waker},
    time::Instant,
};

use gpui_kit::{
    base::text::{RenderedText, TextView, TextViewState},
    *,
};

struct Reply(Entity<TextViewState>);

struct LayoutComparison {
    text: SharedString,
    chunks: Vec<StyledTextChunk>,
    layouts: Rc<RefCell<(TextLayout, TextLayout)>>,
    width: Pixels,
}

impl Render for LayoutComparison {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let whole = StyledText::new(self.text.clone());
        let chunked = StyledText::new(self.text.clone()).with_chunks(self.chunks.clone());
        self.layouts
            .replace((whole.layout().clone(), chunked.layout().clone()));
        div()
            .flex()
            .flex_col()
            .w(self.width)
            .child(whole)
            .child(chunked)
    }
}

fn verify_chunk_layout(window: AnyWindowHandle, cx: &mut AsyncApp) {
    let first = "let statement = call(漢字, \"A long line to wrap across this narrow panel\");";
    let last = "let tail = 1;\n";
    let text: SharedString = format!("{first}\n{last}").into();
    let boundary = first.len() + 1;
    window
        .update(cx, |_, window, cx| {
            let layouts = Rc::new(RefCell::new((TextLayout::default(), TextLayout::default())));
            let comparison = window.replace_root(cx, |_, _| LayoutComparison {
                text,
                chunks: vec![
                    StyledTextChunk::new(first.into(), vec![]),
                    StyledTextChunk::new(last.into(), vec![]),
                ],
                layouts: layouts.clone(),
                width: px(150.),
            });
            window.refresh();
            window.draw(cx).clear(cx);
            {
                let layouts = layouts.borrow();
                assert_eq!(layouts.0.bounds().size, layouts.1.bounds().size);
                assert_eq!(
                    layouts.0.position_for_index(boundary).unwrap() - layouts.0.bounds().origin,
                    layouts.1.position_for_index(boundary).unwrap() - layouts.1.bounds().origin,
                );
            }
            comparison.update(cx, |view, cx| {
                view.width = px(255.);
                cx.notify();
            });
            window.refresh();
            window.draw(cx).clear(cx);
            let layouts = layouts.borrow();
            assert_eq!(layouts.0.bounds().size, layouts.1.bounds().size);
            let offset = point(px(1.), px(1.));
            let whole = layouts.0.position_for_index(boundary).unwrap() + offset;
            let chunked = layouts.1.position_for_index(boundary).unwrap() + offset;
            assert_eq!(
                layouts.0.index_for_position(whole),
                layouts.1.index_for_position(chunked),
            );
        })
        .expect("draw chunked and whole text");
}

async fn append(state: &Entity<TextViewState>, chunk: &str, cx: &mut AsyncApp) -> RenderedText {
    let pending = Rc::new(Cell::<Option<Waker>>::new(None));
    let _subscription = cx.update(|cx| {
        let pending = pending.clone();
        cx.observe(state, move |_, _| {
            if let Some(waker) = pending.take() {
                waker.wake();
            }
        })
    });
    state.update(cx, |state, cx| state.push_str(chunk, cx));
    poll_fn(|task| {
        let rendered = state.read_with(cx, |state, _| state.rendered_text());
        if rendered.source().ends_with(chunk) {
            Poll::Ready(rendered)
        } else {
            pending.set(Some(task.waker().clone()));
            Poll::Pending
        }
    })
    .await
}

async fn verify_streaming(cx: &mut AsyncApp) {
    let late =
        cx.update(|cx| cx.new(|cx| TextViewState::markdown("[guide] works.\n\nMore text.", cx)));
    let ready = append(&late, " More still.", cx).await;
    assert!(ready.as_str().contains("[guide] works."));
    let ready = append(&late, "\n\n[guide]: https://example.com/guide\n", cx).await;
    assert!(ready.as_str().contains("guide works."));
    assert!(!ready.as_str().contains("[guide] works."));

    let early = cx.update(|cx| {
        cx.new(|cx| TextViewState::markdown("[guide]: https://example.com/guide\n\nMore text.", cx))
    });
    let ready = append(&early, " More still.", cx).await;
    assert!(ready.as_str().contains("More text. More still."));
    let ready = append(&early, "\n\n[guide] works.\n", cx).await;
    assert!(ready.as_str().contains("guide works."));
    assert!(!ready.as_str().contains("[guide] works."));

    let mut source = String::from("```rust\n");
    source.push_str(&"let total = 0;\n".repeat(700));
    let fenced = cx.update(|cx| cx.new(|cx| TextViewState::markdown("```rust\n", cx)));
    append(&fenced, &source[8..], cx).await;
    let ready = append(&fenced, "let 汉字 = 1;\n", cx).await;
    let start = source.len();
    let end = start + "let 汉字 = 1;".len();
    let range = ready
        .range_for_source(start..end)
        .expect("code source range");
    assert_eq!(&ready.as_str()[range], "let 汉字 = 1;");
    let ready = append(&fenced, "``", cx).await;
    assert!(ready.as_str().trim_end().ends_with("``"));
    let ready = append(&fenced, "`\n\nThe block ended.\n", cx).await;
    assert!(ready.as_str().trim_end().ends_with("The block ended."));
    assert!(!ready.as_str().contains("``"));
    println!(
        "streamed Markdown verified: early and late links, UTF-8 code mapping, split closing fence"
    );
}

impl Render for Reply {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            div()
                .id("reply-scroll")
                .size_full()
                .overflow_y_scroll()
                .child(
                    div().w(px(480.)).child(
                        TextView::new(&self.0).selectable(true).code_block_actions(
                            |block, _, _| {
                                div().child(format!(
                                    "Copy {}",
                                    std::hint::black_box(block.code().to_string()).len()
                                ))
                            },
                        ),
                    ),
                ),
        )
    }
}

fn main() {
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        if std::env::args().nth(1).as_deref() == Some("--costs") {
            replay_costs(cx);
            cx.quit();
            return;
        }
        let language = std::env::args().nth(2).unwrap_or_else(|| "rust".into());
        let state = cx.new(|cx| TextViewState::markdown(&format!("Here is the [guide].\n\n```{language}\n"), cx));
        let (window, _) = gpui_kit::open_window(
            WindowOptions { focus: false, show: false, ..Default::default() },
            cx,
            |_, cx| cx.new(|_| Reply(state.clone())),
        ).expect("open benchmark window");
        if std::env::args().nth(1).as_deref() == Some("--verify") {
            cx.spawn(async move |cx| {
                verify_streaming(cx).await;
                verify_chunk_layout(window, cx);
                println!("chunked GPUI layout verified at two widths, including the byte offset across a chunk boundary");
                cx.update(|cx| cx.quit());
            }).detach();
            return;
        }
        let initial_lines = std::env::args().nth(1).map_or(1000, |arg| arg.parse().expect("initial line count"));
        cx.spawn(async move |cx| {
            let mut code = String::new();
            for i in 0..initial_lines {
                writeln!(code, "    let value_{i} = parse_input({i}, \"example string for highlighting\");").unwrap();
            }
            let mut samples = Vec::new();
            let mut parse_samples = Vec::new();
            let mut slowest = (0, 0.);
            for i in 0..121 {
                let chunk = if i == 0 {
                    code.clone()
                } else if i % 2 == 1 {
                    format!("    let row_{i} =")
                } else {
                    format!(" parse_input({i}, \"payload\");\n")
                };
                let parse_start = Instant::now();
                append(&state, &chunk, cx).await;
                let parse_elapsed = parse_start.elapsed();
                let elapsed = window.update(cx, |_, window, cx| {
                    let start = Instant::now();
                    window.refresh();
                    window.draw(cx).clear(cx);
                    start.elapsed()
                }).unwrap();
                if i > 0 {
                    let draw_ms = elapsed.as_secs_f64() * 1000.;
                    if draw_ms > slowest.1 {
                        slowest = (i, draw_ms);
                    }
                    samples.push(draw_ms);
                    parse_samples.push(parse_elapsed.as_secs_f64() * 1000.);
                }
            }
            samples.sort_by(f64::total_cmp);
            parse_samples.sort_by(f64::total_cmp);
            let p95 = samples.len() * 95 / 100;
            let settle = append(&state, "``", cx).await;
            assert!(settle.as_str().trim_end().ends_with("``"));
            let settled = append(&state, "`\n\n[guide]: https://example.com/guide\n", cx).await;
            assert!(settled.as_str().starts_with("Here is the guide."));
            let settled_draw = window.update(cx, |_, window, cx| {
                let start = Instant::now();
                window.refresh();
                window.draw(cx).clear(cx);
                start.elapsed().as_secs_f64() * 1000.
            }).unwrap();
            println!("language={language} initial_lines={initial_lines} samples={} draw_p50_ms={:.3} draw_p95_ms={:.3} draw_max_ms={:.3} slowest_chunk={} append_to_parse_p95_ms={:.3} settled_draw_ms={settled_draw:.3}",
                samples.len(), samples[samples.len() / 2], samples[p95], slowest.1, slowest.0, parse_samples[p95]);
            cx.update(|cx| cx.quit());
        }).detach();
    });
}

fn replay_costs(cx: &App) {
    use gpui_kit::base::text::{CodeBlock, TextViewDefaults};
    let highlight = cx.global::<TextViewDefaults>().code_block_highlighter().unwrap();
    let mut source = String::new();
    for i in 0..4000 {
        writeln!(source, "    let value_{i} = parse_input({i}, \"example string for highlighting\");").unwrap();
    }
    source.push_str("/* literal \\(x\\)\n");
    let mut previous = CodeBlock::from_code("", Some("rust"));
    let mut math_source = format!("An equation \\(x\\).\n\n```rust\n{source}");
    let mut projection = markdown_editor::StreamingMath::from(math_source.clone());
    let mut times = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for i in 0..=120 {
        let chunk = match i {
            0 => String::new(),
            1 => " multiline */ let s = r#\"".into(),
            2 => "汉字\n".into(),
            3 => "end\"#;".into(),
            i if i % 2 == 1 => format!("    let row_{i} ="),
            i => format!(" parse_input({i}, \"payload\");\n"),
        };
        source.push_str(&chunk);
        math_source.push_str(&chunk);
        let mut block = CodeBlock::from_code(source.clone(), Some("rust"));
        let start = Instant::now();
        let expected = highlight(&block);
        let whole = start.elapsed();
        block.continue_streaming_from(&previous);
        let start = Instant::now();
        let styles = highlight(&block);
        let incremental = start.elapsed();
        assert_eq!(styles, expected);
        let start = Instant::now();
        let expected_math = markdown_editor::normalize_math(&math_source);
        let math = start.elapsed();
        let start = Instant::now();
        projection.push_str(&chunk);
        let normalized = projection.normalized();
        let math_stream = start.elapsed();
        assert_eq!(normalized.as_ref(), expected_math);
        if i > 0 {
            for (samples, cost) in times.iter_mut().zip([whole, incremental, math, math_stream]) {
                samples.push(cost.as_secs_f64() * 1000.);
            }
        }
        previous = block;
    }
    for (label, mut samples) in ["highlight_full", "highlight_stream", "math_full", "math_stream"].into_iter().zip(times) {
        samples.sort_by(f64::total_cmp);
        println!("{label} samples={} p95_ms={:.3} total_ms={:.3}", samples.len(), samples[114], samples.iter().sum::<f64>());
    }
    let mut check_append = |chunk: &str| {
        projection.push_str(chunk);
        assert_eq!(projection.normalized().as_ref(), markdown_editor::normalize_math(projection.as_str()));
    };
    check_append("\n``");
    check_append("`\r\n\n> \\[a\n> + b\\]\n\n\\(across\n\n");
    check_append("paragraphs\\) and `literal \\(x\\)`\n[guide]: /late\n");
}
