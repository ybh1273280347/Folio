use folio_canvas::{Element, Scene};
use folio_canvas::{
    render::{self, cache::RenderCache, rough},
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
    samples.sort();
    let total: Duration = samples.iter().sum();
    println!(
        "{name} n={n} total={total:?} mean={:?} p50={:?} p95={:?}",
        total / n as u32,
        samples[n / 2],
        samples[n * 95 / 100]
    );
}

struct Bench;
impl Render for Bench {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn main() {
    let stage = std::env::args().nth(1).unwrap_or_default();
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
    if stage.is_empty() || stage == "b" {
        let mut e = Arc::new((*scene.elements()[0]).clone());
        let cache = RenderCache::new();
        let mut camera = Camera::default();
        let mut last = cache.geometry(&e);
        for mode in ["still", "move", "zoom", "width"] {
            let mut hits = 0;
            measure(mode, 100, |_| {
                match mode {
                    "move" => Arc::make_mut(&mut e).translate(1., 0.),
                    "zoom" => camera.zoom += 0.001,
                    "width" => Arc::make_mut(&mut e).style.stroke_width += 0.01,
                    _ => (),
                }
                let (geom, paths) = cache.paths(&e, &camera, point(px(0.), px(0.)), 1., e.style.stroke);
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
    let file = SceneFile::new(&scene, Camera::default(), true, None);
    let json = file.to_json_pretty().unwrap();
    println!("bytes={}", json.len());
    measure("commit", 10, |_| {
        SceneFile::new(&scene, Camera::default(), true, None)
            .to_json_pretty()
            .unwrap()
    });
    measure("parse", 10, |_| SceneFile::parse(&json).unwrap());
    for n in [500, 2000, 5000] {
        let mut ink = ink::InkCollector::new(1., true);
        measure("preview", n, |i| {
            ink.push_at(
                WPoint::new(i as f64 * 3., (i % 17) as f64),
                i as f64 * 4.,
                None,
            );
            let widths = ink.widths().to_vec();
            let mut el = Element::from_absolute_points(
                |points| ElementKind::Freedraw { points, widths },
                ink.points().to_vec(),
                ElementStyle::default(),
            );
            el.seed = 42;
            rough::world_geometry(&el)
        });
    }
    for (w, z) in [(1920., 1.), (2560., 0.8)] {
        let viewport = Bounds::new(point(px(0.), px(0.)), size(px(w), px(w * 0.5625)));
        measure("grid", 60, |_| {
            render::dot_grid(
                &Camera {
                    zoom: z,
                    ..Default::default()
                },
                viewport,
                black(),
            )
        });
    }
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        let open = gpui_kit::open_window(
            WindowOptions {
                show: false,
                focus: false,
                ..Default::default()
            },
            cx,
            |window, cx| {
                for n in [16, 64, 256] {
                    let s = "画布 Folio abc e\u{301} 🖊️ ".repeat(n);
                    println!("chars={}", s.chars().count());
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
                cx.new(|_| Bench)
            },
        );
        cx.spawn(async move |cx| {
            let _window = open.await.unwrap();
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
