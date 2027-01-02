//! Core domain types for `folio-scholar`.

use serde::{Deserialize, Serialize};

/// Search execution mode selectable by the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    /// Instant local SQLite lookup + on-demand arXiv API supplement.
    #[default]
    LocalArxiv,
    /// Direct Semantic Scholar Graph API search (auto-caches results locally).
    SemanticScholar,
}

/// Sort ordering for search results.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    #[default]
    Relevance,
    Newest,
    Citations,
}

/// Availability of LaTeX source bundle for a paper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LatexSourceStatus {
    #[default]
    Unknown,
    Available,
    PdfOnly,
}

impl LatexSourceStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Available => "available",
            Self::PdfOnly => "pdf_only",
        }
    }

    pub fn from_str(raw: &str) -> Self {
        match raw {
            "available" => Self::Available,
            "pdf_only" => Self::PdfOnly,
            _ => Self::Unknown,
        }
    }
}

/// Provenance of citation/venue enrichment metrics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricsSource {
    SemanticScholar,
}

impl MetricsSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SemanticScholar => "s2",
        }
    }

    pub fn from_str(raw: &str) -> Option<Self> {
        match raw {
            "s2" => Some(Self::SemanticScholar),
            _ => None,
        }
    }
}

/// Canonical paper record stored in SQLite and projected to UI/callers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paper {
    /// Stable primary key: `arxiv:<norm_id>`, `doi:<norm_doi>`, or `s2:<paper_id>`.
    pub paper_key: String,
    pub arxiv_id: Option<String>,
    pub doi: Option<String>,
    pub s2_id: Option<String>,
    pub title: String,
    pub normalized_title: String,
    pub authors: Vec<String>,
    pub abstract_text: Option<String>,
    pub categories: Vec<String>,
    /// ISO date `YYYY-MM-DD` (initial submission or publication date).
    pub published_date: Option<String>,
    pub year: Option<i32>,
    /// ISO date `YYYY-MM-DD` of latest arXiv update.
    pub updated_date: Option<String>,
    pub latest_version: Option<String>,
    pub journal_ref: Option<String>,
    pub comments: Option<String>,
    /// Formal venue (conference/journal) enriched from S2 / OpenAlex.
    pub venue: Option<String>,
    pub citation_count: Option<i64>,
    pub influential_citation_count: Option<i64>,
    pub tldr: Option<String>,
    /// Official BibTeX returned by S2 (if available).
    pub s2_bibtex: Option<String>,
    pub url: Option<String>,
    pub pdf_url: Option<String>,
    pub open_access_pdf_url: Option<String>,
    pub latex_source_status: LatexSourceStatus,
    /// Unix epoch seconds when core metadata was last fetched from an online source (0 = snapshot only).
    pub meta_fetched_at: i64,
    /// Unix epoch seconds when citation/venue metrics were last fetched (0 = never fetched).
    pub metrics_fetched_at: i64,
    pub metrics_source: Option<MetricsSource>,
    /// Unix epoch seconds until which metrics refresh should back off after failure.
    pub metrics_retry_after: i64,
    pub last_error: Option<String>,
}

impl Paper {
    /// Best PDF URL available (arXiv PDF or S2 openAccessPdf).
    pub fn best_pdf_url(&self) -> Option<String> {
        if let Some(url) = self.pdf_url.as_deref().filter(|s| !s.is_empty()) {
            return Some(url.to_owned());
        }
        if let Some(url) = self
            .open_access_pdf_url
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            return Some(url.to_owned());
        }
        self.arxiv_id
            .as_deref()
            .map(|id| format!("https://arxiv.org/pdf/{id}.pdf"))
    }

    /// Best web page URL for opening in the user's browser.
    pub fn best_web_url(&self) -> Option<String> {
        if let Some(id) = self.arxiv_id.as_deref() {
            return Some(format!("https://arxiv.org/abs/{id}"));
        }
        if let Some(url) = self.url.as_deref().filter(|s| !s.is_empty()) {
            return Some(url.to_owned());
        }
        if let Some(doi) = self.doi.as_deref() {
            return Some(format!("https://doi.org/{doi}"));
        }
        self.s2_id
            .as_deref()
            .map(|id| format!("https://www.semanticscholar.org/paper/{id}"))
    }

    /// LaTeX e-print source download URL when the paper has an arXiv ID and isn't known PDF-only.
    pub fn latex_source_url(&self) -> Option<String> {
        if self.latex_source_status == LatexSourceStatus::PdfOnly {
            return None;
        }
        self.arxiv_id
            .as_deref()
            .map(|id| format!("https://arxiv.org/e-print/{id}"))
    }

    /// Primary display venue: formal venue if enriched, otherwise journal_ref.
    pub fn display_venue(&self) -> Option<&str> {
        self.venue
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.journal_ref
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
    }

    /// Effective publication year derived from `year` or `published_date`.
    pub fn effective_year(&self) -> Option<i32> {
        self.year.or_else(|| {
            self.published_date
                .as_deref()
                .and_then(|d| d.get(0..4))
                .and_then(|y| y.parse::<i32>().ok())
        })
    }

    /// Formatted short author label such as `Vaswani et al.` or `Smith & Doe`.
    pub fn short_authors(&self) -> String {
        match self.authors.as_slice() {
            [] => String::new(),
            [one] => one.clone(),
            [first, second] => format!("{first}, {second}"),
            [first, ..] => format!("{first} et al."),
        }
    }
}

/// Filters applied to search queries.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchFilter {
    /// Optional category filter, e.g. `"cs.CL"`, `"cs.CV"`, `"cs.*"`.
    pub category: Option<String>,
    pub year_from: Option<i32>,
    pub year_to: Option<i32>,
    pub has_pdf_only: bool,
    pub sort_by: SortBy,
}

/// Parameters for a scholar search request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    pub mode: SearchMode,
    pub filter: SearchFilter,
    pub limit: usize,
    /// When true, bypass fresh cache TTL and trigger an online refresh.
    pub force_refresh: bool,
}

impl Default for SearchQuery {
    fn default() -> Self {
        Self {
            text: String::new(),
            mode: SearchMode::LocalArxiv,
            filter: SearchFilter::default(),
            limit: 20,
            force_refresh: false,
        }
    }
}

/// Lightweight autocomplete suggestion shown under the search input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutocompleteItem {
    pub paper_key: String,
    pub arxiv_id: Option<String>,
    pub title: String,
    pub authors_summary: String,
    pub year: Option<i32>,
    pub citation_count: Option<i64>,
    pub from_cache: bool,
}

/// Search response returned by local or online engines.
#[derive(Clone, Debug, Default)]
pub struct SearchResponse {
    pub papers: Vec<Paper>,
    /// Indicates whether results came from cache while a background refresh is recommended.
    pub stale: bool,
    /// Indicates whether an online supplement is recommended (e.g. local results sparse/empty).
    pub needs_online_supplement: bool,
    /// Total estimate when reported by the backend (e.g. S2 total).
    pub total_hint: Option<usize>,
    /// Non-fatal warning/limitation message (e.g. rate-limited, serving stale cache).
    pub warning: Option<String>,
}

/// Scope filter for cold-start arXiv OAI snapshot import.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotScope {
    /// CS core + ML (`cs.*`, `stat.ML`, `eess.IV`, `eess.AS`, `eess.SP`).
    #[default]
    CsCore,
    /// All arXiv disciplines (~3.2M papers).
    AllDisciplines,
}

impl SnapshotScope {
    pub fn matches_categories(self, categories_raw: &str) -> bool {
        match self {
            Self::AllDisciplines => true,
            Self::CsCore => categories_raw.split_whitespace().any(|cat| {
                cat.starts_with("cs.")
                    || cat == "stat.ML"
                    || matches!(cat, "eess.IV" | "eess.AS" | "eess.SP")
            }),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::CsCore => "cs_core",
            Self::AllDisciplines => "all",
        }
    }
}

/// Progress snapshot emitted periodically during cold-start JSONL import.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportProgress {
    pub bytes_read: u64,
    pub total_bytes: u64,
    pub scanned_records: u64,
    pub imported_records: u64,
    pub complete: bool,
}

impl ImportProgress {
    pub fn fraction(&self) -> f32 {
        if self.total_bytes == 0 {
            return if self.complete { 1.0 } else { 0.0 };
        }
        (self.bytes_read as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
    }
}

/// Summary of the local SQLite database for compact UI status display.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoreStats {
    pub paper_count: u64,
    pub snapshot_imported: u64,
    pub snapshot_complete: bool,
    pub snapshot_path: Option<String>,
}

/// Recent search or imported paper entry shown on the empty start screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentQuery {
    pub query: String,
    pub mode: SearchMode,
    pub used_at: i64,
}
