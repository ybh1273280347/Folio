//! Paper identifier normalization and query intent classification.

use std::sync::LazyLock;

use regex::Regex;
use url::Url;

static ARXIV_ID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^0-9a-zA-Z.])((?:\d{4}\.\d{4,5}|[a-z][a-z.\-]+/\d{7})(?:v\d+)?)(?:$|[^0-9a-zA-Z])")
        .expect("valid arXiv regex")
});

static ARXIV_EXACT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:\d{4}\.\d{4,5}|[a-z][a-z.\-]+/\d{7})(?:v\d+)?$")
        .expect("valid exact arXiv regex")
});

static ARXIV_VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)v\d+$").expect("valid version regex"));

static DOI_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)10\.\d{4,9}/\S+").expect("valid DOI regex"));

static S2_SHA_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[0-9a-f]{40}$").expect("valid S2 SHA regex"));

/// Normalized paper identifier kind.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PaperId {
    Arxiv(String),
    Doi(String),
    S2(String),
}

impl PaperId {
    pub fn paper_key(&self) -> String {
        match self {
            Self::Arxiv(id) => format!("arxiv:{id}"),
            Self::Doi(doi) => format!("doi:{doi}"),
            Self::S2(id) => format!("s2:{id}"),
        }
    }

    /// Serialize into the identifier format accepted by Semantic Scholar Graph API.
    pub fn to_s2_param(&self) -> String {
        match self {
            Self::Arxiv(id) => format!("ARXIV:{id}"),
            Self::Doi(doi) => format!("DOI:{doi}"),
            Self::S2(id) => id.clone(),
        }
    }
}

/// Classification of a raw user query string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryIntent {
    Empty,
    ExactId(PaperId),
    TitleOrKeywords(String),
}

/// Normalize an arXiv ID from bare ID, `arxiv:ID`, or arXiv URL (`/abs/`, `/pdf/`, `/e-print/`, `/html/`).
/// Strips version suffix (`v1`, `v2`, ...) and lowercases.
pub fn normalize_arxiv_id(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if s.is_empty() {
        return None;
    }

    let owned_path: String;
    if s.len() > 7
        && (s[..7].eq_ignore_ascii_case("http://")
            || (s.len() > 8 && s[..8].eq_ignore_ascii_case("https://")))
    {
        let parsed = Url::parse(s).ok()?;
        let host = parsed.host_str()?.to_ascii_lowercase();
        if !host.contains("arxiv.org") && !host.contains("ar5iv") {
            return None;
        }
        let path = parsed.path().trim_start_matches('/');
        let stripped = path
            .strip_prefix("abs/")
            .or_else(|| path.strip_prefix("pdf/"))
            .or_else(|| path.strip_prefix("e-print/"))
            .or_else(|| path.strip_prefix("src/"))
            .or_else(|| path.strip_prefix("html/"))
            .unwrap_or(path);
        owned_path = stripped
            .strip_suffix(".pdf")
            .unwrap_or(stripped)
            .trim_end_matches('/')
            .to_owned();
        s = &owned_path;
    }

    if let Some(rest) = s
        .strip_prefix("arXiv:")
        .or_else(|| s.strip_prefix("arxiv:"))
        .or_else(|| s.strip_prefix("ARXIV:"))
    {
        s = rest.trim();
    }

    // Handle arXiv official DOI form `10.48550/arXiv.2401.01234`
    let lower_s = s.to_ascii_lowercase();
    if let Some(rest) = lower_s.strip_prefix("10.48550/arxiv.") {
        return normalize_arxiv_id(rest);
    }

    if !ARXIV_EXACT_RE.is_match(s) {
        return None;
    }
    let without_ver = ARXIV_VERSION_RE.replace(s, "");
    Some(without_ver.to_ascii_lowercase())
}

/// Extract an arXiv ID embedded in a string (only used when explicitly parsing known arXiv fields).
pub fn extract_arxiv_id(raw: &str) -> Option<String> {
    if let Some(exact) = normalize_arxiv_id(raw) {
        return Some(exact);
    }
    let caps = ARXIV_ID_RE.captures(raw)?;
    let matched = caps.get(1)?.as_str();
    let without_ver = ARXIV_VERSION_RE.replace(matched, "");
    Some(without_ver.to_ascii_lowercase())
}

/// Normalize a single valid DOI from bare DOI, `doi:...`, or `https://doi.org/...`.
/// Rejects multi-DOI strings or prose notes often seen in legacy arXiv metadata.
pub fn normalize_doi(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if s.is_empty() {
        return None;
    }

    let decoded_storage: String;
    if s.len() > 7
        && (s[..7].eq_ignore_ascii_case("http://")
            || (s.len() > 8 && s[..8].eq_ignore_ascii_case("https://")))
    {
        let parsed = Url::parse(s).ok()?;
        let host = parsed.host_str()?.to_ascii_lowercase();
        if !host.ends_with("doi.org") {
            return None;
        }
        decoded_storage = parsed.path().trim_start_matches('/').to_owned();
        s = &decoded_storage;
    }

    if let Some(rest) = s
        .strip_prefix("doi:")
        .or_else(|| s.strip_prefix("DOI:"))
        .or_else(|| s.strip_prefix("Doi:"))
    {
        s = rest.trim();
    }

    // Legacy arXiv snapshots sometimes pack multiple DOIs separated by whitespace.
    if s.split_whitespace().count() > 1 {
        return None;
    }

    let m = DOI_RE.find(s)?;
    if m.start() != 0 {
        return None;
    }
    let cleaned = m
        .as_str()
        .trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | ')' | ']'))
        .to_ascii_lowercase();
    if cleaned.len() < 8 {
        return None;
    }
    Some(cleaned)
}

/// Classify raw user input into exact identifier lookup vs title/keyword search.
pub fn classify_query(raw: &str) -> QueryIntent {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return QueryIntent::Empty;
    }

    // 1. Check arXiv URL, arXiv DOI, `arxiv:` prefix, or exact arXiv ID.
    if let Some(arxiv) = normalize_arxiv_id(trimmed) {
        return QueryIntent::ExactId(PaperId::Arxiv(arxiv));
    }

    // 2. Check Semantic Scholar URL or `s2:` prefix.
    if trimmed.len() > 8
        && (trimmed[..7].eq_ignore_ascii_case("http://")
            || trimmed[..8].eq_ignore_ascii_case("https://"))
        && let Ok(parsed) = Url::parse(trimmed)
        && parsed
            .host_str()
            .is_some_and(|h| h.to_ascii_lowercase().contains("semanticscholar.org"))
        && let Some(last) = parsed
            .path()
            .trim_end_matches('/')
            .rsplit('/')
            .next()
        && S2_SHA_RE.is_match(last)
    {
        return QueryIntent::ExactId(PaperId::S2(last.to_ascii_lowercase()));
    }

    if let Some(rest) = trimmed
        .strip_prefix("s2:")
        .or_else(|| trimmed.strip_prefix("S2:"))
    {
        let id = rest.trim();
        if S2_SHA_RE.is_match(id) {
            return QueryIntent::ExactId(PaperId::S2(id.to_ascii_lowercase()));
        }
    }

    // 3. Check DOI URL, `doi:` prefix, or bare `10.xxxx/...`.
    if let Some(doi) = normalize_doi(trimmed) {
        if let Some(arxiv_rest) = doi.strip_prefix("10.48550/arxiv.")
            && let Some(arxiv) = normalize_arxiv_id(arxiv_rest)
        {
            return QueryIntent::ExactId(PaperId::Arxiv(arxiv));
        }
        return QueryIntent::ExactId(PaperId::Doi(doi));
    }

    QueryIntent::TitleOrKeywords(trimmed.to_owned())
}

/// Derive canonical primary key for a paper record.
pub fn canonical_paper_key(
    arxiv_id: Option<&str>,
    doi: Option<&str>,
    s2_id: Option<&str>,
) -> Option<String> {
    if let Some(id) = arxiv_id.and_then(normalize_arxiv_id) {
        return Some(format!("arxiv:{id}"));
    }
    if let Some(d) = doi.and_then(normalize_doi) {
        if let Some(rest) = d.strip_prefix("10.48550/arxiv.")
            && let Some(id) = normalize_arxiv_id(rest)
        {
            return Some(format!("arxiv:{id}"));
        }
        return Some(format!("doi:{d}"));
    }
    if let Some(s2) = s2_id.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(format!("s2:{}", s2.to_ascii_lowercase()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_modern_legacy_url_and_doi_arxiv_ids() {
        assert_eq!(normalize_arxiv_id("1706.03762"), Some("1706.03762".into()));
        assert_eq!(normalize_arxiv_id("1706.03762v7"), Some("1706.03762".into()));
        assert_eq!(
            normalize_arxiv_id("arXiv:2401.12345V2"),
            Some("2401.12345".into())
        );
        assert_eq!(
            normalize_arxiv_id("https://arxiv.org/abs/1706.03762v5"),
            Some("1706.03762".into())
        );
        assert_eq!(
            normalize_arxiv_id("https://arxiv.org/pdf/2303.08774v3.pdf"),
            Some("2303.08774".into())
        );
        assert_eq!(
            normalize_arxiv_id("hep-th/9901001v1"),
            Some("hep-th/9901001".into())
        );
        assert_eq!(
            normalize_arxiv_id("10.48550/arXiv.1706.03762"),
            Some("1706.03762".into())
        );
        assert_eq!(normalize_arxiv_id("Attention is All You Need"), None);
    }

    #[test]
    fn classifies_queries_accurately() {
        assert_eq!(
            classify_query("https://arxiv.org/abs/1706.03762"),
            QueryIntent::ExactId(PaperId::Arxiv("1706.03762".into()))
        );
        assert_eq!(
            classify_query("https://doi.org/10.48550/arXiv.1706.03762"),
            QueryIntent::ExactId(PaperId::Arxiv("1706.03762".into()))
        );
        assert_eq!(
            classify_query("10.1145/3292500.3330701"),
            QueryIntent::ExactId(PaperId::Doi("10.1145/3292500.3330701".into()))
        );
        assert_eq!(
            classify_query("Attention is All You Need"),
            QueryIntent::TitleOrKeywords("Attention is All You Need".into())
        );
    }
}
