//! Quote extraction, document-order matching, and in-document search & replace.

use super::*;

impl BlockEditorModel {
    /// Expand inline atoms (e.g. inline math `$i$`) into readable plain text,
    /// returning `(expanded_text, raw_starts, raw_ends)` where `raw_starts[i]`
    /// and `raw_ends[i]` map expanded byte offsets back to `inline.text()`.
    pub(crate) fn expand_inline_plain(inline: &InlineText) -> (String, Vec<usize>, Vec<usize>) {
        let raw = inline.text();
        let mut out = String::with_capacity(raw.len());
        let mut starts = Vec::with_capacity(raw.len() + 1);
        let mut ends = Vec::with_capacity(raw.len() + 1);
        ends.push(0);
        for (range, _marks, atom) in inline.pieces() {
            match atom {
                Some(InlineAtom::Custom(node)) => {
                    let s = if node.as_markdown().is_empty() {
                        node.as_text()
                    } else {
                        node.as_markdown()
                    };
                    out.push_str(s);
                    for _ in 0..s.len() {
                        starts.push(range.start);
                        ends.push(range.end);
                    }
                }
                Some(InlineAtom::Image(image)) => {
                    let s = image.alt.as_deref().unwrap_or("");
                    out.push_str(s);
                    for _ in 0..s.len() {
                        starts.push(range.start);
                        ends.push(range.end);
                    }
                }
                None => {
                    let s = &raw[range.clone()];
                    out.push_str(s);
                    for k in 0..s.len() {
                        starts.push(range.start + k);
                        ends.push(range.start + k + 1);
                    }
                }
            }
        }
        starts.push(raw.len());
        (out, starts, ends)
    }
}

impl BlockEditorState {
    /// Text of the current selection, preserving the rows and columns of selected cells.
    pub fn selected_plain_text(&self) -> Option<String> {
        match self.model.selection {
            BlockSelection::Text { anchor, head } if anchor != head => {
                if anchor.block == head.block {
                    let (lo, hi) = (anchor.offset.min(head.offset), anchor.offset.max(head.offset));
                    if let Some(inline) = self.model.doc.inline(anchor.block) {
                        let (expanded, _, _) = BlockEditorModel::expand_inline_plain(&inline.slice(lo..hi));
                        let s = expanded.trim().to_string();
                        return (!s.is_empty()).then_some(s);
                    }
                    if let Some(text) = self.model.doc.leaf_text(anchor.block) {
                        let s = text.get(lo..hi)?.trim().to_string();
                        return (!s.is_empty()).then_some(s);
                    }
                }
            }
            // Reuse the clipboard representation so consumers receive only the selected rectangle.
            BlockSelection::Cells { .. } => return self.model.cells_markdown(),
            _ => return None,
        }
        let (text, _) = self.selected_text();
        let s = text.trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    /// Returns `(quote, occurrence)` for the current text selection within the document.
    pub fn selected_quote_and_occurrence(&self) -> Option<(String, usize)> {
        let BlockSelection::Text { anchor, head } = self.model.selection else {
            return None;
        };
        if anchor == head {
            return None;
        }
        if anchor.block == head.block {
            let lo = anchor.offset.min(head.offset);
            let hi = anchor.offset.max(head.offset);
            return self.quote_and_occurrence_in_span(anchor.block, lo..hi);
        }
        let doc = &self.model.doc;
        let selected = doc.resolve_selection(&self.model.selection).ok()?;
        let quote = self.selected_plain_text()?;
        // The serialized excerpt can omit empty boundary slices and trim whitespace.
        let within_selection = |index, candidate: ResolvedSelection| {
            (doc.cmp_positions(selected.start, candidate.start).ok()?.is_le()
                && doc.cmp_positions(candidate.end, selected.end).ok()?.is_le())
                .then_some(index)
        };
        let occurrence = self.model.find_block_quote_match(&quote, within_selection)
            .or_else(|| self.model.find_quote_match(&quote, within_selection))
            // Some clipboard excerpts include unselected cells because Markdown tables
            // serialize whole. Keep the existing default ordinal for those excerpts.
            .unwrap_or(0);
        Some((quote, occurrence))
    }

    pub(super) fn quote_and_occurrence_in_span(
        &self,
        block: BlockId,
        Range { start: lo, end: hi }: Range<usize>,
    ) -> Option<(String, usize)> {
        let (quote, range) = if let Some(inline) = self.model.doc.inline(block)
            && inline.text()[lo..hi].contains(super::inline::ATOM_CHAR)
        {
            let (expanded, starts, ends) = BlockEditorModel::expand_inline_plain(&inline.slice(lo..hi));
            let trimmed_start = expanded.trim_start();
            let quote = trimmed_start.trim_end();
            if quote.is_empty() {
                return None;
            }
            let start = expanded.len() - trimmed_start.len();
            let range = lo + starts[start]..lo + ends[start + quote.len()];
            (quote.to_owned(), range)
        } else {
            let text = &self.model.doc.leaf_text(block)?[lo..hi];
            let trimmed_start = text.trim_start();
            let quote = trimmed_start.trim_end();
            let start = lo + text.len() - trimmed_start.len();
            (quote.to_owned(), start..start + quote.len())
        };
        // Rank the actual selected range with the same overlapping matches as jump.
        self.model
            .find_quote_match(&quote, |index, candidate| {
                (candidate.start == BlockPosition::new(block, range.start)
                    && candidate.end == BlockPosition::new(block, range.end))
                    .then_some(index)
            })
            .map(|index| (quote, index))
    }

    /// Reveal a saved quote in the current document. A uniquely highlighted
    /// match can recover a moved annotation whose saved ordinal has drifted.
    pub fn select_quote_occurrence(
        &mut self,
        quote: &str,
        occurrence: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(BlockSelection::Text { anchor, head }) = self.model.quote_selection(quote, occurrence, true) else {
            return false;
        };
        self.navigate_to_selection(BlockSelection::Text { anchor, head }, cx)
            .expect("quote match has valid selection endpoints");
        true
    }
}

impl BlockEditorModel {
    /// Return a saved quote's document-order key using the same anchor as navigation.
    pub fn quote_order_key(&self, quote: &str, occurrence: usize) -> Option<(u32, usize)> {
        let (_, rank, offset) = self.quote_order_block(quote, occurrence)?;
        Some((rank, offset))
    }

    /// Return `(anchor_block, rank, offset)` for incremental annotation-order caching.
    pub fn quote_order_block(&self, quote: &str, occurrence: usize) -> Option<(BlockId, u32, usize)> {
        let BlockSelection::Text { anchor, .. } = self.quote_selection(quote, occurrence, true)? else {
            unreachable!("quote selection always returns a text range");
        };
        Some((anchor.block, self.doc.order.rank(anchor.block)?, anchor.offset))
    }

    /// Match the same saved range that deletion will edit, even when the
    /// clicked mark is just one paragraph of a longer annotation.
    pub fn saved_quote_contains_caret(&self, quote: &str, occurrence: usize) -> bool {
        let BlockSelection::Text { anchor, head } = self.selection else { return false };
        if anchor != head {
            return false;
        }
        let Some(BlockSelection::Text { anchor: start, head: end }) =
            self.quote_selection(quote, occurrence, false)
        else {
            return false;
        };
        self.doc.cmp_positions(start, head).is_ok_and(|order| order.is_le())
            && self.doc.cmp_positions(head, end).is_ok_and(|order| order.is_le())
    }

    /// Resolve a saved quote. Navigation may recover a moved highlight, while a
    /// write uses the saved ordinal so retrying cannot jump to another mark.
    pub fn quote_selection(&self, quote: &str, occurrence: usize, recover_moved: bool) -> Option<BlockSelection> {
        let mut ordinal = None;
        let mut marked = None;
        let mut ambiguous_marks = false;
        let mut consider = |index, range: ResolvedSelection| {
            // A substring can split a grapheme even when it is valid UTF-8.
            // Preserve its ordinal without trying to reveal an invalid range.
            self.doc.validate(range.start).ok()?;
            self.doc.validate(range.end).ok()?;
            if !recover_moved {
                return (index == occurrence).then_some(range);
            }
            let highlighted = self
                .text_ranges(range)
                .into_iter()
                .all(|(block, lo, hi)| {
                    lo == hi || self.doc.inline(block).is_some_and(|inline| {
                        inline.pieces()
                            .filter(|(piece, _, _)| piece.start < hi && lo < piece.end)
                            .all(|(_, marks, _)| marks.highlight.is_some())
                    })
                });
            if index == occurrence {
                ordinal = Some(range);
                if highlighted || ambiguous_marks {
                    return ordinal;
                }
            }
            if highlighted && marked != Some(range) {
                ambiguous_marks = marked.replace(range).is_some();
                if ambiguous_marks && ordinal.is_some() {
                    return ordinal;
                }
            }
            None
        };
        // Multiline saved excerpts use Markdown block boundaries. A literal
        // multiline quote (for example inside code) can still match one leaf.
        let mut saw_block_match = false;
        let found = if quote.contains('\n') {
            self.find_block_quote_match(quote, |index, range| {
                saw_block_match = true;
                consider(index, range)
            })
        } else {
            None
        };
        let found = if !saw_block_match {
            self.find_quote_match(quote, consider)
        } else {
            found
        };
        let ResolvedSelection { start: anchor, end: head } =
            found.or(marked.filter(|_| !ambiguous_marks)).or(ordinal)?;
        Some(BlockSelection::Text { anchor, head })
    }

    /// Visit overlapping matches in leaf order, mapping expanded atom text
    /// back to selectable offsets. Legacy quotes with placeholders use raw text.
    fn find_quote_match<T>(
        &self,
        quote: &str,
        mut find: impl FnMut(usize, ResolvedSelection) -> Option<T>,
    ) -> Option<T> {
        let step = quote.chars().next()?.len_utf8();
        let legacy_raw = quote.contains(super::inline::ATOM_CHAR);
        let mut index = 0;
        for &block in self.doc.leaves() {
            let expanded = self
                .doc
                .inline(block)
                .filter(|inline| !legacy_raw && inline.text().contains(super::inline::ATOM_CHAR))
                .map(Self::expand_inline_plain);
            let Some(text) = expanded
                .as_ref()
                .map(|(text, _, _)| text.as_str())
                .or_else(|| self.doc.leaf_text(block))
            else {
                continue;
            };
            let mut from = 0;
            while let Some(relative) = text[from..].find(quote) {
                let start = from + relative;
                let end = start + quote.len();
                let range = match &expanded {
                    Some((_, starts, ends)) => starts[start]..ends[end],
                    None => start..end,
                };
                if let Some(result) = find(
                    index,
                    ResolvedSelection {
                        start: BlockPosition::new(block, range.start),
                        end: BlockPosition::new(block, range.end),
                    },
                ) {
                    return Some(result);
                }
                index += 1;
                from = start + step;
            }
        }
        None
    }

    /// Match the Markdown excerpt stored by cross-block annotations. The first
    /// and last leaves may be partial; every intervening leaf must match whole.
    fn find_block_quote_match<T>(
        &self,
        quote: &str,
        mut find: impl FnMut(usize, ResolvedSelection) -> Option<T>,
    ) -> Option<T> {
        let doc = &self.doc;
        let (excerpt, _) = super::import::parse_document(quote, doc.extensions.clone()).ok()?;
        let [first, ..] = excerpt.leaves() else {
            return None;
        };
        // A body-only excerpt keeps the fold marker, so parsing gives it an
        // empty title. Match the selected body in the same kind of fold.
        let body_fold = match excerpt.index_in_parent(*first) {
            Some((parent, 0)) if excerpt.leaf_text(*first) == Some("") => {
                match excerpt.kind(parent) {
                    Some(BlockKindData::Fold { syntax, .. }) => Some(syntax),
                    _ => None,
                }
            }
            _ => None,
        };
        let leaves = &excerpt.leaves()[usize::from(body_fold.is_some())..];
        if leaves.len() < 2 {
            return None;
        }
        let parts = leaves
            .iter()
            .map(|&block| {
                let text = excerpt.leaf_text(block).unwrap_or_default();
                if text.contains(super::inline::ATOM_CHAR)
                    && let Some(inline) = excerpt.inline(block)
                {
                    Cow::Owned(Self::expand_inline_plain(inline).0)
                } else {
                    Cow::Borrowed(text)
                }
            })
            .collect::<Vec<_>>();
        let last = parts.len() - 1;
        let mut index = 0;
        for blocks in doc.leaves().windows(parts.len()) {
            let mut start = BlockPosition::new(blocks[0], 0);
            let mut end = BlockPosition::new(blocks[last], 0);
            let matches = blocks.iter().zip(&parts).enumerate().all(
                |(i, (&block, part))| {
                    let raw = doc.leaf_text(block).unwrap_or_default();
                    let expanded = doc
                        .inline(block)
                        .filter(|_| raw.contains(super::inline::ATOM_CHAR))
                        .map(Self::expand_inline_plain);
                    let text = expanded.as_ref().map_or(raw, |(text, _, _)| text.as_str());
                    let part = part.as_ref();
                    if i == 0 {
                        let Some(prefix) = text.strip_suffix(part) else {
                            return false;
                        };
                        start.offset = expanded
                            .as_ref()
                            .map_or(prefix.len(), |(_, starts, _)| starts[prefix.len()]);
                        true
                    } else if i == last {
                        if !text.starts_with(part) {
                            return false;
                        }
                        end.offset = expanded
                            .as_ref()
                            .map_or(part.len(), |(_, _, ends)| ends[part.len()]);
                        true
                    } else {
                        text == part
                    }
                },
            );
            if matches && body_fold.is_none_or(|syntax| {
                std::iter::successors(doc.parent(blocks[0]), |&block| doc.parent(block)).any(
                    |block| matches!(doc.kind(block), Some(BlockKindData::Fold { syntax: candidate, .. }) if candidate == syntax),
                )
            }) {
                if let Some(result) = find(index, ResolvedSelection { start, end }) {
                    return Some(result);
                }
                index += 1;
            }
        }
        None
    }

}

fn compile_search_regex(
    query: &str,
    case_sensitive: bool,
    whole_word: bool,
) -> Option<regex::Regex> {
    let compile = |pattern: &str| {
        regex::RegexBuilder::new(pattern)
            .case_insensitive(!case_sensitive)
            .multi_line(true)
            .crlf(true)
            .build()
            .ok()
    };
    let pattern = compile(query)?;
    if whole_word {
        ["", "\n"]
            .into_iter()
            .find_map(|end| compile(&format!(r"\b{{start-half}}(?:{query}{end})\b{{end-half}}")))
    } else {
        Some(pattern)
    }
}

fn delimit_group_numbers(replacement: &str, groups: usize) -> String {
    let mut result = String::with_capacity(replacement.len());
    let mut rest = replacement;
    while let Some((before, after)) = rest.split_once('$') {
        result.push_str(before);
        result.push('$');
        if let Some(after) = after.strip_prefix('$') {
            result.push('$');
            rest = after;
            continue;
        }
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let len = (1..=digits)
            .rev()
            .find(|&len| after[..len].parse().is_ok_and(|ix: usize| ix < groups))
            .unwrap_or(digits);
        let (number, after) = after.split_at(len);
        if !number.is_empty() {
            result.push('{');
            result.push_str(number);
            result.push('}');
        }
        rest = after;
    }
    result.push_str(rest);
    result
}

fn expand_regex_replacement(
    pattern: &regex::Regex,
    text: &str,
    start: usize,
    replacement: &str,
) -> String {
    if !replacement.contains('$') {
        return replacement.to_owned();
    }
    let delimited = delimit_group_numbers(replacement, pattern.captures_len());
    let Some(captures) = pattern.captures_at(text, start) else {
        return replacement.to_owned();
    };
    let mut expanded = String::new();
    captures.expand(&delimited, &mut expanded);
    expanded
}

impl BlockEditorState {
    fn scan_leaf_matches(
        text: &str,
        query: &str,
        options: SearchOptions,
        compiled_regex: Option<&regex::Regex>,
    ) -> Vec<(usize, usize)> {
        if options.regex {
            let Some(pattern) = compiled_regex else {
                return Vec::new();
            };
            return pattern
                .find_iter(text)
                .map(|m| (m.start(), m.end()))
                .filter(|(start, end)| start < end)
                .collect();
        }
        if query.is_empty() {
            return Vec::new();
        }
        let is_word_char = |ch: char| ch.is_alphanumeric() || ch == '_';
        if options.case_sensitive {
            let mut matches = Vec::new();
            let mut cursor = 0usize;
            while let Some(rel) = text[cursor..].find(query) {
                let start = cursor + rel;
                let end = start + query.len();
                if options.whole_word {
                    let prev_word = text[..start].chars().next_back().is_some_and(is_word_char);
                    let next_word = text[end..].chars().next().is_some_and(is_word_char);
                    if prev_word || next_word {
                        cursor = start + text[start..].chars().next().map_or(1, char::len_utf8);
                        continue;
                    }
                }
                matches.push((start, end));
                cursor = end;
            }
            return matches;
        }
        if query.is_ascii() {
            let qbytes = query.as_bytes();
            let qlen = qbytes.len();
            let tbytes = text.as_bytes();
            let first_lo = qbytes[0].to_ascii_lowercase();
            let first_hi = qbytes[0].to_ascii_uppercase();
            let mut matches = Vec::new();
            let mut i = 0usize;
            while i + qlen <= tbytes.len() {
                let b = tbytes[i];
                if (b == first_lo || b == first_hi)
                    && tbytes[i..i + qlen].eq_ignore_ascii_case(qbytes)
                {
                    let start = i;
                    let end = i + qlen;
                    if options.whole_word {
                        let prev_word = text[..start].chars().next_back().is_some_and(is_word_char);
                        let next_word = text[end..].chars().next().is_some_and(is_word_char);
                        if prev_word || next_word {
                            i += 1;
                            continue;
                        }
                    }
                    matches.push((start, end));
                    i = end;
                    continue;
                }
                i += 1;
            }
            return matches;
        }
        let query_chars: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
        let mut matches = Vec::new();
        let mut previous_end = 0usize;
        for (start, _) in text.char_indices() {
            if start < previous_end {
                continue;
            }
            let mut qi = 0usize;
            let mut end = start;
            let mut matched = true;
            for (offset, ch) in text[start..].char_indices() {
                for lc in ch.to_lowercase() {
                    if qi < query_chars.len() && lc == query_chars[qi] {
                        qi += 1;
                    } else {
                        matched = false;
                        break;
                    }
                }
                end = start + offset + ch.len_utf8();
                if !matched || qi == query_chars.len() {
                    break;
                }
            }
            if !(matched && qi == query_chars.len()) {
                continue;
            }
            if options.whole_word {
                let prev_word = text[..start].chars().next_back().is_some_and(is_word_char);
                let next_word = text[end..].chars().next().is_some_and(is_word_char);
                if prev_word || next_word {
                    continue;
                }
            }
            previous_end = end;
            matches.push((start, end));
        }
        matches
    }

    fn collect_search_matches(
        &self,
        query: &str,
        options: SearchOptions,
    ) -> (Vec<(BlockId, usize, usize)>, Option<regex::Regex>, bool) {
        if query.is_empty() {
            return (Vec::new(), None, false);
        }
        let revision = self.model.revision();
        let structure_revision = self.model.structure_revision();
        let mut cache = self.search_cache.borrow_mut();
        let reusable = cache
            .as_ref()
            .is_some_and(|cached| cached.query == query && cached.options == options);
        if !reusable {
            cache.take();
        } else {
            let cached = cache.as_mut().expect("search cache exists");
            if cached.revision != revision {
                if cached.structure_revision == structure_revision
                    && let Some(changed) = self.model.doc.edited_leaves_since(cached.revision)
                {
                    let changed: Vec<_> = changed.collect();
                    let compiled = cached.compiled_regex.as_ref();
                    for id in changed {
                        let next = self
                            .model
                            .doc
                            .leaf_text(id)
                            .map(|text| Self::scan_leaf_matches(text, query, options, compiled))
                            .unwrap_or_default();
                        cached.matches.insert(id, next);
                    }
                    cached.revision = revision;
                } else {
                    cache.take();
                }
            }
        }
        if cache.is_none() {
            let compiled_regex = if options.regex {
                compile_search_regex(query, options.case_sensitive, options.whole_word)
            } else {
                None
            };
            let invalid_regex = options.regex && compiled_regex.is_none();
            let order: Vec<_> = self.model.document().leaves().map(|leaf| leaf.id()).collect();
            let matches = if invalid_regex {
                HashMap::new()
            } else {
                order
                    .iter()
                    .filter_map(|&id| {
                        self.model.doc.leaf_text(id).map(|text| {
                            (
                                id,
                                Self::scan_leaf_matches(text, query, options, compiled_regex.as_ref()),
                            )
                        })
                    })
                    .collect()
            };
            *cache = Some(SearchCache {
                query: query.to_owned(),
                options,
                compiled_regex,
                invalid_regex,
                revision,
                structure_revision,
                order,
                matches,
            });
        }
        let cached = cache.as_ref().expect("search cache initialized");
        let list = cached
            .order
            .iter()
            .flat_map(|id| {
                cached
                    .matches
                    .get(id)
                    .into_iter()
                    .flatten()
                    .map(move |&(start, end)| (*id, start, end))
            })
            .collect();
        (list, cached.compiled_regex.clone(), cached.invalid_regex)
    }

    /// Match order is the same as search_occurrence_with_options. Use the
    /// measured/estimated layout even for blocks outside the mounted viewport.
    pub fn search_markers(
        &self,
        query: &str,
        options: SearchOptions,
    ) -> Vec<(f32, BlockPosition, usize)> {
        let (matches, _, _) = self.collect_search_matches(query, options);
        let cull = self.cull.borrow();
        let index = &cull.index;
        let total = f32::from(index.prefix(index.len())).max(1.);
        let count = matches.len();
        matches.into_iter().enumerate().map(|(i, (block, start, end))| {
            let unit = self.model.doc.path(block).iter().find_map(|id| index.unit_index(*id));
            let fraction = if let Some(unit) = unit {
                let text = self.model.doc.leaf_text(block).unwrap();
                let within = (start + end) as f32 / (2. * text.len() as f32);
                (f32::from(index.prefix(unit)) + within * f32::from(index.height(unit))) / total
            } else {
                (i as f32 + 0.5) / count as f32
            };
            (fraction, BlockPosition::new(block, start), end)
        }).collect()
    }

    pub fn search_leaf_text(&self, block: BlockId) -> &str {
        self.model.doc.leaf_text(block).unwrap()
    }

    pub fn search_occurrence(
        &mut self,
        query: &str,
        index: isize,
        cx: &mut Context<Self>,
    ) -> (usize, usize) {
        self.search_occurrence_with(query, index, false, false, cx)
    }

    pub fn search_occurrence_with(
        &mut self,
        query: &str,
        index: isize,
        case_sensitive: bool,
        whole_word: bool,
        cx: &mut Context<Self>,
    ) -> (usize, usize) {
        let outcome = self.search_occurrence_with_options(
            query,
            index,
            SearchOptions { case_sensitive, whole_word, regex: false },
            cx,
        );
        (outcome.matched_index, outcome.total)
    }

    pub fn search_occurrence_with_options(
        &mut self,
        query: &str,
        index: isize,
        options: SearchOptions,
        cx: &mut Context<Self>,
    ) -> SearchOutcome {
        let (matches, _, invalid_regex) = self.collect_search_matches(query, options);
        let total = matches.len();
        if total == 0 {
            return SearchOutcome { matched_index: 0, total: 0, invalid_regex };
        }
        let chosen = index.rem_euclid(total as isize) as usize;
        let (block, start, end) = matches[chosen];
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(block, start),
            head: BlockPosition::new(block, end),
        });
        self.selection_changed(cx);
        self.reveal_caret(cx);
        SearchOutcome { matched_index: chosen + 1, total, invalid_regex: false }
    }

    pub fn replace_search_occurrence(
        &mut self,
        query: &str,
        replacement: &str,
        index: isize,
        case_sensitive: bool,
        whole_word: bool,
        cx: &mut Context<Self>,
    ) -> (usize, usize) {
        let outcome = self.replace_search_occurrence_with_options(
            query,
            replacement,
            index,
            SearchOptions { case_sensitive, whole_word, regex: false },
            cx,
        );
        (outcome.matched_index, outcome.total)
    }

    pub fn replace_search_occurrence_with_options(
        &mut self,
        query: &str,
        replacement: &str,
        index: isize,
        options: SearchOptions,
        cx: &mut Context<Self>,
    ) -> SearchOutcome {
        if self.readonly {
            return SearchOutcome::default();
        }
        let (matches, compiled_regex, invalid_regex) = self.collect_search_matches(query, options);
        if matches.is_empty() {
            return SearchOutcome { matched_index: 0, total: 0, invalid_regex };
        }
        let chosen = index.rem_euclid(matches.len() as isize) as usize;
        let (block, start, end) = matches[chosen];
        let resolved_replacement = match compiled_regex.as_ref() {
            Some(pattern) => self
                .model
                .doc
                .leaf_text(block)
                .map(|text| expand_regex_replacement(pattern, text, start, replacement))
                .unwrap_or_else(|| replacement.to_owned()),
            None => replacement.to_owned(),
        };
        self.edit(
            EditOrigin::Api,
            |model| {
                model.set_selection(BlockSelection::Text {
                    anchor: BlockPosition::new(block, start),
                    head: BlockPosition::new(block, end),
                })?;
                model.insert_text(&resolved_replacement, EditOrigin::Api)
            },
            cx,
        );
        self.search_occurrence_with_options(query, chosen as isize, options, cx)
    }

    pub fn replace_all_search_occurrences(
        &mut self,
        query: &str,
        replacement: &str,
        case_sensitive: bool,
        whole_word: bool,
        cx: &mut Context<Self>,
    ) -> usize {
        self.replace_all_search_occurrences_with_options(
            query,
            replacement,
            SearchOptions { case_sensitive, whole_word, regex: false },
            cx,
        )
        .0
    }

    pub fn replace_all_search_occurrences_with_options(
        &mut self,
        query: &str,
        replacement: &str,
        options: SearchOptions,
        cx: &mut Context<Self>,
    ) -> (usize, bool) {
        if self.readonly {
            return (0, false);
        }
        let (matches, compiled_regex, invalid_regex) = self.collect_search_matches(query, options);
        let count = matches.len();
        if count == 0 {
            return (0, invalid_regex);
        }
        let edits: Vec<(BlockId, usize, usize, String)> = matches
            .into_iter()
            .map(|(block, start, end)| {
                let resolved = match compiled_regex.as_ref() {
                    Some(pattern) => self
                        .model
                        .doc
                        .leaf_text(block)
                        .map(|text| expand_regex_replacement(pattern, text, start, replacement))
                        .unwrap_or_else(|| replacement.to_owned()),
                    None => replacement.to_owned(),
                };
                (block, start, end, resolved)
            })
            .collect();
        // Apply all single-line matches in one batched transaction so SourceDocument
        // commits once and undo history stays O(M).
        self.edit(
            EditOrigin::Api,
            |model| model.replace_text_ranges(edits, EditOrigin::Api),
            cx,
        );
        (count, false)
    }
}

#[cfg(test)]
mod search_unit_tests {
    use super::*;

    #[test]
    fn literal_search_skips_overlapping_matches_without_missing_whole_words() {
        let literal = SearchOptions::default();
        assert_eq!(
            BlockEditorState::scan_leaf_matches("aaa", "aa", literal, None),
            vec![(0, 2)]
        );
        assert_eq!(
            BlockEditorState::scan_leaf_matches("aaaa", "aa", literal, None),
            vec![(0, 2), (2, 4)]
        );
        let whole = SearchOptions { case_sensitive: false, whole_word: true, regex: false };
        assert_eq!(
            BlockEditorState::scan_leaf_matches("foo barfoo foo", "foo", whole, None),
            vec![(0, 3), (11, 14)]
        );
    }

    #[test]
    fn regex_search_supports_whole_word_invalid_patterns_and_capture_expansion() {
        assert!(compile_search_regex("[unclosed", false, false).is_none());

        let pat = compile_search_regex(r"(\w+)=(\d+)", false, true).expect("valid regex");
        let opts = SearchOptions { case_sensitive: false, whole_word: true, regex: true };
        let text = "a=12 foo=345";
        let matches = BlockEditorState::scan_leaf_matches(text, r"(\w+)=(\d+)", opts, Some(&pat));
        assert_eq!(matches, vec![(0, 4), (5, 12)]);
        assert_eq!(expand_regex_replacement(&pat, text, 0, "$2:$1"), "12:a");
        assert_eq!(expand_regex_replacement(&pat, text, 5, "$2_$1$$"), "345_foo$");
    }
}
