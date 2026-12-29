//! Operations on one project's knowledge index. Callers supply workspace inputs
//! and own job lifetime and publication; the index owns storage and search policy.

use super::{
    AccuratePdfMode, CachedPdfInfo, DirtyDocument, RagConfig, RagError, ReindexReport,
    SearchRequest, SearchResponse, StatusReport,
    client::{EmbeddingClient, RerankClient},
    ocr,
    pipeline::{SyncOptions, sync_project},
};
use crate::export_provenance::load_derived_markdown_entries;
use folio_rag::search::{
    KbSearchCache, KbSearchSnapshots, QueryEmbedder, Reranker, SearchServices, search_project,
};
use folio_rag::store::{PdfLibraryItem, RagStore, StoreStats};
use rusqlite::Connection;
use std::{
    collections::HashSet,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) type LibrarySnapshot = (StoreStats, Vec<PdfLibraryItem>);

#[derive(Default)]
pub(crate) struct ReindexOptions<'a> {
    pub(crate) force_rebuild: bool,
    pub(crate) accurate_mode: Option<AccuratePdfMode>,
    pub(crate) accurate_paths: &'a [String],
}

pub(crate) struct ProjectIndex<'a> {
    root: &'a Path,
    config: &'a RagConfig,
    store: RagStore,
}

impl<'a> ProjectIndex<'a> {
    pub(crate) fn open(root: &'a Path, config: &'a RagConfig) -> Result<Self, RagError> {
        let store = RagStore::open(
            &RagStore::project_path(root),
            &config.embed_model,
            config.embed_dim,
        )
        .map_err(store_error)?;
        Ok(Self {
            root,
            config,
            store,
        })
    }

    pub(crate) fn reindex(
        &mut self,
        eligible: &[String],
        options: ReindexOptions<'_>,
        cancelled: &AtomicBool,
    ) -> Result<ReindexReport, RagError> {
        let embed = EmbeddingClient::from_config(self.config).ok();
        self.sync(eligible, options, embed.as_ref(), cancelled)
    }

    fn sync(
        &mut self,
        eligible: &[String],
        options: ReindexOptions<'_>,
        embed: Option<&EmbeddingClient>,
        cancelled: &AtomicBool,
    ) -> Result<ReindexReport, RagError> {
        sync_project(
            self.root,
            eligible,
            &mut self.store,
            SyncOptions {
                config: self.config,
                embed_client: embed,
                force_rebuild: options.force_rebuild,
                accurate_mode: options.accurate_mode,
                accurate_paths: options.accurate_paths,
            },
            cancelled,
        )
    }

    pub(crate) fn search(
        &mut self,
        request: &SearchRequest,
        eligible: &[String],
        drafts: &[DirtyDocument],
        allowed: Option<&HashSet<String>>,
        cancelled: &AtomicBool,
    ) -> Result<(SearchResponse, bool), RagError> {
        if cancelled.load(Ordering::Relaxed) {
            return Err(RagError::cancelled());
        }
        let embed = EmbeddingClient::from_config(self.config).ok();
        let rerank = RerankClient::from_config(self.config).ok();
        let mut did_initial_sync = false;
        if !eligible.is_empty() && !self.store.has_indexed_documents().map_err(store_error)? {
            self.sync(
                eligible,
                ReindexOptions::default(),
                embed.as_ref(),
                cancelled,
            )?;
            did_initial_sync = true;
        }
        let derived = load_derived_markdown_entries(self.root);
        let response = search_project(
            &mut self.store,
            request,
            drafts,
            allowed,
            SearchServices {
                embed_client: embed.as_ref().map(|client| client as &dyn QueryEmbedder),
                rerank_client: rerank.as_ref().map(|client| client as &dyn Reranker),
                rerank_model: &self.config.rerank_model,
            },
            |path, hash| {
                derived.get(path)
                    .filter(|entry| entry.markdown_hash == hash)
                    .map(|entry| entry.source_pdf_path.as_str())
            },
            cancelled,
        )?;
        Ok((response, did_initial_sync))
    }

    pub(crate) fn upgrade_pdf(
        &mut self,
        path: &str,
        hash: &str,
        fill_missing_only: bool,
        cancelled: &AtomicBool,
        progress: &mut impl FnMut(ocr::OcrProgressEvent),
    ) -> Result<(), RagError> {
        ocr::process_single_pdf_with_progress(
            self.root,
            &mut self.store,
            self.config,
            path,
            hash,
            fill_missing_only,
            cancelled,
            progress,
        )
    }

    pub(crate) fn snapshot(&self) -> Result<LibrarySnapshot, RagError> {
        Ok((self.store.stats().map_err(store_error)?, self.pdf_items()?))
    }

    fn pdf_items(&self) -> Result<Vec<PdfLibraryItem>, RagError> {
        let mut items = self.store.pdf_library_items().map_err(store_error)?;
        ocr::hydrate_pdf_library_items(self.root, &mut items);
        Ok(items)
    }

    pub(crate) fn status(&self) -> Result<(StatusReport, LibrarySnapshot), RagError> {
        let embed = EmbeddingClient::from_config(self.config).ok();
        let rerank = RerankClient::from_config(self.config).ok();
        let embed_server_ready = embed.as_ref().is_some_and(EmbeddingClient::health_check);
        let rerank_server_ready = rerank.as_ref().is_some_and(RerankClient::health_check);
        let stats = self.store.stats().map_err(store_error)?;
        let items = self.pdf_items().unwrap_or_default();
        let (accurate_upgraded_pdfs, accurate_pending_pdfs) =
            self.store.ocr_counts().map_err(store_error)?;
        let cached_pdf_markdowns = self
            .store
            .cached_accurate_pdfs()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(path, hash, parse_tier)| {
                ocr::cache_dir(self.root, &hash)
                    .join("full.md")
                    .exists()
                    .then(|| CachedPdfInfo {
                        path,
                        parse_tier,
                        markdown_cache: format!(".folio/pdf-cache/{hash}/full.md"),
                    })
            })
            .collect();
        let report = StatusReport {
            db_path: RagStore::project_path(self.root)
                .to_string_lossy()
                .into_owned(),
            embed_model: self.config.embed_model.clone(),
            embed_dim: self.config.embed_dim,
            embed_server_ready,
            rerank_server_ready,
            accurate_configured: !ocr::resolve_ocr_token(self.config).is_empty(),
            accurate_upgraded_pdfs,
            accurate_pending_pdfs,
            indexed_files: stats.indexed_files,
            total_chunks: stats.total_chunks,
            vector_chunks: stats.vector_chunks,
            pending_vectors: stats.pending_vectors,
            needs_ocr_files: stats.needs_ocr_files.clone(),
            cached_pdf_markdowns,
        };
        Ok((report, (stats, items)))
    }
}

/// Sidebar queries never create or rebuild an index. The cache follows the
/// read-only snapshot and the drafts captured by the workspace.
pub(crate) fn search_library(
    root: &Path,
    config: &RagConfig,
    cache: &mut KbSearchCache,
    query: String,
    drafts: Vec<DirtyDocument>,
) -> Result<Arc<KbSearchSnapshots>, RagError> {
    let store = RagStore::open_readonly_for_search(
        &RagStore::project_path(root),
        &config.embed_model,
        config.embed_dim,
    )
    .map_err(store_error)?;
    cache.search(&store, query, drafts).map_err(store_error)
}

fn ensure_pdf_ocr_ignores_schema(conn: &mut Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS pdf_ocr_ignores (content_hash TEXT NOT NULL PRIMARY KEY);",
    )
    .map_err(|e| e.to_string())
}

/// Content fingerprints survive renames. Replacing a PDF with new content gets a fresh reminder.
pub(crate) fn load_pdf_ocr_ignores(root: &Path) -> Result<HashSet<String>, String> {
    let db = crate::storage::project_metadata_path(root);
    let res = crate::storage::with_metadata_db(
        &db,
        false,
        crate::storage::meta_schema::NONE,
        |_| Ok(()),
        |conn| {
            if !crate::storage::metadata_has_table(conn, "pdf_ocr_ignores")
                .map_err(|e| e.to_string())?
            {
                return Ok(HashSet::new());
            }
            let mut stmt = conn
                .prepare_cached("SELECT content_hash FROM pdf_ocr_ignores")
                .map_err(|e| e.to_string())?;
            let rows = stmt.query_map([], |row| row.get(0)).map_err(|e| e.to_string())?;
            rows.collect::<Result<HashSet<_>, _>>()
                .map_err(|e| e.to_string())
        },
    )?;
    Ok(res.unwrap_or_default())
}

pub(crate) fn set_pdf_ocr_ignored(root: &Path, hash: &str, ignored: bool) -> Result<(), String> {
    let db = crate::storage::project_metadata_path(root);
    crate::storage::with_metadata_db(
        &db,
        true,
        crate::storage::meta_schema::PDF_OCR_IGNORES,
        ensure_pdf_ocr_ignores_schema,
        |conn| {
            let sql = if ignored {
                "INSERT INTO pdf_ocr_ignores (content_hash) VALUES (?1) ON CONFLICT DO NOTHING"
            } else {
                "DELETE FROM pdf_ocr_ignores WHERE content_hash = ?1"
            };
            conn.prepare_cached(sql)
                .and_then(|mut stmt| stmt.execute([hash]))
                .map_err(|e| e.to_string())?;
            Ok(())
        },
    )?;
    Ok(())
}

fn store_error(error: String) -> RagError {
    RagError::new("store_error", error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use folio_rag::{SubSearch, SubSearchType};
    use std::fs;

    #[test]
    fn rebuilding_the_index_preserves_project_ocr_ignores() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let config = RagConfig {
            embed_url: String::new(),
            ..Default::default()
        };
        let mut index = ProjectIndex::open(root, &config).unwrap();
        set_pdf_ocr_ignored(root, "pdf-hash", true).unwrap();
        index.reindex(
            &[],
            ReindexOptions { force_rebuild: true, ..Default::default() },
            &AtomicBool::new(false),
        ).unwrap();
        assert!(load_pdf_ocr_ignores(root).unwrap().contains("pdf-hash"));
    }

    #[test]
    fn first_search_builds_the_index_and_overlays_the_live_draft() {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("note.md"), "# Saved\n\npermanenttext").unwrap();
        let config = RagConfig {
            embed_url: String::new(),
            rerank_url: String::new(),
            ..Default::default()
        };
        let mut index = ProjectIndex::open(project.path(), &config).unwrap();
        let request = |query: &str| SearchRequest {
            searches: vec![SubSearch {
                kind: SubSearchType::Lex,
                query: query.into(),
            }],
            intent: None,
            rerank: Some(false),
            extensions: vec![],
            under_directory: None,
            limit: 8,
        };
        let eligible = ["note.md".to_owned()];
        let drafts = [DirtyDocument {
            rel_path: "note.md".into(),
            text: "# Working\n\ntransientdraft".into(),
        }];
        let running = AtomicBool::new(false);
        let (response, did_sync) = index
            .search(
                &request("transientdraft"),
                &eligible,
                &drafts,
                None,
                &running,
            )
            .unwrap();
        assert!(did_sync);
        assert_eq!(response.indexed_files, 1);
        assert!(
            response
                .results
                .iter()
                .any(|hit| hit.path == "note.md" && hit.dirty_buffer)
        );

        let cancelled = AtomicBool::new(true);
        let error = index
            .reindex(
                &eligible,
                ReindexOptions {
                    force_rebuild: true,
                    ..Default::default()
                },
                &cancelled,
            )
            .unwrap_err();
        assert_eq!(error.code, "cancelled");
        assert_eq!(index.snapshot().unwrap().0.indexed_files, 1);
        let (response, did_sync_second) = index
            .search(&request("transientdraft"), &eligible, &[], None, &running)
            .unwrap();
        assert!(!did_sync_second);
        assert!(
            response.results.is_empty(),
            "the draft must not leak into storage"
        );
    }
}
