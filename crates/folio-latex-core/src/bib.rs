//! Pure-Rust BibTeX identifier extraction, deduplication, cite-key collision
//! resolution, and append planning for `.bib` files.

use crate::index::{CitationEntry, bib_header};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

static ARXIV_MODERN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(\d{4}\.\d{4,5})(?:v\d+)?\b").unwrap());
static ARXIV_LEGACY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b([a-z-]+(?:\.[a-z-]+)?/\d{7})(?:v\d+)?\b").unwrap()
});
static DOI_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(10\.\d{4,9}/[^\s\}]+)").unwrap());

/// Outcome of planning to append a single BibTeX entry into a target `.bib` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BibAppendPlan {
    /// A semantically matching paper (by DOI, arXiv ID, or normalized title) already exists.
    AlreadyExists {
        existing_key: String,
        path: String,
        line: u32,
    },
    /// Ready to append into the target `.bib` file with a conflict-free cite key.
    Append {
        final_key: String,
        key_renamed: bool,
        appended_entry: String,
        updated_content: String,
    },
}

/// Extract the cite key from the first `@type{key,` header in a BibTeX snippet.
pub fn extract_bib_entry_key(bibtex: &str) -> Option<String> {
    for line in bibtex.lines() {
        if let Some(cap) = bib_header(line) {
            let key = cap[2].trim();
            if !key.is_empty() {
                return Some(key.to_owned());
            }
        }
    }
    None
}

/// Replace the cite key in the first `@type{old_key,` header while preserving all fields.
pub fn rewrite_bib_entry_key(bibtex: &str, new_key: &str) -> String {
    let mut offset = 0usize;
    for line in bibtex.split_inclusive('\n') {
        if let Some(cap) = bib_header(line)
            && let Some(key_match) = cap.get(2)
        {
            let start = offset + key_match.start();
            let end = offset + key_match.end();
            let mut out = String::with_capacity(bibtex.len() + new_key.len());
            out.push_str(&bibtex[..start]);
            out.push_str(new_key);
            out.push_str(&bibtex[end..]);
            return out;
        }
        offset += line.len();
    }
    bibtex.to_owned()
}

/// Normalize a DOI into canonical lowercase `10.xxxx/...` form.
pub fn normalize_doi_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let cap = DOI_RE.captures(trimmed)?;
    let cleaned = cap[1]
        .trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | ')' | ']' | '"'))
        .to_ascii_lowercase();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Extract and normalize a versionless arXiv identifier from an `eprint`, `journal`,
/// `note`, `url`, or arXiv DOI string.
pub fn extract_arxiv_id_from_text(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let mentions_arxiv = lower.contains("arxiv")
        || lower.contains("10.48550/")
        || lower.starts_with("abs/")
        || looks_like_bare_arxiv(trimmed);
    if !mentions_arxiv {
        return None;
    }
    if let Some(cap) = ARXIV_MODERN_RE.captures(trimmed) {
        return Some(cap[1].to_owned());
    }
    if let Some(cap) = ARXIV_LEGACY_RE.captures(trimmed) {
        return Some(cap[1].to_ascii_lowercase());
    }
    None
}

/// Normalize an arXiv identifier from an explicit `eprint` or external arXiv ID field.
pub fn normalize_arxiv_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(cap) = ARXIV_MODERN_RE.captures(trimmed) {
        return Some(cap[1].to_owned());
    }
    if let Some(cap) = ARXIV_LEGACY_RE.captures(trimmed) {
        return Some(cap[1].to_ascii_lowercase());
    }
    None
}

fn looks_like_bare_arxiv(raw: &str) -> bool {
    let s = raw
        .trim()
        .strip_prefix("arXiv:")
        .or_else(|| raw.trim().strip_prefix("arxiv:"))
        .unwrap_or(raw.trim());
    let mut parts = s.split('v');
    let base = parts.next().unwrap_or("");
    let rest = parts.next();
    if parts.next().is_some() {
        return false;
    }
    if let Some(ver) = rest
        && (ver.is_empty() || !ver.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    if let Some((ym, seq)) = base.split_once('.') {
        ym.len() == 4
            && ym.bytes().all(|b| b.is_ascii_digit())
            && (4..=5).contains(&seq.len())
            && seq.bytes().all(|b| b.is_ascii_digit())
    } else if let Some((cat, num)) = base.split_once('/') {
        !cat.is_empty()
            && cat
                .bytes()
                .all(|b| b.is_ascii_alphabetic() || b == b'-' || b == b'.')
            && num.len() == 7
            && num.bytes().all(|b| b.is_ascii_digit())
    } else {
        false
    }
}

/// Normalize a paper title for duplicate matching (matches `folio-scholar` normalization).
pub fn normalize_title_for_match(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        if matches!(ch, '{' | '}') {
            continue;
        }
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Return true when a `.bib` venue string looks like an arXiv / CoRR preprint rather
/// than a formal conference or journal publication.
pub fn is_preprint_venue(venue: &str) -> bool {
    let trimmed = venue.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.contains("arxiv")
        || lower.contains("preprint")
        || lower == "corr"
        || lower.starts_with("corr ")
        || lower.contains("computing research repository")
}

/// Find an existing `.bib` entry representing the same paper by DOI, arXiv ID, or title.
pub fn find_duplicate_citation<'a>(
    existing: &'a [CitationEntry],
    doi: Option<&str>,
    arxiv_id: Option<&str>,
    title: &str,
) -> Option<&'a CitationEntry> {
    let target_doi = doi.and_then(normalize_doi_key);
    let target_arxiv = arxiv_id
        .and_then(normalize_arxiv_key)
        .or_else(|| target_doi.as_deref().and_then(extract_arxiv_id_from_text));
    let target_title = normalize_title_for_match(title);

    if let Some(ref d) = target_doi
        && let Some(hit) = existing
            .iter()
            .find(|c| c.doi.as_deref().and_then(normalize_doi_key).as_deref() == Some(d.as_str()))
    {
        return Some(hit);
    }

    if let Some(ref a) = target_arxiv
        && let Some(hit) = existing.iter().find(|c| {
            c.arxiv_id
                .as_deref()
                .and_then(normalize_arxiv_key)
                .as_deref()
                == Some(a.as_str())
        })
    {
        return Some(hit);
    }

    if target_title.len() >= 12
        && let Some(hit) = existing
            .iter()
            .find(|c| normalize_title_for_match(&c.title) == target_title)
    {
        return Some(hit);
    }

    None
}

/// Resolve a conflict-free cite key against `existing_keys`.
pub fn resolve_unique_cite_key(base_key: &str, existing_keys: &HashSet<String>) -> String {
    let base = if base_key.trim().is_empty() {
        "ref"
    } else {
        base_key.trim()
    };
    if !existing_keys.contains(base) {
        return base.to_owned();
    }
    for letter in b'b'..=b'z' {
        let candidate = format!("{base}_{}", letter as char);
        if !existing_keys.contains(&candidate) {
            return candidate;
        }
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{base}_{n}");
        if !existing_keys.contains(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Append a BibTeX entry cleanly to `current_content`, preserving CRLF vs LF line endings.
pub fn append_bib_entry(current_content: &str, bibtex: &str) -> String {
    let use_crlf = current_content.contains("\r\n");
    let nl = if use_crlf { "\r\n" } else { "\n" };
    let normalized_entry = bibtex
        .trim()
        .replace("\r\n", "\n")
        .replace('\n', nl);

    if current_content.trim().is_empty() {
        return format!("{normalized_entry}{nl}");
    }

    let trimmed_end = current_content.trim_end_matches(['\r', '\n']);
    format!("{trimmed_end}{nl}{nl}{normalized_entry}{nl}")
}

/// Plan deduplicated, conflict-free insertion of `raw_bibtex` into a project's `.bib` file.
pub fn prepare_bib_append(
    existing_entries: &[CitationEntry],
    current_target_content: &str,
    raw_bibtex: &str,
    doi: Option<&str>,
    arxiv_id: Option<&str>,
    title: &str,
) -> Result<BibAppendPlan, String> {
    let trimmed = raw_bibtex.trim();
    if trimmed.is_empty() {
        return Err("Empty BibTeX entry".to_owned());
    }
    let raw_key = extract_bib_entry_key(trimmed)
        .ok_or_else(|| "Invalid BibTeX entry: missing @type{key, header".to_owned())?;

    if let Some(dup) = find_duplicate_citation(existing_entries, doi, arxiv_id, title) {
        return Ok(BibAppendPlan::AlreadyExists {
            existing_key: dup.key.clone(),
            path: dup.path.clone(),
            line: dup.line,
        });
    }

    let existing_keys: HashSet<String> = existing_entries.iter().map(|c| c.key.clone()).collect();
    let final_key = resolve_unique_cite_key(&raw_key, &existing_keys);
    let key_renamed = final_key != raw_key;
    let entry = if key_renamed {
        rewrite_bib_entry_key(trimmed, &final_key)
    } else {
        trimmed.to_owned()
    };
    let updated_content = append_bib_entry(current_target_content, &entry);
    Ok(BibAppendPlan::Append {
        final_key,
        key_renamed,
        appended_entry: entry,
        updated_content,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::parse_bib_entries;

    #[test]
    fn deduplicates_by_doi_arxiv_and_title() {
        let bib = r#"@inproceedings{vaswani2017attention,
  title = {{Attention Is All You Need}},
  author = {Vaswani, Ashish},
  journal = {arXiv preprint arXiv:1706.03762v5},
  doi = {https://doi.org/10.48550/ARXIV.1706.03762},
  year = {2017}
}
"#;
        let entries = parse_bib_entries("references.bib", bib);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].arxiv_id.as_deref(), Some("1706.03762"));
        assert_eq!(entries[0].doi.as_deref(), Some("10.48550/arxiv.1706.03762"));

        let by_arxiv = prepare_bib_append(
            &entries,
            bib,
            "@article{other2017, title={Different}}",
            None,
            Some("1706.03762"),
            "Different",
        )
        .unwrap();
        assert_eq!(
            by_arxiv,
            BibAppendPlan::AlreadyExists {
                existing_key: "vaswani2017attention".into(),
                path: "references.bib".into(),
                line: 1,
            }
        );

        let by_title = prepare_bib_append(
            &entries,
            bib,
            "@article{other2017, title={Attention is all you need!}}",
            None,
            None,
            "Attention is all you need!",
        )
        .unwrap();
        assert!(matches!(by_title, BibAppendPlan::AlreadyExists { .. }));
    }

    #[test]
    fn resolves_cite_key_collision_and_preserves_crlf() {
        let existing_text = "@article{smith2024,\r\n  title = {First Paper on Systems},\r\n  year = {2024}\r\n}\r\n";
        let entries = parse_bib_entries("refs.bib", existing_text);
        let incoming = "@inproceedings{smith2024,\n  title = {Second Distinct Paper},\n  year = {2024}\n}";

        let plan = prepare_bib_append(
            &entries,
            existing_text,
            incoming,
            Some("10.1145/1234567"),
            None,
            "Second Distinct Paper",
        )
        .unwrap();

        match plan {
            BibAppendPlan::Append {
                final_key,
                key_renamed,
                updated_content,
                ..
            } => {
                assert_eq!(final_key, "smith2024_b");
                assert!(key_renamed);
                assert!(updated_content.contains("@inproceedings{smith2024_b,\r\n"));
                assert!(updated_content.contains("}\r\n\r\n@inproceedings{smith2024_b,"));
                assert!(updated_content.ends_with("\r\n"));
            }
            other => panic!("expected Append, got {other:?}"),
        }
    }

    #[test]
    fn extracts_arxiv_from_s2_abs_volume() {
        let bib = "@Article{Brown2020LanguageMA,\n  journal = {ArXiv},\n  volume = {abs/2005.14165},\n  title = {Language Models are Few-Shot Learners}\n}\n";
        let entries = parse_bib_entries("references.bib", bib);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].arxiv_id.as_deref(), Some("2005.14165"));
    }

    #[test]
    fn detects_preprint_vs_formal_venues() {
        assert!(is_preprint_venue(""));
        assert!(is_preprint_venue("arXiv preprint arXiv:2305.10601"));
        assert!(is_preprint_venue("CoRR"));
        assert!(!is_preprint_venue("NeurIPS"));
        assert!(!is_preprint_venue("IEEE Transactions on Pattern Analysis"));
    }
}
