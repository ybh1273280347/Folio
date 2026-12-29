//! Hybrid retrieval, reranking and read-only sidebar snapshots.

use crate::{
    DirtyDocument, RagError, SearchHit, SearchRequest, SearchResponse, SubSearchType,
    check_cancelled, chunker::chunk_text_document_lexical, doc_kind, sha256_hex,
    snippet::build_snippet,
    store::{RagStore, ScoredChunk, TrigramFingerprint, is_pdf_path, path_matches_filters},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, atomic::AtomicBool},
};

const RRF_K: f64 = 60.0;
const RERANK_TOP_K: usize = 25;
const MAX_CHUNKS_PER_FILE: usize = 4;

pub trait QueryEmbedder {
    fn ensure_ready(&self) -> bool;
    fn embed_queries(&self, queries: &[&str]) -> Result<Vec<Vec<f32>>, String>;
}

pub trait Reranker {
    fn ensure_ready(&self) -> bool;
    fn rerank(&self, query: &str, documents: &[&str]) -> Result<Vec<f64>, String>;
}

pub struct SearchServices<'a> {
    pub embed_client: Option<&'a dyn QueryEmbedder>,
    pub rerank_client: Option<&'a dyn Reranker>,
    pub rerank_model: &'a str,
}

/// Search indexed content and live drafts. The caller identifies PDF exports
/// by relative path and indexed content hash before result deduplication.
pub fn search_project<'a>(
    store: &mut RagStore,
    req: &SearchRequest,
    dirty_docs: &[DirtyDocument],
    allowed_paths: Option<&HashSet<String>>,
    services: SearchServices<'_>,
    source_pdf: impl Fn(&str, &str) -> Option<&'a str>,
    cancelled: &AtomicBool,
) -> Result<SearchResponse, RagError> {
    check_cancelled(cancelled)?;
    let mut lex_queries: Vec<(f64, String)> = Vec::new();
    let mut vec_queries: Vec<(f64, String)> = Vec::new();
    let mut seen_lex: HashSet<String> = HashSet::new();
    let mut seen_vec: HashSet<String> = HashSet::new();
    let mut first = true;
    for item in &req.searches {
        let q = item.query.trim();
        if q.is_empty() {
            continue;
        }
        let weight = if first {
            first = false;
            2.0
        } else {
            1.0
        };
        match item.kind {
            SubSearchType::Lex => {
                if seen_lex.insert(q.to_owned()) {
                    lex_queries.push((weight, q.to_owned()));
                }
            }
            SubSearchType::Vec => {
                if seen_vec.insert(q.to_owned()) {
                    vec_queries.push((weight, q.to_owned()));
                }
            }
        }
    }
    if lex_queries.is_empty() && vec_queries.is_empty() {
        return Err(RagError::new(
            "invalid_request",
            "searches 不能为空，且至少需要一条有效查询。",
        ));
    }

    let intent = req.intent.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let limit = req.limit.clamp(1, 20);
    let candidate_limit = (limit * 4).clamp(24, 60);
    let under_dir = req.under_directory.as_deref();
    let stats = store.stats().map_err(|e| RagError::new("store_error", e))?;

    let mut ranked_lists: Vec<(f64, Vec<Candidate>)> = Vec::new();
    let mut degraded_reason: Option<String> = None;

    let dirty_paths: HashSet<String> = dirty_docs.iter().map(|d| d.rel_path.clone()).collect();
    let dirty_filter = |candidates: Vec<ScoredChunk>, dirty: bool| -> Vec<Candidate> {
        chunks_to_candidates(candidates, dirty, &dirty_paths)
    };

    let want_lex = !lex_queries.is_empty();
    let want_vec = !vec_queries.is_empty();

    for (weight, q) in &lex_queries {
        check_cancelled(cancelled)?;
        let hits = store
            .search_fts(q, allowed_paths, under_dir, &req.extensions, candidate_limit)
            .map_err(|e| RagError::new("store_error", e))?;
        if !hits.is_empty() {
            ranked_lists.push((*weight, dirty_filter(hits, false)));
        }
    }

    let mut vec_used = false;
    if want_vec {
        if stats.vector_chunks == 0 {
            degraded_reason = Some("向量索引尚未构建（请确认 llama-server 可用并运行索引）".to_owned());
        } else if let Some(client) = services.embed_client
            && client.ensure_ready()
        {
            let vec_texts: Vec<&str> = vec_queries.iter().map(|(_, q)| q.as_str()).collect();
            match client.embed_queries(&vec_texts) {
                Ok(embeddings) => {
                    vec_used = true;
                    for ((weight, _), emb) in vec_queries.iter().zip(embeddings) {
                        check_cancelled(cancelled)?;
                        let hits = store
                            .search_vec(&emb, allowed_paths, under_dir, &req.extensions, candidate_limit)
                            .map_err(|e| RagError::new("store_error", e))?;
                        if !hits.is_empty() {
                            ranked_lists.push((*weight, dirty_filter(hits, false)));
                        }
                    }
                }
                Err(err) => {
                    degraded_reason = Some(format!("Embedding 服务请求失败，已降级为关键词检索: {err}"));
                }
            }
        } else {
            degraded_reason = Some("未检测到本地 llama-server Embedding 服务，已降级为关键词检索".to_owned());
        }
    }

    let mut dirty_terms: Vec<String> = lex_queries.iter().map(|(_, q)| q.clone()).collect();
    if let Some(intent_text) = intent {
        dirty_terms.push(intent_text.to_owned());
    }
    if dirty_terms.is_empty() {
        dirty_terms.extend(vec_queries.iter().map(|(_, q)| q.clone()));
    }
    let dirty_hits = search_dirty_buffers(dirty_docs, &dirty_terms, allowed_paths, under_dir, &req.extensions);
    if !dirty_hits.is_empty() {
        ranked_lists.push((2.0, dirty_hits));
    }

    if !want_lex && want_vec && !vec_used {
        let fallback_query = intent.unwrap_or(&vec_queries[0].1);
        let fallback = store
            .search_fts(
                fallback_query,
                allowed_paths,
                under_dir,
                &req.extensions,
                candidate_limit,
            )
            .map_err(|e| RagError::new("store_error", e))?;
        if !fallback.is_empty() {
            ranked_lists.push((1.5, dirty_filter(fallback, false)));
        }
    }

    let mut rrf_ranked = fuse_rrf(&ranked_lists);
    let mut rerank_used = false;
    let rerank_anchor = intent
        .or_else(|| vec_queries.first().map(|(_, q)| q.as_str()))
        .or_else(|| lex_queries.first().map(|(_, q)| q.as_str()));
    let should_rerank = req.rerank.unwrap_or(want_vec || intent.is_some());
    if should_rerank
        && rrf_ranked.len() > 1
        && let Some(anchor) = rerank_anchor
        && let Some(reranker) = services.rerank_client
        && reranker.ensure_ready()
    {
        check_cancelled(cancelled)?;
        rerank_used = apply_rerank_blend(
            store,
            reranker,
            services.rerank_model,
            anchor,
            &mut rrf_ranked,
        )?;
    }

    if want_vec {
        let chunk_ids: Vec<i64> = rrf_ranked
            .iter()
            .filter_map(|(_, candidate)| candidate.key.strip_prefix("db:")?.parse().ok())
            .collect();
        let embeddings = store
            .candidate_vectors(&chunk_ids)
            .map_err(|err| RagError::new("store_error", err))?;
        rerank_with_mmr(&mut rrf_ranked, &embeddings, limit, 0.75);
    }
    if want_vec || should_rerank {
        apply_soft_file_decay(&mut rrf_ranked);
    }

    let results = collapse_and_format(rrf_ranked, &dirty_terms, limit, source_pdf);
    let base_mode = match (want_lex, vec_used) {
        (true, true) => "hybrid",
        (false, true) => "semantic",
        _ => "keyword_only",
    };
    let mode_used = if rerank_used {
        format!("{base_mode}+rerank")
    } else {
        base_mode.to_owned()
    };

    Ok(SearchResponse {
        mode_used,
        degraded_reason,
        indexed_files: stats.indexed_files,
        pending_vectors: stats.pending_vectors,
        results,
    })
}

#[derive(Clone, Debug, Default)]
pub struct KbSearchSnapshots {
    /// The query that produced these hits, including while a newer search is running.
    pub query: String,
    pub all: Vec<SearchHit>,
    pub notes: Vec<SearchHit>,
    pub pdf: Vec<SearchHit>,
}

/// Recent searches for one workspace and one index/draft snapshot.
#[derive(Clone, Default)]
pub struct KbSearchCache {
    revision: Option<String>,
    dirty_docs: Arc<[DirtyDocument]>,
    entries: VecDeque<(String, Arc<KbSearchSnapshots>)>,
}

impl KbSearchCache {
    pub fn search(
        &mut self,
        store: &RagStore,
        query: String,
        dirty_docs: Vec<DirtyDocument>,
    ) -> Result<Arc<KbSearchSnapshots>, String> {
        const MAX_CACHED_QUERIES: usize = 8;
        store.with_read_snapshot(|store| {
            let revision = store.kb_search_revision()?;
            if self.revision != revision || self.dirty_docs.as_ref() != dirty_docs.as_slice() {
                self.entries.clear();
                self.revision = revision;
                self.dirty_docs = dirty_docs.into();
            }
            if let Some(index) = self.entries.iter().position(|(cached, _)| *cached == query) {
                let entry = self.entries.remove(index).unwrap();
                let snapshots = entry.1.clone();
                self.entries.push_front(entry);
                return Ok(snapshots);
            }
            let snapshots = Arc::new(
                search_kb_snapshots(store, &query, &self.dirty_docs, 20).map_err(|err| err.message)?,
            );
            self.entries.push_front((query, snapshots.clone()));
            self.entries.truncate(MAX_CACHED_QUERIES);
            Ok(snapshots)
        })
    }
}

/// Runs one lexical KB query under the caller's read snapshot and materializes
/// `all`, `notes`, and `pdf` hit lists from that single pass.
fn search_kb_snapshots(
    store: &RagStore,
    query: &str,
    dirty_docs: &[DirtyDocument],
    limit: usize,
) -> Result<KbSearchSnapshots, RagError> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(KbSearchSnapshots::default());
    }
    let limit = limit.clamp(1, 20);
    let candidate_limit = (limit * 4).clamp(24, 60);
    let buckets = store
        .search_fts_kb_buckets(q, candidate_limit)
        .map_err(|e| RagError::new("store_error", e))?;

    let dirty_paths: HashSet<String> = dirty_docs.iter().map(|d| d.rel_path.clone()).collect();
    let queries = vec![q.to_owned()];
    let dirty_hits = search_dirty_buffers(dirty_docs, &queries, None, None, &[]);

    let rank_bucket = |db_hits: Vec<ScoredChunk>, bucket_dirty: Vec<Candidate>| -> Vec<SearchHit> {
        let mut ranked_lists: Vec<(f64, Vec<Candidate>)> = Vec::new();
        let db_candidates = chunks_to_candidates(db_hits, false, &dirty_paths);
        if !db_candidates.is_empty() {
            ranked_lists.push((2.0, db_candidates));
        }
        if !bucket_dirty.is_empty() {
            ranked_lists.push((2.0, bucket_dirty));
        }
        let rrf_ranked = fuse_rrf(&ranked_lists);
        collapse_and_format(rrf_ranked, &queries, limit, |_, _| None)
    };

    let all = rank_bucket(buckets.all, dirty_hits.clone());
    let notes = rank_bucket(buckets.notes, dirty_hits);
    let pdf = rank_bucket(buckets.pdf, Vec::new());

    Ok(KbSearchSnapshots {
        query: q.to_owned(),
        all,
        notes,
        pdf,
    })
}

fn chunks_to_candidates(
    candidates: Vec<ScoredChunk>,
    dirty: bool,
    dirty_paths: &HashSet<String>,
) -> Vec<Candidate> {
    candidates
        .into_iter()
        .filter(|c| dirty || !dirty_paths.contains(&c.rel_path))
        .map(|chunk| Candidate {
            key: format!("db:{}", chunk.chunk_id),
            docid: chunk.docid,
            rel_path: chunk.rel_path,
            kind: chunk.kind,
            parse_tier: chunk.parse_tier,
            content_hash: Some(chunk.content_hash),
            heading_path: chunk.heading_path,
            line_start: chunk.line_start,
            line_end: chunk.line_end,
            page_num: chunk.page_num,
            chunk_text: chunk.chunk_text,
            dirty_buffer: dirty,
        })
        .collect()
}

#[derive(Clone, Debug)]
struct Candidate {
    key: String,
    docid: String,
    rel_path: String,
    kind: String,
    parse_tier: String,
    content_hash: Option<String>,
    heading_path: String,
    line_start: Option<usize>,
    line_end: Option<usize>,
    page_num: Option<usize>,
    chunk_text: String,
    dirty_buffer: bool,
}

fn fuse_rrf(lists: &[(f64, Vec<Candidate>)]) -> Vec<(f64, Candidate)> {
    let mut scores: HashMap<String, f64> = HashMap::new();
    let mut items: HashMap<String, Candidate> = HashMap::new();

    for (weight, list) in lists {
        for (rank, candidate) in list.iter().enumerate() {
            let bonus = match rank {
                0 => 0.05,
                1 | 2 => 0.02,
                _ => 0.0,
            };
            let delta = (*weight / (RRF_K + (rank as f64) + 1.0)) + bonus;
            *scores.entry(candidate.key.clone()).or_insert(0.0) += delta;
            items
                .entry(candidate.key.clone())
                .or_insert_with(|| candidate.clone());
        }
    }

    let mut ranked: Vec<(f64, Candidate)> = scores
        .into_iter()
        .filter_map(|(k, score)| items.remove(&k).map(|c| (score, c)))
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    ranked
}

fn apply_soft_file_decay(ranked: &mut [(f64, Candidate)]) {
    let mut per_file: HashMap<String, usize> = HashMap::new();
    for (score, candidate) in ranked.iter_mut() {
        let path = candidate.rel_path.strip_suffix("#annotations").unwrap_or(&candidate.rel_path);
        let rank = per_file.entry(path.to_owned()).or_default();
        *score *= 0.75_f64.powi((*rank).min(i32::MAX as usize) as i32);
        *rank += 1;
    }
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
}

fn rerank_with_mmr(
    ranked: &mut Vec<(f64, Candidate)>,
    embeddings: &HashMap<i64, Vec<f32>>,
    limit: usize,
    lambda: f64,
) {
    ranked.truncate(limit);
    let original = std::mem::take(ranked);
    if original.is_empty() {
        return;
    }
    let max_relevance = original.iter().map(|(score, _)| *score).fold(0.0_f64, f64::max).max(1e-9);
    let mut remaining: Vec<usize> = (0..original.len()).collect();
    let mut max_similarity = vec![0.0_f64; original.len()];
    let mut selected = Vec::with_capacity(original.len());
    while !remaining.is_empty() {
        let next_position = remaining
            .iter()
            .enumerate()
            .max_by(|(_, left), (_, right)| {
                let utility = |index: usize| {
                    lambda * (original[index].0 / max_relevance)
                        - (1.0 - lambda) * max_similarity[index]
                };
                utility(**left).total_cmp(&utility(**right))
            })
            .map(|(position, _)| position)
            .expect("non-empty MMR candidates");
        let chosen = remaining.remove(next_position);
        let chosen_id = original[chosen].1.key.strip_prefix("db:").and_then(|id| id.parse().ok());
        if let Some(chosen_embedding) = chosen_id.and_then(|id| embeddings.get(&id)) {
            for index in &remaining {
                let candidate_id = original[*index].1.key.strip_prefix("db:").and_then(|id| id.parse().ok());
                if let Some(candidate_embedding) = candidate_id.and_then(|id| embeddings.get(&id)) {
                    max_similarity[*index] = max_similarity[*index]
                        .max(cosine_similarity(candidate_embedding, chosen_embedding));
                }
            }
        }
        selected.push(original[chosen].clone());
    }
    *ranked = selected;
}

fn cosine_similarity(left: &[f32], right: &[f32]) -> f64 {
    let dot: f64 = left.iter().zip(right).map(|(a, b)| f64::from(*a) * f64::from(*b)).sum();
    let left_norm = left.iter().map(|value| f64::from(*value).powi(2)).sum::<f64>().sqrt();
    let right_norm = right.iter().map(|value| f64::from(*value).powi(2)).sum::<f64>().sqrt();
    dot / (left_norm * right_norm).max(1e-9)
}

fn apply_rerank_blend(
    store: &mut RagStore,
    reranker: &dyn Reranker,
    rerank_model: &str,
    query: &str,
    ranked: &mut [(f64, Candidate)],
) -> Result<bool, RagError> {
    let count = ranked.len().min(RERANK_TOP_K);
    let keys: Vec<String> = ranked[..count]
        .iter()
        .map(|(_, c)| {
            let text_hash = sha256_hex(c.chunk_text.as_bytes());
            sha256_hex(format!("{rerank_model}\0{query}\0{text_hash}").as_bytes())
        })
        .collect();

    let cached = store
        .get_rerank_scores(&keys)
        .map_err(|e| RagError::new("store_error", e))?;

    let mut miss_indices = Vec::new();
    let mut miss_texts = Vec::new();
    for (idx, key) in keys.iter().enumerate() {
        if !cached.contains_key(key) {
            miss_indices.push(idx);
            miss_texts.push(ranked[idx].1.chunk_text.as_str());
        }
    }

    let mut fresh_scores: HashMap<usize, f64> = HashMap::new();
    if !miss_texts.is_empty() {
        let Ok(scores) = reranker.rerank(query, &miss_texts) else {
            return Ok(false);
        };
        let mut to_cache = Vec::with_capacity(scores.len());
        for (idx, score) in miss_indices.into_iter().zip(scores) {
            fresh_scores.insert(idx, score);
            to_cache.push((keys[idx].clone(), score));
        }
        let _ = store.put_rerank_scores(&to_cache);
    }

    let mut rerank_scores = Vec::with_capacity(count);
    for (idx, key) in keys.iter().enumerate() {
        let score = cached
            .get(key)
            .copied()
            .or_else(|| fresh_scores.get(&idx).copied())
            .unwrap_or(0.0);
        rerank_scores.push(score);
    }

    position_aware_blend(&mut ranked[..count], &rerank_scores);
    ranked[..count].sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(true)
}

pub fn position_aware_blend_scores(rrf_scores: &[f64], rerank_scores: &[f64]) -> Vec<f64> {
    let max_rrf = rrf_scores
        .iter()
        .copied()
        .fold(0.0_f64, f64::max)
        .max(1e-9);
    rrf_scores
        .iter()
        .zip(rerank_scores)
        .enumerate()
        .map(|(idx, (rrf, rerank))| {
            let norm_rrf = (rrf / max_rrf).clamp(0.0, 1.0);
            let clamped_rerank = rerank.clamp(0.0, 1.0);
            let w_rrf = match idx {
                0..=2 => 0.75,
                3..=9 => 0.60,
                _ => 0.40,
            };
            w_rrf * norm_rrf + (1.0 - w_rrf) * clamped_rerank
        })
        .collect()
}

fn position_aware_blend(ranked: &mut [(f64, Candidate)], rerank_scores: &[f64]) {
    let rrf_scores: Vec<f64> = ranked.iter().map(|(s, _)| *s).collect();
    let blended = position_aware_blend_scores(&rrf_scores, rerank_scores);
    for ((slot, _), score) in ranked.iter_mut().zip(blended) {
        *slot = score;
    }
}

fn collapse_and_format<'a>(
    ranked: Vec<(f64, Candidate)>,
    queries: &[String],
    limit: usize,
    source_pdf: impl Fn(&str, &str) -> Option<&'a str>,
) -> Vec<SearchHit> {
    let mut snippet_terms: Vec<String> = Vec::new();
    for lq in queries {
        for term in lq.split_whitespace() {
            snippet_terms.push(term.to_owned());
        }
    }

    let mut per_file: HashMap<String, usize> = HashMap::new();
    let mut selected_fingerprints = Vec::<TrigramFingerprint>::new();
    let mut out = Vec::new();
    for (score, cand) in ranked {
        let base_path = cand.rel_path.strip_suffix("#annotations").unwrap_or(&cand.rel_path);
        let origin = source_pdf(base_path, cand.content_hash.as_deref().unwrap_or_default());
        let source_path = origin.unwrap_or(base_path);
        let count = per_file.entry(source_path.to_owned()).or_insert(0);
        if *count >= MAX_CHUNKS_PER_FILE {
            continue;
        }
        let check_dup = origin.is_some() || is_pdf_path(source_path);
        let cand_fp = TrigramFingerprint::from_text(&cand.chunk_text);
        if check_dup
            && selected_fingerprints
                .iter()
                .any(|other| cand_fp.is_near_duplicate_of(other))
        {
            continue;
        }
        *count += 1;
        selected_fingerprints.push(cand_fp);

        let markdown_cache = if cand.kind == "pdf"
            && matches!(cand.parse_tier.as_str(), "accurate" | "mineru" | "hybrid")
        {
            cand.content_hash
                .as_ref()
                .map(|h| format!(".folio/pdf-cache/{h}/full.md"))
        } else {
            None
        };

        let (snippet, keyword) = build_snippet(&cand.chunk_text, &snippet_terms);
        out.push(SearchHit {
            docid: cand.docid,
            path: cand.rel_path,
            kind: cand.kind,
            parse_tier: cand.parse_tier,
            heading: cand.heading_path,
            line_start: cand.line_start,
            line_end: cand.line_end,
            page: cand.page_num,
            score: (score * 1000.0).round() / 1000.0,
            snippet,
            keyword,
            markdown_cache,
            dirty_buffer: cand.dirty_buffer,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn search_dirty_buffers(
    dirty_docs: &[DirtyDocument],
    terms: &[String],
    allowed_paths: Option<&HashSet<String>>,
    under_dir: Option<&str>,
    extensions: &[String],
) -> Vec<Candidate> {
    let mut query_tokens: Vec<String> = Vec::new();
    for raw in terms {
        for tok in raw.split_whitespace() {
            let lower = tok.trim().to_ascii_lowercase();
            if !lower.is_empty() && !query_tokens.contains(&lower) {
                query_tokens.push(lower);
            }
        }
    }
    if query_tokens.is_empty() {
        return Vec::new();
    }

    let mut scored: Vec<(usize, Candidate)> = Vec::new();
    for doc in dirty_docs {
        if !path_matches_filters(&doc.rel_path, allowed_paths, under_dir, extensions) {
            continue;
        }
        let Some(kind) = doc_kind(&doc.rel_path) else {
            continue;
        };
        if kind == "pdf" {
            continue;
        }
        let path_lower = doc.rel_path.to_ascii_lowercase();
        let text_lower = doc.text.to_ascii_lowercase();
        if !query_tokens
            .iter()
            .any(|tok| path_lower.contains(tok.as_str()) || text_lower.contains(tok.as_str()))
        {
            continue;
        }
        let chunks = chunk_text_document_lexical(&doc.rel_path, kind, &doc.text);
        let docid = sha256_hex(doc.rel_path.as_bytes())[..8].to_owned();
        for chunk in chunks {
            let lower = chunk.chunk_text.to_ascii_lowercase();
            let hits: usize = query_tokens
                .iter()
                .filter(|t| lower.contains(t.as_str()))
                .count();
            if hits > 0 {
                scored.push((
                    hits,
                    Candidate {
                        key: format!("dirty:{}:{}", doc.rel_path, chunk.seq),
                        docid: docid.clone(),
                        rel_path: doc.rel_path.clone(),
                        kind: kind.to_owned(),
                        parse_tier: "dirty_buffer".to_owned(),
                        content_hash: None,
                        heading_path: chunk.heading_path,
                        line_start: chunk.line_start,
                        line_end: chunk.line_end,
                        page_num: None,
                        chunk_text: chunk.chunk_text,
                        dirty_buffer: true,
                    },
                ));
            }
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.into_iter().map(|(_, c)| c).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SubSearch, chunker::ChunkDraft};
    use tempfile::tempdir;

    #[test]
    fn kb_search_reuses_empty_hits_until_pdf_text_changes() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("rag.sqlite3");
        let mut writer = RagStore::open(&db_path, "test-embed", 2).unwrap();
        let reader = RagStore::open_readonly_for_search(&db_path, "test-embed", 2).unwrap();
        let mut cache = KbSearchCache::default();
        let query = "gradient";
        let initial = cache.search(&reader, query.into(), vec![]).unwrap();
        assert!(initial.all.is_empty());

        let mut chunk = ChunkDraft {
            seq: 0,
            heading_path: "scan.pdf".into(),
            line_start: None,
            line_end: None,
            page_num: Some(1),
            chunk_text: "draft scan".into(),
        };
        writer
            .upsert_document(
                "scan.pdf", "pdf", "pdf-hash", 1, 10, "needs_ocr",
                Some(&chunk.chunk_text), Some("fast_pdf"), Some(std::slice::from_ref(&chunk)),
            )
            .unwrap();
        let before_ocr = cache.search(&reader, query.into(), vec![]).unwrap();
        assert!(before_ocr.all.is_empty());
        assert!(!Arc::ptr_eq(&initial, &before_ocr));
        cache.search(&reader, "draft".into(), vec![]).unwrap();
        let chunk_id = writer.pending_vector_chunks(0, 1).unwrap()[0].chunk_id;
        writer.insert_chunk_vectors(&[(chunk_id, vec![1.0, 0.0])]).unwrap();
        let after_vectors = cache.search(&reader, query.into(), vec![]).unwrap();
        assert!(Arc::ptr_eq(&before_ocr, &after_vectors));

        chunk.chunk_text = "gradient descent".into();
        writer
            .upgrade_pdf_content(
                "pdf-hash", &chunk.chunk_text, "accurate", "indexed", std::slice::from_ref(&chunk),
            )
            .unwrap();
        let after_ocr = cache.search(&reader, query.into(), vec![]).unwrap();
        assert_eq!(after_ocr.pdf[0].path, "scan.pdf");

        writer.deactivate_missing(&HashSet::new()).unwrap();
        let after_delete = cache.search(&reader, query.into(), vec![]).unwrap();
        assert!(after_delete.all.is_empty());
    }

    #[test]
    fn kb_search_refreshes_hits_when_an_unsaved_draft_changes() {
        let dir = tempdir().unwrap();
        let store = RagStore::open(&dir.path().join("rag.sqlite3"), "test-embed", 2).unwrap();
        let mut cache = KbSearchCache::default();
        let mut draft = DirtyDocument {
            rel_path: "note.md".into(),
            text: "A note about gradient descent.".into(),
        };
        let initial = cache.search(&store, "gradient".into(), vec![draft.clone()]).unwrap();
        assert!(initial.notes[0].dirty_buffer);

        draft.text = "A note about eigenvalues.".into();
        let updated = cache.search(&store, "gradient".into(), vec![draft]).unwrap();
        assert!(updated.all.is_empty());
    }

    #[test]
    fn kb_hit_resolves_the_body_keyword_in_its_own_section() {
        let dir = tempdir().unwrap();
        let store = RagStore::open(&dir.path().join("rag.sqlite3"), "test-embed", 2).unwrap();
        let text = concat!(
            "## 前一节\r\n已有时间复杂度。\r\n\r\n",
            "## 时间复杂度\r\n\r\n先看递归式。\r\n",
            "该算法的**时间复杂度**为 O(n)。\r\n",
        );
        let draft = DirtyDocument {
            rel_path: "note.md".into(),
            text: text.into(),
        };
        let hits = KbSearchCache::default()
            .search(&store, "时间复杂度".into(), vec![draft])
            .unwrap();
        let hit = hits.notes.iter().find(|hit| hit.line_start == Some(4)).unwrap();
        let range = hit.source_keyword(text).unwrap();
        assert_eq!(&text[range.clone()], "时间复杂度");
        assert_eq!(range.start, text.rfind("时间复杂度").unwrap());
    }

    #[test]
    fn rrf_rewards_multi_list_and_collapses_same_file() {
        let c1 = Candidate {
            key: "db:1".into(),
            docid: "aaaa1111".into(),
            rel_path: "a.md".into(),
            kind: "md".into(),
            parse_tier: "source".into(),
            content_hash: None,
            heading_path: "a.md > H1".into(),
            line_start: Some(1),
            line_end: Some(10),
            page_num: None,
            chunk_text: "[a.md > H1]\nAlpha beta gamma".into(),
            dirty_buffer: false,
        };
        let c2 = Candidate {
            key: "db:2".into(),
            rel_path: "a.md".into(),
            ..c1.clone()
        };
        let c3 = Candidate {
            key: "db:3".into(),
            rel_path: "a.md".into(),
            ..c1.clone()
        };
        let c4 = Candidate {
            key: "db:4".into(),
            docid: "bbbb2222".into(),
            rel_path: "b.md".into(),
            ..c1.clone()
        };
        let c5 = Candidate {
            key: "db:5".into(),
            rel_path: "a.md".into(),
            ..c1.clone()
        };
        let c6 = Candidate {
            key: "db:6".into(),
            rel_path: "a.md".into(),
            ..c1.clone()
        };

        let lists = vec![
            (
                2.0,
                vec![c1.clone(), c2.clone(), c3.clone(), c5, c6, c4.clone()],
            ),
            (1.0, vec![c4, c1]),
        ];
        let ranked = fuse_rrf(&lists);
        let hits = collapse_and_format(ranked, &["Alpha".to_owned()], 6, |_, _| None);
        assert_eq!(hits.len(), 5);
        assert_eq!(hits[0].docid, "aaaa1111");
        assert!(hits.iter().any(|h| h.path == "b.md"));
    }

    #[test]
    fn exported_markdown_shares_pdf_quota_and_collapses_near_duplicate_text() {
        let make_candidate = |key: &str, path: &str, text: &str, hash: &str, kind: &str| Candidate {
            key: key.into(),
            docid: key.into(),
            rel_path: path.into(),
            kind: kind.into(),
            parse_tier: "source".into(),
            content_hash: Some(hash.into()),
            heading_path: key.into(),
            line_start: Some(1),
            line_end: Some(2),
            page_num: None,
            chunk_text: text.into(),
            dirty_buffer: false,
        };
        let pdf = make_candidate("pdf", "papers/book.pdf", "The quick brown fox jumps over the lazy dog.", "pdf-hash", "pdf");
        let exported = make_candidate("export", "papers/book_folio-parse.md", "the quick brown fox jumps over the lazy dog", "md-hash", "md");
        let distinct = make_candidate("distinct", "papers/book_folio-parse.md", "A separate theorem is explained in this chapter.", "md-hash", "md");
        let hits = collapse_and_format(
            vec![(1.0, pdf), (0.9, exported), (0.8, distinct)], &[], 5,
            |path, hash| (path == "papers/book_folio-parse.md" && hash == "md-hash")
                .then_some("papers/book.pdf"),
        );
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].path, "papers/book.pdf");
        assert!(hits[1].snippet.contains("separate theorem"));
    }

    #[test]
    fn position_aware_blend_protects_top_ranks_and_promotes_lower_hits() {
        let mut rrf = vec![0.10; 12];
        rrf[0] = 1.0; // rank 1
        rrf[11] = 0.2; // rank 12
        let mut rerank = vec![0.1; 12];
        rerank[0] = 0.0; // reranker dislikes rank 1
        rerank[11] = 1.0; // reranker strongly prefers rank 12

        let blended = position_aware_blend_scores(&rrf, &rerank);
        // Rank 1 keeps 0.75 weight from RRF (0.75) vs rank 12 getting 0.60*1.0 + 0.40*0.2 = 0.68.
        assert!((blended[0] - 0.75).abs() < 1e-6);
        assert!((blended[11] - 0.68).abs() < 1e-6);
    }

    #[test]
    fn vector_search_uses_mmr_to_choose_a_diverse_second_result() {
        let dir = tempdir().unwrap();
        let mut store = RagStore::open(&dir.path().join("rag.sqlite3"), "test", 2).unwrap();
        let drafts = [
            ("first.md", "hash-1", "first candidate"),
            ("similar.md", "hash-2", "near duplicate candidate"),
            ("distinct.md", "hash-3", "different relevant candidate"),
        ];
        for (path, hash, text) in drafts {
            let chunk = ChunkDraft {
                seq: 0,
                heading_path: path.into(),
                line_start: Some(1),
                line_end: Some(1),
                page_num: None,
                chunk_text: text.into(),
            };
            store.upsert_document(path, "md", hash, 1, text.len() as i64, "indexed", Some(text), Some("source"), Some(std::slice::from_ref(&chunk))).unwrap();
        }
        let pending = store.pending_vector_chunks(0, 3).unwrap();
        store.insert_chunk_vectors(&[
            (pending[0].chunk_id, vec![1.0, 0.0]),
            (pending[1].chunk_id, vec![0.99, 0.01]),
            (pending[2].chunk_id, vec![0.0, 1.0]),
        ]).unwrap();
        let mut vector_hits = store.search_vec(&[1.0, 0.0], None, None, &[], 3).unwrap();
        vector_hits.sort_by(|a, b| {
            let priority = |hit: &ScoredChunk| match hit.rel_path.as_str() {
                "first.md" => 3_usize,
                "similar.md" => 2_usize,
                _ => 1_usize,
            };
            priority(b).cmp(&priority(a))
        });
        let candidates = chunks_to_candidates(vector_hits, false, &HashSet::new());
        let mut ranked: Vec<_> = candidates.into_iter().enumerate()
            .map(|(rank, candidate)| ((3 - rank) as f64, candidate))
            .collect();
        let ids: Vec<_> = ranked.iter().filter_map(|(_, candidate)| candidate.key.strip_prefix("db:")?.parse().ok()).collect();
        let embeddings = store.candidate_vectors(&ids).unwrap();
        rerank_with_mmr(&mut ranked, &embeddings, 3, 0.75);
        assert_eq!(ranked[0].1.rel_path, "first.md");
        assert_eq!(ranked[1].1.rel_path, "similar.md");
    }

    #[test]
    fn vector_mmr_selects_relevant_diverse_chunks_without_model_calls() {
        let candidate = |key: &str| Candidate {
            key: format!("db:{key}"),
            docid: key.into(),
            rel_path: format!("{key}.md"),
            kind: "md".into(),
            parse_tier: "source".into(),
            content_hash: Some(format!("{key}-hash")),
            heading_path: key.into(),
            line_start: Some(1),
            line_end: Some(1),
            page_num: None,
            chunk_text: key.into(),
            dirty_buffer: false,
        };
        let mut ranked = vec![(1.0, candidate("1")), (0.95, candidate("2")), (0.8, candidate("3"))];
        let embeddings = HashMap::from([
            (1, vec![1.0, 0.0]),
            (2, vec![0.99, 0.01]),
            (3, vec![0.0, 1.0]),
        ]);
        rerank_with_mmr(&mut ranked, &embeddings, 3, 0.75);
        assert_eq!(ranked[0].1.key, "db:1");
        assert_eq!(ranked[1].1.key, "db:3");
    }

    #[test]
    fn exact_short_keyword_hits_are_not_suppressed_as_near_duplicates() {
        let dir = tempdir().unwrap();
        let mut store = RagStore::open(&dir.path().join(".folio/rag.sqlite3"), "test-embed", 4).unwrap();
        let first = ChunkDraft {
            seq: 0,
            heading_path: "one.md".into(),
            line_start: Some(1),
            line_end: Some(2),
            page_num: None,
            chunk_text: "gradient descent update rule".into(),
        };
        let second = ChunkDraft {
            seq: 0,
            heading_path: "two.md".into(),
            line_start: Some(1),
            line_end: Some(2),
            page_num: None,
            chunk_text: "gradient descent is the exact term definition".into(),
        };
        store.upsert_document("one.md", "md", "one-hash", 1, 30, "indexed", Some(&first.chunk_text), Some("source"), Some(std::slice::from_ref(&first))).unwrap();
        store.upsert_document("two.md", "md", "two-hash", 1, 40, "indexed", Some(&second.chunk_text), Some("source"), Some(std::slice::from_ref(&second))).unwrap();
        let response = search_project(
            &mut store,
            &SearchRequest {
                searches: vec![SubSearch { kind: SubSearchType::Lex, query: "gradient descent".into() }],
                intent: None,
                rerank: None,
                extensions: Vec::new(),
                under_directory: None,
                limit: 5,
            },
            &[],
            None,
            SearchServices { embed_client: None, rerank_client: None, rerank_model: "test" },
            |_, _| None,
            &AtomicBool::new(false),
        ).unwrap();
        assert_eq!(response.results.len(), 2);
    }

    #[test]
    fn search_degrades_gracefully_and_includes_dirty_buffers() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("rag.sqlite3");
        let mut store = RagStore::open(&db, "test-embed", 4).unwrap();
        let chunks = vec![ChunkDraft {
            seq: 0,
            heading_path: "old.md > Sec".into(),
            line_start: Some(1),
            line_end: Some(3),
            page_num: None,
            chunk_text: "[old.md > Sec]\nOld disk content with Lagrange multiplier.".into(),
        }];
        store
            .upsert_document(
                "old.md",
                "md",
                "hash00001111",
                1,
                32,
                "indexed",
                Some("Old disk content with Lagrange multiplier."),
                Some("source"),
                Some(&chunks),
            )
            .unwrap();

        let dirty = vec![DirtyDocument {
            rel_path: "old.md".into(),
            text: "# Sec\nFresh unsaved Lagrange dual bound.\n".into(),
        }];
        let req = SearchRequest {
            searches: vec![SubSearch {
                kind: SubSearchType::Vec,
                query: "Lagrange".into(),
            }],
            intent: None,
            rerank: Some(true),
            extensions: vec![],
            under_directory: None,
            limit: 5,
        };
        let cancel = AtomicBool::new(false);
        let resp = search_project(
            &mut store,
            &req,
            &dirty,
            None,
            SearchServices {
                embed_client: None,
                rerank_client: None,
                rerank_model: "rerank",
            },
            |_, _| None,
            &cancel,
        )
        .unwrap();
        assert_eq!(resp.mode_used, "keyword_only");
        assert!(resp.degraded_reason.is_some());
        assert_eq!(resp.results.len(), 1);
        assert!(resp.results[0].dirty_buffer);
        assert!(resp.results[0].snippet.contains("Fresh unsaved"));

        let lex_only = SearchRequest {
            searches: vec![SubSearch {
                kind: SubSearchType::Lex,
                query: "Lagrange".into(),
            }],
            intent: None,
            rerank: None,
            extensions: vec![],
            under_directory: None,
            limit: 5,
        };
        let lex_resp = search_project(
            &mut store,
            &lex_only,
            &dirty,
            None,
            SearchServices {
                embed_client: None,
                rerank_client: None,
                rerank_model: "rerank",
            },
            |_, _| None,
            &cancel,
        )
        .unwrap();
        assert_eq!(lex_resp.mode_used, "keyword_only");
        assert!(lex_resp.degraded_reason.is_none());
        assert_eq!(lex_resp.results.len(), 1);
    }
}
