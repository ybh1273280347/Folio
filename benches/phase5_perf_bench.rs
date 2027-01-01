//! Phase 5 performance benchmark (Database `.base`, Knowledge Graph, LaTeX / SyncTeX,
//! and cross-module metadata SQLite / session / file-watcher self-echo infrastructure).
//!
//! Run with:
//! `cargo build --locked --release -j 4 --example phase5_perf_bench`
//! `target/release/examples/phase5_perf_bench.exe [a|b|c|d|frames]`

#![allow(dead_code, unused_imports, unused_variables, clippy::all)]

#[path = "../src/i18n/mod.rs"]
mod i18n;
#[path = "../src/model/mod.rs"]
mod model;
#[path = "../src/files/mod.rs"]
mod files;
#[path = "../src/storage.rs"]
mod storage;
#[path = "../src/tags/mod.rs"]
mod tags;
#[path = "../src/theme.rs"]
mod theme;
#[path = "../src/ui/mod.rs"]
mod ui;
#[path = "../src/markdown/links.rs"]
pub(crate) mod markdown_links_impl;
#[path = "../src/markdown/frontmatter/sync.rs"]
pub(crate) mod markdown_frontmatter_sync;
mod markdown {
    pub(crate) use crate::markdown_links_impl as links;
    pub mod frontmatter {
        pub(crate) use crate::markdown_frontmatter_sync::{
            build_new_markdown_with_frontmatter, extract_properties, extract_tags,
            remove_property_in_markdown, set_property_in_markdown, update_tags_in_markdown,
        };
    }
}
#[path = "../src/canvas"]
mod canvas {
    pub mod draft;
    pub mod index;
}
#[path = "../src/database/mod.rs"]
mod database;
#[path = "../src/graph/mod.rs"]
mod graph;
#[path = "../src/graph/pane/geometry.rs"]
mod graph_geometry;
#[path = "../src/workspace/documents/self_echo.rs"]
mod self_echo;

use database::{
    model::{
        BaseDocument, BuiltInColumn, ColumnKey, DocumentRow, SortRule, folder_from_rel_path,
        title_from_rel_path,
    },
    query::execute_query,
    store as db_store,
};
use files::{FileKind, ProjectFile};
use folio_graph::{
    GraphBuilder, GraphColorMode, GraphEdgeKind, GraphFilter, GraphNodeKind, GraphSimulation,
    GraphSnapshot,
};
use folio_latex_core::{
    UiLang, completion, editing,
    index::{CitationEntry, Heading, LabelEntry, LabelKind, MacroDef, ProjectIndex},
    synctex::{self, SyncTexContext},
};
use folio_properties::{CellValue, PropertySchema, PropertyType};
use gpui_kit::{
    component::input::{Rope, RopeExt as _},
    prelude::*,
    *,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    hint::black_box,
    io::Write as _,
    path::Path,
    rc::Rc,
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
        total / n.max(1) as u32,
        samples[n / 2],
        samples[(n * 95 / 100).min(n.saturating_sub(1))]
    );
    let _ = std::io::stdout().flush();
}

struct XorShift64(u64);

impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

/// Write a valid RFC 1952 gzip stream using uncompressed DEFLATE stored blocks
/// so `flate2::read::MultiGzDecoder` exercises real gzip framing & CRC verification
/// without adding a direct `flate2` dependency to the root crate.
fn write_gzip_stored(path: &Path, data: &[u8]) {
    let mut out = Vec::with_capacity(data.len() + (data.len() / 65535 + 1) * 5 + 18);
    // GZIP header: ID1, ID2, CM=8(deflate), FLG=0, MTIME=0, XFL=0, OS=255
    out.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xff]);
    if data.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xff, 0xff]);
    } else {
        let mut chunks = data.chunks(65535).peekable();
        while let Some(chunk) = chunks.next() {
            let bfinal = u8::from(chunks.peek().is_none());
            out.push(bfinal); // BTYPE = 00 (stored)
            let len = chunk.len() as u16;
            let nlen = !len;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&nlen.to_le_bytes());
            out.extend_from_slice(chunk);
        }
    }
    let crc = crc32_ieee(data);
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    std::fs::write(path, out).expect("write gzip");
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

// ============================================================================
// Stage 5A: Document Database (.base)
// ============================================================================

fn build_db_rows(count: usize) -> (Vec<DocumentRow>, BaseDocument) {
    let mut rng = XorShift64(0x5EED_F010_0005_000A);
    let base_ms: i64 = 1_760_000_000_000;
    let day_ms: i64 = 86_400_000;
    let statuses = ["待读", "精读中", "已读", "归档"];
    let folders = [
        "papers/ml",
        "papers/systems",
        "papers/math",
        "notes/daily",
        "notes/ideas",
        "drafts/icml",
    ];
    let mut rows = Vec::with_capacity(count);
    for i in 0..count {
        let day_offset = (rng.next() % 30) as i64;
        let sub_day = (rng.next() % (day_ms as u64)) as i64;
        let folder = folders[(rng.next() as usize) % folders.len()];
        let rel = format!("{folder}/Doc_{:05}_{}.md", (rng.next() % 99999), i);
        let mut props = BTreeMap::new();
        props.insert(
            "status".to_owned(),
            CellValue::Text(statuses[(rng.next() as usize) % statuses.len()].to_owned()),
        );
        props.insert(
            "rating".to_owned(),
            CellValue::Number(((rng.next() % 50) as f64) / 10.0),
        );
        rows.push(DocumentRow {
            title: title_from_rel_path(&rel),
            folder: folder_from_rel_path(&rel),
            kind: FileKind::Markdown,
            modified_ms: base_ms - day_offset * day_ms + sub_day,
            tags: vec![format!("tag-{}", i % 12)],
            backlinks: (rng.next() % 40) as usize,
            properties: props,
            path: rel,
        });
    }
    let mut doc = BaseDocument::default_for_folder(None);
    doc.properties.push(PropertySchema::new("status", PropertyType::Select));
    doc.properties.push(PropertySchema::new("rating", PropertyType::Number));
    (rows, doc)
}

fn run_stage_a() {
    println!("=== Stage 5A: Document Database (.base) ===");
    let (rows, doc) = build_db_rows(10_000);
    let default_view = doc.views[0].clone();
    let quick = BTreeMap::new();

    measure("5a_query_default_sort_10k", 5, |_| {
        let res = execute_query(&rows, &doc, &default_view, "", &quick);
        res.groups[0].row_indices[0]
    });

    let mut multi_view = default_view.clone();
    multi_view.sorts = vec![
        SortRule {
            column: ColumnKey::Property("status".into()),
            descending: false,
        },
        SortRule {
            column: ColumnKey::Property("rating".into()),
            descending: true,
        },
        SortRule {
            column: ColumnKey::BuiltIn(BuiltInColumn::Title),
            descending: false,
        },
    ];
    measure("5a_query_multi_sort_10k", 5, |_| {
        let res = execute_query(&rows, &doc, &multi_view, "", &quick);
        res.groups[0].row_indices[0]
    });

    // Build 1,000 realistic ~16 KiB Markdown files (50% with frontmatter, 50% plain body).
    let dir = tempfile::tempdir().expect("tempdir 5a");
    let root = dir.path();
    let notes = root.join("notes");
    std::fs::create_dir_all(&notes).expect("mkdir notes");
    let filler = "这是一段用于测试数据库扫描与 YAML Frontmatter 解析性能的正文段落，包含公式 $E=mc^2$ 与常规中文内容。\n".repeat(130);
    let mut project_files = Vec::with_capacity(1_000);
    for i in 0..1_000 {
        let rel = format!("notes/doc_{i:04}.md");
        let content = if i % 2 == 0 {
            format!("---\nstatus: 已读\nrating: {}\nauthor: Researcher {i}\n---\n\n# Doc {i}\n\n{filler}", (i % 5) + 1)
        } else {
            format!("# Plain Doc {i}\n\n{filler}")
        };
        std::fs::write(root.join(&rel), content).expect("write md");
        project_files.push(ProjectFile {
            path: rel,
            kind: FileKind::Markdown,
        });
    }
    let tags = tags::Snapshot::default();
    let empty_drafts: BTreeMap<String, &str> = BTreeMap::new();

    measure("5a_scan_cold_1000_md", 3, |iter| {
        let db = root.join(".folio").join(format!("cold_{iter}.sqlite3"));
        db_store::scan_workspace(root, &db, &project_files, &empty_drafts, &tags)
            .expect("cold scan")
            .len()
    });

    let warm_db = storage::project_metadata_path(root);
    let _ = db_store::scan_workspace(root, &warm_db, &project_files, &empty_drafts, &tags)
        .expect("seed warm");
    measure("5a_scan_warm_1000_md", 5, |_| {
        db_store::scan_workspace(root, &warm_db, &project_files, &empty_drafts, &tags)
            .expect("warm scan")
            .len()
    });

    // Phase 5A single-file edit refresh uses incremental `scan_single_file` instead of full scan.
    let edited_file = project_files[0].clone();
    measure("5a_single_file_edit_refresh_1000", 5, |iter| {
        let draft = format!("---\nstatus: 精读中\nrating: {}\n---\n\n# Edited {iter}\n", iter + 1);
        db_store::scan_single_file(root, &warm_db, &edited_file, Some(&draft), &tags, Some(2))
            .expect("single file refresh")
            .properties
            .len()
    });
}

// ============================================================================
// Stage 5B: Knowledge Graph
// ============================================================================

fn build_graph_fixture(node_count: usize, edge_count: usize) -> GraphSnapshot {
    let mut rng = XorShift64(0x5EED_F010_0005_000B);
    let folders = ["algebra", "analysis", "geometry", "systems", "ml"];
    let mut builder = GraphBuilder::default();
    for i in 0..node_count {
        let folder = folders[i % folders.len()];
        let path = format!("{folder}/note_{i:04}.md");
        let label = format!("Note {i:04} · {}", folder);
        let kind = if i % 20 == 0 {
            GraphNodeKind::Canvas
        } else {
            GraphNodeKind::Markdown
        };
        builder.ensure_node(&path, |_| (kind, label, vec![(folder.to_owned(), (i % 6) as u8)]));
    }
    for e in 0..edge_count {
        // Dense intra-cluster edges + sparse cross-cluster links.
        let src = (rng.next() as usize) % node_count;
        let dst = if e % 5 != 0 {
            let cluster = src % folders.len();
            let member = (rng.next() as usize) % (node_count / folders.len());
            (member * folders.len() + cluster).min(node_count - 1)
        } else {
            (rng.next() as usize) % node_count
        };
        if src != dst {
            builder.add_edge(
                src,
                dst,
                if e % 12 == 0 {
                    GraphEdgeKind::CanvasAnchor
                } else {
                    GraphEdgeKind::MarkdownLink
                },
                format!("link-{e}"),
                Some((e % 80) + 1),
                None,
            );
        }
    }
    builder.finish()
}

fn run_stage_b() {
    println!("=== Stage 5B: Knowledge Graph ===");
    let snap = build_graph_fixture(1_000, 3_000);
    let filter = GraphFilter::default();
    let visible = snap.compute_visible(&filter);

    measure("5b_layout_init_1000_clustered", 3, |_| {
        let sim = GraphSimulation::new(&snap, &visible, GraphColorMode::Folder);
        sim.positions.len()
    });

    let mut sim = GraphSimulation::new(&snap, &visible, GraphColorMode::Folder);
    sim.reheat(1.0);
    measure("5b_layout_step_1000_clustered", 30, |_| {
        sim.reheat(0.8);
        sim.step(&snap, &visible, GraphColorMode::Folder, 0.016)
    });

    // Edge hit testing across 3,000 edges (mirrors GraphPane::hit_test_edge).
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(900.), px(720.)));
    let camera = graph_geometry::Camera {
        pan_x: 450.0,
        pan_y: 360.0,
        zoom: 1.1,
    };
    let mut layout = GraphSimulation::new(&snap, &visible, GraphColorMode::Folder);
    let initial = layout.positions.clone();
    layout.warmup_steps(&snap, &visible, GraphColorMode::Folder, folio_graph::DEFAULT_WARMUP_STEPS);
    let fixed = (0..snap.nodes.len())
        .map(|i| ((i % 40) as f32 * 32. - 624., (i / 40) as f32 * 32. - 384.))
        .collect::<Vec<_>>();
    let hit = |positions: &[(f32, f32)], i: usize, coarse: bool| {
        let cursor = point(px(120.0 + (i as f32 * 13.0) % 660.0), px(90.0 + (i as f32 * 19.0) % 540.0));
        let mut best: Option<(usize, f32)> = None;
        let mut candidates = 0;
        for &ei in &visible.visible_edges {
            let edge = &snap.edges[ei];
            let p0 = positions[edge.source];
            let p1 = positions[edge.target];
            if coarse && !graph_geometry::edge_coarse_hit_possible(cursor, p0, p1, &camera, bounds, 7.5) {
                continue;
            }
            candidates += 1;
            let bidir = visible.directed_pairs.contains(&(edge.target, edge.source));
            let Some(curve) = graph_geometry::compute_edge_screen_curve(p0, p1, bidir, &camera, bounds) else {
                continue;
            };
            if let Some(dist_sq) = graph_geometry::point_to_cubic_bezier_dist_sq(cursor, &curve, 7.5)
                && best.is_none_or(|(_, d)| dist_sq < d)
            {
                best = Some((ei, dist_sq));
            }
        }
        (best.map(|(ei, _)| ei), candidates)
    };
    for (label, positions) in [
        ("step30", &sim.positions), ("fixed", &fixed), ("initial", &initial),
        ("warm48", &layout.positions),
    ] {
        let mut hits = 0;
        let mut candidates = 0;
        measure(&format!("5b_edge_{label}"), 50, |i| {
            let (edge, count) = hit(positions, i, true);
            hits += usize::from(edge.is_some());
            candidates += count;
            edge
        });
        println!("{label} edges={} candidates={candidates} hits={hits}", visible.visible_edges.len());
    }
    let expected = (0..50).map(|i| hit(&fixed, i, true).0).collect::<Vec<_>>();
    measure("5b_edge_fixed_without_coarse", 50, |i| {
        assert_eq!(hit(&fixed, i, false).0, expected[i]);
    });
}

// ============================================================================
// Stage 5C: LaTeX Editing & SyncTeX
// ============================================================================

fn build_large_tex(lines: usize) -> String {
    let mut s = String::with_capacity(lines * 64);
    s.push_str("\\documentclass{article}\n\\usepackage{amsmath,amssymb,graphicx}\n");
    for i in 0..20 {
        let _ = writeln!(s, "\\newcommand{{\\vec{}}}{{\\mathbf{{{}}}}}", (b'a' + (i % 26) as u8) as char, (b'a' + (i % 26) as u8) as char);
    }
    s.push_str("\\begin{document}\n");
    let mut n = 25;
    let mut sec = 0;
    while n < lines {
        if n % 100 == 0 {
            sec += 1;
            let _ = writeln!(s, "\\section{{Section {sec}: Optimization & Analysis}}");
            let _ = writeln!(s, "\\label{{sec:s{sec}}}");
            n += 2;
        } else if n % 25 == 0 {
            let _ = writeln!(s, "% Comment block line 1 for section {sec}");
            let _ = writeln!(s, "% Comment block line 2 describing convergence");
            let _ = writeln!(s, "% Comment block line 3 describing bounds");
            let _ = writeln!(s, "\\begin{{equation}}");
            let _ = writeln!(s, "  \\label{{eq:e{n}}}");
            let _ = writeln!(s, "  \\sum_{{i=1}}^{{n}} \\alpha_i x_i = \\int_0^1 f(t)\\,dt");
            let _ = writeln!(s, "\\end{{equation}}");
            n += 7;
        } else {
            let _ = writeln!(
                s,
                "In line {n}, we apply Lemma \\ref{{sec:s{}}} and cite \\cite{{paper2025a}} for smooth convergence.",
                sec.max(1)
            );
            n += 1;
        }
    }
    s.push_str("\\end{document}\n");
    s
}

fn build_project_index() -> (ProjectIndex, Vec<String>) {
    let mut idx = ProjectIndex::default();
    for i in 0..100 {
        idx.headings.push(Heading {
            level: (i % 3) as u8 + 1,
            title: format!("Section {i} Theoretical Framework"),
            path: format!("sections/ch{:02}.tex", i % 10),
            line: (i * 40 + 1) as u32,
            pdf_page: None,
        });
    }
    for i in 0..400 {
        idx.labels.push(LabelEntry {
            label: format!("eq:theorem_{i:03}"),
            kind: if i % 3 == 0 { LabelKind::Figure } else { LabelKind::Equation },
            title: format!("Theorem / Figure {i}"),
            path: format!("sections/ch{:02}.tex", i % 10),
            line: (i * 12 + 5) as u32,
            snippet: format!("\\label{{eq:theorem_{i:03}}}"),
            image_path: (i % 3 == 0).then(|| format!("figs/fig_{i:03}.pdf")),
            compiled_number: Some(format!("{}.{}", i / 10 + 1, i % 10 + 1)),
            compiled_page: Some(format!("{}", i / 6 + 1)),
        });
    }
    for i in 0..600 {
        idx.citations.push(CitationEntry {
            key: format!("smith202{}_{i:03}", i % 6),
            entry_type: "inproceedings".to_owned(),
            title: format!("Scalable Methods for Sparse Convex Problems Part {i}"),
            authors: "A. Smith, B. Zhang, C. Lee".to_owned(),
            year: format!("{}", 2018 + (i % 8)),
            venue: "NeurIPS".to_owned(),
            path: "refs.bib".to_owned(),
            line: (i * 8 + 1) as u32,
            arxiv_id: None,
            doi: None,
        });
    }
    for i in 0..60 {
        idx.macros.push(MacroDef {
            name: format!("\\op{:02}", i),
            arg_count: u8::from(i % 2 == 0),
            body: if i % 2 == 0 {
                format!("\\operatorname{{Op{i}}}(#1)")
            } else {
                format!("\\mathbb{{R}}^{{{i}}}")
            },
            path: "preamble.tex".to_owned(),
            line: (i + 1) as u32,
        });
    }
    let files: Vec<String> = (0..500)
        .map(|i| {
            if i % 3 == 0 {
                format!("figs/fig_{i:03}.pdf")
            } else {
                format!("sections/file_{i:03}.tex")
            }
        })
        .collect();
    (idx, files)
}

fn build_synthetic_synctex_text(root: &Path, pages: u32, records_per_page: u32) -> String {
    let mut s = String::with_capacity((pages * records_per_page) as usize * 32);
    s.push_str("SyncTeX Version:1\n");
    for tag in 1..=40u32 {
        let name = if tag == 1 {
            root.join("main.tex")
        } else {
            root.join(format!("sections/ch{:02}.tex", tag - 1))
        };
        let _ = writeln!(s, "Input:{tag}:{}", name.display());
    }
    s.push_str("Output:pdf\nMagnification:1000\nUnit:1\nX Offset:0\nY Offset:0\nContent:\n");
    for p in 1..=pages {
        let _ = writeln!(s, "{{{p}");
        let _ = writeln!(s, "[1,1:4736286,4736286:30000000,40000000,0");
        for r in 0..records_per_page {
            let tag = if r % 4 == 0 { 1 } else { 2 + (r % 38) };
            let line = (p - 1) * 80 + (r % 80) + 1;
            let h = 4_736_286 + (r % 10) * 1_800_000;
            let v = 6_000_000 + (r / 10) * 200_000;
            if r % 5 == 0 {
                let _ = writeln!(s, "({tag},{line}:{h},{v}:3000000,786432,196608");
                let _ = writeln!(s, "h{tag},{line}:{h},{v}:1200000,786432,196608");
                let _ = writeln!(s, "k{tag},{line}:{h},{v}:150000");
                s.push_str(")\n");
            } else {
                let _ = writeln!(s, "x{tag},{line}:{h},{v}");
            }
        }
        s.push_str("]\n");
        let _ = writeln!(s, "}}{p}");
    }
    s.push_str("Postamble:\nCount:0\nPost scriptum:\n");
    s
}

fn run_stage_c() {
    println!("=== Stage 5C: LaTeX Editing & SyncTeX ===");
    let tex_src = build_large_tex(5_000);
    measure("5c_folding_5000_lines", 10, |_| {
        editing::folding_ranges(&tex_src).len()
    });

    // Completion on a 5,000-line Rope + realistic Arc<ProjectIndex> (Phase 5C line-sliced + Arc).
    let mut comp_src = tex_src.clone();
    comp_src.push_str("\nWe cite \\cite{smith202");
    let rope = Rope::from(comp_src.as_str());
    let offset = rope.len();
    let (index, proj_files) = build_project_index();
    let index_arc = Arc::new(index);
    let files_arc = Arc::new(proj_files);
    measure("5c_completion_5000_lines", 50, |_| {
        let pos = rope.offset_to_position(offset);
        let line_start = rope.line_start_offset(pos.line as usize);
        let line_slice = rope.slice(line_start..offset);
        let line_prefix = line_slice
            .as_str()
            .map(std::borrow::Cow::Borrowed)
            .unwrap_or_else(|| std::borrow::Cow::Owned(line_slice.to_string()));
        let idx = Arc::clone(&index_arc);
        let files = Arc::clone(&files_arc);
        completion::complete_at_localized(&line_prefix, line_prefix.len(), &idx, &files, UiLang::Zh)
            .len()
    });

    let formula = r"\op00{x} + \op01 + \op02{y} + \op03 + \sum_{k=1}^n \op04{k} \cdot \op05";
    measure("5c_macro_expand_60x60", 5, |_| {
        // Phase 5C caches expanded macro output once per (formula, index_version) instead of 60× per hover.
        let cached = editing::expand_macros(formula, &index_arc.macros);
        let mut total = 0usize;
        for _ in 0..60 {
            total += black_box(cached.as_str()).len();
        }
        total
    });

    // Synthetic 60-page × 1,000-group (~120k lines) .synctex.gz
    let dir = tempfile::tempdir().expect("tempdir 5c");
    let root = dir.path();
    std::fs::create_dir_all(root.join("sections")).expect("mkdir sections");
    std::fs::write(root.join("main.tex"), &tex_src).expect("write main.tex");
    for tag in 1..40 {
        std::fs::write(root.join(format!("sections/ch{tag:02}.tex")), "line 1\nline 2\n")
            .expect("write sub tex");
    }
    let synctex_text = build_synthetic_synctex_text(root, 60, 1_000);
    let gz_path = root.join("main.synctex.gz");
    write_gzip_stored(&gz_path, synctex_text.as_bytes());
    let ctx = SyncTexContext {
        project_root: root.to_path_buf(),
        compile_dir: root.to_path_buf(),
        pdf_path: root.join("main.pdf"),
        synctex_map: gz_path.clone(),
    };
    println!(
        "5c_synctex_fixture_bytes raw={} gz={}",
        synctex_text.len(),
        std::fs::metadata(&gz_path).unwrap().len()
    );

    // 20-line selection forward search (cold = fresh file path each iter; warm = repeated on same file).
    measure("5c_synctex_gz_forward_20lines_cold", 3, |iter| {
        let cold_gz = root.join(format!("cold_{iter}.synctex.gz"));
        std::fs::copy(&gz_path, &cold_gz).expect("copy gz");
        let cold_ctx = SyncTexContext {
            project_root: root.to_path_buf(),
            compile_dir: root.to_path_buf(),
            pdf_path: root.join("main.pdf"),
            synctex_map: cold_gz,
        };
        synctex::forward_search_lines(&cold_ctx, "main.tex", 2405, 2424, 1)
            .map(|v| v.len())
            .unwrap_or(0)
    });

    measure("5c_synctex_gz_forward_20lines_warm", 10, |_| {
        synctex::forward_search_lines(&ctx, "main.tex", 2405, 2424, 1)
            .map(|v| v.len())
            .unwrap_or(0)
    });

    measure("5c_synctex_gz_inverse_warm", 10, |iter| {
        let page = 15 + (iter as u32 % 30);
        synctex::inverse_search(&ctx, page, 150.0, 260.0)
            .map(|t| t.line)
            .unwrap_or(0)
    });

    let heading_queries: Vec<(String, u32)> = (0..60)
        .map(|i| ("main.tex".to_owned(), (i * 80 + 5) as u32))
        .collect();
    measure("5c_synctex_gz_heading_pages", 5, |_| {
        synctex::resolve_heading_pages(&ctx, &heading_queries)
            .into_iter()
            .flatten()
            .count()
    });
}

// ============================================================================
// Stage 5D: Metadata SQLite Pool + Session Save + Self-Echo Overhead
// ============================================================================

fn run_stage_d() {
    println!("=== Stage 5D: Metadata SQLite + Session Save + Self-Echo ===");
    let dir = tempfile::tempdir().expect("tempdir 5d");
    let root = dir.path();
    std::fs::create_dir_all(root.join("notes")).expect("mkdir notes");
    let md_path = root.join("notes/alpha.md");
    let md_text = "# Alpha\n\nSee [Beta](beta.md) and [Gamma](gamma.md).\n";
    std::fs::write(&md_path, md_text).expect("write alpha.md");
    std::fs::write(root.join("notes/beta.md"), "# Beta\n").expect("write beta.md");

    let db_path = storage::project_metadata_path(root);
    let tag_store = tags::Store::project(root);
    let _ = tag_store
        .change(tags::Change::Create {
            name: "Research",
            paths: &["notes/alpha.md".to_owned()],
            color: 1,
        })
        .expect("create tag");
    let _ = markdown::links::sync_markdown_links(&db_path, "notes/alpha.md", md_text, &md_path);
    let _ = db_store::save_instant_view(root, "folder:", r#"{"version":1,"source":{},"properties":[],"views":[]}"#);

    measure("5d_metadata_mixed_ops_200", 3, |iter| {
        let mut count = 0usize;
        for i in 0..40 {
            let text = format!("# Alpha {iter}-{i}\n\nSee [Beta](beta.md) and [Gamma](gamma.md).\n");
            let _ = markdown::links::sync_markdown_links(&db_path, "notes/alpha.md", &text, &md_path);
            count += markdown::links::backlinks_for(&db_path, "notes/beta.md")
                .map(|v| v.len())
                .unwrap_or(0);
            count += canvas::index::backlinks_for(&db_path, "notes/beta.md").len();
            count += tag_store.snapshot().map(|s| s.tags.len()).unwrap_or(0);
            count += usize::from(
                db_store::load_instant_view_with_db(&db_path, "folder:")
                    .ok()
                    .flatten()
                    .is_some(),
            );
        }
        count
    });

    // Session save benchmark in isolated FOLIO_USER_DATA.
    let user_data = dir.path().join("user_data");
    std::fs::create_dir_all(&user_data).expect("mkdir user_data");
    // SAFETY: single-threaded benchmark process before spawning threads.
    unsafe {
        std::env::set_var("FOLIO_USER_DATA", &user_data);
    }
    let session = model::WorkspaceSession {
        tabs: (0..20).map(|i| format!("notes/tab_{i:02}.md")).collect(),
        active: "notes/tab_00.md".to_owned(),
        reading_panes: vec!["notes/ref.pdf".to_owned()],
        collapsed_folders: Some((0..120).map(|i| format!("folder_{i:03}")).collect()),
    };
    measure("5d_session_save_30", 3, |_| {
        for i in 0..30 {
            let mut s = session.clone();
            s.active = format!("notes/tab_{:02}.md", i % 20);
            storage::queue_workspace_session("proj-bench", Some(s));
        }
        storage::flush_pending_workspace_sessions().expect("flush coalesced sessions");
        30usize
    });

    // Self-echo overhead benchmark: 10,000 tracked project paths + 64 KiB saved file.
    let big_md_path = root.join("notes/big.md");
    let big_md = "Self-echo benchmark paragraph with markdown text.\n".repeat(1_300);
    std::fs::write(&big_md_path, &big_md).expect("write big.md");
    let tree_files: Vec<ProjectFile> = (0..10_000)
        .map(|i| ProjectFile {
            path: format!("dir_{:02}/sub_{:02}/file_{i:05}.md", i % 20, (i / 20) % 20),
            kind: FileKind::Markdown,
        })
        .collect();
    let mut echo_tracker = self_echo::SelfEchoTracker::default();
    echo_tracker.record_write(&big_md_path);
    measure("5d_self_echo_10k_paths", 20, |_| {
        // Phase 5D: SelfEchoTracker verifies exact (mtime_ns, size) and short-circuits
        // before cloning 10k tree paths or running SHA-256 read_document_at.
        let mut batch = BTreeSet::from([big_md_path.clone()]);
        if echo_tracker.filter_confirmed_echoes(&mut batch) {
            return 1usize;
        }
        let prev: BTreeSet<String> = tree_files.iter().map(|f| f.path.clone()).collect();
        let disk = files::read_document_at(&big_md_path).expect("read doc");
        prev.len() + disk.revision.len()
    });
    storage::close_metadata_db(&db_path);
}

// ============================================================================
// Stage frames: GPUI Native Rendering (5A Database Ctrl+A + 5B Graph Pane)
// ============================================================================

fn run_stage_frames() {
    println!("=== Stage 5A+5B GPUI Native Frames ===");
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        let opening = gpui_kit::open_window(
            WindowOptions {
                focus: false,
                show: true,
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(40.), px(40.)),
                    size(px(960.), px(720.)),
                ))),
                ..Default::default()
            },
            cx,
            |window, cx| {
                let (rows, doc) = build_db_rows(10_000);
                let rows = Arc::new(rows);
                let pane = cx.new(|cx| {
                    let mut pane = database::DatabasePane::new_instant(
                        "folder:".into(),
                        "All".into(),
                        None,
                        doc,
                        window,
                        cx,
                    );
                    pane.set_snapshot(rows.clone(), Vec::new(), Vec::new(), Vec::new(), cx);
                    pane.selected_rows = rows.iter().map(|r| r.path.clone()).collect();
                    pane
                });
                pane
            },
        );
        cx.spawn(async move |cx| {
            // --- 5A: DatabasePane 10k rows Ctrl+A scroll frames ---
            let (db_window, db_pane) = opening.await.expect("open db window");
            let _ = db_window.update(cx, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
            let mut db_samples = Vec::with_capacity(20);
            for frame in 0..20 {
                let y_offset = -((frame as f32) * 320.0);
                let _ = db_pane.update(cx, |pane, cx| {
                    pane.table_scroll.set_offset(point(px(0.), px(y_offset)));
                    cx.notify();
                });
                let dt = db_window
                    .update(cx, |_, window, cx| {
                        let start = Instant::now();
                        window.refresh();
                        window.draw(cx).clear(cx);
                        start.elapsed()
                    })
                    .expect("draw db frame");
                db_samples.push(dt);
            }
            let anchors_len = db_pane.read_with(cx, |pane, _| pane.anchors.borrow().len());
            db_samples.sort();
            let total: Duration = db_samples.iter().sum();
            println!(
                "5a_gpui_db_ctrl_a_frames n=20 total={total:?} mean={:?} p50={:?} p95={:?} anchors_len={anchors_len}",
                total / 20,
                db_samples[10],
                db_samples[19]
            );
            let _ = std::io::stdout().flush();

            // --- 5B: GraphPane 1,200 nodes / 2,800 edges zoomed frames + MouseMove ---
            let snap = Arc::new(build_graph_fixture(1_200, 2_800));
            let graph_opening = cx.update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        focus: false,
                        show: true,
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(60.), px(60.)),
                            size(px(960.), px(720.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    move |window, cx| {
                        let snap = snap.clone();
                        cx.new(|cx| {
                            let mut pane = graph::GraphPane::new(window, cx);
                            pane.set_snapshot(snap, true, cx);
                            pane
                        })
                    },
                )
            });
            let (g_window, g_pane) = graph_opening.await.expect("await graph window");
            // Initial layout + fit_view.
            for _ in 0..3 {
                let _ = g_window.update(cx, |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                });
            }
            // Zoom in via scroll wheel so zoom >= 1.1 (dot grid active + ~85% nodes offscreen).
            for _ in 0..10 {
                let _ = g_window.update(cx, |_, window, cx| {
                    let _ = window.dispatch_event(
                        PlatformInput::Scroll(ScrollEvent {
                            position: point(px(480.), px(360.)),
                            delta: ScrollDelta::Lines(point(0.0, 2.0)),
                            modifiers: Modifiers::default(),
                            touch_phase: TouchPhase::Moved,
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.refresh();
                    window.draw(cx).clear(cx);
                });
            }
            let mut g_samples = Vec::with_capacity(20);
            for frame in 0..20 {
                let _ = g_pane.update(cx, |_, cx| cx.notify());
                let dt = g_window
                    .update(cx, |_, window, cx| {
                        let start = Instant::now();
                        window.refresh();
                        window.draw(cx).clear(cx);
                        start.elapsed()
                    })
                    .expect("draw graph frame");
                g_samples.push(dt);
                let _ = frame;
            }
            g_samples.sort();
            let g_total: Duration = g_samples.iter().sum();
            println!(
                "5b_gpui_graph_zoomed_frames n=20 total={g_total:?} mean={:?} p50={:?} p95={:?}",
                g_total / 20,
                g_samples[10],
                g_samples[19]
            );

            let mut mm_samples = Vec::with_capacity(50);
            for i in 0..50 {
                let pos = point(
                    px(120.0 + (i as f32 * 15.0) % 720.0),
                    px(100.0 + (i as f32 * 19.0) % 520.0),
                );
                let dt = g_window
                    .update(cx, |_, window, cx| {
                        let start = Instant::now();
                        let _ = window.dispatch_event(
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position: pos,
                                pressed_button: None,
                                modifiers: Modifiers::default(),
                            }),
                            cx,
                        );
                        start.elapsed()
                    })
                    .expect("mouse move");
                mm_samples.push(dt);
            }
            mm_samples.sort();
            let mm_total: Duration = mm_samples.iter().sum();
            println!(
                "5b_gpui_graph_mouse_move_50 n=50 total={mm_total:?} mean={:?} p50={:?} p95={:?}",
                mm_total / 50,
                mm_samples[25],
                mm_samples[47]
            );
            let _ = std::io::stdout().flush();

            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

fn generate_acceptance_samples(out_root: &Path) {
    let samples = out_root.join("samples");
    if samples.exists() {
        std::fs::remove_dir_all(&samples).expect("clean samples dir");
    }
    std::fs::create_dir_all(&samples).expect("mkdir samples");
    let db_path = storage::project_metadata_path(&samples);

    let statuses = ["待读", "精读中", "已读", "归档"];
    let priorities = ["高", "中", "低"];
    let topics = [
        "凸优化", "矩阵分解", "图神经网络", "注意力机制", "形式化验证",
        "系统架构", "数据库索引", "编译原理", "概率图模型", "实验记录",
    ];
    let mut md_paths_all = Vec::with_capacity(600);
    let mut tag_groups: [Vec<String>; 4] = Default::default();

    for i in 0..600usize {
        let cluster = i / 60;
        let in_cluster = i % 60;
        let dir_rel = format!("notes/batch_{cluster:02}");
        std::fs::create_dir_all(samples.join(&dir_rel)).expect("mkdir batch");
        let rel = format!("{dir_rel}/note_{i:03}.md");
        let full = samples.join(&rel);

        let hub_idx = cluster * 60;
        let next_in_cluster = cluster * 60 + ((in_cluster + 1) % 60);
        let cross_cluster = ((cluster + 1) % 10) * 60 + (in_cluster % 10);
        let hub_rel = format!("../batch_{cluster:02}/note_{hub_idx:03}.md");
        let next_rel = format!("../batch_{cluster:02}/note_{next_in_cluster:03}.md");
        let cross_rel = format!(
            "../batch_{:02}/note_{cross_cluster:03}.md",
            (cluster + 1) % 10
        );

        let status = statuses[i % statuses.len()];
        let priority = priorities[i % priorities.len()];
        let rating = format!("{:.1}", ((i % 5) + 1) as f32 * 0.9 + 0.5);
        let done = if i % 3 == 0 { "true" } else { "false" };
        let due = format!("2026-{:02}-{:02}", (i % 12) + 1, (i % 27) + 1);
        let topic = topics[cluster];

        let mut text = format!(
            "---\nstatus: {status}\npriority: {priority}\nrating: {rating}\ndone: {done}\ndue: {due}\n---\n\n\
             # {topic} · 笔记 {i:03}\n\n\
             核心关联：[主题枢纽]({hub_rel}) · [同组延伸]({next_rel}) · [跨组对照]({cross_rel})\n\n"
        );
        if i % 25 == 0 {
            text.push_str(&format!(
                "待补全草稿：[未建条目 {cluster:02}](../pending/todo_{cluster:02}.md)\n\n"
            ));
        }
        text.push_str(&format!(
            "本节记录第 {i} 号研究笔记（主题：{topic}），用于验证文档数据库 600+ 行全选滚动、\
             单行增量编辑、知识图谱 600+ 节点后台预热与视口裁剪，以及自动保存 200ms 自回声消除。\n"
        ));
        std::fs::write(&full, &text).expect("write sample note");
        let _ = markdown::links::sync_markdown_links(&db_path, &rel, &text, &full);
        tag_groups[i % 4].push(rel.clone());
        md_paths_all.push(rel);
    }

    // Populate tags in .folio/metadata.sqlite3.
    let tag_store = tags::Store::project(&samples);
    let tag_defs = [("核心", 1u8), ("待复习", 2u8), ("实验", 4u8), ("草稿", 5u8)];
    for (idx, (name, color)) in tag_defs.iter().enumerate() {
        let _ = tag_store
            .change(tags::Change::Create {
                name,
                paths: &tag_groups[idx],
                color: *color,
            })
            .expect("seed tag");
    }

    // Populate 3 native .canvas maps with NoteCard anchors.
    std::fs::create_dir_all(samples.join("maps")).expect("mkdir maps");
    for c in 0..3usize {
        let mut scene = folio_canvas::Scene::new();
        for k in 0..6usize {
            let note_idx = (c * 180 + k * 20) % md_paths_all.len();
            let note_rel = &md_paths_all[note_idx];
            scene.add(folio_canvas::Element::new_note_card(
                folio_canvas::WPoint::new((k as f64) * 320.0, (c as f64) * 200.0),
                folio_canvas::KnowledgeAnchor::MarkdownFile {
                    path: note_rel.clone(),
                },
                Some(format!("专题卡片 {c}-{k}")),
                folio_canvas::ElementStyle::default(),
            ));
        }
        let doc = folio_canvas::SceneFile::new(&scene, Default::default(), false, None);
        let rel = format!("maps/hub_{c:02}.canvas");
        let full = samples.join(&rel);
        let json = serde_json::to_string_pretty(&doc).expect("serialize canvas");
        std::fs::write(&full, json).expect("write canvas");
        let _ = canvas::index::sync_canvas_links(&db_path, &rel, &doc);
    }

    // Create research.base with custom columns and persist project schemas.
    let mut base_doc = BaseDocument::default_for_folder(None);
    let mut status_schema = PropertySchema::new("status", PropertyType::Select);
    for s in statuses {
        status_schema.ensure_option(s);
    }
    let mut priority_schema = PropertySchema::new("priority", PropertyType::Select);
    for p in priorities {
        priority_schema.ensure_option(p);
    }
    let schemas = vec![
        status_schema,
        priority_schema,
        PropertySchema::new("rating", PropertyType::Number),
        PropertySchema::new("done", PropertyType::Bool),
        PropertySchema::new("due", PropertyType::Date),
    ];
    base_doc.properties = schemas.clone();
    if let Some(view) = base_doc.views.first_mut() {
        for schema in &schemas {
            view.columns.push(database::model::ColumnConfig {
                key: ColumnKey::Property(schema.key.clone()),
                width: 120.0,
                hidden: false,
                stat: database::model::ColumnStat::None,
                relative_time: false,
            });
        }
    }
    let base_json = base_doc.to_json().expect("serialize research.base");
    std::fs::write(samples.join("research.base"), base_json).expect("write research.base");
    let _ = db_store::upsert_project_schemas(&samples, &schemas);

    // Create multi-file LaTeX paper (~2,200 lines) for 5C editing, completion, hover & SyncTeX.
    std::fs::create_dir_all(samples.join("paper/sections")).expect("mkdir paper/sections");
    let intro_tex = r#"\section{Introduction}
\label{sec:intro}

We study fast iterative optimization over $\R^n$ with expectation operator $\E[\cdot]$,
Euclidean norm $\norm{x}$, and inner product $\inner{x}{y}$ following~\cite{ref_00,ref_01}.

\begin{theorem}[Convergence Baseline]
\label{thm:intro_conv}
For any $L$-smooth convex objective $f : \R^n \to \R$, the iterates satisfy
\[
  f(x_k) - f(x^*) \le \frac{L \norm{x_0 - x^*}^2}{2k}.
\]
\end{theorem}

\begin{proof}
Standard descent lemma combined with telescoping sums yields the bound directly.
\end{proof}
"#;
    std::fs::write(samples.join("paper/sections/intro.tex"), intro_tex).expect("write intro.tex");

    let mut bib = String::new();
    for i in 0..30usize {
        bib.push_str(&format!(
            "@article{{ref_{i:02},\n  author = {{Author {i}}},\n  title = {{Optimization Study Part {i}}},\n  journal = {{Journal of Computational Methods}},\n  year = {{{}}}\n}}\n\n",
            2005 + (i % 21)
        ));
    }
    std::fs::write(samples.join("paper/refs.bib"), bib).expect("write refs.bib");

    let mut main_tex = String::with_capacity(120_000);
    main_tex.push_str(
        "\\documentclass[11pt]{article}\n\
         \\usepackage{amsmath,amssymb,amsthm}\n\
         \\newtheorem{theorem}{Theorem}\n\
         \\newtheorem{lemma}{Lemma}\n\
         \\newcommand{\\R}{\\mathbb{R}}\n\
         \\newcommand{\\E}{\\mathbb{E}}\n\
         \\newcommand{\\norm}[1]{\\left\\lVert #1 \\right\\rVert}\n\
         \\newcommand{\\inner}[2]{\\left\\langle #1, #2 \\right\\rangle}\n\
         \\newcommand{\\grad}{\\nabla f}\n\
         \\title{Phase 5 Acceptance Paper: Large Multi-Section LaTeX Document}\n\
         \\author{Folio Benchmark Suite}\n\
         \\begin{document}\n\
         \\maketitle\n\
         \\input{sections/intro}\n\n",
    );
    for s in 1..=40usize {
        main_tex.push_str(&format!(
            "\\section{{Analysis Module {s}}}\n\\label{{sec:mod_{s:02}}}\n\n\
             Building upon Section~\\ref{{sec:intro}} and Theorem~\\ref{{thm:intro_conv}}, \
             we examine variance-reduced dynamics~\\cite{{ref_{:02},ref_{:02}}}.\n\n\
             \\begin{{lemma}}[Stability Bound {s}]\n\\label{{lem:stab_{s:02}}}\n\
             Let $x_k \\in \\R^n$ denote iterate $k$. Then\n\
             \\begin{{align}}\n\
               \\E\\left[\\norm{{x_{{k+1}} - x^*}}^2\\right] &= \\norm{{x_k - x^*}}^2 - 2\\eta \\inner{{\\grad(x_k)}}{{x_k - x^*}} + \\eta^2 \\norm{{\\grad(x_k)}}^2 \\label{{eq:step_{s:02}}} \\\\\n\
               &\\le (1 - \\mu \\eta)\\norm{{x_k - x^*}}^2 + \\frac{{\\eta^2 \\sigma^2}}{{{s}}}.\n\
             \\end{{align}}\n\
             \\end{{lemma}}\n\n\
             \\begin{{proof}}\n",
            s % 30,
            (s + 7) % 30
        ));
        for p in 0..8usize {
            main_tex.push_str(&format!(
                "Step {p}: applying Cauchy--Schwarz to Equation~\\eqref{{eq:step_{s:02}}} and \
                 expanding $\\inner{{x_k - x^*}}{{\\grad(x_k)}}$ preserves the Lyapunov potential across sub-block {p}.\n"
            ));
        }
        main_tex.push_str("\\end{proof}\n\n");
    }
    main_tex.push_str("\\bibliographystyle{plain}\n\\bibliography{refs}\n\\end{document}\n");
    std::fs::write(samples.join("paper/main.tex"), main_tex).expect("write main.tex");

    // Checkpoint WAL and close handle cleanly before package.ps1 zips the directory.
    storage::close_metadata_db(&db_path);
    println!("Generated Phase 5 acceptance workspace at {}", samples.display());
}

fn main() {
    let stage = std::env::args().nth(1).unwrap_or_default();
    if stage == "samples" {
        let out = std::env::args()
            .nth(2)
            .expect("usage: phase5_perf_bench samples <out_dir>");
        generate_acceptance_samples(Path::new(&out));
        return;
    }
    if stage == "frames" {
        run_stage_frames();
        return;
    }
    if stage.is_empty() || stage == "a" {
        run_stage_a();
    }
    if stage.is_empty() || stage == "b" {
        run_stage_b();
    }
    if stage.is_empty() || stage == "c" {
        run_stage_c();
    }
    if stage.is_empty() || stage == "d" {
        run_stage_d();
    }
}
