//! Deterministic micro-benchmark for `folio-scholar` high-frequency call chains.
//!
//! Run with:
//!   cargo run --release -p folio-scholar --example perf_baseline

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use folio_scholar::{
    HttpError, HttpRequest, HttpResponse, HttpTransport, LatexSourceStatus, MetricsSource, Paper,
    ScholarService, ScholarStore, SearchFilter, SearchMode, SortBy, normalize_title,
};
use tempfile::tempdir;

const SEED_PAPERS: usize = 10_000;

const PREFIXES: &[&str] = &[
    "Transformer",
    "Training",
    "Tracking",
    "Transfer",
    "Attention",
    "Adaptive",
    "Agentic",
    "Diffusion",
    "Deep",
    "Dynamic",
    "Efficient",
    "Graph",
    "Hierarchical",
    "Large",
    "Learning",
    "Memory",
    "Multimodal",
    "Neural",
    "Reinforcement",
    "Scalable",
];

const TOPICS: &[&str] = &[
    "Language Models",
    "Visual Reasoning",
    "Graph Networks",
    "Code Generation",
    "Speech Synthesis",
    "Sparse Retrieval",
    "World Models",
    "Theorem Proving",
    "Robotics Control",
    "Molecular Docking",
    "Long Context Inference",
    "Quantization Aware Training",
    "Video Understanding",
    "Document Layout Analysis",
    "Program Synthesis",
    "Structured Prediction",
];

const SUFFIXES: &[&str] = &[
    "with Sparse Mixture of Experts",
    "via Test-Time Scaling",
    "for Scientific Discovery",
    "under Distribution Shift",
    "at Billion-Parameter Scale",
    "with Self-Supervised Alignment",
    "Using Contrastive Distillation",
    "in Low-Resource Regimes",
];

const CATS: &[&str] = &[
    "cs.CL", "cs.LG", "cs.CV", "cs.AI", "cs.RO", "cs.SE", "cs.CR", "cs.DC", "stat.ML",
];

fn make_seed_papers(count: usize) -> Vec<Paper> {
    let base_abstract = "We present a comprehensive empirical and theoretical study of scalable \
        neural architectures across diverse benchmarks. Our method combines structured sparsity, \
        adaptive routing, and hardware-aware scheduling to improve throughput and generalization \
        while preserving sample efficiency across long-horizon reasoning tasks. Extensive ablations \
        across twelve public datasets demonstrate consistent improvements over strong baselines, \
        reducing compute cost while maintaining calibrated uncertainty estimates and robust \
        out-of-distribution transferability across domains and modalities. "
        .repeat(3);

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let p = PREFIXES[i % PREFIXES.len()];
        let t = TOPICS[(i / PREFIXES.len()) % TOPICS.len()];
        let s = SUFFIXES[(i / (PREFIXES.len() * TOPICS.len())) % SUFFIXES.len()];
        let title = if i == 42 {
            "Attention Is All You Need".to_owned()
        } else {
            format!("{p} {t} {s} (Part {})", i % 97)
        };
        let norm = normalize_title(&title);
        let year = 2016 + (i % 11) as i32;
        let month = 1 + (i % 12);
        let day = 1 + (i % 28);
        let id = format!("{:02}{:02}.{:05}", year % 100, month, 10000 + i);
        let author_count = if i % 50 == 0 { 80 } else { 4 + (i % 6) };
        let authors = (0..author_count)
            .map(|a| format!("Author{} Surname{}", (i + a) % 500, (i * 7 + a) % 997))
            .collect();
        let c1 = CATS[i % CATS.len()].to_owned();
        let c2 = CATS[(i + 3) % CATS.len()].to_owned();
        out.push(Paper {
            paper_key: format!("arxiv:{id}"),
            arxiv_id: Some(id.clone()),
            doi: Some(format!("10.48550/arxiv.{id}")),
            s2_id: Some(format!("{i:040x}")),
            title,
            normalized_title: norm,
            authors,
            abstract_text: Some(base_abstract.clone()),
            categories: vec![c1, c2],
            published_date: Some(format!("{year:04}-{month:02}-{day:02}")),
            year: Some(year),
            updated_date: Some(format!("{year:04}-{month:02}-{day:02}")),
            latest_version: Some("v2".to_owned()),
            journal_ref: (i % 5 == 0).then(|| format!("Proc. Conf. {year}")),
            comments: Some("14 pages, 8 figures".to_owned()),
            venue: (i % 3 == 0).then(|| "NeurIPS".to_owned()),
            citation_count: Some(((i * 37) % 15_000) as i64),
            influential_citation_count: Some(((i * 7) % 1200) as i64),
            tldr: Some("A scalable architecture improving efficiency and generalization.".to_owned()),
            s2_bibtex: Some(format!(
                "@inproceedings{{author{i}{year},\n  title={{Paper {i}}},\n  year={{{year}}}\n}}"
            )),
            url: Some(format!("https://arxiv.org/abs/{id}")),
            pdf_url: Some(format!("https://arxiv.org/pdf/{id}.pdf")),
            open_access_pdf_url: None,
            latex_source_status: LatexSourceStatus::Unknown,
            meta_fetched_at: 1_700_000_000,
            metrics_fetched_at: 100, // stale so enrich_metrics_batch updates them
            metrics_source: Some(MetricsSource::SemanticScholar),
            metrics_retry_after: 0,
            last_error: None,
        });
    }
    out
}

struct MockBatchTransport {
    batch_json: Vec<u8>,
}

impl HttpTransport for MockBatchTransport {
    fn send(&self, req: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
        Ok(HttpResponse {
            status: 200,
            final_url: req.url.to_owned(),
            content_type: "application/json".to_owned(),
            content_disposition: None,
            body: self.batch_json.clone(),
        })
    }
}

fn build_s2_batch_json(papers: &[Paper], found_count: usize) -> Vec<u8> {
    let mut rows = Vec::with_capacity(papers.len());
    for (idx, p) in papers.iter().enumerate() {
        if idx < found_count {
            rows.push(serde_json::json!({
                "paperId": p.s2_id,
                "externalIds": {
                    "ArXiv": p.arxiv_id,
                    "DOI": p.doi,
                },
                "title": p.title,
                "authors": p.authors.iter().map(|a| serde_json::json!({"name": a})).collect::<Vec<_>>(),
                "year": p.year,
                "publicationDate": p.published_date,
                "venue": "ICML",
                "citationCount": p.citation_count.unwrap_or(0) + 10,
                "influentialCitationCount": p.influential_citation_count.unwrap_or(0) + 1,
                "tldr": {"text": "Updated concise summary from Semantic Scholar."},
            }));
        } else {
            rows.push(serde_json::Value::Null);
        }
    }
    serde_json::to_vec(&rows).unwrap()
}

fn bench_ms(iters: usize, mut f: impl FnMut()) -> (f64, f64, f64) {
    let mut samples = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t0 = Instant::now();
        f();
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    let avg = samples.iter().sum::<f64>() / samples.len() as f64;
    let p95 = samples[((samples.len() - 1) * 95) / 100];
    let max = *samples.last().unwrap();
    (avg, p95, max)
}

fn main() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("bench-scholar.sqlite3");

    let papers = make_seed_papers(SEED_PAPERS);
    let t_seed = Instant::now();
    {
        let mut store = ScholarStore::open(&db_path).unwrap();
        for chunk in papers.chunks(500) {
            store.upsert_papers(chunk).unwrap();
        }
    }
    println!(
        "Seeded {} papers in {:.1} ms",
        SEED_PAPERS,
        t_seed.elapsed().as_secs_f64() * 1000.0
    );

    let batch_100: Vec<Paper> = papers[..100].to_vec();
    let keys_100: Vec<String> = batch_100.iter().map(|p| p.paper_key.clone()).collect();
    let batch_50: Vec<Paper> = papers[100..150].to_vec();
    let batch_json = build_s2_batch_json(&batch_100, 80);

    let transport = Arc::new(MockBatchTransport { batch_json });
    let store = ScholarStore::open(&db_path).unwrap();
    let svc = Arc::new(ScholarService::with_transport(store, transport, None, false));

    // 1. enrich_metrics_batch (100 papers: 80 updated + 20 missing)
    let (avg, p95, max) = bench_ms(5, || {
        let res = svc.enrich_metrics_batch(&keys_100, true).unwrap();
        assert_eq!(res.len(), 80);
    });
    println!("1. enrich_metrics_batch(100: 80 upd + 20 miss): avg={avg:7.2} ms  p95={p95:7.2} ms  max={max:7.2} ms");

    // 2. upsert_papers (50 existing papers with unchanged title/authors)
    {
        let mut s = ScholarStore::open(&db_path).unwrap();
        let (avg, p95, max) = bench_ms(5, || {
            let res = s.upsert_papers(&batch_50).unwrap();
            assert_eq!(res.len(), 50);
        });
        println!("2. upsert_papers(50 unchanged titles):          avg={avg:7.2} ms  p95={p95:7.2} ms  max={max:7.2} ms");

        // 3. record_metrics_backoff (100 papers)
        let (avg, p95, max) = bench_ms(5, || {
            s.record_metrics_backoff(&keys_100, 1_900_000_000, "429")
                .unwrap();
        });
        println!("3. record_metrics_backoff(100):                 avg={avg:7.2} ms  p95={p95:7.2} ms  max={max:7.2} ms");

        // 4. mark_metrics_checked (100 papers)
        let (avg, p95, max) = bench_ms(5, || {
            s.mark_metrics_checked(&keys_100, 1_700_000_100, MetricsSource::SemanticScholar)
                .unwrap();
        });
        println!("4. mark_metrics_checked(100):                   avg={avg:7.2} ms  p95={p95:7.2} ms  max={max:7.2} ms");

        // 5. get_many_by_keys (100 keys)
        let (avg, p95, max) = bench_ms(20, || {
            let got = s.get_many_by_keys(&keys_100).unwrap();
            assert_eq!(got.len(), 100);
        });
        println!("5. get_many_by_keys(100):                       avg={avg:7.2} ms  p95={p95:7.2} ms  max={max:7.2} ms");

        // 6. autocomplete_local
        let (avg_2, p95_2, max_2) = bench_ms(30, || {
            let items = s.autocomplete_local("tr", 6).unwrap();
            assert!(!items.is_empty());
        });
        println!("6a. autocomplete_local(\"tr\", 6) [2-char]:       avg={avg_2:7.2} ms  p95={p95_2:7.2} ms  max={max_2:7.2} ms");

        let (avg_3, p95_3, max_3) = bench_ms(30, || {
            let items = s.autocomplete_local("transformer", 6).unwrap();
            assert!(!items.is_empty());
        });
        println!("6b. autocomplete_local(\"transformer\", 6):       avg={avg_3:7.2} ms  p95={p95_3:7.2} ms  max={max_3:7.2} ms");

        // 7. search_local (Relevance / Filtered / Newest / Citations / Typo)
        let f_rel = SearchFilter::default();
        let (avg, p95, max) = bench_ms(20, || {
            let res = s
                .search_local("transformer language models", &f_rel, 20)
                .unwrap();
            assert!(!res.is_empty());
        });
        println!("7a. search_local(Relevance, common):            avg={avg:7.2} ms  p95={p95:7.2} ms  max={max:7.2} ms");

        let f_filtered = SearchFilter {
            category: Some("cs.CL".to_owned()),
            year_from: Some(2024),
            year_to: None,
            has_pdf_only: true,
            sort_by: SortBy::Citations,
        };
        let (avg, p95, max) = bench_ms(20, || {
            let res = s
                .search_local("transformer language", &f_filtered, 20)
                .unwrap();
            assert!(!res.is_empty());
        });
        println!("7b. search_local(Citations+cs.CL+>=2024):       avg={avg:7.2} ms  p95={p95:7.2} ms  max={max:7.2} ms");

        let (avg, p95, max) = bench_ms(20, || {
            let res = s
                .search_local("atention is all you ned", &f_rel, 20)
                .unwrap();
            assert!(!res.is_empty());
        });
        println!("7c. search_local(Typo fuzzy fallback):          avg={avg:7.2} ms  p95={p95:7.2} ms  max={max:7.2} ms");

        // 8. record_recent_query + list_recent_queries
        let (avg, p95, max) = bench_ms(30, || {
            s.record_recent_query("Transformer Language Models", SearchMode::Arxiv, 1_700_000_500)
                .unwrap();
            let _ = s.list_recent_queries(6).unwrap();
        });
        println!("8. record_recent_query + list_recent_queries:   avg={avg:7.2} ms  p95={p95:7.2} ms  max={max:7.2} ms");
    }

    // 9. Concurrent read latency during active enrich_metrics_batch write
    let stop = Arc::new(AtomicBool::new(false));
    let svc_writer = svc.clone();
    let keys_writer = keys_100.clone();
    let stop_writer = stop.clone();
    let writer_handle = std::thread::spawn(move || {
        while !stop_writer.load(Ordering::Relaxed) {
            let _ = svc_writer.enrich_metrics_batch(&keys_writer, true);
        }
    });
    std::thread::sleep(Duration::from_millis(5));
    let mut conc_samples = Vec::with_capacity(25);
    for _ in 0..25 {
        let t0 = Instant::now();
        let items = svc.autocomplete_local("attention", 6).unwrap();
        conc_samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert!(!items.is_empty());
        std::thread::sleep(Duration::from_millis(2));
    }
    conc_samples.sort_by(|a, b| a.total_cmp(b));
    let avg_conc = conc_samples.iter().sum::<f64>() / conc_samples.len() as f64;
    let p95_conc = conc_samples[((conc_samples.len() - 1) * 95) / 100];
    let max_conc = *conc_samples.last().unwrap();
    stop.store(true, Ordering::Relaxed);
    writer_handle.join().unwrap();
    println!("9. autocomplete_local WHILE writing(100):       avg={avg_conc:7.2} ms  p95={p95_conc:7.2} ms  max={max_conc:7.2} ms");

    // 10. Simulate 60fps card render cloning overhead (20 cards with 2 collaboration papers)
    let cards_20: Vec<Paper> = papers.iter().step_by(25).take(20).cloned().collect();
    let (avg_clone, p95_clone, _) = bench_ms(60, || {
        let mut sink = 0usize;
        for paper in &cards_20 {
            // Legacy render_paper_card cloned Paper 6 times + formatted authors/meta/abstract per frame.
            let c1 = paper.clone();
            let c2 = paper.clone();
            let c3 = paper.clone();
            let c4 = paper.clone();
            let c5 = paper.clone();
            let c6 = paper.clone();
            let authors = if paper.authors.len() <= 6 {
                paper.authors.join(", ")
            } else {
                paper.authors[..6].join(", ")
            };
            let abs: String = paper
                .abstract_text
                .as_deref()
                .unwrap_or("")
                .chars()
                .take(260)
                .collect();
            sink += c1.title.len() + c2.title.len() + c3.title.len()
                + c4.title.len() + c5.title.len() + c6.title.len()
                + authors.len() + abs.len();
        }
        std::hint::black_box(sink);
    });
    let cards_arc: Vec<Arc<Paper>> = cards_20.into_iter().map(Arc::new).collect();
    let (avg_arc, p95_arc, _) = bench_ms(60, || {
        let mut sink = 0usize;
        for paper in &cards_arc {
            let c1 = Arc::clone(paper);
            let c2 = Arc::clone(paper);
            let c3 = Arc::clone(paper);
            let c4 = Arc::clone(paper);
            let c5 = Arc::clone(paper);
            let c6 = Arc::clone(paper);
            sink += c1.title.len() + c2.title.len() + c3.title.len()
                + c4.title.len() + c5.title.len() + c6.title.len();
        }
        std::hint::black_box(sink);
    });
    println!(
        "10. card_render_prep(20 cards/frame):           legacy={avg_clone:.3} ms (p95={p95_clone:.3}) vs arc+precomp={avg_arc:.4} ms (p95={p95_arc:.4}) => {:.1}x",
        avg_clone / avg_arc.max(1e-6)
    );
}
