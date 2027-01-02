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

/// Reusable scratch buffers for zero-allocation batch candidate scoring.
#[derive(Default)]
pub struct TitleScoreScratch {
    cand_chars: Vec<char>,
    lev_prev: Vec<usize>,
    lev_curr: Vec<usize>,
}

/// Precomputed query state for fast multi-candidate title relevance scoring.
pub struct PreparedTitleQuery<'a> {
    normalized_query: &'a str,
    query_tokens: HashSet<&'a str>,
    query_chars: Vec<char>,
}

impl<'a> PreparedTitleQuery<'a> {
    pub fn new(normalized_query: &'a str, query_tokens: &'a [String]) -> Self {
        let mut set = HashSet::with_capacity(query_tokens.len());
        for tok in query_tokens {
            set.insert(tok.as_str());
        }
        let query_chars = normalized_query.chars().take(180).collect();
        Self {
            normalized_query,
            query_tokens: set,
            query_chars,
        }
    }

    pub fn score_candidate(
        &self,
        candidate_normalized_title: &str,
        candidate_authors_lower: &str,
        fts_rank_boost: f64,
        citation_count: Option<i64>,
        compute_edit_distance: bool,
        scratch: &mut TitleScoreScratch,
    ) -> f64 {
        if self.normalized_query.is_empty() {
            return 0.0;
        }

        // 1. Exact normalized title match always wins decisively.
        let is_exact = candidate_normalized_title == self.normalized_query;
        let mut base = if is_exact {
            10.0
        } else if candidate_normalized_title.starts_with(self.normalized_query) {
            6.5
        } else if candidate_normalized_title.contains(self.normalized_query) {
            5.0
        } else {
            0.0
        };

        // 2. Token coverage & Jaccard overlap using borrowed `&str` slices (no String allocations).
        if !self.query_tokens.is_empty() {
            let mut cand_tokens: HashSet<&str> = HashSet::new();
            for tok in candidate_normalized_title.split(|c: char| !c.is_alphanumeric()) {
                if !tok.is_empty() {
                    cand_tokens.insert(tok);
                }
            }
            if !cand_tokens.is_empty() {
                let hits = self
                    .query_tokens
                    .iter()
                    .filter(|t| cand_tokens.contains(**t))
                    .count();
                let coverage = hits as f64 / self.query_tokens.len() as f64;
                let union = self.query_tokens.len() + cand_tokens.len() - hits;
                let jaccard = if union > 0 {
                    hits as f64 / union as f64
                } else {
                    0.0
                };
                base += coverage * 3.0 + jaccard * 2.0;

                // Small author match bonus when query mentions author surname alongside title words.
                if !candidate_authors_lower.is_empty() {
                    let author_hits = self
                        .query_tokens
                        .iter()
                        .filter(|t| t.len() >= 3 && candidate_authors_lower.contains(**t))
                        .count();
                    if author_hits > 0 {
                        base += (author_hits as f64 / self.query_tokens.len() as f64) * 1.2;
                    }
                }
            }
        }

        // 3. Edit-distance similarity for fuzzy / slightly misspelled titles.
        let edit_sim = if is_exact {
            1.0
        } else if compute_edit_distance {
            levenshtein_ratio_prepared(&self.query_chars, candidate_normalized_title, scratch)
        } else {
            0.0
        };
        base += edit_sim * 2.5 + fts_rank_boost.clamp(0.0, 2.0);

        // 4. Gentle bounded citation prior (matching wisepen-scholar-service's smooth boost).
        let citations = citation_count.unwrap_or(0).max(0) as f64;
        let prior = 1.0 + 0.18 * (citations / (citations + 100.0));
        base * prior
    }
}

fn levenshtein_ratio_prepared(
    a_chars: &[char],
    b: &str,
    scratch: &mut TitleScoreScratch,
) -> f64 {
    scratch.cand_chars.clear();
    scratch.cand_chars.extend(b.chars().take(180));
    let b_chars = &scratch.cand_chars;
    let max_len = a_chars.len().max(b_chars.len());
    if max_len == 0 {
        return 1.0;
    }
    if a_chars.is_empty() || b_chars.is_empty() {
        return 0.0;
    }

    let cols = b_chars.len() + 1;
    scratch.lev_prev.clear();
    scratch.lev_prev.extend(0..cols);
    scratch.lev_curr.resize(cols, 0);

    for (i, &ca) in a_chars.iter().enumerate() {
        scratch.lev_curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            let del = scratch.lev_prev[j + 1] + 1;
            let ins = scratch.lev_curr[j] + 1;
            let sub = scratch.lev_prev[j] + cost;
            scratch.lev_curr[j + 1] = del.min(ins).min(sub);
        }
        std::mem::swap(&mut scratch.lev_prev, &mut scratch.lev_curr);
    }
    let dist = scratch.lev_prev[b_chars.len()];
    1.0 - (dist as f64 / max_len as f64)
}

/// Compute normalized Levenshtein similarity in `[0.0, 1.0]` with bounded work for long strings.
pub fn levenshtein_ratio(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    let a_chars: Vec<char> = a.chars().take(180).collect();
    let mut scratch = TitleScoreScratch::default();
    levenshtein_ratio_prepared(&a_chars, b, &mut scratch)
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
    let prepared = PreparedTitleQuery::new(normalized_query, query_tokens);
    let mut scratch = TitleScoreScratch::default();
    prepared.score_candidate(
        candidate_normalized_title,
        candidate_authors_lower,
        fts_rank_boost,
        citation_count,
        true,
        &mut scratch,
    )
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
