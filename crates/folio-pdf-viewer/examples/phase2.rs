use folio_pdf::*;
use std::{fmt::Write, hint::black_box, sync::Arc, time::Instant};

fn fixture() -> Vec<u8> {
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R /Outlines 3 0 R /Names << /Dests 4 0 R >> >>".to_owned(),
        format!(
            "<< /Type /Pages /Count 500 /Kids [{}] >>",
            (7..507).map(|i| format!("{i} 0 R ")).collect::<String>()
        ),
        "<< /Type /Outlines /First 507 0 R /Last 1506 0 R /Count 1000 >>".into(),
        format!(
            "<< /Names [{}] >>",
            (0..5000)
                .map(|i| format!("(d{i:04}) [{} 0 R /Fit] ", 7 + i % 500))
                .collect::<String>()
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
    ];
    let stream = format!(
        "BT /F 10 Tf 36 760 Td 14 TL {} ET",
        format!("({}) Tj T* ", "Folio paper ".repeat(9)).repeat(50)
    );
    objects.push(format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    ));
    for i in 0..500 {
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F 5 0 R >> >> /Contents 6 0 R /Annots [<< /Subtype /Link /Rect [36 755 60 775] /Dest [{} 0 R /Fit] >>] >>",7+(i+1)%500));
    }
    for i in 0..1000 {
        let next = if i == 999 {
            String::new()
        } else {
            format!("/Next {} 0 R", 508 + i)
        };
        objects.push(format!(
            "<< /Title (Chapter {i}) /Parent 3 0 R /Dest (d{:04}) {next} >>",
            4000 + i
        ));
    }
    let mut pdf = String::from("%PDF-1.7\n");
    let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for (i, obj) in objects.iter().enumerate() {
        writeln!(xref, "{:010} 00000 n ", pdf.len()).unwrap();
        writeln!(pdf, "{} 0 obj\n{obj}\nendobj", i + 1).unwrap();
    }
    format!(
        "{pdf}{xref}trailer\n<< /Root 1 0 R /Size {} >>\nstartxref\n{}\n%%EOF\n",
        objects.len() + 1,
        pdf.len()
    )
    .into_bytes()
}

fn main() {
    let bytes = Arc::new(fixture());
    std::fs::write("target/phase2.pdf", &*bytes).unwrap();
    let t = Instant::now();
    let p = prepare(bytes, "").ok().unwrap();
    println!("prepare {:?}", t.elapsed());
    assert_eq!(p.toc.len(), 1000);
    assert!(
        p.toc
            .iter()
            .enumerate()
            .all(|(i, x)| x.page == Some(i % 500))
    );
    let pt = extract_page_text(&p.doc, 0).unwrap();
    let t = Instant::now();
    let m = pt.find_matches("o");
    println!("search {} {:?}", m.len(), t.elapsed());
    assert_eq!(m.len(), 900);
    let t = Instant::now();
    let mut extractor = TextExtractor::new(&p.doc);
    let index: Vec<_> = (0..500)
        .map(|i| extractor.search_text(i).unwrap())
        .collect();
    println!("extract {:?}", t.elapsed());
    let t = Instant::now();
    let count: usize = index.iter().map(|s| s.matches("o").count()).sum();
    println!("warm search {count} {:?}", t.elapsed());
    assert_eq!(count, 450000);
    let t = Instant::now();
    let tops = folio_pdf_viewer::PageTops::new(&p.dims, 612.);
    for i in 0..100000 {
        black_box(tops.window((i % 500) as f32 * 800., 900.));
    }
    println!("window {:?}", t.elapsed());
    let t = Instant::now();
    for i in 1..201 {
        black_box(pt.drag_contours(1000, 1000 + i, 612., 792.));
    }
    println!("drag {:?}", t.elapsed());
    let t = Instant::now();
    for i in 1..201 {
        let (s, obstacles) = pt
            .select_range_with_obstacles(1000, 1000 + i, 612., 792.)
            .unwrap();
        black_box(build_highlight_silhouette(
            &s.rects,
            612.,
            792.,
            Some(pt.median_em() * 792.),
            &obstacles,
        ));
    }
    println!("full selection + contours {:?}", t.elapsed());
    // Replay a one-pixel mouse sweep at 2x display width. Measure both event
    // policies on the same engine so the effect of coalescing is isolated.
    for coalesce in [false, true] {
        let t = Instant::now();
        let mut last = None;
        let mut block = None;
        let mut line = None;
        let mut paints = 0;
        for x in 72..1072 {
            let point = NormPoint {
                x: x as f32 / 1224.,
                y: 28. / 792.,
            };
            let caret = pt.resolve_caret(point, block, line).unwrap();
            block = Some(caret.block_id);
            line = Some(caret.line_id);
            if coalesce && last == Some(caret.run_index) {
                continue;
            }
            last = Some(caret.run_index);
            paints += 1;
            if coalesce {
                black_box(pt.drag_contours(0, caret.run_index, 1224., 1584.));
            } else {
                let (s, ob) = pt
                    .select_range_with_obstacles(0, caret.run_index, 1224., 1584.)
                    .unwrap();
                black_box(build_highlight_silhouette(
                    &s.rects,
                    1224.,
                    1584.,
                    Some(pt.median_em() * 1584.),
                    &ob,
                ));
            }
        }
        println!(
            "sweep coalesce={coalesce} paints={paints} {:?}",
            t.elapsed()
        );
    }
    let t = Instant::now();
    let raster = Rasterizer::new(&p.doc);
    for i in 0..8 {
        let (_, _, pixels) = raster.render(i, 3.).unwrap();
        black_box(pixels);
    }
    println!("raster {:?}", t.elapsed());
}
