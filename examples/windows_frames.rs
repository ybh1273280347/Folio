//! Visible Windows benchmark. Keep the window unobscured and the pointer still.
#[cfg(windows)]
#[path = "../src/ui/loading.rs"]
mod loading;

#[cfg(not(windows))]
fn main() {
    panic!("Windows only");
}

#[cfg(windows)]
fn main() {
    use ::windows::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    use gpui_kit::{assets::IconName, component::Icon, frame_bench::*, prelude::*, *};
    use markdown_editor::{BlockEditor, BlockEditorState};
    use std::{
        sync::atomic::Ordering,
        time::{Duration, Instant},
    };

    fn cpu_ticks() -> u64 {
        let [mut start, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
        unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut start,
                &mut exit,
                &mut kernel,
                &mut user,
            )
            .unwrap();
        }
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        ticks(kernel) + ticks(user)
    }

    struct View {
        case: &'static str,
        editor: Entity<BlockEditorState>,
        scroll: ScrollHandle,
        start: Instant,
    }
    impl Render for View {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let mut panel = div()
                .size_full()
                .flex()
                .flex_col()
                .bg(rgb(0xffffff))
                .child(self.case);
            if matches!(self.case, "spin" | "scroll" | "mixed") {
                panel = panel.child(loading::spinner(
                    Icon::new(IconName::LoaderCircle)
                        .size(px(15.))
                        .text_color(rgb(0x3366cc)),
                    "spin",
                    Duration::from_millis(900),
                ));
            }
            if matches!(self.case, "pulse" | "mixed") {
                panel = panel.child(div().child("Running").with_animation(
                    "pulse",
                    loading::pulse(),
                    |el, t| {
                        el.opacity(0.55 + 0.45 * (0.5 - 0.5 * (t * std::f32::consts::TAU).cos()))
                    },
                ));
            }
            if self.case == "10Hz" {
                panel = panel.child(
                    svg()
                        .path(IconName::LoaderCircle.path())
                        .size(px(16.))
                        .text_color(rgb(0x3366cc))
                        .with_timed_transformation(
                            TimedTransformation::rotation(
                                Duration::from_secs(1),
                                Transformation::default(),
                            )
                            .with_max_fps(10.),
                        ),
                );
            }
            if self.case == "scroll" {
                self.scroll.set_offset(point(
                    px(0.),
                    px(-600. * self.start.elapsed().as_secs_f32()),
                ));
                window.request_animation_frame();
            }
            panel.child(
                div()
                    .id("document")
                    .flex_1()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(BlockEditor::new(&self.editor)),
            )
        }
    }

    application().with_assets(assets::Assets).run(|cx| {
        gpui_kit::init(cx);
        markdown_editor::init(cx);
        assert!(!cx.reduce_motion(), "Enable animations to benchmark");
        let opening = gpui_kit::open_window(
            WindowOptions {
                // Windows can change foreground ownership during a run.
                inactive_frame_interval: None,
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(40.), px(40.)),
                    size(px(960.), px(640.)),
                ))),
                ..Default::default()
            },
            cx,
            |window, cx| {
                let scroll = ScrollHandle::new();
                let text = "## Folio\n\n静止阅读与滚动测试 **Markdown** 和 `inline code`。\n\n"
                    .repeat(300);
                let editor = cx.new(|cx| {
                    let mut state = BlockEditorState::new(window, cx).with_source(&text);
                    state.set_scroll_handle(scroll.clone());
                    state
                });
                cx.new(|_| View {
                    case: "warmup",
                    editor,
                    scroll,
                    start: Instant::now(),
                })
            },
        );
        cx.spawn(async move |cx| {
            let (window, root) = opening.await.unwrap();
            let editor = cx.read_entity(&root, |view, _| view.editor.clone());
            let counters = [&VSYNC, &REDRAW, &PAINT, &REQUEST, &DRAW];
            println!(
                "case,elapsed_ms,vsync,redraw,paint,request,draw,present,cpu_ms,gap95_ms,gap99_ms,edit95_ms,active"
            );
            for case in [
                "idle",
                "10Hz",
                "pulse",
                "spin",
                "mixed",
                "scroll",
                "minimized",
                "restored",
                "typing",
                "caret",
            ] {
                let before = DRAW.load(Ordering::Relaxed);
                window
                    .update(cx, |_, window, cx| {
                        if case == "caret" {
                            editor.read(cx).focus_handle(cx).focus(window, cx);
                        }
                        if case == "minimized" {
                            window.minimize_window();
                        }
                        if case == "restored" {
                            window.activate_window();
                        }
                        root.update(cx, |view, cx| {
                            view.case = case;
                            view.start = Instant::now();
                            view.scroll.set_offset(point(px(0.), px(0.)));
                            cx.notify();
                        });
                    })
                    .unwrap();
                cx.background_executor()
                    .timer(Duration::from_millis(600))
                    .await;
                if case != "minimized" {
                    assert!(DRAW.load(Ordering::Relaxed) > before, "no draw for {case}");
                }
                let active = window.update(cx, |_, window, _| window.is_window_active()).unwrap();
                let base = counters.map(|c| c.load(Ordering::Relaxed));
                PRESENTS.lock().unwrap().clear();
                let cpu = cpu_ticks();
                let start = Instant::now();
                let mut edits = Vec::new();
                if case == "typing" {
                    for _ in 0..40 {
                        edits.push(Instant::now());
                        window.update(cx, |_, window, cx| {
                            editor.update(cx, |ed, cx| {
                                ed.replace_text_in_range(None, "a", window, cx);
                            });
                        }).unwrap();
                        cx.background_executor().timer(Duration::from_millis(100)).await;
                    }
                } else {
                    let seconds = if case == "idle" { 30 } else { 4 };
                    cx.background_executor().timer(Duration::from_secs(seconds)).await;
                }
                let elapsed = start.elapsed().as_millis();
                let cpu = (cpu_ticks() - cpu) as f64 / 10000.;
                let [vs, rd, paint, req, draw] =
                    std::array::from_fn(|i| counters[i].load(Ordering::Relaxed) - base[i]);
                let times = PRESENTS.lock().unwrap();
                let mut latency: Vec<_> = edits.iter().map(|&edit| {
                    let next = times[times.partition_point(|&t| t < edit)];
                    (next - edit).as_secs_f64() * 1000.
                }).collect();
                latency.sort_by(f64::total_cmp);
                let edit95 = latency.get(latency.len() * 95 / 100).copied().unwrap_or(0.);
                let mut gaps: Vec<_> = times
                    .windows(2)
                    .map(|w| (w[1] - w[0]).as_secs_f64() * 1000.)
                    .collect();
                gaps.sort_by(f64::total_cmp);
                let gap = |p: usize| gaps.get(gaps.len() * p / 100).copied().unwrap_or(0.);
                println!(
                    "{case},{elapsed},{vs},{rd},{paint},{req},{draw},{},{cpu:.2},{:.2},{:.2},{edit95:.2},{active}",
                    times.len(),
                    gap(95),
                    gap(99)
                );
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
