use folio_canvas::{Element, Scene};
#[path = "../src/canvas/draft.rs"]
mod draft;
use draft::CanvasDraft;
use folio_canvas::{
    render::{self, cache::RenderCache},
    *,
};
use gpui_kit::{prelude::*, *};
use std::{
    hint::black_box,
    sync::Arc,
    time::{Duration, Instant},
};

fn measure<T>(name: &str, n: usize, mut f: impl FnMut(usize) -> T) {
    let mut samples = Vec::with_capacity(n);
    for i in 0..n {
        let start = Instant::now();
        black_box(f(i));
        samples.push(start.elapsed());
    }
    let first = samples[0];
    samples.sort();
    let total: Duration = samples.iter().sum();
    println!(
        "{name} n={n} first={first:?} total={total:?} mean={:?} p50={:?} p95={:?}",
        total / n as u32,
        samples[n / 2],
        samples[n * 95 / 100]
    );
}

struct Bench(Arc<render::DotGrid>);
impl Render for Bench {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let grid = self.0.clone();
        gpui::canvas(
            move |bounds, _, _| {
                let rows = grid.paths(&Camera::default(), bounds, black());
                rows
            },
            |_, rows, window, _| {
                for row in rows {
                    window.paint_path(row.path, row.color);
                }
            },
        )
        .w(px(900.))
        .h(px(560.))
    }
}

fn main() {
    let stage = std::env::args().nth(1).unwrap_or_default();
    let view = stage == "audit-view";
    let audit = stage == "audit" || view;
    let mut scene = Scene::new();
    for i in 0..500 {
        let mut e = Element::new(
            ElementKind::Freedraw {
                points: (0..200)
                    .map(|x| WPoint::new(x as f64, (x % 8) as f64))
                    .collect(),
                widths: vec![1.; 200],
            },
            WBounds::new((i % 20) as f64 * 240., (i / 20) as f64 * 48., 199., 7.),
            ElementStyle::default(),
        );
        e.seed = i + 1;
        scene.add(e);
    }
    if stage.is_empty() || stage == "a" {
        for (name, x) in [("miss", -500.), ("hit", 10.)] {
            measure(name, 100, |_| scene.hit_test(WPoint::new(x, 3.), 8.));
        }
        measure("erase", 20, |_| {
            for i in 1..=24 {
                black_box(scene.hit_test(WPoint::new(10., i as f64 * 6.), 8.));
            }
        });
    }
    if stage == "a" {
        return;
    }
    if stage.is_empty() || stage == "b" || stage == "samples" || audit {
        let mut e = Arc::new((*scene.elements()[0]).clone());
        let cache = RenderCache::new();
        let mut camera = Camera::default();
        let mut last = cache.geometry(&e);
        if audit {
            measure("fingerprint", 500, |_| render::cache::fingerprint(black_box(&e)));
            measure("outline", 500, |_| render::rough::world_geometry(black_box(&e)));
            measure("screen_path", 500, |_| {
                render::rough::paint_world_geom(&last, &e, &camera, point(px(0.), px(0.)))
            });
            let batch = RenderCache::new();
            measure("pan_100", 60, |i| {
                let cam = Camera { x: i as f64, ..Camera::default() };
                for stroke in &scene.elements()[..100] {
                    black_box(batch.paths(stroke, &cam, point(px(0.), px(0.)), 1., stroke.style.stroke));
                }
            });
        }
        for mode in ["still", "move", "zoom", "width"]
            .into_iter()
            .filter(|_| stage != "samples")
        {
            let mut hits = 0;
            measure(mode, 100, |_| {
                match mode {
                    "move" => Arc::make_mut(&mut e).translate(1., 0.),
                    "zoom" => camera.zoom += 0.001,
                    "width" => Arc::make_mut(&mut e).style.stroke_width += 0.01,
                    _ => (),
                }
                let (geom, paths) =
                    cache.paths(&e, &camera, point(px(0.), px(0.)), 1., e.style.stroke);
                hits += Arc::ptr_eq(&last, &geom) as usize;
                last = geom;
                paths
            });
            println!("geometry hits {hits}/100");
        }
        let mut big = Scene::new();
        let ids: Vec<_> = (0..4999)
            .map(|i| {
                big.add(Element::new(
                    ElementKind::Rectangle,
                    WBounds::new((i % 100) as f64 * 110., (i / 100) as f64 * 90., 90., 60.),
                    ElementStyle::default(),
                ))
            })
            .collect();
        big.add(Element::from_absolute_points(
            |points| ElementKind::Arrow {
                points,
                start_arrowhead: false,
                end_arrowhead: true,
                start_binding: None,
                end_binding: Some(EndpointBinding {
                    element_id: ids[0],
                    rel_x: 0.,
                    rel_y: 0.5,
                }),
            },
            vec![WPoint::new(-100., 30.), WPoint::new(0., 30.)],
            ElementStyle::default(),
        ));
        if stage == "samples" {
            samples(&scene, &big);
            return;
        }
        measure("lookup", 1000, |i| big.get(ids[3999 + i]));
        measure("selection", 60, |_| {
            ids[2999..]
                .iter()
                .map(|id| big.get(*id).unwrap().bounds)
                .reduce(|a, b| a.union(&b))
        });
        measure("bound", 100, |_| big.translate_selection(&ids[..1], 1., 0.));
        measure("multi", 60, |_| {
            big.translate_selection(&ids[2999..], 1., 0.)
        });
    }
    if stage == "b" {
        return;
    }
    let frames = stage == "frames";
    let preview_only = stage == "preview" || frames;
    if !preview_only {
        let file = SceneFile::new(&scene, Camera::default(), true, None);
        let json = if audit {
            let path = std::env::args().nth(2).expect("audit <fixed.canvas>");
            let input = std::fs::read_to_string(path).unwrap();
            scene = Scene::from_elements(SceneFile::parse(&input).unwrap().elements);
            input
        } else {
            file.to_json_pretty().unwrap()
        };
        println!("bytes={}", json.len());
        measure("commit", 10, |_| {
            SceneFile::new(&scene, Camera::default(), true, None)
                .to_json_pretty()
                .unwrap()
        });
        measure("parse", 10, |_| SceneFile::parse(&json).unwrap());
        if audit {
            measure("serde_only", 10, |_| serde_json::from_str::<SceneFile>(&json).unwrap());
            let saved = CanvasDraft::parse(&json);
            measure("remount_parse", 10, |_| CanvasDraft::parse(&json));
            measure("remount_shared", 1000, |_| saved.clone());
        }
        let mut latest = CanvasDraft::parse(&json);
        let moving = scene.elements()[0].id;
        measure("publish", 10, |_| {
            scene.translate_selection(&[moving], 1., 0.);
            latest = CanvasDraft::new(SceneFile::new(&scene, Camera::default(), true, None));
        });
        let start = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                black_box(latest.links());
                black_box(latest.text());
            });
        });
        println!("prepare latest {:?}", start.elapsed());
        measure("prepared", 100, |_| (latest.text(), latest.links()));
        assert_eq!(
            SceneFile::parse(latest.text()).unwrap(),
            *latest.file.as_ref().unwrap()
        );
    }
    for n in [500, 2000, 5000].into_iter().filter(|_| !frames) {
        let mut ink = ink::InkCollector::new(1., true);
        let mut ribbon = ink::outline::LiveRibbon::default();
        let style = ElementStyle::default();
        measure("preview", n, |i| {
            ink.push_at(
                WPoint::new(i as f64 * 3., (i % 17) as f64),
                i as f64 * 4.,
                None,
            );
            ribbon.update(ink.points(), ink.widths(), style.stroke_width);
            black_box(&ribbon);
        });
    }
    for (w, z) in [(1920., 1.), (2560., 0.8)]
        .into_iter()
        .filter(|_| !preview_only)
    {
        let viewport = Bounds::new(point(px(0.), px(0.)), size(px(w), px(w * 0.5625)));
        let grid = render::DotGrid::default();
        measure("grid", 60, |_| {
            grid.paths(
                &Camera {
                    zoom: z,
                    ..Default::default()
                },
                viewport,
                black(),
            )
        });
    }
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        let open = gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(40.), px(40.)),
                    size(px(960.), px(640.)),
                ))),
                show: frames,
                focus: false,
                ..Default::default()
            },
            cx,
            move |window, cx| {
                for n in [16, 64, 256].into_iter().filter(|_| !preview_only) {
                    let s = "画布 Folio abc e\u{301} 🖊️ ".repeat(n);
                    println!("chars={}", s.chars().count());
                    if audit {
                        let cache = render::cache::TextCache::new();
                        let cfg = Default::default();
                        let shape = |zoom| cache.shaped(&s, 16., render::SYSTEM_FONT, &cfg,
                            Some(480.), black(), &Camera { zoom, ..Default::default() }, window);
                        measure("first_layout", 1, |_| shape(1.));
                        measure("zoom_layout", 40, |i| shape(1.01 + i as f64 * 0.01));
                        measure("repeat_layout", 40, |_| shape(1.));
                        let unique = (0..n).map(|i| format!("画布 Folio {i:03} e\u{301} 🖊️ ")).collect::<String>();
                        measure(if view { "unique_view" } else { "unique_layout" }, 20, |i| {
                            cache.shaped_in_view(&unique, 16., render::SYSTEM_FONT, &cfg, Some(480.),
                                black(), &Camera { zoom: 1. + i as f64 * 0.01, ..Default::default() },
                                window, view.then_some(px(0.)..px(640.)))
                        });
                        if view && n == 256 {
                            let cam = Camera { zoom: 1.125, ..Default::default() };
                            let middle = cache.shaped_in_view(&unique, 16., render::SYSTEM_FONT,
                                &cfg, Some(480.), black(), &cam, window, Some(px(900.)..px(1540.)));
                            let all = cache.shaped(&unique, 16., render::SYSTEM_FONT,
                                &cfg, Some(480.), black(), &cam, window);
                            let end = middle.first_line + middle.lines.len();
                            assert!(middle.first_line > 0 && end < all.lines.len());
                            assert!(middle.line_height * middle.first_line as f32 <= px(900.));
                            assert!(middle.line_height * end as f32 >= px(1540.));
                            assert!(middle.lines.iter().map(|l| (&l.byte_range, l.width))
                                .eq(all.lines[middle.first_line..end].iter().map(|l| (&l.byte_range, l.width))));
                            println!("middle={}..{end} full={}", middle.first_line, all.lines.len());
                        }
                        continue;
                    }
                    measure("wrap", 10, |i| {
                        render::shape_text(
                            &s,
                            16.,
                            &Camera {
                                zoom: 1. + i as f64 * 0.01,
                                ..Default::default()
                            },
                            black(),
                            Some(480.),
                            render::SYSTEM_FONT,
                            &Default::default(),
                            window,
                        )
                    });
                }
                let s = "中  e\u{301}👨‍👩‍👧‍👦\n\nFolio";
                let (lines, _) = render::shape_text(
                    s,
                    16.,
                    &Camera::default(),
                    black(),
                    Some(1.),
                    render::SYSTEM_FONT,
                    &Default::default(),
                    window,
                );
                let parts: Vec<_> = lines.iter().map(|l| &s[l.byte_range.clone()]).collect();
                assert_eq!(parts.concat(), s.replace('\n', ""));
                assert!(parts.contains(&"e\u{301}"));
                assert!(parts.contains(&"👨‍👩‍👧‍👦"));
                let cache = render::cache::TextCache::new();
                let cfg = Default::default();
                let layout = |zoom, color| cache.shaped(s, 16., render::SYSTEM_FONT, &cfg,
                    Some(1.), color, &Camera { zoom, ..Default::default() }, window);
                let _ = layout(1., black());
                let scaled = layout(1.375, white());
                let (reference, height) = render::shape_text(
                    s, 16., &Camera { zoom: 1.375, ..Default::default() }, white(),
                    Some(1.), render::SYSTEM_FONT, &cfg, window,
                );
                assert_eq!(scaled.line_height, height);
                assert!(scaled.lines.iter().map(|l| (&l.byte_range, l.width))
                    .eq(reference.iter().map(|l| (&l.byte_range, l.width))));
                cx.new(|_| Bench(Default::default()))
            },
        );
        cx.spawn(async move |cx| {
            let (win, _view) = open.await.unwrap();
            win.update(cx, |_, window, cx| {
                if !frames {
                    return;
                }
                println!("grid frame {:?}", window.viewport_size());
                assert!(
                    window.viewport_size().width >= px(800.)
                        && window.viewport_size().height >= px(480.)
                );
                measure("window.draw grid", 20, |_| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                });
            })
            .unwrap();
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

fn samples(ink: &Scene, big: &Scene) {
    use std::fs;
    let dir = std::path::Path::new("target/phase3-acceptance/samples");
    fs::create_dir_all(dir.join(".folio")).unwrap();
    let write = |name: &str, scene: &Scene, zoom: f64| {
        let json = SceneFile::new(
            scene,
            Camera {
                x: -48.,
                y: -48.,
                zoom,
            },
            true,
            None,
        )
        .to_json_pretty()
        .unwrap();
        assert_eq!(
            SceneFile::parse(&json).unwrap().elements.len(),
            scene.elements().len()
        );
        fs::write(dir.join(name), json).unwrap();
    };
    write("02-Ink.canvas", ink, 0.55);
    write("03-Layers.canvas", big, 0.6);
    let mut scene = Scene::new();
    let mut text = Element::new_text(
        WPoint::new(10., 300.),
        "画布 Folio  中文与 English 🖊️ e\u{301}   longwordwithoutspaces1234567890\n".repeat(42),
        17.,
        render::SYSTEM_FONT.into(),
        folio_canvas::TextAlign::Left,
        ElementStyle::default(),
    );
    if let ElementKind::Text { wrap_width, .. } = &mut text.kind {
        *wrap_width = Some(470.);
    }
    scene.add(text);
    for (i, brush) in [
        None,
        Some(Brush::Ink),
        Some(Brush::Pencil),
        Some(Brush::DryBrush),
    ]
    .into_iter()
    .enumerate()
    {
        let mut e = Element::new(
            ElementKind::Freedraw {
                points: (0..180)
                    .map(|x| WPoint::new(x as f64 * 2., 20. + 20. * (x as f64 / 12.).sin()))
                    .collect(),
                widths: (0..180).map(|x| 0.25 + x as f64 / 180.).collect(),
            },
            WBounds::new(560., 310. + i as f64 * 85., 358., 40.),
            ElementStyle {
                brush,
                stroke: 0x2467bc,
                stroke_width: 6.,
                opacity: 0.8,
                ..Default::default()
            },
        );
        e.seed = 42;
        scene.add(e);
    }
    let a = scene.add(Element::new_note_card(
        WPoint::new(10., 10.),
        KnowledgeAnchor::MarkdownQuote {
            path: "Note.md".into(),
            quote: "Folio 画布反链验收".into(),
            occurrence: 0,
            heading_path: vec![],
            line_hint: None,
        },
        Some("移动这张卡片，检查箭头起点。".into()),
        ElementStyle::default(),
    ));
    let b = scene.add(Element::new_note_card(
        WPoint::new(560., 10.),
        KnowledgeAnchor::PdfAnnotation {
            path: "Paper.pdf".into(),
            annotation_id: 1,
            page: 1,
            quote: "Folio".into(),
            rects: vec![NormalizedRect {
                x: 0.05882353,
                y: 0.03156566,
                w: 0.03594771,
                h: 0.01010101,
            }],
        },
        Some("打开第一页批注，检查反链。".into()),
        ElementStyle::default(),
    ));
    scene.add(Element::from_absolute_points(
        |points| ElementKind::Arrow {
            points,
            start_arrowhead: false,
            end_arrowhead: true,
            start_binding: Some(EndpointBinding {
                element_id: a,
                rel_x: 1.,
                rel_y: 0.5,
            }),
            end_binding: Some(EndpointBinding {
                element_id: b,
                rel_x: 0.,
                rel_y: 0.5,
            }),
        },
        vec![
            scene.get(a).unwrap().bounds.anchor_point(1., 0.5),
            scene.get(b).unwrap().bounds.anchor_point(0., 0.5),
        ],
        ElementStyle::default(),
    ));
    write("01-Links.canvas", &scene, 0.85);
    fs::write(dir.join("Note.md"), "# Phase 3\n\nFolio 画布反链验收\n").unwrap();
}
