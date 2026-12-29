//! Compare retained history memory and recording time with an identical edit sequence.
use folio_canvas::{Element, ElementKind, ElementStyle, History, Scene, TextAlign, WBounds, WPoint};
use std::time::Instant;

fn main() {
    let mut scene = Scene::new();
    let mut history = History::new();
    let moving = scene.add(Element::new(
        ElementKind::Rectangle,
        WBounds::new(0.0, 0.0, 80.0, 60.0),
        ElementStyle::default(),
    ));
    for i in 0..256 {
        scene.add(Element::new(
            ElementKind::Freedraw {
                points: (0..512).map(|x| WPoint::new(x as f64, (x % 32) as f64)).collect(),
                widths: vec![1.0; 512],
            },
            WBounds::new(0.0, i as f64, 511.0, 31.0),
            ElementStyle::default(),
        ));
        scene.add(Element::new_text(
            WPoint::new(0.0, i as f64),
            "画布历史".repeat(512),
            16.0,
            String::new(),
            TextAlign::Left,
            ElementStyle::default(),
        ));
    }
    let sample = std::env::args().any(|arg| arg == "--sample");
    let mut elapsed = std::time::Duration::ZERO;
    for step in 0..=100 {
        if sample && matches!(step, 0 | 100) {
            println!("step={step}");
            std::io::stdin().read_line(&mut String::new()).unwrap();
        }
        if step < 100 {
            let start = Instant::now();
            history.record(&scene);
            scene.translate_selection(&[moving], 1.0, 0.0);
            elapsed += start.elapsed();
        }
    }
    let start = Instant::now();
    for _ in 0..100 {
        assert!(history.undo(&mut scene));
    }
    assert_eq!(scene.get(moving).unwrap().bounds.x, 0.0);
    for _ in 0..100 {
        assert!(history.redo(&mut scene));
    }
    assert_eq!(scene.get(moving).unwrap().bounds.x, 100.0);
    println!("record_move={elapsed:?} undo_redo={:?}", start.elapsed());
}
