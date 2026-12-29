//! Project file, annotation and vector synchronization.

use super::{
    AccuratePdfMode, RagConfig, RagError, ReindexReport,
    client::EmbeddingClient,
    extract::chunk_annotations,
    doc_kind, ocr,
};
use crate::{
    annotations::AnnotationItem,
    export_provenance::{
        has_folio_pdf_fingerprint, load_derived_markdown_entries,
        load_derived_pdf_hashes,
    },
    files::sha256_hex,
    storage,
};
use folio_rag::{
    check_cancelled, chunker::chunk_text_document, search::QueryEmbedder,
    store::{DocumentMeta, RagStore},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::ErrorKind,
    path::Path,
    sync::atomic::AtomicBool,
    time::UNIX_EPOCH,
};

const EMBED_SYNC_PAGE: usize = 64;
const SYNC_COMMIT_BATCH: usize = 64;

pub struct SyncOptions<'a> {
    pub config: &'a RagConfig,
    pub embed_client: Option<&'a EmbeddingClient>,
    pub force_rebuild: bool,
    pub accurate_mode: Option<AccuratePdfMode>,
    pub accurate_paths: &'a [String],
}

pub fn sync_project(
    root: &Path,
    eligible_paths: &[String],
    store: &mut RagStore,
    opts: SyncOptions<'_>,
    cancelled: &AtomicBool,
) -> Result<ReindexReport, RagError> {
    check_cancelled(cancelled)?;
    if opts.force_rebuild {
        store
            .reset_index(&opts.config.embed_model, opts.config.embed_dim)
            .map_err(|e| RagError::new("store_error", e))?;
    }

    let existing = store
        .active_documents()
        .map_err(|e| RagError::new("store_error", e))?;
    let derived_hashes = load_derived_pdf_hashes(root);
    let derived_markdown = load_derived_markdown_entries(root);
    let mut live_set = HashSet::with_capacity(eligible_paths.len());
    let mut updated_files = 0usize;
    let mut skipped_unchanged = 0usize;

    for path_chunk in eligible_paths.chunks(SYNC_COMMIT_BATCH) {
        let mut batch = store
            .begin_batch()
            .map_err(|e| RagError::new("store_error", e))?;

        for rel_path in path_chunk {
            check_cancelled(cancelled)?;

            let Some(kind) = doc_kind(rel_path) else {
                continue;
            };
            let abs_path = root.join(rel_path);
            let meta = match fs::metadata(&abs_path) {
                Ok(meta) => meta,
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                Err(err) => {
                    return Err(RagError::new(
                        "io_error",
                        format!("读取文件属性失败 ({rel_path}): {err}"),
                    ));
                }
            };
            let file_size = meta.len() as i64;
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos() as i64);

            if let Some(prev) = existing.get(rel_path)
                && prev.mtime_ns == mtime_ns
                && prev.file_size == file_size
                && derived_markdown.get(rel_path).is_none_or(|entry| {
                    fs::read(&abs_path)
                        .is_ok_and(|bytes| sha256_hex(&bytes) == entry.markdown_hash)
                })
            {
                live_set.insert(rel_path.clone());
                skipped_unchanged += 1;
                continue;
            }

            // Deactivate only confirmed missing paths, including a removal between stat and read.
            let bytes = match fs::read(&abs_path) {
                Ok(bytes) => bytes,
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                Err(err) => {
                    return Err(RagError::new("io_error", format!("读取文件失败 ({rel_path}): {err}")));
                }
            };
            check_cancelled(cancelled)?;
            live_set.insert(rel_path.clone());
            let content_hash = if kind == "pdf" {
                let hash = folio_pdf::ops::content_hash_hex(&bytes);
                ocr::migrate_legacy_cache_if_needed(root, &hash, &bytes)?;
                hash
            } else {
                sha256_hex(&bytes)
            };
            if kind == "md"
                && let Some(export) = derived_markdown.get(rel_path)
                && export.markdown_hash == content_hash
                && rel_path
                    .strip_suffix("_folio-parse.md")
                    .is_some_and(|stem| {
                        Path::new(&export.source_pdf_path)
                            .file_stem()
                            .is_some_and(|source_stem| source_stem.to_string_lossy().eq_ignore_ascii_case(stem.rsplit('/').next().unwrap_or(stem)))
                    })
            {
                let source_is_indexed = existing
                    .get(&export.source_pdf_path)
                    .is_some_and(|source| source.content_hash == export.source_pdf_hash)
                    || batch
                        .has_active_document_hash(&export.source_pdf_path, &export.source_pdf_hash)
                        .map_err(|err| RagError::new("store_error", err))?
                    || batch
                        .indexed_content_status(&export.source_pdf_hash)
                        .map_err(|err| RagError::new("store_error", err))?
                        .is_some();
                if source_is_indexed {
                    // Reverting an edited export removes its independent Markdown index. The PDF
                    // remains live and owns the shared content chunks for the original export.
                    live_set.remove(rel_path);
                    updated_files += 1;
                    continue;
                }
            }
            if kind == "pdf"
                && (derived_hashes.contains(&content_hash)
                    || has_folio_pdf_fingerprint(&bytes)
                    || (!derived_hashes.is_empty() && derived_hashes.contains(&sha256_hex(&bytes))))
            {
                let derived_key = format!("derived:{content_hash}");
                batch
                    .upsert_document_meta(
                        rel_path,
                        kind,
                        &derived_key,
                        mtime_ns,
                        file_size,
                        "derived",
                        Some(0),
                        Some("derived"),
                        None,
                        Some(&[]),
                    )
                    .map_err(|e| RagError::new("store_error", e))?;
                updated_files += 1;
            } else if let Some(status) = batch
                .indexed_content_status(&content_hash)
                .map_err(|e| RagError::new("store_error", e))?
            {
                batch
                    .upsert_document_meta(
                        rel_path,
                        kind,
                        &content_hash,
                        mtime_ns,
                        file_size,
                        &status,
                        None,
                        None,
                        None,
                        None,
                    )
                    .map_err(|e| RagError::new("store_error", e))?;
                updated_files += 1;
            } else if kind == "pdf" {
                if let Some(cached) = ocr::load_cached_pdf(root, rel_path, &content_hash) {
                    let status = if cached.needs_ocr {
                        "needs_ocr"
                    } else {
                        "indexed"
                    };
                    batch
                        .upsert_document_meta(
                            rel_path,
                            kind,
                            &content_hash,
                            mtime_ns,
                            file_size,
                            status,
                            Some(cached.byte_len),
                            Some(cached.parse_tier),
                            cached.total_pages.zip(cached.missing_pages),
                            Some(&cached.chunks),
                        )
                        .map_err(|e| RagError::new("store_error", e))?;
                    updated_files += 1;
                } else {
                    match super::extract::extract_and_chunk_pdf_with_pages(rel_path, &bytes) {
                        Ok((extracted, pages)) => {
                            ocr::write_pages_cache(&ocr::cache_dir(root, &content_hash), &pages, None)
                                .map_err(|e| RagError::new("io_error", e))?;
                            let status = if extracted.needs_ocr {
                                "needs_ocr"
                            } else {
                                "indexed"
                            };
                            batch
                                .upsert_document_meta(
                                    rel_path,
                                    kind,
                                    &content_hash,
                                    mtime_ns,
                                    file_size,
                                    status,
                                    Some(extracted.byte_len),
                                    Some(extracted.parse_tier),
                                    extracted.total_pages.zip(extracted.missing_pages),
                                    Some(&extracted.chunks),
                                )
                                .map_err(|e| RagError::new("store_error", e))?;
                            updated_files += 1;
                        }
                        Err(_) => {
                            batch
                                .upsert_document_meta(
                                    rel_path,
                                    kind,
                                    &content_hash,
                                    mtime_ns,
                                    file_size,
                                    "needs_ocr",
                                    Some(0),
                                    Some("fast_pdf"),
                                    None,
                                    Some(&[]),
                                )
                                .map_err(|e| RagError::new("store_error", e))?;
                            updated_files += 1;
                        }
                    }
                }
            } else {
                let text = String::from_utf8_lossy(&bytes);
                let extracted = chunk_text_document(rel_path, kind, &text);
                batch
                    .upsert_document_meta(
                        rel_path,
                        kind,
                        &content_hash,
                        mtime_ns,
                        file_size,
                        "indexed",
                        Some(extracted.byte_len),
                        Some(extracted.parse_tier),
                        None,
                        Some(&extracted.chunks),
                    )
                    .map_err(|e| RagError::new("store_error", e))?;
                updated_files += 1;
            }
        }

        batch
            .commit()
            .map_err(|e| RagError::new("store_error", e))?;
    }

    for (markdown_path, export) in &derived_markdown {
        if eligible_paths.contains(&export.source_pdf_path)
            && Path::new(markdown_path).file_stem().is_some_and(|markdown_stem| {
                markdown_stem
                    .to_string_lossy()
                    .strip_suffix("_folio-parse")
                    .is_some_and(|stem| {
                        Path::new(&export.source_pdf_path)
                            .file_stem()
                            .is_some_and(|pdf_stem| pdf_stem.to_string_lossy().eq_ignore_ascii_case(stem))
                    })
            })
            && fs::read(root.join(markdown_path))
                .is_ok_and(|bytes| sha256_hex(&bytes) == export.markdown_hash)
        {
            live_set.insert(export.source_pdf_path.clone());
        }
    }

    updated_files += sync_annotations(root, eligible_paths, store, &mut live_set, &existing)?;

    check_cancelled(cancelled)?;
    let removed_files = store
        .deactivate_missing(&live_set)
        .map_err(|e| RagError::new("store_error", e))?;

    let mut accurate_stats = ocr::AccurateUpgradeStats::default();
    if let Some(accurate_mode) = opts.accurate_mode {
        accurate_stats = ocr::upgrade_pdfs(
            root,
            store,
            opts.config,
            accurate_mode,
            opts.accurate_paths,
            cancelled,
        )?;
    }

    let mut embedded_chunks = 0usize;
    let mut embed_server_ready = false;
    if let Some(client) = opts.embed_client {
        check_cancelled(cancelled)?;
        // Finish the incremental sync without starting a model if the index has no vector work.
        let mut pending = store
            .pending_vector_chunks(0, EMBED_SYNC_PAGE)
            .map_err(|e| RagError::new("store_error", e))?;
        embed_server_ready = !pending.is_empty() && client.ensure_ready();
        // Each successful batch advances this sync's cursor. A fresh sync starts at the
        // beginning and can retry any chunks left pending after an interruption.
        while let Some(last_chunk) = pending.last().filter(|_| embed_server_ready) {
            check_cancelled(cancelled)?;
            let texts: Vec<&str> = pending.iter().map(|c| c.chunk_text.as_str()).collect();
            let vectors = client
                .embed_documents(&texts)
                .map_err(|e| RagError::new("embed_error", e))?;
            check_cancelled(cancelled)?;
            let pairs: Vec<(i64, Vec<f32>)> = pending
                .iter()
                .zip(vectors)
                .map(|(chunk, vec)| (chunk.chunk_id, vec))
                .collect();
            store
                .insert_chunk_vectors(&pairs)
                .map_err(|e| RagError::new("store_error", e))?;
            embedded_chunks += pairs.len();
            pending = store
                .pending_vector_chunks(last_chunk.chunk_id, EMBED_SYNC_PAGE)
                .map_err(|e| RagError::new("store_error", e))?;
        }
    }

    let stats = store.stats().map_err(|e| RagError::new("store_error", e))?;
    Ok(ReindexReport {
        scanned_files: eligible_paths.len(),
        updated_files,
        skipped_unchanged,
        removed_files,
        embedded_chunks,
        pending_vectors: stats.pending_vectors,
        embed_server_ready,
        accurate_upgraded_pdfs: accurate_stats.upgraded_pdfs,
        accurate_failed_pdfs: accurate_stats.failed_pdfs,
        needs_ocr_files: stats.needs_ocr_files,
    })
}

fn sync_annotations(
    root: &Path,
    eligible_paths: &[String],
    store: &mut RagStore,
    live_set: &mut HashSet<String>,
    existing: &HashMap<String, DocumentMeta>,
) -> Result<usize, RagError> {
    let mut sidecars = BTreeSet::new();
    for path in eligible_paths {
        let dir = path.rsplit_once('/').map_or("", |(parent, _)| parent);
        let pdf = crate::files::is_pdf(Path::new(path));
        let sidecar = crate::annotations::annotations_store_path(&root.join(path));
        sidecars.insert((dir, sidecar, pdf));
    }

    let mut updated = 0usize;
    let mut batch = store
        .begin_batch()
        .map_err(|e| RagError::new("store_error", e))?;
    for (dir, sidecar, pdf) in sidecars {
        let meta = match fs::metadata(&sidecar) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(RagError::new(
                    "io_error",
                    format!("读取批注文件属性失败 ({}): {err}", sidecar.display()),
                ));
            }
        };
        let items = storage::read_json::<Vec<AnnotationItem>>(&sidecar)
            .map_err(|err| RagError::new("io_error", format!("读取批注失败 ({}): {err}", sidecar.display())))?;
        if items.is_empty() {
            continue;
        }
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as i64);

        let mut grouped: BTreeMap<String, Vec<AnnotationItem>> = BTreeMap::new();
        for item in items {
            let item_is_pdf = crate::files::is_pdf(Path::new(&item.file));
            if item_is_pdf != pdf || pdf && item.comment.is_empty() {
                continue;
            }
            let target_rel = if dir.is_empty() {
                item.file.clone()
            } else {
                format!("{dir}/{}", item.file)
            };
            if live_set.contains(&target_rel) {
                grouped.entry(target_rel).or_default().push(item);
            }
        }

        for (target_rel, group) in grouped {
            let syn_path = format!("{target_rel}#annotations");
            // The index depends on anchors as well as text. Compare the source group before
            // tokenizing so an edit to a neighboring document does not rechunk this one.
            let source = serde_json::to_vec(&(&target_rel, &group))
                .map_err(|err| RagError::new("io_error", format!("序列化批注失败 ({target_rel}): {err}")))?;
            let hash = format!("{}:annotation", sha256_hex(&source));
            if existing.get(&syn_path).is_some_and(|prev| prev.content_hash == hash) {
                live_set.insert(syn_path);
                continue;
            }
            let extracted = chunk_annotations(&target_rel, &group);
            if extracted.chunks.is_empty() {
                continue;
            }
            live_set.insert(syn_path.clone());
            batch
                .upsert_document_meta(
                    &syn_path,
                    "annotation",
                    &hash,
                    mtime_ns,
                    source.len() as i64,
                    "indexed",
                    Some(extracted.byte_len),
                    Some(extracted.parse_tier),
                    None,
                    Some(&extracted.chunks),
                )
                .map_err(|e| RagError::new("store_error", e))?;
            updated += 1;
        }
    }
    batch
        .commit()
        .map_err(|e| RagError::new("store_error", e))?;
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rag::client::RerankClient;
    use folio_rag::{SearchRequest, SubSearch, SubSearchType, search::{SearchServices, search_project}};
    use tempfile::tempdir;

    #[test]
    fn sync_project_indexes_annotations_and_cached_accurate_pdfs() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("papers")).unwrap();
        fs::create_dir_all(root.join("papers/.folio")).unwrap();
        fs::write(root.join("papers/sample.pdf"), b"%PDF-1.4 dummy").unwrap();
        let pdf_hash = sha256_hex(b"%PDF-1.4 dummy");
        let cache = ocr::cache_dir(root, &pdf_hash);
        fs::create_dir_all(&cache).unwrap();
        fs::write(
            cache.join("full.md"),
            "# Theorem\n\nProximal gradient convergence rate.\n",
        )
        .unwrap();
        fs::write(
            root.join("papers/.folio/pdf-marks.json"),
            r#"[{"id":1,"file":"sample.pdf","page":2,"quote":"Proximal gradient","occurrence":0,"color":"yellow","comment":"Key step in proof"}]"#,
        )
        .unwrap();

        let db = root.join(".folio/rag.sqlite3");
        let cfg = RagConfig::default();
        let mut store = RagStore::open(&db, &cfg.embed_model, cfg.embed_dim).unwrap();
        let cancel = AtomicBool::new(false);
        let sync = |store: &mut RagStore| sync_project(
            root,
            &["papers/sample.pdf".to_owned()],
            store,
            SyncOptions {
                config: &cfg,
                embed_client: None,
                force_rebuild: false,
                accurate_mode: None,
                accurate_paths: &[],
            },
            &cancel,
        );
        let report = sync(&mut store).unwrap();

        assert_eq!(report.updated_files, 2); // pdf + annotation
        let ann_hits = store
            .search_fts("Key step in proof", None, None, &[], 5)
            .unwrap();
        assert_eq!(ann_hits.len(), 1);
        assert_eq!(ann_hits[0].kind, "annotation");
        assert_eq!(ann_hits[0].page_num, Some(3));

        fs::write(
            root.join("papers/.folio/pdf-marks.json"),
            r#"[{"id":1,"file":"sample.pdf","page":3,"quote":"Proximal gradient","occurrence":0,"color":"yellow","comment":"Key step in proof"}]"#,
        )
        .unwrap();
        sync(&mut store).unwrap();
        let moved_hits = store.search_fts("Key step in proof", None, None, &[], 5).unwrap();
        assert_eq!(moved_hits.len(), 1);
        assert_eq!(moved_hits[0].page_num, Some(4));
    }

    #[test]
    #[ignore = "requires local llama-server binary and GGUF models"]
    fn live_llama_server_end_to_end() {
        let embed_path = std::env::var("FOLIO_LIVE_EMBED_MODEL")
            .unwrap_or_else(|_| "D:/Models/folio-rag/Qwen3-Embedding-0.6B-Q8_0.gguf".into());
        let rerank_path = std::env::var("FOLIO_LIVE_RERANK_MODEL")
            .unwrap_or_else(|_| "D:/Models/folio-rag/qwen3-reranker-0.6b-q8_0.gguf".into());
        let pdf_src = std::env::var("FOLIO_LIVE_PDF").ok();

        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("opt.md"),
            "# 凸优化笔记\n\n## KKT 互补松弛\n\n在强对偶成立时，最优解满足互补松弛条件 $\\lambda_i^* g_i(x^*) = 0$。\n",
        )
        .unwrap();
        fs::write(
            root.join("cooking.md"),
            "# 家常菜谱\n\n番茄炒蛋需要先将鸡蛋打散，热锅冷油滑炒后盛出。\n",
        )
        .unwrap();

        let mut files = vec!["opt.md".to_owned(), "cooking.md".to_owned()];
        if let Some(pdf) = pdf_src.as_deref().filter(|p| Path::new(p).exists()) {
            fs::copy(pdf, root.join("adam.pdf")).unwrap();
            files.push("adam.pdf".to_owned());
        }

        let cfg = RagConfig {
            embed_url: "http://127.0.0.1:18111".into(),
            rerank_url: "http://127.0.0.1:18112".into(),
            embed_model_path: embed_path,
            rerank_model_path: rerank_path,
            auto_manage_server: true,
            ..RagConfig::default()
        };

        let embed_client = EmbeddingClient::from_config(&cfg).unwrap();
        let rerank_client = RerankClient::from_config(&cfg).unwrap();
        let db = root.join(".folio/rag.sqlite3");
        let mut store = RagStore::open(&db, &cfg.embed_model, cfg.embed_dim).unwrap();
        let cancel = AtomicBool::new(false);

        let report = sync_project(
            root,
            &files,
            &mut store,
            SyncOptions {
                config: &cfg,
                embed_client: Some(&embed_client),
                force_rebuild: false,
                accurate_mode: None,
                accurate_paths: &[],
            },
            &cancel,
        )
        .unwrap();
        assert!(report.embed_server_ready);
        assert!(report.embedded_chunks >= 2);
        assert_eq!(report.pending_vectors, 0);

        let resp = search_project(
            &mut store,
            &SearchRequest {
                searches: vec![
                    SubSearch {
                        kind: SubSearchType::Lex,
                        query: "KKT".into(),
                    },
                    SubSearch {
                        kind: SubSearchType::Vec,
                        query: "complementary slackness condition".into(),
                    },
                ],
                intent: Some("什么时候满足互补松弛？".into()),
                rerank: Some(true),
                extensions: vec![],
                under_directory: None,
                limit: 3,
            },
            &[],
            None,
            SearchServices {
                embed_client: Some(&embed_client),
                rerank_client: Some(&rerank_client),
                rerank_model: &cfg.rerank_model,
            },
            |_, _| None,
            &cancel,
        )
        .unwrap();
        println!("live_resp: {resp:#?}");
        assert_eq!(resp.mode_used, "hybrid+rerank");
        assert_eq!(resp.results[0].path, "opt.md");

        if files.iter().any(|f| f == "adam.pdf") {
            let pdf_resp = search_project(
                &mut store,
                &SearchRequest {
                    searches: vec![
                        SubSearch {
                            kind: SubSearchType::Lex,
                            query: "Adam moment".into(),
                        },
                        SubSearch {
                            kind: SubSearchType::Vec,
                            query: "Adam bias-corrected first and second moment estimates".into(),
                        },
                    ],
                    intent: Some("Adam bias-corrected first and second moment estimates".into()),
                    rerank: Some(true),
                    extensions: vec![],
                    under_directory: None,
                    limit: 3,
                },
                &[],
                None,
                SearchServices {
                    embed_client: Some(&embed_client),
                    rerank_client: Some(&rerank_client),
                    rerank_model: &cfg.rerank_model,
                },
                |_, _| None,
                &cancel,
            )
            .unwrap();
            println!("pdf_resp: {pdf_resp:#?}");
            assert_eq!(pdf_resp.mode_used, "hybrid+rerank");
            assert_eq!(pdf_resp.results[0].path, "adam.pdf");
            assert!(pdf_resp.results[0].page.is_some());
        }

        crate::rag::client::shutdown_managed_servers();
    }

    #[test]
    #[ignore = "requires PaddleOCR token and local llama-server GGUFs"]
    fn live_accurate_pdf_upgrade_and_search() {
        let embed_path = std::env::var("FOLIO_LIVE_EMBED_MODEL")
            .unwrap_or_else(|_| "D:/Models/folio-rag/Qwen3-Embedding-0.6B-Q8_0.gguf".into());
        let rerank_path = std::env::var("FOLIO_LIVE_RERANK_MODEL")
            .unwrap_or_else(|_| "D:/Models/folio-rag/qwen3-reranker-0.6b-q8_0.gguf".into());
        let pdf_src = std::env::var("FOLIO_LIVE_PDF").expect("set FOLIO_LIVE_PDF");
        let paddleocr_token = ocr::resolve_ocr_token(&RagConfig::default());
        assert!(
            !paddleocr_token.is_empty(),
            "set PADDLEOCR_ACCESS_TOKEN or PADDLEOCR_MCP_AISTUDIO_ACCESS_TOKEN"
        );

        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::copy(&pdf_src, root.join("adam.pdf")).unwrap();

        let cfg = RagConfig {
            embed_url: "http://127.0.0.1:18121".into(),
            rerank_url: "http://127.0.0.1:18122".into(),
            embed_model_path: embed_path,
            rerank_model_path: rerank_path,
            auto_manage_server: true,
            paddleocr_token,
            ..RagConfig::default()
        };
        let embed_client = EmbeddingClient::from_config(&cfg).unwrap();
        let rerank_client = RerankClient::from_config(&cfg).unwrap();
        let db = root.join(".folio/rag.sqlite3");
        let mut store = RagStore::open(&db, &cfg.embed_model, cfg.embed_dim).unwrap();
        let cancel = AtomicBool::new(false);

        let report = sync_project(
            root,
            &["adam.pdf".to_owned()],
            &mut store,
            SyncOptions {
                config: &cfg,
                embed_client: Some(&embed_client),
                force_rebuild: false,
                accurate_mode: Some(AccuratePdfMode::All),
                accurate_paths: &[],
            },
            &cancel,
        )
        .unwrap();
        assert_eq!(report.accurate_upgraded_pdfs, 1);
        assert!(report.accurate_failed_pdfs.is_empty());
        assert_eq!(report.pending_vectors, 0);

        let pdf_hash = folio_pdf::ops::content_hash_hex(&fs::read(root.join("adam.pdf")).unwrap());
        assert!(ocr::cache_dir(root, &pdf_hash).join("full.md").exists());
        assert!(ocr::cache_dir(root, &pdf_hash).join("pages.json").exists());

        let resp = search_project(
            &mut store,
            &SearchRequest {
                searches: vec![
                    SubSearch {
                        kind: SubSearchType::Lex,
                        query: "AdaMax bias correction".into(),
                    },
                    SubSearch {
                        kind: SubSearchType::Vec,
                        query: "Adam convergence regret bound beta1 beta2".into(),
                    },
                ],
                intent: Some("Adam convergence regret bound beta1 beta2".into()),
                rerank: Some(true),
                extensions: vec![],
                under_directory: None,
                limit: 3,
            },
            &[],
            None,
            SearchServices {
                embed_client: Some(&embed_client),
                rerank_client: Some(&rerank_client),
                rerank_model: &cfg.rerank_model,
            },
            |_, _| None,
            &cancel,
        )
        .unwrap();
        assert_eq!(resp.mode_used, "hybrid+rerank");
        assert!(!resp.results.is_empty());
        assert_eq!(resp.results[0].parse_tier, "accurate");
        assert!(resp.results[0].page.is_some());

        crate::rag::client::shutdown_managed_servers();
    }

    #[test]
    fn derived_pdf_filtering_uses_fingerprints_only_not_filenames() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        fs::write(root.join("notes.tex"), "\\section{Intro}\nUniqueTeXToken\n").unwrap();
        // Same-named independent PDF without Folio fingerprint must still be indexed.
        fs::write(root.join("notes.pdf"), b"%PDF-1.4\n% independent slides").unwrap();
        // Renamed TeX build recorded in `.folio/derived-pdfs.json`.
        let tex_out = b"%PDF-1.4\n% compiled tex output bytes";
        fs::write(root.join("renamed-tex-output.pdf"), tex_out).unwrap();
        crate::export_provenance::record_derived_pdf(
            root,
            &root.join("notes.tex"),
            &root.join("renamed-tex-output.pdf"),
            tex_out,
            "tex",
        )
        .unwrap();
        // Renamed Markdown/krilla export stamped with protocol metadata.
        fs::write(
            root.join("renamed-md-export.pdf"),
            b"%PDF-1.7\n1 0 obj << /Creator (Folio) /Keywords (folio-derived) >> endobj",
        )
        .unwrap();

        let eligible = crate::rag::collect_eligible_paths([
            "notes.tex",
            "notes.pdf",
            "renamed-tex-output.pdf",
            "renamed-md-export.pdf",
        ]);
        assert_eq!(eligible.len(), 4);

        let cfg = RagConfig::default();
        let db = root.join(".folio/rag.sqlite3");
        let mut store = RagStore::open(&db, &cfg.embed_model, cfg.embed_dim).unwrap();
        let cancel = AtomicBool::new(false);
        let report = sync_project(
            root,
            &eligible,
            &mut store,
            SyncOptions {
                config: &cfg,
                embed_client: None,
                force_rebuild: false,
                accurate_mode: None,
                accurate_paths: &[],
            },
            &cancel,
        )
        .unwrap();

        // Only notes.tex + independent notes.pdf are indexed; the two fingerprinted exports are derived.
        let stats = store.stats().unwrap();
        assert_eq!(stats.indexed_files, 2);
        assert_eq!(stats.needs_ocr_files, vec!["notes.pdf".to_owned()]);
        assert_eq!(report.needs_ocr_files, vec!["notes.pdf".to_owned()]);
        assert_eq!(
            store
                .pdf_upgrade_candidates(AccuratePdfMode::All, &[])
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn untouched_pdf_markdown_export_is_skipped_but_edits_are_indexed() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let pdf_path = root.join("paper.pdf");
        let pdf_bytes = b"%PDF-1.4\nDerived Markdown source";
        fs::write(&pdf_path, pdf_bytes).unwrap();
        let pdf_hash = sha256_hex(pdf_bytes);
        let markdown = "# Source\n\nUnique exported passage for retrieval.";
        let markdown_path = root.join("paper_folio-parse.md");
        fs::write(&markdown_path, markdown).unwrap();
        crate::export_provenance::record_derived_markdown(
            root,
            &markdown_path,
            &pdf_path,
            &pdf_hash,
            markdown,
        )
        .unwrap();

        let cfg = RagConfig::default();
        let mut store = RagStore::open(&root.join(".folio/rag.sqlite3"), &cfg.embed_model, cfg.embed_dim).unwrap();
        let cancelled = AtomicBool::new(false);
        let paths = ["paper.pdf".to_owned(), "paper_folio-parse.md".to_owned()];
        let sync = |store: &mut RagStore| sync_project(
            root,
            &paths,
            store,
            SyncOptions {
                config: &cfg,
                embed_client: None,
                force_rebuild: false,
                accurate_mode: None,
                accurate_paths: &[],
            },
            &cancelled,
        );

        sync(&mut store).unwrap();
        assert_eq!(store.stats().unwrap().indexed_files, 1);
        assert!(store.active_documents().unwrap().contains_key("paper.pdf"));

        let edited = "# Edited\n\nA user-written passage worth indexing.";
        fs::write(&markdown_path, edited).unwrap();
        sync(&mut store).unwrap();
        let hits = store.search_fts("user-written passage", None, None, &[], 5).unwrap();
        assert_eq!(hits.first().map(|hit| hit.rel_path.as_str()), Some("paper_folio-parse.md"));
        assert_eq!(store.stats().unwrap().indexed_files, 2);
        fs::write(&markdown_path, markdown).unwrap();
        sync(&mut store).unwrap();
        let restored = store.active_documents().unwrap();
        assert!(restored.contains_key("paper.pdf"));
        assert!(!restored.contains_key("paper_folio-parse.md"));
    }
}
