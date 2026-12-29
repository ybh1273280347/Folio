//! Phase 4 performance benchmark (RAG storage/sync/retrieval + AI streaming/rendering).
//!
//! Run with:
//! `cargo build --locked --release -j 4 --example phase4_perf_bench`
//! `target/release/examples/phase4_perf_bench.exe [a|b|c|frames]`

#[path = "../src/ai/stream.rs"]
#[allow(dead_code)]
mod ai_stream;
#[path = "../src/ai/transcript_layout.rs"]
#[allow(dead_code)]
mod transcript_layout;

use folio_rag::{
    DirtyDocument,
    chunker::{ChunkDraft, chunk_text_document},
    search::KbSearchCache,
    store::{RagStore, TrigramFingerprint, is_near_duplicate},
};
use gpui_kit::{
    base::text::{TextView, TextViewState, TextViewStyle},
    prelude::*,
    *,
};
use markdown_editor::{StreamingMath, normalize_math};
use std::{
    collections::HashSet,
    fmt::Write as _,
    hint::black_box,
    io::Write as _,
    path::Path,
    time::{Duration, Instant},
};

const BENCH_DOCS: usize = 250;
const CHUNKS_PER_DOC: usize = 20; // 5,000 chunks total
const EMBED_DIM: usize = 1024; // 20 MiB raw float32 embeddings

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
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn unit_vec(&mut self, dim: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(dim);
        let mut norm_sq = 0.0_f64;
        for _ in 0..dim {
            let bits = (self.next_u64() >> 40) as f32 / ((1u32 << 24) as f32);
            let val = bits * 2.0 - 1.0;
            norm_sq += f64::from(val) * f64::from(val);
            v.push(val);
        }
        let inv = (1.0 / norm_sq.sqrt().max(1e-9)) as f32;
        for x in &mut v {
            *x *= inv;
        }
        v
    }
}

fn build_rag_fixture(db_path: &Path) -> (RagStore, Vec<f32>, Vec<String>) {
    let mut store = RagStore::open(db_path, "qwen3-embed-0.6b", EMBED_DIM).expect("open rag store");
    let mut rng = XorShift64(0x5EED_F010_0004_0001);
    let mut live_paths = Vec::with_capacity(BENCH_DOCS);

    let topics = [
        "梯度下降与强凸函数收敛性分析，包含 Armijo 线搜索与条件数界。",
        "拉格朗日对偶与互补松弛条件在锥规划中的几何解释。",
        "Transformer 注意力机制中的键值缓存与旋转位置编码推导。",
        "有限元离散中的刚度矩阵组装、稀疏求解器与预处理共轭梯度。",
        "概率图模型中的变分推断、证据下界以及期望最大化算法。",
    ];

    for doc_idx in 0..BENCH_DOCS {
        let is_pdf = doc_idx % 5 == 0;
        let rel_path = if is_pdf {
            format!("papers/paper_{doc_idx:04}.pdf")
        } else {
            format!("notes/chapter_{doc_idx:04}.md")
        };
        let kind = if is_pdf { "pdf" } else { "md" };
        let hash = format!("bench_hash_{doc_idx:08}");
        let mut raw_text = String::with_capacity(24 * 1024);
        let mut chunks = Vec::with_capacity(CHUNKS_PER_DOC);

        for seq in 0..CHUNKS_PER_DOC {
            let topic = topics[(doc_idx + seq) % topics.len()];
            let special = if doc_idx % 25 == 0 && seq == 3 {
                " 这里重点讨论矩阵特征值分解、栈式内存布局以及互补松弛条件。"
            } else if doc_idx % 40 == 0 && seq == 7 {
                " 栈操作序列满足后进先出约束。"
            } else {
                ""
            };
            let heading = format!("{rel_path} > 第{}节 推导", seq + 1);
            let mut body = format!(
                "[{heading}]\n文档 {doc_idx} 片段 {seq}：{topic}{special}\n"
            );
            for rep in 0..6 {
                let _ = writeln!(
                    body,
                    "段落 {rep}：在数值优化与知识检索场景中，需要平衡召回率、延迟和内存占用，确保大仓库下稳定响应。"
                );
            }
            raw_text.push_str(&body);
            raw_text.push('\n');
            chunks.push(ChunkDraft {
                seq,
                heading_path: heading,
                line_start: if is_pdf { None } else { Some(seq * 10 + 1) },
                line_end: if is_pdf { None } else { Some(seq * 10 + 9) },
                page_num: if is_pdf { Some(seq + 1) } else { None },
                chunk_text: body,
            });
        }

        store
            .upsert_document(
                &rel_path,
                kind,
                &hash,
                1_700_000_000 + doc_idx as i64,
                raw_text.len() as i64,
                "indexed",
                Some(&raw_text),
                Some(if is_pdf { "fast_pdf" } else { "source" }),
                Some(&chunks),
            )
            .expect("upsert fixture doc");
        live_paths.push(rel_path);
    }

    // Insert 10,000 × 1024-dim float32 vectors in batches of 500.
    let mut after = 0i64;
    let mut inserted = 0usize;
    loop {
        let pending = store.pending_vector_chunks(after, 500).expect("pending");
        if pending.is_empty() {
            break;
        }
        after = pending.last().unwrap().chunk_id;
        let pairs: Vec<(i64, Vec<f32>)> = pending
            .into_iter()
            .map(|c| (c.chunk_id, rng.unit_vec(EMBED_DIM)))
            .collect();
        inserted += pairs.len();
        store.insert_chunk_vectors(&pairs).expect("insert vecs");
    }
    assert_eq!(inserted, BENCH_DOCS * CHUNKS_PER_DOC);
    let query_vec = rng.unit_vec(EMBED_DIM);
    (store, query_vec, live_paths)
}

fn run_stage_a(db_path: &Path, store: &mut RagStore, live_paths: &[String]) {
    println!("=== 4A: RAG storage, pending vectors, short CJK & orphan prune ===");
    if let Ok(meta) = std::fs::metadata(db_path) {
        println!("fixture_db_bytes={}", meta.len());
    }

    let pending = store.pending_vector_chunks(0, 64).expect("pending");
    assert!(pending.is_empty());
    measure("4a_pending_zero", 3, |_| {
        store.pending_vector_chunks(0, 64).expect("pending").len()
    });

    measure("4a_stats", 5, |_| {
        let s = store.stats().expect("stats");
        (s.indexed_files, s.total_chunks, s.vector_chunks, s.pending_vectors)
    });

    let cjk2 = store.search_fts("矩阵", None, None, &[], 20).expect("cjk2");
    assert!(!cjk2.is_empty());
    measure("4a_short_cjk_2char", 10, |_| {
        store.search_fts("矩阵", None, None, &[], 20).expect("cjk2").len()
    });

    let cjk1 = store.search_fts("栈", None, None, &[], 20).expect("cjk1");
    assert!(!cjk1.is_empty());
    measure("4a_short_cjk_1char", 10, |_| {
        store.search_fts("栈", None, None, &[], 20).expect("cjk1").len()
    });

    let long_hits = store
        .search_fts("互补松弛条件", None, None, &[], 20)
        .expect("long fts");
    assert!(!long_hits.is_empty());
    measure("4a_long_fts", 20, |_| {
        store
            .search_fts("互补松弛条件", None, None, &[], 20)
            .expect("long fts")
            .len()
    });

    // Measure orphan pruning when 10 documents' hashes are replaced and old vectors purged.
    let live_set: HashSet<String> = live_paths.iter().cloned().collect();
    let mut replace_and_prune = |round| {
        for idx in 0..10 {
            let rel_path = &live_paths[idx];
            let new_hash = format!("replaced_hash_{round}_{idx}");
            let draft = ChunkDraft {
                seq: 0,
                heading_path: format!("{rel_path} > Updated"),
                line_start: Some(1),
                line_end: Some(2),
                page_num: None,
                chunk_text: format!("[{rel_path} > Updated]\n更新后的矩阵分解正文 round={round}."),
            };
            store
                .upsert_document(
                    rel_path,
                    "md",
                    &new_hash,
                    2_000_000_000 + round as i64,
                    64,
                    "indexed",
                    Some(&draft.chunk_text),
                    Some("source"),
                    Some(std::slice::from_ref(&draft)),
                )
                .expect("replace doc");
        }
        store.deactivate_missing(&live_set).expect("prune")
    };
    // Only the initial documents have 20 embedded chunks each. Replacements have
    // one unembedded chunk, so subsequent rounds do not repeat vector deletion.
    measure("4a_replace_200_embedded_chunks", 1, |_| replace_and_prune(0));
    measure("4a_replace_10_pending_chunks", 20, |i| replace_and_prune(i + 1));

    // Measure upserting 200 documents into a fresh DB using 64-doc write batches (matching sync_project).
    measure("4a_upsert_200_docs", 3, |round| {
        let dir = tempfile::tempdir().expect("tempdir");
        let fresh_db = dir.path().join("batch.sqlite3");
        let mut s = RagStore::open(&fresh_db, "qwen3-embed-0.6b", 64).expect("open");
        for chunk_start in (0..200).step_by(64) {
            let mut batch = s.begin_batch().expect("batch");
            for i in chunk_start..(chunk_start + 64).min(200) {
                let path = format!("notes/batch_{round}_{i:03}.md");
                let hash = format!("bhash_{round}_{i:03}");
                let text = format!("# Note {i}\n\n矩阵与向量检索基准文档 {i}。\n");
                let chunk = ChunkDraft {
                    seq: 0,
                    heading_path: format!("{path} > Note {i}"),
                    line_start: Some(1),
                    line_end: Some(3),
                    page_num: None,
                    chunk_text: format!("[{path} > Note {i}]\n{text}"),
                };
                batch
                    .upsert_document_meta(
                        &path,
                        "md",
                        &hash,
                        100 + i as i64,
                        text.len() as i64,
                        "indexed",
                        Some(text.len()),
                        Some("source"),
                        None,
                        Some(&[chunk]),
                    )
                    .expect("upsert");
            }
            batch.commit().expect("commit");
        }
        s.stats().expect("stats").indexed_files
    });
}

fn run_stage_b(db_path: &Path, query_vec: &[f32]) {
    println!("=== 4B: RAG vec search, near-dup, dirty buffers & chunker ===");

    // Cold open + first vec search
    let cold_start = Instant::now();
    let ro = RagStore::open_readonly_for_search(db_path, "qwen3-embed-0.6b", EMBED_DIM)
        .expect("open ro");
    let first_hits = ro
        .search_vec(query_vec, None, None, &[], 24)
        .expect("vec search cold");
    let cold_elapsed = cold_start.elapsed();
    assert_eq!(first_hits.len(), 24);
    println!(
        "4b_vec_search_cold total={cold_elapsed:?} top1_id={} top1_score={:.6}",
        first_hits[0].chunk_id, first_hits[0].raw_score
    );

    measure("4b_vec_search_warm", 10, |_| {
        let hits = ro
            .search_vec(query_vec, None, None, &[], 24)
            .expect("vec search warm");
        assert_eq!(hits[0].chunk_id, first_hits[0].chunk_id);
        hits.len()
    });

    // Near-duplicate check: 100 candidates against 20 selected ~1200-char chunks.
    let selected: Vec<String> = (0..20)
        .map(|i| {
            format!(
                "[papers/book_{i}.pdf > p.{}]\n{}",
                i + 1,
                format!("第{i}章阐述凸优化对偶理论与梯度下降收敛速度界限，结合矩阵谱半径分析。")
                    .repeat(24)
            )
        })
        .collect();
    let candidates: Vec<String> = (0..100)
        .map(|i| {
            if i % 5 == 0 {
                selected[i % selected.len()].clone()
            } else {
                format!(
                    "[notes/cand_{i}.md > Sec]\n{}",
                    format!("独立实验编号 {i} 讨论有限元离散误差估计与稀疏线性系统预处理。")
                        .repeat(24)
                )
            }
        })
        .collect();
    measure("4b_near_dup_100x20", 10, |_| {
        let mut dups = 0usize;
        for cand in &candidates {
            if is_near_duplicate(cand, &selected) {
                dups += 1;
            }
        }
        dups
    });
    measure("4b_near_dup_precomputed_100x20", 10, |_| {
        let selected_fps: Vec<_> = selected
            .iter()
            .map(|s| TrigramFingerprint::from_text(s))
            .collect();
        let mut dups = 0usize;
        for cand in &candidates {
            let fp = TrigramFingerprint::from_text(cand);
            if selected_fps.iter().any(|other| fp.is_near_duplicate_of(other)) {
                dups += 1;
            }
        }
        dups
    });

    // Dirty buffer search: 5 unsaved 20KB Markdown drafts.
    let dirty_docs: Vec<DirtyDocument> = (0..5)
        .map(|i| {
            let mut text = String::with_capacity(22 * 1024);
            for sec in 0..15 {
                let _ = writeln!(text, "## Section {i}-{sec}\n");
                for p in 0..8 {
                    let extra = if sec == 7 && p == 3 {
                        " 关键术语：矩阵分解与奇异值截断。"
                    } else {
                        ""
                    };
                    let _ = writeln!(
                        text,
                        "草稿 {i} 第 {sec} 节第 {p} 段：记录实验参数、公式推导与边界条件验证。{extra}\n"
                    );
                }
            }
            DirtyDocument {
                rel_path: format!("notes/draft_{i}.md"),
                text,
            }
        })
        .collect();
    measure("4b_dirty_search_5x20kb", 10, |round| {
        let mut cache = KbSearchCache::default();
        let query = if round % 2 == 0 {
            "矩阵分解".to_owned()
        } else {
            "奇异值截断".to_owned()
        };
        let snap = cache
            .search(&ro, query, dirty_docs.clone())
            .expect("kb search");
        assert!(!snap.notes.is_empty());
        snap.notes.len()
    });

    // Long Markdown chunking (~100KB).
    let mut long_md = String::with_capacity(110 * 1024);
    for sec in 0..40 {
        let _ = writeln!(long_md, "## Chapter {sec}: Optimization & Retrieval\n");
        for para in 0..12 {
            let _ = writeln!(
                long_md,
                "Paragraph {sec}.{para}: 在大规模个人知识库中，结构化分块需要兼顾中文语义、LaTeX 公式块与代码围栏，同时控制 token 上限在 480 以内，避免超长输入截断。\n"
            );
        }
    }
    measure("4b_first_encode", 1, |_| folio_inference::encode("矩阵"));
    measure("4b_chunk_100kb_md_warm", 20, |_| {
        chunk_text_document("notes/long.md", "md", &long_md)
            .chunks
            .len()
    });
}

fn build_streaming_math_sample() -> String {
    let mut s = String::with_capacity(28 * 1024);
    for i in 0..28 {
        let _ = writeln!(s, "## 推导步骤 {i}\n");
        let _ = writeln!(
            s,
            "考虑带约束优化问题，使用 `alpha_{i}` 与行内公式 \\(f_{i}(x) = x^T A_{i} x + b_{i}^T x\\) 表示目标函数，并检验 **关键收敛性质 {i}** 是否成立。\n"
        );
        let _ = writeln!(
            s,
            "\\[\n\\mathcal{{L}}_{i}(x, \\lambda) = f_{i}(x) + \\sum_{{j=1}}^{{m}} \\lambda_j g_j(x) \\le \\frac{{1}}{{2}} \\|x - x^*\\|_2^2\n\\]\n"
        );
        let _ = writeln!(
            s,
            "当步长满足 $0 < \\eta_k \\le \\frac{{1}}{{L}}$ 时，利用 `gradient_step({i})` 可得误差单调下降；同时在表格中记录结果：\n"
        );
        let _ = writeln!(s, "| 迭代 | 残差 | 步长 |");
        let _ = writeln!(s, "| --- | --- | --- |");
        let _ = writeln!(s, "| {i} | 1e-{} | 0.01 |\n", (i % 6) + 1);
    }
    s.push_str("## 结论\n\n最终我们可以看到 **随着迭代推进所有约束条件均满足互补松弛并且数值误差稳定收敛到机器精度范围内，同时在凸优化与大规模稀疏线性系统求解中保持单调下降与数值稳定性，无需重复扫描前缀正文即可完成全部数学推导与表格汇总，每步迭代都满足严格界限与误差收敛要求，证明全部结论均成立**，证明完毕。\n");
    s
}

fn run_stage_c_cpu() {
    println!("=== 4C: AI StreamingMath, StreamPacer & Decode tail (CPU) ===");
    let sample = build_streaming_math_sample();
    let expected = normalize_math(&sample);
    println!("sample_bytes={}", sample.len());

    // Build 120 cumulative UTF-8 boundaries across the trailing 40% (simulating streaming after ~9KB).
    let start_at = sample.floor_char_boundary(sample.len() * 60 / 100);
    let tail_chars: Vec<usize> = sample[start_at..]
        .char_indices()
        .map(|(rel, ch)| start_at + rel + ch.len_utf8())
        .collect();
    let step = (tail_chars.len() / 120).max(1);
    let cuts: Vec<usize> = tail_chars
        .iter()
        .step_by(step)
        .copied()
        .take(119)
        .chain(std::iter::once(sample.len()))
        .collect();

    // 1. Direct StreamingMath append on prose + math + inline code (no open fence).
    let mut sm = StreamingMath::from(sample[..start_at].to_owned());
    let _ = sm.normalized();
    let mut prev = start_at;
    measure("4c_streaming_math_append", cuts.len(), |idx| {
        let cut = cuts[idx];
        sm.push_str(&sample[prev..cut]);
        prev = cut;
        let out = sm.normalized();
        out.len()
    });
    assert_eq!(sm.normalized().as_ref(), expected.as_str());

    // 2. Full StreamPacer (close_streaming_markdown + StreamingMath) streaming word-by-word
    // inside an unclosed trailing `**...**` bold span where inline closure appends `**`.
    let bold_tail_pos = sample
        .rfind("**随着")
        .expect("trailing bold span in sample");
    let bold_tail_end = sample
        .rfind("**，证明完毕")
        .expect("closing bold marker in sample");
    let mut pacer = ai_stream::StreamPacer::settled(
        &sample[..bold_tail_pos + 2],
        ai_stream::ReleaseUnit::Word,
        0.0,
    );
    let _ = pacer.normalized_markdown();
    let bold_chars: Vec<usize> = sample[bold_tail_pos + 2..bold_tail_end]
        .char_indices()
        .map(|(rel, ch)| bold_tail_pos + 2 + rel + ch.len_utf8())
        .collect();
    let bold_cuts: Vec<usize> = bold_chars.into_iter().take(60).collect();
    assert_eq!(bold_cuts.len(), 60);
    measure("4c_pacer_bold_tail", bold_cuts.len(), |idx| {
        let cut = bold_cuts[idx];
        pacer.sync_source(&sample[..cut], true);
        while pacer.visible_text().len() < cut && pacer.advance(0.05, false) {}
        let out = pacer.normalized_markdown();
        assert!(out.ends_with("**"));
        out.len()
    });
    pacer.sync_source(&sample, false);
    while pacer.advance(0.05, false) {}
    assert_eq!(pacer.normalized_markdown().as_ref(), expected.as_str());

    // 3. Tool detail Decode overlay on 50KB visible output across 200 ticks.
    let mut tool_out = String::with_capacity(52 * 1024);
    for i in 0..800 {
        let _ = writeln!(
            tool_out,
            "[{i:04}] processed chunk_id={} score=0.9812 path=notes/chapter_{:03}.md",
            i * 17,
            i % 100
        );
    }
    let front_chars = tool_out.chars().count() as f32 - 2.0;
    let style = TextStyle::default();
    measure("4c_decode_tail_50kb", 200, |tick| {
        let styled = ai_stream::build_decode_styled_text(
            &tool_out,
            front_chars,
            &style,
            tick as u64,
            false,
        );
        black_box(styled);
        1usize
    });
    // 4. Turn preview extraction over 120 × 12KB historical assistant messages (60 frames).
    let long_msgs: Vec<String> = (0..120)
        .map(|i| {
            format!(
                "  第 {i} 轮分析报告\n\n{}",
                "关于矩阵特征值分解、知识库混合检索与流式渲染帧率优化的详细推导内容。 ".repeat(120)
            )
        })
        .collect();
    measure("4c_preview_120x12kb_baseline", 20, |_| {
        let mut chars = 0usize;
        for msg in &long_msgs {
            let normalized: String = msg.split_whitespace().collect::<Vec<_>>().join(" ");
            chars += normalized.chars().take(240).count();
        }
        chars
    });
    measure("4c_preview_120x12kb_bounded", 20, |_| {
        let mut chars = 0usize;
        for msg in &long_msgs {
            chars += transcript_layout::summarize_preview(msg, 240).len();
        }
        chars
    });
}

struct TranscriptBenchView {
    views: Vec<Entity<TextViewState>>,
    scroll: ScrollHandle,
    virtualized: bool,
    cached_style: Option<TextViewStyle>,
    layout: transcript_layout::TranscriptHeightIndex,
}

impl Render for TranscriptBenchView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = if let Some(cached) = &self.cached_style {
            cached.clone()
        } else {
            let base = TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx));
            base.with_heading(|level| {
                let sz = if level == 1 { px(20.) } else { px(16.) };
                StyleRefinement::default().text_size(sz)
            })
        };

        let total = self.views.len();
        let mut children: Vec<AnyElement> = Vec::new();
        if self.virtualized {
            let viewport_h = f32::from(self.scroll.bounds().size.height).max(720.0);
            let scroll_top = f32::from(-self.scroll.offset().y).max(0.0);
            let overscan = viewport_h * 1.5;
            let visible = self.layout.visible_range(scroll_top, viewport_h, overscan);
            let spans = transcript_layout::TranscriptHeightIndex::build_mount_spans(
                total,
                visible,
                &[total.saturating_sub(1)],
            );
            let mut cursor = 0usize;
            for span in spans {
                if span.start > cursor {
                    let spacer_h = self.layout.spacer_height_for_range(cursor..span.start);
                    if spacer_h > 0.0 {
                        children.push(div().flex_shrink_0().h(px(spacer_h)).into_any_element());
                    }
                }
                for idx in span.clone() {
                    children.push(
                        div()
                            .id(("ai-bench-row", idx))
                            .flex_shrink_0()
                            .child(TextView::new(&self.views[idx]).style(style.clone()))
                            .into_any_element(),
                    );
                }
                cursor = span.end;
            }
            if cursor < total {
                let spacer_h = self.layout.spacer_height_for_range(cursor..total);
                if spacer_h > 0.0 {
                    children.push(div().flex_shrink_0().h(px(spacer_h)).into_any_element());
                }
            }
        } else {
            for (idx, state) in self.views.iter().enumerate() {
                children.push(
                    div()
                        .id(("ai-bench-row", idx))
                        .flex_shrink_0()
                        .child(TextView::new(state).style(style.clone()))
                        .into_any_element(),
                );
            }
        }

        div().size_full().child(
            div()
                .id("ai-bench-stream")
                .track_scroll(&self.scroll)
                .size_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(12.))
                .children(children),
        )
    }
}

fn run_stage_frames() {
    println!("=== 4C GPUI frames: 120-turn transcript draw (all vs virtualized+cached style) ===");
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        let opening = gpui_kit::open_window(
            WindowOptions {
                focus: false,
                show: true,
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(40.), px(40.)),
                    size(px(900.), px(720.)),
                ))),
                ..Default::default()
            },
            cx,
            |_, cx| {
                let views: Vec<_> = (0..120)
                    .map(|i| {
                        let md = format!(
                            "### Turn {i}\n\n这是第 {i} 轮回复，包含一段中文说明与行内代码 `step_{i}`，用于测量长对话滚动与流式更新期间的单帧 CPU 绘制开销。\n\n- 要点 A：验证样式缓存与重排范围\n- 要点 B：验证视口外消息不进入布局树"
                        );
                        cx.new(|cx| TextViewState::markdown(&md, cx).hit_testable(true))
                    })
                    .collect();
                let mut layout = transcript_layout::TranscriptHeightIndex::new(12.0);
                layout.sync(&vec![120.0; views.len()], 900.0);
                cx.new(|_| TranscriptBenchView {
                    views,
                    scroll: ScrollHandle::new(),
                    virtualized: false,
                    cached_style: None,
                    layout,
                })
            },
        );
        cx.spawn(async move |cx| {
            let (window, view) = opening.await.expect("open window");
            // Warm up initial layout.
            let _ = window.update(cx, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
            for (label, virtualized, cache_style) in [
                ("4c_gpui_120turns_all_uncached_style", false, false),
                ("4c_gpui_120turns_virt_cached_style", true, true),
            ] {
                let _ = view.update(cx, |v, cx| {
                    v.virtualized = virtualized;
                    v.cached_style = cache_style.then(|| {
                        let base = TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx));
                        base.with_heading(|level| {
                            let sz = if level == 1 { px(20.) } else { px(16.) };
                            StyleRefinement::default().text_size(sz)
                        })
                    });
                    cx.notify();
                });
                let _ = window.update(cx, |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                });
                let mut samples = Vec::with_capacity(20);
                for frame in 0..20 {
                    // Mutate only the last message (simulating streaming append).
                    let _ = view.update(cx, |v, cx| {
                        let last = v.views.last().unwrap().clone();
                        last.update(cx, |st, cx| {
                            st.push_str(&format!(" token_{frame}"), cx);
                        });
                    });
                    let dt = window
                        .update(cx, |_, window, cx| {
                            let start = Instant::now();
                            window.refresh();
                            window.draw(cx).clear(cx);
                            start.elapsed()
                        })
                        .expect("draw");
                    samples.push(dt);
                }
                samples.sort();
                let total: Duration = samples.iter().sum();
                println!(
                    "{label} n=20 total={total:?} mean={:?} p50={:?} p95={:?}",
                    total / 20,
                    samples[10],
                    samples[19]
                );
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

fn generate_acceptance_samples(out_dir: &Path) {
    let samples_dir = out_dir.join("samples");
    let notes_dir = samples_dir.join("notes");
    std::fs::create_dir_all(&notes_dir).expect("create samples/notes");

    // 60 Chinese/English Markdown notes + 1 LaTeX + 1 BibTeX
    for i in 0..60 {
        let mut body = format!("# 第 {i:02} 章 · 数值优化与知识检索\n\n");
        let extra = match i % 4 {
            0 => "## 矩阵分解与谱分析\n\n这里讨论奇异值分解、特征值扰动界与稀疏刚度矩阵预处理。\n\n",
            1 => "## 栈与队列结构\n\n栈满足后进先出约束，常用于表达式求值、回溯与语法分析。\n\n",
            2 => "## 凸优化与互补松弛条件\n\n强对偶成立时，最优解满足 KKT 互补松弛条件 $\\lambda_i^* g_i(x^*) = 0$。\n\n",
            _ => "## 流式算法与索引结构\n\n利用倒排索引、局部块检查点与虚拟化视口裁剪降低大规模交互延迟。\n\n",
        };
        body.push_str(extra);
        for p in 0..6 {
            let _ = writeln!(
                body,
                "第 {p} 段：验收测试正文（文档 {i:02}），用于核对知识库 1-2 字中文检索、增量同步、草稿叠加与回收站恢复流程。\n"
            );
        }
        std::fs::write(notes_dir.join(format!("chapter_{i:02}.md")), body)
            .expect("write sample md");
    }

    std::fs::write(
        notes_dir.join("opt_theory.tex"),
        "\\section{Duality}\n\\begin{theorem}\nComplementary slackness holds at any primal-dual optimum.\n\\end{theorem}\n",
    )
    .expect("write sample tex");
    std::fs::write(
        notes_dir.join("refs.bib"),
        "@article{boyd2004,\n  title={Convex Optimization},\n  author={Boyd, Stephen and Vandenberghe, Lieven}\n}\n",
    )
    .expect("write sample bib");

    // Pre-build a v2 RAG index over all generated files so KB search works immediately on launch.
    let db_path = RagStore::project_path(&samples_dir);
    let mut store = RagStore::open(&db_path, "qwen3-embed-0.6b", 64).expect("open sample rag db");
    let mut batch = store.begin_batch().expect("sample batch");
    for i in 0..60 {
        let rel = format!("notes/chapter_{i:02}.md");
        let text = std::fs::read_to_string(samples_dir.join(&rel)).expect("read sample md");
        let extracted = chunk_text_document(&rel, "md", &text);
        let hash = format!("sample_md_hash_{i:04}");
        batch
            .upsert_document_meta(
                &rel,
                "md",
                &hash,
                1_700_000_000 + i as i64,
                text.len() as i64,
                "indexed",
                Some(extracted.byte_len),
                Some(extracted.parse_tier),
                None,
                Some(&extracted.chunks),
            )
            .expect("upsert sample md");
    }
    for (rel, kind, hash) in [
        ("notes/opt_theory.tex", "tex", "sample_tex_hash_0001"),
        ("notes/refs.bib", "bib", "sample_bib_hash_0001"),
    ] {
        let text = std::fs::read_to_string(samples_dir.join(rel)).expect("read sample file");
        let extracted = chunk_text_document(rel, kind, &text);
        batch
            .upsert_document_meta(
                rel,
                kind,
                hash,
                1_700_000_999,
                text.len() as i64,
                "indexed",
                Some(extracted.byte_len),
                Some(extracted.parse_tier),
                None,
                Some(&extracted.chunks),
            )
            .expect("upsert sample extra");
    }
    batch.commit().expect("commit sample batch");
    println!(
        "generated Phase 4 acceptance samples at {} ({} indexed files)",
        samples_dir.display(),
        store.stats().expect("stats").indexed_files
    );
}

fn main() {
    let stage = std::env::args().nth(1).unwrap_or_default();
    if stage == "samples" {
        let target = std::env::args()
            .nth(2)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("target/phase4-acceptance"));
        generate_acceptance_samples(&target);
        return;
    }
    if stage == "frames" {
        run_stage_frames();
        return;
    }

    let need_rag = stage.is_empty() || stage == "a" || stage == "b";
    let _dir;
    if need_rag {
        _dir = tempfile::tempdir().expect("tempdir");
        let db_path = _dir.path().join("rag.sqlite3");
        let setup_start = Instant::now();
        let (mut store, query_vec, live_paths) = build_rag_fixture(&db_path);
        println!("fixture_setup={:?}", setup_start.elapsed());

        if stage.is_empty() || stage == "a" {
            run_stage_a(&db_path, &mut store, &live_paths);
        }
        if stage.is_empty() || stage == "b" {
            drop(store);
            run_stage_b(&db_path, &query_vec);
        }
    }

    if stage.is_empty() || stage == "c" {
        run_stage_c_cpu();
    }
}
