//! arXiv Atom API client (`https://export.arxiv.org/api/query`) using `roxmltree`.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use roxmltree::Document;
use url::form_urlencoded;

use crate::{
    http::{HttpRequest, HttpTransport},
    identifiers::{extract_arxiv_id, normalize_arxiv_id, normalize_doi},
    model::{LatexSourceStatus, Paper, SearchFilter, SortBy},
    store::unix_now,
    title_match::{collapse_whitespace, normalize_title, tokenize},
};

const ARXIV_ENDPOINT: &str = "https://export.arxiv.org/api/query";
const ARXIV_MIN_INTERVAL: Duration = Duration::from_millis(3000);
const ARXIV_TIMEOUT: Duration = Duration::from_secs(18);
const MAX_XML_BYTES: usize = 8 * 1024 * 1024;
const PACE_POLL_SLICE: Duration = Duration::from_millis(40);

pub struct ArxivClient {
    last_request: Mutex<Option<Instant>>,
    enforce_pacing: bool,
}

impl Default for ArxivClient {
    fn default() -> Self {
        Self::new(true)
    }
}

impl ArxivClient {
    pub fn new(enforce_pacing: bool) -> Self {
        Self {
            last_request: Mutex::new(None),
            enforce_pacing,
        }
    }

    /// Cooperative pacing that never holds the mutex across sleeps and aborts promptly
    /// when `cancel` is triggered without consuming a rate-limit slot.
    fn pace(&self, cancel: Option<&AtomicBool>) -> bool {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return false;
        }
        if !self.enforce_pacing {
            return true;
        }
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return false;
            }
            let wait = {
                let mut guard = self.last_request.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(prev) = *guard {
                    let elapsed = prev.elapsed();
                    if elapsed < ARXIV_MIN_INTERVAL {
                        Some(ARXIV_MIN_INTERVAL - elapsed)
                    } else {
                        *guard = Some(Instant::now());
                        None
                    }
                } else {
                    *guard = Some(Instant::now());
                    None
                }
            };
            match wait {
                None => return true,
                Some(rem) => std::thread::sleep(rem.min(PACE_POLL_SLICE)),
            }
        }
    }

    /// Lookup one or more normalized arXiv IDs via `id_list=`.
    pub fn lookup_ids(
        &self,
        transport: &dyn HttpTransport,
        arxiv_ids: &[String],
    ) -> Result<Vec<Paper>, String> {
        self.lookup_ids_cancellable(transport, arxiv_ids, None)
    }

    pub fn lookup_ids_cancellable(
        &self,
        transport: &dyn HttpTransport,
        arxiv_ids: &[String],
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<Paper>, String> {
        if arxiv_ids.is_empty() {
            return Ok(Vec::new());
        }
        if !self.pace(cancel) {
            return Err("cancelled".to_owned());
        }
        let id_list = arxiv_ids.join(",");
        let query = form_urlencoded::Serializer::new(String::new())
            .append_pair("id_list", &id_list)
            .append_pair("max_results", &arxiv_ids.len().to_string())
            .finish();
        let url = format!("{ARXIV_ENDPOINT}?{query}");
        let resp = transport
            .send(&HttpRequest {
                method: "GET",
                url: &url,
                headers: &[("Accept", "application/atom+xml")],
                body: None,
                timeout: ARXIV_TIMEOUT,
                max_response_bytes: MAX_XML_BYTES,
            })
            .map_err(|e| format!("arXiv lookup failed: {e}"))?;
        if resp.status != 200 {
            return Err(format!("arXiv API returned HTTP {}", resp.status));
        }
        parse_atom_feed(&resp.body, unix_now())
    }

    /// Search arXiv by title / keywords with optional CS category constraint.
    pub fn search(
        &self,
        transport: &dyn HttpTransport,
        raw_query: &str,
        filter: &SearchFilter,
        limit: usize,
    ) -> Result<Vec<Paper>, String> {
        self.search_cancellable(transport, raw_query, filter, limit, None)
    }

    pub fn search_cancellable(
        &self,
        transport: &dyn HttpTransport,
        raw_query: &str,
        filter: &SearchFilter,
        limit: usize,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<Paper>, String> {
        let trimmed = raw_query.trim();
        if trimmed.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        if !self.pace(cancel) {
            return Err("cancelled".to_owned());
        }

        let search_expr = build_arxiv_search_query(trimmed, filter.category.as_deref());
        let sort_by = match filter.sort_by {
            SortBy::Newest => "submittedDate",
            SortBy::Relevance | SortBy::Citations => "relevance",
        };
        let fetch_limit = limit.clamp(1, 50).to_string();
        let query = form_urlencoded::Serializer::new(String::new())
            .append_pair("search_query", &search_expr)
            .append_pair("start", "0")
            .append_pair("max_results", &fetch_limit)
            .append_pair("sortBy", sort_by)
            .append_pair("sortOrder", "descending")
            .finish();
        let url = format!("{ARXIV_ENDPOINT}?{query}");
        let resp = transport
            .send(&HttpRequest {
                method: "GET",
                url: &url,
                headers: &[("Accept", "application/atom+xml")],
                body: None,
                timeout: ARXIV_TIMEOUT,
                max_response_bytes: MAX_XML_BYTES,
            })
            .map_err(|e| format!("arXiv search failed: {e}"))?;
        if resp.status != 200 {
            return Err(format!("arXiv API returned HTTP {}", resp.status));
        }
        parse_atom_feed(&resp.body, unix_now())
    }
}

fn build_arxiv_search_query(raw: &str, category: Option<&str>) -> String {
    let tokens = tokenize(raw);
    let term_expr = if tokens.len() >= 2 && tokens.len() <= 10 {
        // Favor title matches while still recalling via all-fields.
        let ti_terms = tokens
            .iter()
            .map(|t| format!("ti:{t}"))
            .collect::<Vec<_>>()
            .join(" AND ");
        let all_terms = tokens
            .iter()
            .map(|t| format!("all:{t}"))
            .collect::<Vec<_>>()
            .join(" AND ");
        format!("(({ti_terms}) OR ({all_terms}))")
    } else if !tokens.is_empty() {
        let joined = tokens
            .iter()
            .take(8)
            .map(|t| format!("all:{t}"))
            .collect::<Vec<_>>()
            .join(" AND ");
        format!("({joined})")
    } else {
        format!("all:\"{}\"", raw.replace('"', ""))
    };

    if let Some(cat) = category.map(str::trim).filter(|s| !s.is_empty()) {
        format!("({term_expr}) AND cat:{cat}")
    } else {
        term_expr
    }
}

/// Parse arXiv Atom XML feed into canonical `Paper` records.
pub fn parse_atom_feed(xml_bytes: &[u8], fetched_at: i64) -> Result<Vec<Paper>, String> {
    let text = std::str::from_utf8(xml_bytes)
        .map_err(|e| format!("arXiv XML is not valid UTF-8: {e}"))?;
    let doc = Document::parse(text).map_err(|e| format!("failed to parse arXiv XML: {e}"))?;
    let mut papers = Vec::new();

    for entry in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "entry")
    {
        let raw_id = child_text(entry, "id").unwrap_or_default();
        let Some(arxiv_id) = extract_arxiv_id(&raw_id) else {
            continue;
        };
        let title_raw = child_text(entry, "title").unwrap_or_default();
        let title = collapse_whitespace(&title_raw);
        if title.is_empty() || title.eq_ignore_ascii_case("Error") {
            continue;
        }
        let normalized_title = normalize_title(&title);
        let abstract_text = child_text(entry, "summary")
            .map(|s| collapse_whitespace(&s))
            .filter(|s| !s.is_empty());

        let mut authors = Vec::new();
        for author_node in entry
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "author")
        {
            if let Some(name) = child_text(author_node, "name") {
                let clean = collapse_whitespace(&name);
                if !clean.is_empty() {
                    authors.push(clean);
                }
            }
        }

        let mut categories = Vec::new();
        for cat_node in entry
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "category")
        {
            if let Some(term) = cat_node.attribute("term") {
                let clean = term.trim();
                if !clean.is_empty() && !categories.iter().any(|c| c == clean) {
                    categories.push(clean.to_owned());
                }
            }
        }

        let published_date = child_text(entry, "published")
            .and_then(|s| s.get(0..10).map(str::to_owned));
        let updated_date = child_text(entry, "updated")
            .and_then(|s| s.get(0..10).map(str::to_owned));
        let year = published_date
            .as_deref()
            .and_then(|d| d.get(0..4))
            .and_then(|y| y.parse::<i32>().ok());

        let latest_version = raw_id
            .rsplit_once('v')
            .and_then(|(_, num)| {
                (!num.is_empty() && num.chars().all(|c| c.is_ascii_digit()))
                    .then(|| format!("v{num}"))
            });

        let doi = child_text(entry, "doi")
            .as_deref()
            .and_then(normalize_doi);
        let journal_ref = child_text(entry, "journal_ref")
            .map(|s| collapse_whitespace(&s))
            .filter(|s| !s.is_empty());
        let comments = child_text(entry, "comment")
            .map(|s| collapse_whitespace(&s))
            .filter(|s| !s.is_empty());

        let pdf_url = entry
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "link")
            .find(|n| n.attribute("title") == Some("pdf"))
            .and_then(|n| n.attribute("href"))
            .map(|h| h.replace("http://", "https://"))
            .or_else(|| Some(format!("https://arxiv.org/pdf/{arxiv_id}.pdf")));

        let canonical_id = normalize_arxiv_id(&arxiv_id).unwrap_or(arxiv_id);
        papers.push(Paper {
            paper_key: format!("arxiv:{canonical_id}"),
            url: Some(format!("https://arxiv.org/abs/{canonical_id}")),
            pdf_url,
            arxiv_id: Some(canonical_id),
            doi,
            s2_id: None,
            title,
            normalized_title,
            authors,
            abstract_text,
            categories,
            published_date,
            year,
            updated_date,
            latest_version,
            journal_ref,
            comments,
            venue: None,
            citation_count: None,
            influential_citation_count: None,
            tldr: None,
            s2_bibtex: None,
            open_access_pdf_url: None,
            latex_source_status: LatexSourceStatus::Unknown,
            meta_fetched_at: fetched_at,
            metrics_fetched_at: 0,
            metrics_source: None,
            metrics_retry_after: 0,
            last_error: None,
        });
    }

    Ok(papers)
}

fn child_text(node: roxmltree::Node<'_, '_>, tag: &str) -> Option<String> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == tag)
        .and_then(|n| n.text())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_arxiv_atom_entry() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:arxiv="http://arxiv.org/schemas/atom">
  <entry>
    <id>http://arxiv.org/abs/1706.03762v7</id>
    <updated>2023-08-02T00:41:18Z</updated>
    <published>2017-06-12T17:57:34Z</published>
    <title>Attention Is All
      You Need</title>
    <summary>  The dominant sequence transduction models... </summary>
    <author><name>Ashish Vaswani</name></author>
    <author><name>Noam Shazeer</name></author>
    <arxiv:comment>15 pages, 5 figures</arxiv:comment>
    <link title="pdf" href="http://arxiv.org/pdf/1706.03762v7" rel="related" type="application/pdf"/>
    <category term="cs.CL" scheme="http://arxiv.org/schemas/atom"/>
    <category term="cs.LG" scheme="http://arxiv.org/schemas/atom"/>
  </entry>
</feed>"#;
        let papers = parse_atom_feed(xml, 1_700_000_000).unwrap();
        assert_eq!(papers.len(), 1);
        let p = &papers[0];
        assert_eq!(p.paper_key, "arxiv:1706.03762");
        assert_eq!(p.title, "Attention Is All You Need");
        assert_eq!(p.latest_version.as_deref(), Some("v7"));
        assert_eq!(p.year, Some(2017));
        assert_eq!(p.categories, vec!["cs.CL", "cs.LG"]);
        assert_eq!(
            p.pdf_url.as_deref(),
            Some("https://arxiv.org/pdf/1706.03762v7")
        );
    }
}
