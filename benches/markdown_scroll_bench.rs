//! Count frames requested after a single navigation, without a platform frame clock.
use gpui_kit::{div, prelude::*, *};
use markdown_editor::{BlockEditor, BlockEditorState};

struct Page(Entity<BlockEditorState>, ScrollHandle);

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.0.read(cx).advance_scroll_glide(!cx.reduce_motion()) {
            window.request_animation_frame();
        }
        div()
            .id("markdown-content")
            .w(px(640.))
            .h(px(480.))
            .flex()
            .items_start()
            .overflow_y_scroll()
            .track_scroll(&self.1)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .flex_shrink_0()
                    .text_size(px(16.))
                    .line_height(relative(1.65))
                    .px(px(24.))
                    .pt(px(16.))
                    .pb(px(192.))
                    .child(BlockEditor::new(&self.0).with_caret_bottom_margin(px(86.4))),
            )
    }
}

fn main() {
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        markdown_editor::init(cx);
        cx.set_reduce_motion(std::env::args().any(|arg| arg == "--reduce-motion"));
        cx.spawn(async move |cx| {
            for count in [400, 2000, 10000] {
                let mut source = String::new();
                for i in 0..count {
                    if i == count / 2 {
                        source.push_str("## Middle\n\n");
                    }
                    source.push_str(&format!("Paragraph {i} — 测量长文档滚动结束后的布局。\n\n"));
                }
                for scale in [1., 1.25, 1.5, 2.] {
                    let source = source.clone();
                    let opening = cx.update(|cx| {
                        gpui_kit::open_window(
                            WindowOptions { show: false, focus: false, ..Default::default() },
                            cx,
                            move |window, cx| {
                                window.set_scale_factor(scale);
                                let scroll = ScrollHandle::new();
                                let editor = cx.new(|cx| {
                                    let mut state = BlockEditorState::new(window, cx).with_source(&source);
                                    state.set_scroll_handle(scroll.clone());
                                    state
                                });
                                window.focus(&editor.read(cx).focus_handle(cx), cx);
                                cx.new(|_| Page(editor, scroll))
                            },
                        )
                    });
                    let (window, root) = opening.await.unwrap();
                    let (editor, scroll) = root.read_with(cx, |page, _| (page.0.clone(), page.1.clone()));
                    for action in ["open", "ctrl-end", "outline", "bottom", "interrupt"] {
                        if action == "interrupt" && cx.update(|cx| cx.reduce_motion()) {
                            continue;
                        }
                        window.update(cx, |_, window, cx| match action {
                            "ctrl-end" => {
                                window.dispatch_keystroke(Keystroke::parse("ctrl-end").unwrap(), cx);
                            }
                            "outline" | "interrupt" => editor.update(cx, |state, cx| {
                                state.navigate_to_heading(state.heading_block_at(0).unwrap(), cx).unwrap();
                            }),
                            "bottom" => scroll.set_offset(point(px(0.), -scroll.max_offset().y)),
                            "open" => {}
                            _ => unreachable!(),
                        }).unwrap();
                        let started = std::time::Instant::now();
                        for frame in 0.. {
                            if action == "interrupt" && frame == 1 {
                                scroll.set_offset(point(px(0.), px(-320.)));
                            }
                            let pending = window.update(cx, |_, window, cx| {
                                window.refresh();
                                window.draw(cx).clear(cx);
                                window.simulate_next_frame(cx)
                            }).unwrap();
                            if pending == 0 || started.elapsed().as_secs() >= 3 {
                                let caret = editor.read_with(cx, |state, _| state.caret_window_bounds());
                                println!("{count} {scale} {action} extra={frame} ms={} pending={pending} y={:?}/{:?} caret={:?}",
                                    started.elapsed().as_millis(), -scroll.offset().y, scroll.max_offset().y, caret.map(|c| c.top()));
                                assert_eq!(pending, 0, "layout did not settle");
                                match action {
                                    "ctrl-end" | "outline" => {
                                        let caret = caret.unwrap();
                                        let view = scroll.bounds();
                                        assert!(caret.top() >= view.top() && caret.bottom() <= view.bottom());
                                    }
                                    "interrupt" => assert!((scroll.offset().y + px(320.)).abs() <= px(1.)),
                                    _ => {}
                                }
                                break;
                            }
                        }
                    }
                    window.update(cx, |_, window, _| window.remove_window()).unwrap();
                }
            }
            cx.update(|cx| cx.quit());
        }).detach();
    });
}
