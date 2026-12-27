//! Folio project indexing, PDF extraction, OCR and model service management.

pub mod client;
mod extract;
pub mod ocr;
mod pipeline;
pub(crate) mod project_index;

pub use crate::model::RagConfig;
pub use folio_rag::{
    AccuratePdfMode, DirtyDocument, PdfPageMarkdown, RagError, SearchHit, SearchRequest,
    SearchResponse, SubSearch, doc_kind,
};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedPdfInfo {
    pub path: String,
    pub parse_tier: String,
    pub markdown_cache: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfReadResult {
    pub path: String,
    pub source: &'static str,
    pub parse_tier: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub markdown_cache: Option<String>,
    pub total_pages: usize,
    pub start_page: usize,
    pub end_page: usize,
    pub needs_ocr: bool,
    pub pages: Vec<PdfPageMarkdown>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusReport {
    pub db_path: String,
    pub embed_model: String,
    pub embed_dim: usize,
    pub embed_server_ready: bool,
    pub rerank_server_ready: bool,
    pub accurate_configured: bool,
    pub accurate_upgraded_pdfs: usize,
    pub accurate_pending_pdfs: usize,
    pub indexed_files: usize,
    pub total_chunks: usize,
    pub vector_chunks: usize,
    pub pending_vectors: usize,
    pub needs_ocr_files: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cached_pdf_markdowns: Vec<CachedPdfInfo>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReindexReport {
    pub scanned_files: usize,
    pub updated_files: usize,
    pub skipped_unchanged: usize,
    pub removed_files: usize,
    pub embedded_chunks: usize,
    pub pending_vectors: usize,
    /// Whether this sync prepared a backend for pending vectors. Live health is reported by status.
    pub embed_server_ready: bool,
    pub accurate_upgraded_pdfs: usize,
    pub accurate_failed_pdfs: Vec<String>,
    pub needs_ocr_files: Vec<String>,
}

/// Collects project-relative paths eligible for RAG indexing by extension.
/// Derived PDFs are filtered later in `sync_project` strictly by protocol fingerprints.
pub fn collect_eligible_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    paths
        .into_iter()
        .filter(|path| doc_kind(path).is_some())
        .map(str::to_owned)
        .collect()
}
