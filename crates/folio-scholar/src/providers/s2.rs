//! Semantic Scholar Graph API client (direct search, autocomplete, title match, and batch enrichment).

use std::{
    sync::{
        LazyLock, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::Deserialize;
use url::form_urlencoded;

use crate::{
    http::{HttpRequest, HttpTransport},
    identifiers::{PaperId, canonical_paper_key, normalize_arxiv_id, normalize_doi},
    model::{
        AutocompleteItem, LatexSourceStatus, MetricsSource, Paper, SearchFilter, SortBy,
    },
    unix_now,
    title_match::{collapse_whitespace, normalize_title},
};

const S2_BASE: &str = "https://api.semanticscholar.org/graph/v1";
const S2_TIMEOUT: Duration = Duration::from_secs(16);
pub(super) const RATE_LIMIT_COOLDOWN: Duration =
    Duration::from_secs(super::BACKOFF_RATE_LIMIT_SECS as u64);
const MAX_JSON_BYTES: usize = 8 * 1024 * 1024;
use super::{GateError, RequestGate};
static GATE: LazyLock<Mutex<RequestGate>> = LazyLock::new(Mutex::default);
const S2_FIELDS: &str = "paperId,externalIds,url,title,abstract,authors,year,publicationDate,venue,publicationVenue,citationCount,influentialCitationCount,tldr,openAccessPdf,citationStyles,fieldsOfStudy";

#[derive(Clone, Debug)]
pub enum S2Error {
    RateLimited(String),
    NotFound,
    Cancelled,
    Transport(String),
    Protocol(String),
}

impl std::fmt::Display for S2Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RateLimited(m) => write!(f, "Semantic Scholar rate limited: {m}"),
            Self::NotFound => write!(f, "Semantic Scholar returned 404"),
            Self::Cancelled => write!(f, "Semantic Scholar request cancelled"),
            Self::Transport(m) => write!(f, "Semantic Scholar transport error: {m}"),
            Self::Protocol(m) => write!(f, "Semantic Scholar protocol error: {m}"),
        }
    }
}

pub struct S2SearchOutput {
    pub papers: Vec<Paper>,
    pub total: Option<usize>,
}

pub struct S2Client {
    enforce_pacing: bool,
}

impl Default for S2Client {
    fn default() -> Self {
        Self::new(true)
    }
}

impl S2Client {
    pub fn new(enforce_pacing: bool) -> Self {
        Self {
            enforce_pacing,
        }
    }

    fn pace(&self, has_key: bool, cancel: Option<&AtomicBool>) -> Result<Option<MutexGuard<'static, RequestGate>>, S2Error> {
        if !self.enforce_pacing {
            return if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                Err(S2Error::Cancelled)
            } else {
                Ok(None)
            };
        }
        let interval = Duration::from_millis(if has_key { 1050 } else { 1600 });
        RequestGate::enter(&GATE, interval, cancel).map(Some).map_err(|err| match err {
            GateError::Cancelled => S2Error::Cancelled,
            GateError::CoolingDown => S2Error::RateLimited("HTTP 429 cooldown".into()),
        })
    }

    fn build_headers<'a>(api_key: Option<&'a str>, is_json_post: bool) -> Vec<(&'a str, &'a str)> {
        let mut h = vec![("Accept", "application/json")];
        if is_json_post {
            h.push(("Content-Type", "application/json"));
        }
        if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
            h.push(("x-api-key", key));
        }
        h
    }

    /// Direct Semantic Scholar autocomplete (`/graph/v1/paper/autocomplete`).
    pub fn autocomplete(
        &self,
        transport: &dyn HttpTransport,
        query_text: &str,
        api_key: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AutocompleteItem>, S2Error> {
        self.autocomplete_cancellable(transport, query_text, api_key, limit, None)
    }

    pub fn autocomplete_cancellable(
        &self,
        transport: &dyn HttpTransport,
        query_text: &str,
        api_key: Option<&str>,
        limit: usize,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<AutocompleteItem>, S2Error> {
        let trimmed = query_text.trim();
        if trimmed.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let has_key = api_key.is_some_and(|k| !k.trim().is_empty());
        let permit = self.pace(has_key, cancel)?;

        let qs = form_urlencoded::Serializer::new(String::new())
            .append_pair("query", trimmed)
            .finish();
        let url = format!("{S2_BASE}/paper/autocomplete?{qs}");
        let headers = Self::build_headers(api_key, false);
        let resp = transport
            .send(&HttpRequest {
                method: "GET",
                url: &url,
                headers: &headers,
                body: None,
                timeout: Duration::from_secs(8),
                max_response_bytes: 512 * 1024,
            })
            .map_err(|e| S2Error::Transport(e.to_string()))?;
        RequestGate::finish(permit, resp.status, RATE_LIMIT_COOLDOWN);
        check_status(resp.status)?;
        let parsed: S2AutocompleteResp =
            serde_json::from_slice(&resp.body).map_err(|e| S2Error::Protocol(e.to_string()))?;
        Ok(parsed
            .matches
            .into_iter()
            .take(limit)
            .map(|m| {
                let year = m
                    .authors_year
                    .as_deref()
                    .and_then(|s| s.rsplit(',').next())
                    .and_then(|y| y.trim().parse::<i32>().ok());
                let authors_summary = m
                    .authors_year
                    .as_deref()
                    .and_then(|s| s.rsplit_once(',').map(|(a, _)| a.trim().to_owned()))
                    .unwrap_or_default();
                AutocompleteItem {
                    paper_key: format!("s2:{}", m.id.to_ascii_lowercase()),
                    arxiv_id: None,
                    title: collapse_whitespace(&m.title),
                    authors_summary,
                    year,
                    citation_count: None,
                    from_cache: false,
                }
            })
            .collect())
    }

    /// Direct Semantic Scholar search (`/graph/v1/paper/search`).
    pub fn search(
        &self,
        transport: &dyn HttpTransport,
        query_text: &str,
        filter: &SearchFilter,
        api_key: Option<&str>,
        limit: usize,
    ) -> Result<S2SearchOutput, S2Error> {
        self.search_cancellable(transport, query_text, filter, api_key, limit, None)
    }

    pub fn search_cancellable(
        &self,
        transport: &dyn HttpTransport,
        query_text: &str,
        filter: &SearchFilter,
        api_key: Option<&str>,
        limit: usize,
        cancel: Option<&AtomicBool>,
    ) -> Result<S2SearchOutput, S2Error> {
        let trimmed = query_text.trim();
        if trimmed.is_empty() || limit == 0 {
            return Ok(S2SearchOutput {
                papers: Vec::new(),
                total: Some(0),
            });
        }
        let has_key = api_key.is_some_and(|k| !k.trim().is_empty());
        let permit = self.pace(has_key, cancel)?;

        let mut ser = form_urlencoded::Serializer::new(String::new());
        ser.append_pair("query", trimmed);
        ser.append_pair("fields", S2_FIELDS);
        ser.append_pair("limit", &limit.clamp(1, 50).to_string());
        if filter.year_from.is_some() || filter.year_to.is_some() {
            let from = filter.year_from.map(|y| y.to_string()).unwrap_or_default();
            let to = filter.year_to.map(|y| y.to_string()).unwrap_or_default();
            ser.append_pair("year", &format!("{from}-{to}"));
        }
        if filter.has_pdf_only {
            ser.append_pair("openAccessPdf", "");
        }
        if filter
            .category
            .as_deref()
            .is_some_and(|c| c.starts_with("cs"))
        {
            ser.append_pair("fieldsOfStudy", "Computer Science");
        }
        let qs = ser.finish();
        let url = format!("{S2_BASE}/paper/search?{qs}");
        let headers = Self::build_headers(api_key, false);
        let resp = transport
            .send(&HttpRequest {
                method: "GET",
                url: &url,
                headers: &headers,
                body: None,
                timeout: S2_TIMEOUT,
                max_response_bytes: MAX_JSON_BYTES,
            })
            .map_err(|e| S2Error::Transport(e.to_string()))?;
        RequestGate::finish(permit, resp.status, RATE_LIMIT_COOLDOWN);
        check_status(resp.status)?;

        let parsed: S2SearchResp =
            serde_json::from_slice(&resp.body).map_err(|e| S2Error::Protocol(e.to_string()))?;
        let now = unix_now();
        let mut papers: Vec<Paper> = parsed
            .data
            .into_iter()
            .filter_map(|row| s2_paper_to_model(row, now))
            .collect();

        match filter.sort_by {
            SortBy::Relevance => {}
            SortBy::Newest => {
                papers.sort_by(|a, b| {
                    b.published_date
                        .as_deref()
                        .unwrap_or("")
                        .cmp(a.published_date.as_deref().unwrap_or(""))
                        .then_with(|| b.effective_year().cmp(&a.effective_year()))
                });
            }
            SortBy::Citations => {
                papers.sort_by(|a, b| {
                    b.citation_count
                        .unwrap_or(-1)
                        .cmp(&a.citation_count.unwrap_or(-1))
                });
            }
        }

        Ok(S2SearchOutput {
            papers,
            total: parsed.total,
        })
    }

    /// Exact/fuzzy single-title match (`/graph/v1/paper/search/match`).
    pub fn match_title(
        &self,
        transport: &dyn HttpTransport,
        title: &str,
        api_key: Option<&str>,
    ) -> Result<Option<Paper>, S2Error> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let has_key = api_key.is_some_and(|k| !k.trim().is_empty());
        let permit = self.pace(has_key, None)?;

        let qs = form_urlencoded::Serializer::new(String::new())
            .append_pair("query", trimmed)
            .append_pair("fields", S2_FIELDS)
            .finish();
        let url = format!("{S2_BASE}/paper/search/match?{qs}");
        let headers = Self::build_headers(api_key, false);
        let resp = transport
            .send(&HttpRequest {
                method: "GET",
                url: &url,
                headers: &headers,
                body: None,
                timeout: S2_TIMEOUT,
                max_response_bytes: MAX_JSON_BYTES,
            })
            .map_err(|e| S2Error::Transport(e.to_string()))?;
        if resp.status == 404 {
            return Ok(None);
        }
        RequestGate::finish(permit, resp.status, RATE_LIMIT_COOLDOWN);
        check_status(resp.status)?;
        let parsed: S2SearchResp =
            serde_json::from_slice(&resp.body).map_err(|e| S2Error::Protocol(e.to_string()))?;
        let now = unix_now();
        Ok(parsed
            .data
            .into_iter()
            .find_map(|row| s2_paper_to_model(row, now)))
    }

    /// Batch paper lookup / citation enrichment (`POST /graph/v1/paper/batch`).
    /// Returns a vector aligned 1:1 with `ids` (`None` means S2 does not index that paper).
    pub fn lookup_batch(
        &self,
        transport: &dyn HttpTransport,
        ids: &[PaperId],
        api_key: Option<&str>,
    ) -> Result<Vec<Option<Paper>>, S2Error> {
        self.lookup_batch_cancellable(transport, ids, api_key, None)
    }

    pub fn lookup_batch_cancellable(
        &self,
        transport: &dyn HttpTransport,
        ids: &[PaperId],
        api_key: Option<&str>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<Option<Paper>>, S2Error> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let has_key = api_key.is_some_and(|k| !k.trim().is_empty());
        let permit = self.pace(has_key, cancel)?;

        let qs = form_urlencoded::Serializer::new(String::new())
            .append_pair("fields", S2_FIELDS)
            .finish();
        let url = format!("{S2_BASE}/paper/batch?{qs}");
        let payload = serde_json::json!({
            "ids": ids.iter().map(PaperId::to_s2_param).collect::<Vec<_>>()
        });
        let body = serde_json::to_vec(&payload).map_err(|e| S2Error::Protocol(e.to_string()))?;
        let headers = Self::build_headers(api_key, true);
        let resp = transport
            .send(&HttpRequest {
                method: "POST",
                url: &url,
                headers: &headers,
                body: Some(&body),
                timeout: S2_TIMEOUT,
                max_response_bytes: MAX_JSON_BYTES,
            })
            .map_err(|e| S2Error::Transport(e.to_string()))?;
        RequestGate::finish(permit, resp.status, RATE_LIMIT_COOLDOWN);
        check_status(resp.status)?;

        let rows: Vec<Option<S2PaperRow>> =
            serde_json::from_slice(&resp.body).map_err(|e| S2Error::Protocol(e.to_string()))?;
        if rows.len() != ids.len() {
            return Err(S2Error::Protocol(format!(
                "batch returned {} entries for {} IDs", rows.len(), ids.len()
            )));
        }
        let now = unix_now();
        rows.into_iter().zip(ids).map(|(row, id)| {
            let Some(row) = row else { return Ok(None) };
            let paper = s2_paper_to_model(row, now)
                .ok_or_else(|| S2Error::Protocol("invalid batch paper".into()))?;
            let conflicts = match id {
                PaperId::Arxiv(key) => paper.arxiv_id.as_ref().is_some_and(|v| v != key),
                PaperId::Doi(key) => paper.doi.as_ref().is_some_and(|v| v != key),
                PaperId::S2(key) => paper.s2_id.as_ref().is_some_and(|v| v != key),
            };
            if conflicts {
                return Err(S2Error::Protocol("batch paper ID mismatch".into()));
            }
            Ok(Some(paper))
        }).collect()
    }
}

fn check_status(status: u16) -> Result<(), S2Error> {
    match status {
        200 => Ok(()),
        404 => Err(S2Error::NotFound),
        429 => Err(S2Error::RateLimited("HTTP 429 Too Many Requests".into())),
        other => Err(S2Error::Protocol(format!("HTTP {other}"))),
    }
}

#[derive(Deserialize)]
struct S2AutocompleteResp {
    #[serde(default)]
    matches: Vec<S2AutocompleteMatch>,
}

#[derive(Deserialize)]
struct S2AutocompleteMatch {
    id: String,
    title: String,
    #[serde(rename = "authorsYear", default)]
    authors_year: Option<String>,
}

#[derive(Deserialize)]
struct S2SearchResp {
    #[serde(default)]
    total: Option<usize>,
    #[serde(default)]
    data: Vec<S2PaperRow>,
}

#[derive(Deserialize)]
struct S2PaperRow {
    #[serde(rename = "paperId", default)]
    paper_id: Option<String>,
    #[serde(rename = "externalIds", default)]
    external_ids: Option<S2ExternalIds>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(rename = "abstract", default)]
    r#abstract: Option<String>,
    #[serde(default)]
    authors: Option<Vec<S2Author>>,
    #[serde(default)]
    year: Option<i32>,
    #[serde(rename = "publicationDate", default)]
    publication_date: Option<String>,
    #[serde(default)]
    venue: Option<String>,
    #[serde(rename = "publicationVenue", default)]
    publication_venue: Option<S2Venue>,
    #[serde(rename = "citationCount", default)]
    citation_count: Option<i64>,
    #[serde(rename = "influentialCitationCount", default)]
    influential_citation_count: Option<i64>,
    #[serde(default)]
    tldr: Option<S2Tldr>,
    #[serde(rename = "openAccessPdf", default)]
    open_access_pdf: Option<S2OpenAccessPdf>,
    #[serde(rename = "citationStyles", default)]
    citation_styles: Option<S2CitationStyles>,
    #[serde(rename = "fieldsOfStudy", default)]
    fields_of_study: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct S2ExternalIds {
    #[serde(rename = "ArXiv", default)]
    arxiv: Option<String>,
    #[serde(rename = "DOI", default)]
    doi: Option<String>,
}

#[derive(Deserialize)]
struct S2Author {
    name: String,
}

#[derive(Deserialize)]
struct S2Venue {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct S2Tldr {
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
struct S2OpenAccessPdf {
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
struct S2CitationStyles {
    #[serde(default)]
    bibtex: Option<String>,
}

fn s2_paper_to_model(row: S2PaperRow, now: i64) -> Option<Paper> {
    let title = collapse_whitespace(row.title.as_deref()?);
    if title.is_empty() {
        return None;
    }
    let ext = row.external_ids.as_ref();
    let arxiv_id = ext
        .and_then(|e| e.arxiv.as_deref())
        .and_then(normalize_arxiv_id);
    let doi = ext
        .and_then(|e| e.doi.as_deref())
        .and_then(normalize_doi);
    let s2_id = row
        .paper_id
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let paper_key = canonical_paper_key(arxiv_id.as_deref(), doi.as_deref(), s2_id.as_deref())?;

    let venue = row
        .publication_venue
        .and_then(|v| v.name)
        .or(row.venue)
        .map(|s| collapse_whitespace(&s))
        .filter(|s| !s.is_empty());

    let authors = row
        .authors
        .unwrap_or_default()
        .into_iter()
        .map(|a| collapse_whitespace(&a.name))
        .filter(|s| !s.is_empty())
        .collect();

    let open_access_pdf_url = row
        .open_access_pdf
        .and_then(|p| p.url)
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty());

    let pdf_url = arxiv_id
        .as_deref()
        .map(|id| format!("https://arxiv.org/pdf/{id}.pdf"));

    let categories = row
        .fields_of_study
        .unwrap_or_default()
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect();

    Some(Paper {
        paper_key,
        arxiv_id,
        doi,
        s2_id,
        normalized_title: normalize_title(&title),
        title,
        authors,
        abstract_text: row
            .r#abstract
            .map(|s| collapse_whitespace(&s))
            .filter(|s| !s.is_empty()),
        categories,
        published_date: row.publication_date,
        year: row.year,
        updated_date: None,
        latest_version: None,
        journal_ref: None,
        comments: None,
        venue,
        citation_count: row.citation_count,
        influential_citation_count: row.influential_citation_count,
        tldr: row
            .tldr
            .and_then(|t| t.text)
            .map(|s| collapse_whitespace(&s))
            .filter(|s| !s.is_empty()),
        s2_bibtex: row
            .citation_styles
            .and_then(|c| c.bibtex)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        url: row.url,
        pdf_url,
        open_access_pdf_url,
        latex_source_status: LatexSourceStatus::Unknown,
        meta_fetched_at: now,
        metrics_fetched_at: now,
        metrics_source: Some(MetricsSource::SemanticScholar),
        metrics_retry_after: 0,
        last_error: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_s2_batch_item_with_arxiv_key_and_bibtex() {
        let json = r#"{
            "paperId": "204e3073870fae3d05bcbc2f6a8e263d9b72e776",
            "externalIds": {"ArXiv": "1706.03762", "DOI": "10.48550/arXiv.1706.03762"},
            "url": "https://www.semanticscholar.org/paper/204e3073870fae3d05bcbc2f6a8e263d9b72e776",
            "title": "Attention is All you Need",
            "authors": [{"name": "Ashish Vaswani"}],
            "year": 2017,
            "venue": "NeurIPS",
            "citationCount": 142310,
            "influentialCitationCount": 15200,
            "tldr": {"text": "Proposes Transformer."},
            "openAccessPdf": {"url": "https://arxiv.org/pdf/1706.03762.pdf"},
            "citationStyles": {"bibtex": "@inproceedings{Vaswani2017,\n title={Attention}\n}"}
        }"#;
        let row: S2PaperRow = serde_json::from_str(json).unwrap();
        let paper = s2_paper_to_model(row, 1_700_000_000).unwrap();
        assert_eq!(paper.paper_key, "arxiv:1706.03762");
        assert_eq!(paper.citation_count, Some(142_310));
        assert_eq!(paper.venue.as_deref(), Some("NeurIPS"));
        assert_eq!(paper.tldr.as_deref(), Some("Proposes Transformer."));
        assert!(paper.s2_bibtex.as_deref().unwrap().contains("Vaswani2017"));
    }
}
