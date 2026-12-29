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
    for i in 0..500 {
        black_box(extractor.extract(i).unwrap().into_search_text());
    }
    println!("extract {:?}", t.elapsed());
    let t = Instant::now();
    let tops = folio_pdf_viewer::PageTops::new(&p.dims, 612.);
    for i in 0..100000 {
        black_box(tops.window(
            (i % 500) as f32 * 800.,
            900.,
        ));
    }
    println!("window {:?}", t.elapsed());
    let t = Instant::now();
    for i in 1..201 {
        black_box(
            pt.select_range_with_obstacles(1000, 1000 + i, 612., 792.)
                .unwrap(),
        );
    }
    println!("drag {:?}", t.elapsed());
    let t = Instant::now();
    for i in 0..8 {
        let (_, _, pixels) = rasterize_page_bgra(&p.doc, i, 3.).unwrap();
        black_box(pixels);
    }
    println!("raster {:?}", t.elapsed());
}
