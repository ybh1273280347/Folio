//! Headless lightweight academic resource search engine for Folio.
//!
//! Owns paper normalization, SQLite FTS5/trigram persistence, cold-start arXiv OAI
//! snapshot import, BibTeX formatting, online arXiv / Semantic Scholar clients,
//! SWR caching with in-flight coalescing, and PDF / LaTeX source downloads.

pub mod bibtex;
pub mod download;
pub mod http;
pub mod identifiers;
pub mod model;
pub mod providers;
pub mod service;
pub mod store;
pub mod title_match;

pub use bibtex::{BibtexVariants, bibtex_variants, generate_bibtex, make_cite_key};
pub use download::{
    DownloadedPdf, LatexDownloadOutcome, detect_main_tex, download_latex_source, download_pdf,
    suggest_latex_dirname, suggest_pdf_filename,
};
pub use http::{HttpError, HttpRequest, HttpResponse, HttpTransport, NativeHttpTransport};
pub use identifiers::{
    PaperId, QueryIntent, canonical_paper_key, classify_query, normalize_arxiv_id, normalize_doi,
};
pub use model::{
    AutocompleteItem, ImportProgress, LatexSourceStatus, MetricsSource, Paper, RecentQuery,
    SearchFilter, SearchMode, SearchQuery, SearchResponse, SnapshotScope, SortBy, StoreStats,
};
pub use service::{ImmediateSearchOutcome, ScholarService};
pub use store::{CachedQuery, ScholarStore};
pub use title_match::{collapse_whitespace, normalize_title, score_title_candidate};
