//! Deterministic BibTeX formatting with preference for official S2 BibTeX when present.

use crate::model::Paper;

/// Available BibTeX variants for a paper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BibtexVariants {
    /// Preferred BibTeX (official S2 citation style if present, otherwise deterministic local generation).
    pub preferred: String,
    /// Deterministic arXiv / local BibTeX (always available).
    pub arxiv_or_generated: String,
    /// True when `preferred` came from Semantic Scholar's official `citationStyles.bibtex`.
    pub preferred_is_official: bool,
}

/// Produce BibTeX variants for one-click copy and optional variant switching.
pub fn bibtex_variants(paper: &Paper) -> BibtexVariants {
    let generated = generate_bibtex(paper);
    if let Some(official) = paper
        .s2_bibtex
        .as_deref()
        .map(str::trim)
        .filter(|s| s.starts_with('@') && s.ends_with('}'))
    {
        return BibtexVariants {
            preferred: official.to_owned(),
            arxiv_or_generated: generated,
            preferred_is_official: true,
        };
    }
    BibtexVariants {
        preferred: generated.clone(),
        arxiv_or_generated: generated,
        preferred_is_official: false,
    }
}

/// Generate clean, deterministic BibTeX from paper metadata.
pub fn generate_bibtex(paper: &Paper) -> String {
    let cite_key = make_cite_key(paper);
    let title = escape_bibtex_value(&paper.title);
    let authors = if paper.authors.is_empty() {
        "Unknown".to_owned()
    } else {
        paper
            .authors
            .iter()
            .map(|a| escape_bibtex_value(a))
            .collect::<Vec<_>>()
            .join(" and ")
    };
    let year = paper
        .effective_year()
        .map(|y| y.to_string())
        .unwrap_or_else(|| "n.d.".to_owned());

    let formal_venue = paper.display_venue();
    let (entry_type, venue_field) = match formal_venue {
        Some(v) if looks_like_conference(v) => ("inproceedings", Some(("booktitle", v))),
        Some(v) => ("article", Some(("journal", v))),
        None if paper.arxiv_id.is_some() => ("misc", None),
        None => ("article", None),
    };

    let mut lines = Vec::with_capacity(10);
    lines.push(format!("@{entry_type}{{{cite_key},"));
    lines.push(format!("  title = {{{{{title}}}}},"));
    lines.push(format!("  author = {{{authors}}},"));
    if let Some((field, value)) = venue_field {
        lines.push(format!("  {field} = {{{}}},", escape_bibtex_value(value)));
    }
    lines.push(format!("  year = {{{year}}},"));
    if let Some(arxiv) = paper.arxiv_id.as_deref() {
        lines.push(format!("  eprint = {{{arxiv}}},"));
        lines.push("  archivePrefix = {arXiv},".to_owned());
        if let Some(primary) = paper.categories.first() {
            lines.push(format!("  primaryClass = {{{primary}}},"));
        }
    }
    if let Some(doi) = paper.doi.as_deref() {
        lines.push(format!("  doi = {{{}}},", escape_bibtex_value(doi)));
    }
    if let Some(url) = paper.best_web_url() {
        lines.push(format!("  url = {{{url}}},"));
    }
    // Strip trailing comma on last field for strict BibTeX compatibility.
    if let Some(last) = lines.last_mut()
        && last.ends_with(',')
    {
        last.pop();
    }
    lines.push("}".to_owned());
    lines.join("\n")
}

/// Generate a readable citation key like `vaswani2017attention`.
pub fn make_cite_key(paper: &Paper) -> String {
    let surname = paper
        .authors
        .first()
        .and_then(|author| {
            // Handle both "First Last" and "Last, First"
            let candidate = if let Some((last, _)) = author.split_once(',') {
                last.trim()
            } else {
                author.split_whitespace().last().unwrap_or(author)
            };
            let ascii: String = candidate
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| c.to_ascii_lowercase())
                .collect();
            (!ascii.is_empty()).then_some(ascii)
        })
        .unwrap_or_else(|| "paper".to_owned());

    let year = paper
        .effective_year()
        .map(|y| y.to_string())
        .unwrap_or_default();

    let stop = [
        "a", "an", "the", "on", "of", "for", "in", "to", "with", "via", "from", "by", "and",
    ];
    let keyword = paper
        .title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .map(|w| w.to_ascii_lowercase())
        .find(|w| w.len() >= 3 && !stop.contains(&w.as_str()))
        .unwrap_or_default();

    format!("{surname}{year}{keyword}")
}

fn looks_like_conference(venue: &str) -> bool {
    let lower = venue.to_ascii_lowercase();
    [
        "conference",
        "proceedings",
        "workshop",
        "symposium",
        "neurips",
        "nips",
        "icml",
        "iclr",
        "cvpr",
        "iccv",
        "eccv",
        "acl",
        "emnlp",
        "naacl",
        "aaai",
        "ijcai",
        "sigir",
        "sigmod",
        "vldb",
        "sosp",
        "osdi",
        "nsdi",
        "usenix",
        "ccs",
        "icse",
        "fse",
        "pldi",
        "popl",
        "kdd",
        "www",
        "chi",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn escape_bibtex_value(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('{', "\\{")
        .replace('}', "\\}")
        .replace('\n', " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_arxiv_and_conference_bibtex() {
        let paper = Paper {
            paper_key: "arxiv:1706.03762".into(),
            arxiv_id: Some("1706.03762".into()),
            title: "Attention Is All You Need".into(),
            authors: vec!["Ashish Vaswani".into(), "Noam Shazeer".into()],
            categories: vec!["cs.CL".into(), "cs.LG".into()],
            published_date: Some("2017-06-12".into()),
            year: Some(2017),
            venue: Some("NeurIPS".into()),
            ..Default::default()
        };
        let bib = generate_bibtex(&paper);
        assert!(bib.starts_with("@inproceedings{vaswani2017attention,"));
        assert!(bib.contains("booktitle = {NeurIPS}"));
        assert!(bib.contains("eprint = {1706.03762}"));
        assert!(bib.contains("primaryClass = {cs.CL}"));
    }

    #[test]
    fn prefers_official_s2_bibtex_when_present() {
        let paper = Paper {
            paper_key: "arxiv:1706.03762".into(),
            arxiv_id: Some("1706.03762".into()),
            title: "Attention Is All You Need".into(),
            s2_bibtex: Some("@article{Vaswani2017,\n  title={Attention Is All You Need}\n}".into()),
            ..Default::default()
        };
        let v = bibtex_variants(&paper);
        assert!(v.preferred_is_official);
        assert!(v.preferred.starts_with("@article{Vaswani2017,"));
        assert!(v.arxiv_or_generated.contains("eprint = {1706.03762}"));
    }
}
