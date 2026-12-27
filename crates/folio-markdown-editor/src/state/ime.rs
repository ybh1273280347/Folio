//! IME composition (EntityInputHandler), UTF-16 offset mapping, balanced pairs, and inline delimiter helpers.

use super::*;

impl BlockEditorState {
    // ---- IME ---------------------------------------------------------------

    /// The IME sees the caret leaf as its document.
    pub(super) fn ime_block(&self) -> Option<BlockId> {
        if let Some(m) = &self.marked {
            return Some(m.block);
        }
        let (_, head) = self.head_anchor()?;
        Some(head.block)
    }

    pub(super) fn ime_text(&self) -> &str {
        self.ime_block()
            .and_then(|id| self.model.doc.leaf_text(id))
            .unwrap_or("")
    }

    pub(super) fn select_utf16(&mut self, block: BlockId, range16: Range<usize>) {
        let text = self.ime_text();
        let range = utf16_to_byte(text, range16.start)..utf16_to_byte(text, range16.end);
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(block, range.start),
            head: BlockPosition::new(block, range.end),
        });
    }

    pub(super) fn select_marked_or(&mut self, range16: Option<Range<usize>>) {
        let Some(block) = self.ime_block() else {
            return;
        };
        if let Some(range16) = range16 {
            self.select_utf16(block, range16);
        } else if let Some(m) = self.marked.clone() {
            let _ = self.model.set_selection(BlockSelection::Text {
                anchor: BlockPosition::new(m.block, m.range.start),
                head: BlockPosition::new(m.block, m.range.end),
            });
        }
    }
}

pub(super) fn command_name(command: &EditorCommand) -> &'static str {
    match command {
        EditorCommand::ToggleMark(_) => "toggle_mark",
        EditorCommand::ApplyMark(_) => "apply_mark",
        EditorCommand::SetBlockKind(_) => "set_block_kind",
        EditorCommand::TurnInto(_) => "turn_into",
        EditorCommand::ToggleList { .. } => "toggle_list",
        EditorCommand::ToggleTask => "toggle_task",
        EditorCommand::ToggleBlockquote => "toggle_blockquote",
        EditorCommand::SetTaskChecked(_) => "set_task_checked",
        EditorCommand::Indent => "indent",
        EditorCommand::Outdent => "outdent",
        EditorCommand::MoveBlocks { .. } => "move_blocks",
        EditorCommand::InsertBlock(_) => "insert_block",
        EditorCommand::SelectAll => "select_all",
        EditorCommand::DeleteSelection => "delete_selection",
        EditorCommand::SetCodeBlock { .. } => "code_block",
        EditorCommand::InsertTable { .. } => "insert_table",
        EditorCommand::InsertHtmlTable { .. } => "insert_html_table",
        EditorCommand::MergeHtmlCells => "merge_html_cells",
        EditorCommand::SplitHtmlCell => "split_html_cell",
        EditorCommand::EditTable(_) => "edit_table",
    }
}

pub(crate) fn utf16_to_byte(text: &str, utf16: usize) -> usize {
    let mut count = 0;
    for (ix, ch) in text.char_indices() {
        if count >= utf16 {
            return ix;
        }
        count += ch.len_utf16();
    }
    text.len()
}

pub(crate) fn byte_to_utf16(text: &str, byte: usize) -> usize {
    text.get(..byte.min(text.len()))
        .map(|s| s.encode_utf16().count())
        .unwrap_or(0)
}

impl EntityInputHandler for BlockEditorState {
    fn text_for_range(
        &mut self,
        range16: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.ime_text();
        let range = utf16_to_byte(text, range16.start)..utf16_to_byte(text, range16.end);
        adjusted.replace(byte_to_utf16(text, range.start)..byte_to_utf16(text, range.end));
        text.get(range).map(str::to_string)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (anchor, head) = self.head_anchor()?;
        let text = self.ime_text();
        // Cross-block selections are reported as the caret leaf's part.
        let in_leaf = |p: BlockPosition| {
            if p.block == head.block {
                p.offset
            } else if self.model.doc.cmp_positions(p, head).ok() == Some(std::cmp::Ordering::Less) {
                0
            } else {
                text.len()
            }
        };
        let (a, h) = (in_leaf(anchor), head.offset);
        Some(UTF16Selection {
            range: byte_to_utf16(text, a.min(h))..byte_to_utf16(text, a.max(h)),
            reversed: h < a,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let m = self.marked.as_ref()?;
        let text = self.model.doc.leaf_text(m.block)?;
        Some(byte_to_utf16(text, m.range.start)..byte_to_utf16(text, m.range.end))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.pause_blink(cx);
        self.end_composition();
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        BlockEditorState::paste(self, item, false, cx);
    }

    fn replace_text_in_range(
        &mut self,
        range16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        self.pause_blink(cx);
        let composing = self.marked.is_some();
        let explicit_range = range16.is_some();
        self.select_marked_or(range16);
        if !composing && !explicit_range && self.try_smart_pair(text, cx) {
            self.end_composition();
            return;
        }
        let origin = if composing {
            EditOrigin::Ime
        } else {
            EditOrigin::Typing
        };
        self.edit(origin, |m| m.insert_text(text, origin), cx);
        self.end_composition();
        // A completed pair may already surround the caret (e.g. $$|$$).
        // Skip scanning multiline siblings on ordinary prose keystrokes that
        // cannot possibly form a math delimiter.
        if self.rule_on(RuleKind::Math)
            && (text.contains(['$', '\\', '[', ']', '(', ')'])
                || self
                    .model
                    .caret()
                    .and_then(|pos| self.model.doc.leaf_text(pos.block))
                    .is_some_and(|leaf| leaf.contains(['$', '\\'])))
        {
            self.edit(
                EditOrigin::InputRule("math"),
                |model| model.apply_math_rule(),
                cx,
            );
        }
        if text == " " {
            self.apply_input_rule(cx);
        } else if text.ends_with(['`', '*', '~']) && self.rule_on(RuleKind::InlineMarks) {
            self.apply_mark_rule(cx);
        } else if text.ends_with(')') && self.rule_on(RuleKind::Link) {
            self.apply_link_rule(cx);
        } else if (text.ends_with([']', '[', '^'])
            || (text.contains("[^") && text.contains(']')))
            && self.rule_on(RuleKind::Footnote)
        {
            self.edit(
                EditOrigin::InputRule("footnote"),
                |model| {
                    if !model.apply_typed_footnote()?
                        && text.contains("[^")
                        && text.contains(']')
                        && let Some(pos) = model.caret()
                    {
                        model.apply_footnote_rules_in_blocks(
                            &[pos.block],
                            EditOrigin::InputRule("footnote"),
                        )?;
                    }
                    Ok(())
                },
                cx,
            );
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range16: Option<Range<usize>>,
        new_text: &str,
        new_selected16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        self.pause_blink(cx);
        if new_text.is_empty() {
            // Cancelled composition: remove the marked text, close the group.
            if let Some(marked) = self.marked.clone() {
                self.select_marked_or(None);
                if !marked.range.is_empty() {
                    self.edit(EditOrigin::Ime, |m| m.delete(false), cx);
                }
            }
            self.end_composition();
            return;
        }
        self.select_marked_or(range16);
        let start = match self.model.doc.resolve_selection(self.model.selection()) {
            Ok(range) => range.start,
            Err(_) => return,
        };
        if !self.composition_open {
            // The whole composition is one undo step. Opened only once
            // something is about to be inserted; always closed by
            // `end_composition`.
            self.model.history.begin_transaction();
            self.composition_open = true;
        }
        let revision = self.model.revision();
        self.edit(
            EditOrigin::Ime,
            |m| m.insert_text(new_text, EditOrigin::Ime),
            cx,
        );
        let inserted = self.model.revision() != revision;
        let Some((_, head)) = self.head_anchor().filter(|_| inserted) else {
            // Nothing was inserted (e.g. into a code block): close the group.
            self.end_composition();
            return;
        };
        let block = head.block;
        let begin = if block == start.block {
            start.offset
        } else {
            head.offset.saturating_sub(new_text.len())
        };
        let range = begin..begin + new_text.len();
        self.marked = Some(Marked {
            block,
            range: range.clone(),
        });
        if let Some(sel16) = new_selected16 {
            let sel = utf16_to_byte(new_text, sel16.start)..utf16_to_byte(new_text, sel16.end);
            let _ = self.model.set_selection(BlockSelection::Text {
                anchor: BlockPosition::new(block, range.start + sel.start),
                head: BlockPosition::new(block, range.start + sel.end),
            });
        }
    }

    fn bounds_for_range(
        &mut self,
        range16: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let block = self.ime_block()?;
        let text = self.ime_text();
        let start = utf16_to_byte(text, range16.start);
        let end = utf16_to_byte(text, range16.end);
        let frame = self.frame.borrow();
        let width = self.style.caret_width();
        let a = frame.caret_bounds(BlockPosition::new(block, start), width)?;
        let b = frame.caret_bounds(BlockPosition::new(block, end), width)?;
        Some(Bounds::from_corners(
            a.origin,
            gpui::point(
                b.origin.x.max(a.origin.x + width),
                a.origin.y + a.size.height,
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        at: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let pos = self.frame.borrow().hit_test(at)?;
        if Some(pos.block) != self.ime_block() {
            return None;
        }
        Some(byte_to_utf16(self.ime_text(), pos.offset))
    }
}

/// The link URL covering `offset`, if any.
pub(super) fn link_url_at(inline: &super::inline::InlineText, offset: usize) -> Option<SharedString> {
    inline.pieces().find_map(|(r, marks, _)| {
        (r.start <= offset && offset < r.end)
            .then(|| marks.link.as_ref().map(|l| l.url.clone()))
            .flatten()
    })
}

pub(super) fn model_or_inherited_mark(
    doc: &super::document::EditorDocument,
    pos: BlockPosition,
) -> gpui_kit::base::text::editor_host::TextMark {
    doc.inline(pos.block)
        .and_then(|in_| in_.mark_after(pos.offset).cloned())
        .unwrap_or_default()
}

pub(super) fn wrap_pair_closer(open: char) -> Option<&'static str> {
    match open {
        '(' => Some(")"),
        '[' => Some("]"),
        '{' => Some("}"),
        '"' => Some("\""),
        '“' => Some("”"),
        '「' => Some("」"),
        '（' => Some("）"),
        '`' => Some("`"),
        '$' => Some("$"),
        _ => None,
    }
}

pub(super) fn has_any_inline_mark(marks: &super::MarkSet) -> bool {
    marks.has(MarkKind::Bold)
        || marks.has(MarkKind::Italic)
        || marks.has(MarkKind::Code)
        || marks.has(MarkKind::Strikethrough)
        || marks.has(MarkKind::Underline)
        || marks.has(MarkKind::Highlight)
        || marks.has(MarkKind::Link)
}

pub(super) fn text_mark_has_format(mark: &gpui_kit::base::text::editor_host::TextMark) -> bool {
    mark.bold
        || mark.italic
        || mark.code
        || mark.strikethrough
        || mark.underline
        || mark.highlight.is_some()
        || mark.link.is_some()
}

pub(super) fn inline_mark_at(
    inline: &super::inline::InlineText,
    offset: usize,
) -> Option<gpui_kit::base::text::editor_host::TextMark> {
    inline.pieces().find_map(|(r, marks, _)| {
        (r.start <= offset && offset < r.end && text_mark_has_format(marks)).then(|| marks.clone())
    })
}

/// Returns `(start, end)` of the contiguous inline-formatted run around `offset`, if any.
pub(super) fn active_inline_mark_scope(
    inline: &super::inline::InlineText,
    offset: usize,
    stored: Option<&gpui_kit::base::text::editor_host::TextMark>,
) -> Option<(usize, usize)> {
    if let Some(m) = stored
        && !text_mark_has_format(m)
    {
        return None;
    }
    let pieces: Vec<_> = inline
        .pieces()
        .map(|(r, m, _)| (r, m.clone()))
        .collect();
    if pieces.is_empty() {
        return None;
    }
    let ix = pieces
        .iter()
        .position(|(r, m)| r.start <= offset && offset < r.end && text_mark_has_format(m))
        .or_else(|| {
            (offset > 0).then(|| {
                pieces.iter().position(|(r, m)| r.end == offset && text_mark_has_format(m))
            })?
        })?;
    let target = &pieces[ix].1;
    let mut lo = ix;
    while lo > 0 && pieces[lo - 1].1 == *target {
        lo -= 1;
    }
    let mut hi = ix;
    while hi + 1 < pieces.len() && pieces[hi + 1].1 == *target {
        hi += 1;
    }
    Some((pieces[lo].0.start, pieces[hi].0.end))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BalancedPair {
    pub(crate) outer_start: usize,
    pub(crate) inner_start: usize,
    pub(crate) inner_end: usize,
    pub(crate) outer_end: usize,
}

const PAIR_KINDS: &[(char, char)] = &[
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('“', '”'),
    ('「', '」'),
    ('（', '）'),
    ('"', '"'),
    ('`', '`'),
];

pub(super) fn all_balanced_pairs(text: &str) -> Vec<BalancedPair> {
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut pairs = Vec::new();
    for (byte_ix, ch) in text.char_indices() {
        let mut handled = false;
        for (kind_ix, &(open, close)) in PAIR_KINDS.iter().enumerate() {
            if open == close && ch == open {
                if let Some(pos) = stack.iter().rposition(|&(k, _)| k == kind_ix) {
                    let (_, open_ix) = stack[pos];
                    stack.truncate(pos);
                    pairs.push(BalancedPair {
                        outer_start: open_ix,
                        inner_start: open_ix + open.len_utf8(),
                        inner_end: byte_ix,
                        outer_end: byte_ix + close.len_utf8(),
                    });
                } else {
                    stack.push((kind_ix, byte_ix));
                }
                handled = true;
                break;
            }
            if ch == open {
                stack.push((kind_ix, byte_ix));
                handled = true;
                break;
            }
            if ch == close {
                if let Some(pos) = stack.iter().rposition(|&(k, _)| k == kind_ix) {
                    let (_, open_ix) = stack[pos];
                    stack.truncate(pos);
                    pairs.push(BalancedPair {
                        outer_start: open_ix,
                        inner_start: open_ix + open.len_utf8(),
                        inner_end: byte_ix,
                        outer_end: byte_ix + close.len_utf8(),
                    });
                }
                handled = true;
                break;
            }
        }
        let _ = handled;
    }
    pairs
}

/// Innermost balanced pair enclosing `offset` (strictly inside delimiters).
pub(crate) fn enclosing_pair(text: &str, offset: usize) -> Option<BalancedPair> {
    all_balanced_pairs(text)
        .into_iter()
        .filter(|p| p.inner_start <= offset && offset <= p.inner_end)
        .min_by_key(|p| p.outer_end - p.outer_start)
}

/// If a balanced pair ends right at `offset`, returns its `inner_end` for Shift+Tab re-entry.
pub(crate) fn pair_ending_at(text: &str, offset: usize) -> Option<usize> {
    all_balanced_pairs(text)
        .into_iter()
        .find(|p| p.outer_end == offset)
        .map(|p| p.inner_end)
}

pub(super) fn is_cjk_ideograph(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

pub(super) fn cjk_run_at(text: &str, offset: usize) -> Option<Range<usize>> {
    if text.is_empty() {
        return None;
    }
    let at = offset.min(text.len());
    let anchor = if at < text.len() && text[at..].chars().next().is_some_and(is_cjk_ideograph) {
        at
    } else if at > 0
        && let Some((prev, ch)) = text[..at].char_indices().next_back()
        && is_cjk_ideograph(ch)
    {
        prev
    } else {
        return None;
    };
    let mut start = anchor;
    for (ix, ch) in text[..anchor].char_indices().rev() {
        if is_cjk_ideograph(ch) {
            start = ix;
        } else {
            break;
        }
    }
    let mut end = anchor;
    for (rel, ch) in text[anchor..].char_indices() {
        if is_cjk_ideograph(ch) {
            end = anchor + rel + ch.len_utf8();
        } else {
            break;
        }
    }
    (start < end).then_some(start..end)
}

pub(crate) fn sentence_range_around(text: &str, lo: usize, hi: usize) -> Option<Range<usize>> {
    if text.is_empty() {
        return None;
    }
    let is_end_punct = |c: char| matches!(c, '.' | '!' | '?' | '。' | '！' | '？' | '；' | '\n');
    let mut start = 0;
    for (ix, ch) in text[..lo.min(text.len())].char_indices().rev() {
        if is_end_punct(ch) {
            let after = ix + ch.len_utf8();
            // Skip ASCII decimal like `3.14`.
            if ch == '.'
                && text[..ix].chars().next_back().is_some_and(|c| c.is_ascii_digit())
                && text[after..].chars().next().is_some_and(|c| c.is_ascii_digit())
            {
                continue;
            }
            start = after;
            break;
        }
    }
    while start < lo && text[start..].chars().next().is_some_and(char::is_whitespace) {
        start += text[start..].chars().next().map_or(0, char::len_utf8);
    }

    let mut end = text.len();
    for (rel, ch) in text[hi.min(text.len())..].char_indices() {
        if is_end_punct(ch) {
            let abs = hi + rel;
            let after = abs + ch.len_utf8();
            if ch == '.'
                && text[..abs].chars().next_back().is_some_and(|c| c.is_ascii_digit())
                && text[after..].chars().next().is_some_and(|c| c.is_ascii_digit())
            {
                continue;
            }
            end = if ch == '\n' { abs } else { after };
            break;
        }
    }
    while end > hi && text[..end].chars().next_back().is_some_and(char::is_whitespace) {
        if let Some((prev, _)) = text[..end].char_indices().next_back() {
            end = prev;
        } else {
            break;
        }
    }
    (start < end && (start < lo || end > hi)).then_some(start..end)
}

/// Computes the next strictly larger semantic selection rung:
/// word/atom -> inner/outer balanced pair -> inline format run -> sentence ->
/// leaf/paragraph -> ancestor container(s) -> full document.
pub(crate) fn next_expanded_selection(
    doc: &super::document::EditorDocument,
    current: &BlockSelection,
) -> Option<BlockSelection> {
    let resolved = doc.resolve_selection(current).ok()?;
    let mut candidates: Vec<(usize, BlockSelection)> = Vec::new();

    if resolved.start.block == resolved.end.block {
        let block = resolved.start.block;
        let lo = resolved.start.offset;
        let hi = resolved.end.offset;
        if let Some(text) = doc.leaf_text(block) {
            let mut push_range = |r: Range<usize>| {
                if r.start <= lo && r.end >= hi && (r.start < lo || r.end > hi) {
                    candidates.push((
                        r.end - r.start,
                        BlockSelection::Text {
                            anchor: BlockPosition::new(block, r.start),
                            head: BlockPosition::new(block, r.end),
                        },
                    ));
                }
            };
            // 1. Word / inline atom / CJK phrase when collapsed.
            if lo == hi {
                if let Some((prev_ix, prev_ch)) = text[..lo].char_indices().next_back()
                    && prev_ch == super::inline::ATOM_CHAR
                {
                    push_range(prev_ix..lo);
                } else if let Some(next_ch) = text[lo..].chars().next()
                    && next_ch == super::inline::ATOM_CHAR
                {
                    push_range(lo..lo + next_ch.len_utf8());
                } else if let Some(cjk) = cjk_run_at(text, lo) {
                    push_range(cjk);
                } else if let Some(word) = crate::support::word_range_at(text, lo) {
                    push_range(word);
                }
            }
            // 2. Enclosing balanced pairs (inner then outer).
            for pair in all_balanced_pairs(text) {
                if pair.inner_start <= lo && hi <= pair.inner_end {
                    push_range(pair.inner_start..pair.inner_end);
                }
                if pair.outer_start <= lo && hi <= pair.outer_end {
                    push_range(pair.outer_start..pair.outer_end);
                }
            }
            // 3. Contiguous inline format mark run.
            if let Some(inline) = doc.inline(block)
                && let Some((ms, me)) = active_inline_mark_scope(inline, lo, None)
            {
                push_range(ms..me);
            }
            // 4. Sentence around selection.
            if let Some(sent) = sentence_range_around(text, lo, hi) {
                push_range(sent);
            }
            // 5. Whole leaf.
            push_range(0..text.len());
        }
    }

    if let Some((_, best)) = candidates.into_iter().min_by_key(|(len, _)| *len) {
        return Some(best);
    }

    // 6. Climb ancestor containers from the common ancestor up to the document root.
    let leaves = doc.walk_leaves();
    let subtree_selection = |container: BlockId| -> Option<BlockSelection> {
        let mut first = None;
        let mut last = None;
        for &leaf in &leaves {
            let inside = leaf == container || doc.path(leaf).contains(&container);
            if inside {
                if first.is_none() {
                    first = Some(leaf);
                }
                last = Some(leaf);
            }
        }
        let (first, last) = (first?, last?);
        let end_len = doc.leaf_len(last).unwrap_or(0);
        Some(BlockSelection::Text {
            anchor: BlockPosition::new(first, 0),
            head: BlockPosition::new(last, end_len),
        })
    };

    let mut ancestor = Some(resolved.start.block);
    while let Some(node) = ancestor {
        if let Some(sel) = subtree_selection(node)
            && let Ok(cand) = doc.resolve_selection(&sel)
        {
            let covers_start = doc.cmp_positions(cand.start, resolved.start).ok()
                .is_some_and(|o| o != std::cmp::Ordering::Greater);
            let covers_end = doc.cmp_positions(cand.end, resolved.end).ok()
                .is_some_and(|o| o != std::cmp::Ordering::Less);
            let strictly_larger = cand.start != resolved.start || cand.end != resolved.end;
            if covers_start && covers_end && strictly_larger {
                return Some(sel);
            }
        }
        ancestor = doc.parent(node);
    }

    // 7. Full document fallback.
    let full = BlockSelection::Text {
        anchor: doc.first_caret(),
        head: doc.last_caret(),
    };
    (full != *current).then_some(full)
}

/// If the characters immediately before and after `offset` form a balanced empty pair,
/// returns the byte range covering both delimiters.
pub(crate) fn empty_pair_around(text: &str, offset: usize) -> Option<Range<usize>> {
    if offset == 0 || offset >= text.len() {
        return None;
    }
    let (prev_ix, prev_ch) = text[..offset].char_indices().next_back()?;
    let next_ch = text[offset..].chars().next()?;
    let matched = matches!(
        (prev_ch, next_ch),
        ('(', ')')
            | ('[', ']')
            | ('{', '}')
            | ('"', '"')
            | ('“', '”')
            | ('「', '」')
            | ('（', '）')
            | ('$', '$')
            | ('`', '`')
    );
    matched.then_some(prev_ix..offset + next_ch.len_utf8())
}

/// The byte range of the contiguous run linking to `url` around `offset`.
pub(super) fn link_extent(
    inline: &super::inline::InlineText,
    offset: usize,
    url: &SharedString,
) -> Option<Range<usize>> {
    let pieces: Vec<_> = inline
        .pieces()
        .map(|(range, marks, _)| (range, marks.link.as_ref().map(|l| l.url.clone())))
        .collect();
    let ix = pieces
        .iter()
        .position(|(r, _)| r.start <= offset && offset < r.end)?;
    let same = |i: usize| pieces[i].1.as_ref() == Some(url);
    let (mut lo, mut hi) = (ix, ix);
    while lo > 0 && same(lo - 1) {
        lo -= 1;
    }
    while hi + 1 < pieces.len() && same(hi + 1) {
        hi += 1;
    }
    Some(pieces[lo].0.start..pieces[hi].0.end)
}

/// `[text](url)` ending at `caret`: the `[` offset, the text and the url.
pub(super) fn link_rule(text: &str, caret: usize) -> Option<(usize, String, String)> {
    let before = text.get(..caret)?.strip_suffix(')')?;
    let open_paren = before.rfind("](")?;
    let url = &before[open_paren + 2..];
    if url.is_empty() || url.contains(char::is_whitespace) {
        return None;
    }
    let head = &before[..open_paren];
    let open = head.rfind('[')?;
    let label = &head[open + 1..];
    if label.is_empty() || label.contains(['[', ']']) {
        return None;
    }
    Some((open, label.to_string(), url.to_string()))
}

/// The language of a typed code fence (```` ``` ```` plus an optional word).
pub(super) fn code_fence(text: &str) -> Option<String> {
    let lang = text.strip_prefix("```")?;
    lang.chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '+' | '-' | '_' | '#' | '.'))
        .then(|| lang.to_string())
}

/// The `(opening delimiter, closing delimiter, mark, typed_opening)` of an
/// inline-mark input rule completed by the delimiter just typed before
/// `caret`. Either order works: the closing delimiter typed after the text
/// (`*it*`), or, when the text already ends with one, the opening delimiter
/// typed in front of it (`it*`, caret moved back, `*`). Nothing fires inside
/// inline code, across an atom, around empty / space-padded content, or for
/// an escaped (`\`) delimiter.
pub(super) fn mark_rule(
    inline: &super::inline::InlineText,
    caret: usize,
) -> Option<(Range<usize>, Range<usize>, MarkKind, bool)> {
    let text = inline.text();
    let prefix = text.get(..caret)?;
    let (delim, kind) = typed_delimiter(prefix)?;
    let typed = caret - delim.len()..caret;
    let pair = closing_pair(text, typed.clone(), delim)
        .map(|open| (open, typed.clone(), false))
        .or_else(|| opening_pair(text, typed.clone(), delim).map(|close| (typed, close, true)))?;
    let (open, close, typed_opening) = pair;
    let content = &text[open.end..close.start];
    if content.is_empty()
        || content.contains(super::inline::ATOM_CHAR)
        || (kind != MarkKind::Code
            && (content.starts_with(char::is_whitespace) || content.ends_with(char::is_whitespace)))
    {
        return None;
    }
    let in_code = inline
        .pieces()
        .any(|(r, m, _)| m.code && r.start < close.end && r.end > open.start);
    (!in_code).then_some((open, close, kind, typed_opening))
}

/// The delimiter ending `prefix` and its mark (longest first).
pub(super) fn typed_delimiter(prefix: &str) -> Option<(&'static str, MarkKind)> {
    if prefix.ends_with('`') {
        Some(("`", MarkKind::Code))
    } else if prefix.ends_with("~~") {
        Some(("~~", MarkKind::Strikethrough))
    } else if prefix.ends_with("**") {
        Some(("**", MarkKind::Bold))
    } else if prefix.ends_with('*') {
        Some(("*", MarkKind::Italic))
    } else {
        None
    }
}

/// Forward order: the opening `delim` before the just-typed closing one.
pub(super) fn closing_pair(text: &str, close: Range<usize>, delim: &str) -> Option<Range<usize>> {
    let before = &text[..close.start];
    let start = before.rfind(delim)?;
    // `*` must not be half of a `**`.
    if delim == "*" && (before[..start].ends_with('*') || before.ends_with('*')) {
        return None;
    }
    Some(start..start + delim.len())
}

/// Reverse order: `delim` was just typed in front of text that already ends
/// with a matching closing `delim`. Both delimiters must sit on word edges
/// (so `2*3` or `snake_case*` style punctuation inside words stays literal),
/// neither may be escaped or half of a longer run of the same character, and
/// the closing one is the nearest after the caret.
pub(super) fn opening_pair(text: &str, open: Range<usize>, delim: &str) -> Option<Range<usize>> {
    let ch = delim.chars().next()?;
    let before = &text[..open.start];
    let after = &text[open.end..];
    if before.ends_with(ch) || before.ends_with('\\') || after.starts_with(ch) {
        return None;
    }
    if before
        .chars()
        .next_back()
        .is_some_and(char::is_alphanumeric)
    {
        return None;
    }
    let rel = after.find(delim)?;
    let close = open.end + rel..open.end + rel + delim.len();
    let (inner, tail) = (&text[open.end..close.start], &text[close.end..]);
    if inner.ends_with(ch) || inner.ends_with('\\') || tail.starts_with(ch) {
        return None;
    }
    if tail.chars().next().is_some_and(char::is_alphanumeric) {
        return None;
    }
    Some(close)
}
