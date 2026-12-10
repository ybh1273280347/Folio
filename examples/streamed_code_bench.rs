//! Run with `cargo run --release --locked --example streamed_code_bench`.
//! Measures CPU time for a native GPUI draw after each parsed append.

use std::{
    fmt::Write as _,
    time::{Duration, Instant},
};

use gpui_kit::{
    base::text::{TextView, TextViewState},
    *,
};

struct Reply(Entity<TextViewState>);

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
        let language = std::env::args().nth(2).unwrap_or_else(|| "rust".into());
        let state = cx.new(|cx| TextViewState::markdown(&format!("Here is the implementation.\n\n```{language}\n"), cx));
        let (window, _) = gpui_kit::open_window(
            WindowOptions { focus: false, show: false, ..Default::default() },
            cx,
            |_, cx| cx.new(|_| Reply(state.clone())),
        ).expect("open benchmark window");
        let initial_lines = std::env::args().nth(1).map_or(1000, |arg| arg.parse().expect("initial line count"));
        cx.spawn(async move |cx| {
            let mut code = String::new();
            for i in 0..initial_lines {
                writeln!(code, "    let value_{i} = parse_input({i}, \"example string for highlighting\");").unwrap();
            }
            let mut samples = Vec::new();
            for i in 0..121 {
                let chunk = if i == 0 {
                    code.clone()
                } else if i % 2 == 1 {
                    format!("    let row_{i} =")
                } else {
                    format!(" parse_input({i}, \"payload\");\n")
                };
                state.update(cx, |state, cx| state.push_str(&chunk, cx));
                let expected = chunk.trim_end_matches('\n');
                let deadline = Instant::now() + Duration::from_secs(5);
                while !state.read_with(cx, |state, _| state.rendered_text().as_str().trim_end().ends_with(expected)) {
                    assert!(Instant::now() < deadline, "streamed Markdown never reached chunk {i}");
                    cx.background_executor().timer(Duration::from_millis(1)).await;
                }
                let elapsed = window.update(cx, |_, window, cx| {
                    let start = Instant::now();
                    window.refresh();
                    window.draw(cx).clear(cx);
                    start.elapsed()
                }).unwrap();
                if i > 0 {
                    samples.push(elapsed.as_secs_f64() * 1000.);
                }
            }
            samples.sort_by(f64::total_cmp);
            println!("language={language} initial_lines={initial_lines} samples={} draw_p50_ms={:.3} draw_p95_ms={:.3} draw_max_ms={:.3}",
                samples.len(), samples[samples.len() / 2], samples[samples.len() * 95 / 100], samples[samples.len() - 1]);
            cx.update(|cx| cx.quit());
        }).detach();
    });
}
