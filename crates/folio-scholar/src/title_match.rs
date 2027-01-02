//! Title normalization and lightweight composite similarity scoring (no ML/vector deps).

use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;

/// Collapse newlines/tabs and normalize typography while preserving words, order, and math symbols.
/// Mirrors `wisepen-scholar-service/src/scholar/utils.py::normalize_title`.
pub fn normalize_title(title: &str) -> String {
    let mut mapped = String::with_capacity(title.len());
    for ch in title.nfkc() {
        let ch = match ch {
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' => '-',
            _ => ch,
        };
        for lc in ch.to_lowercase() {
            mapped.push(lc);
        }
    }
    let mut out = String::with_capacity(mapped.len());
    for part in mapped.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

/// Collapse raw multiline arXiv titles/abstracts into clean single-spaced display text.
pub fn collapse_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for part in raw.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

/// Extract alphanumeric tokens for lightweight lexical similarity and FTS query construction.
pub fn tokenize(text: &str) -> Vec<String> {
    let normalized = normalize_title(text);
    normalized
        .split(|c: char| !c.is_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Compute normalized Levenshtein similarity in `[0.0, 1.0]` with bounded work for long strings.
pub fn levenshtein_ratio(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    let a_chars: Vec<char> = a.chars().take(180).collect();
    let b_chars: Vec<char> = b.chars().take(180).collect();
    let max_len = a_chars.len().max(b_chars.len());
    if max_len == 0 {
        return 1.0;
    }
    if a_chars.is_empty() || b_chars.is_empty() {
        return 0.0;
    }

    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    let dist = prev[b_chars.len()];
    1.0 - (dist as f64 / max_len as f64)
}

/// Compute composite title relevance score combining exact match, prefix/substring containment,
/// token Jaccard/coverage, character edit similarity, and bounded citation prior.
pub fn score_title_candidate(
    normalized_query: &str,
    query_tokens: &[String],
    candidate_normalized_title: &str,
    candidate_authors_lower: &str,
    fts_rank_boost: f64,
    citation_count: Option<i64>,
) -> f64 {
    if normalized_query.is_empty() {
        return 0.0;
    }

    // 1. Exact normalized title match always wins decisively.
    let mut base = if candidate_normalized_title == normalized_query {
        10.0
    } else if candidate_normalized_title.starts_with(normalized_query) {
        6.5
    } else if candidate_normalized_title.contains(normalized_query) {
        5.0
    } else {
        0.0
    };

    // 2. Token coverage & Jaccard overlap.
    let cand_tokens: HashSet<String> = candidate_normalized_title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .map(str::to_owned)
        .collect();
    if !query_tokens.is_empty() && !cand_tokens.is_empty() {
        let q_set: HashSet<&str> = query_tokens.iter().map(String::as_str).collect();
        let hits = q_set
            .iter()
            .filter(|t| cand_tokens.contains(**t))
            .count();
        let coverage = hits as f64 / q_set.len() as f64;
        let union = q_set.len() + cand_tokens.len() - hits;
        let jaccard = if union > 0 {
            hits as f64 / union as f64
        } else {
            0.0
        };
        base += coverage * 3.0 + jaccard * 2.0;

        // Small author match bonus when query mentions author surname alongside title words.
        if !candidate_authors_lower.is_empty() {
            let author_hits = q_set
                .iter()
                .filter(|t| t.len() >= 3 && candidate_authors_lower.contains(**t))
                .count();
            if author_hits > 0 {
                base += (author_hits as f64 / q_set.len() as f64) * 1.2;
            }
        }
    }

    // 3. Edit-distance similarity for fuzzy / slightly misspelled titles.
    let edit_sim = levenshtein_ratio(normalized_query, candidate_normalized_title);
    base += edit_sim * 2.5 + fts_rank_boost.clamp(0.0, 2.0);

    // 4. Gentle bounded citation prior (matching wisepen-scholar-service's smooth boost).
    let citations = citation_count.unwrap_or(0).max(0) as f64;
    let prior = 1.0 + 0.18 * (citations / (citations + 100.0));
    base * prior
}

/// Build a safe FTS5 `MATCH` query from user tokens (prefix-matching the last token for live search).
pub fn build_fts_token_query(tokens: &[String], prefix_last: bool) -> Option<String> {
    if tokens.is_empty() {
        return None;
    }
    let last_idx = tokens.len() - 1;
    let parts: Vec<String> = tokens
        .iter()
        .enumerate()
        .map(|(idx, tok)| {
            let escaped = tok.replace('"', "\"\"");
            if prefix_last && idx == last_idx && tok.len() >= 2 {
                format!("\"{escaped}\"*")
            } else {
                format!("\"{escaped}\"")
            }
        })
        .collect();
    Some(parts.join(" AND "))
}

/// Build an OR-relaxed FTS5 query when AND returns too few results (e.g. partial/noisy titles).
pub fn build_fts_relaxed_query(tokens: &[String]) -> Option<String> {
    let significant: Vec<&String> = tokens.iter().filter(|t| t.len() >= 3).collect();
    if significant.is_empty() {
        return None;
    }
    let parts: Vec<String> = significant
        .into_iter()
        .take(10)
        .map(|tok| format!("\"{}\"", tok.replace('"', "\"\"")))
        .collect();
    Some(parts.join(" OR "))
}

/// Build a safe FTS5 trigram query for substring/typo recall (requires >= 3 chars).
pub fn build_fts_trigram_query(normalized_query: &str) -> Option<String> {
    if normalized_query.chars().count() < 3 {
        return None;
    }
    // Trigram matches substrings directly; quote to avoid FTS syntax errors.
    let escaped = normalized_query.replace('"', "\"\"");
    Some(format!("\"{escaped}\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_typography_and_case() {
        assert_eq!(
            normalize_title("“Attention”\n  Is All—You’ll Need"),
            "\"attention\" is all-you'll need"
        );
    }

    #[test]
    fn ranks_exact_and_near_title_above_unrelated() {
        let q = normalize_title("Attention is all you need");
        let toks = tokenize(&q);
        let exact = score_title_candidate(&q, &toks, "attention is all you need", "vaswani", 1.0, Some(100_000));
        let typo = score_title_candidate(&q, &toks, "atention is all you ned", "vaswani", 0.5, None);
        let noisy = score_title_candidate(&q, &toks, "graph neural networks for molecular docking", "someone", 0.1, Some(500));
        assert!(exact > typo);
        assert!(typo > noisy);
    }
}
