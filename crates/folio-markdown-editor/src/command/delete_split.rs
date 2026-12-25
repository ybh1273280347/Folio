//! Deletion, block splitting, code block enter/indent, and container exit/lift commands.

use super::*;

impl BlockEditorModel {
    pub fn delete(&mut self, forward: bool) -> Result<(), CommandError> {
        self.delete_as(forward, false)
    }

    /// [`Self::delete`]; `word` records it as a word delete (D21), which
    /// coalesces only with other word deletes.
    pub(crate) fn delete_as(&mut self, forward: bool, word: bool) -> Result<(), CommandError> {
        if self.selected_cells().is_some() {
            return self
                .clear_cells(EditOrigin::Command("clear_cells"))
                .map(|_| ());
        }
        if self.is_block_selection() {
            return self.delete_blocks().map(|_| ());
        }
        let range = self.resolved()?;
        if !range.is_collapsed()
            && crosses_footnote_boundary(&self.doc, range.start.block, range.end.block)
        {
            return Ok(());
        }
        if !forward && range.is_collapsed() && range.start.offset == 0
            && let Some((fold, 0)) = self.doc.index_in_parent(range.start.block)
            && matches!(self.doc.kind(fold), Some(BlockKindData::Fold { .. }))
        {
            self.set_selection(BlockSelection::Blocks { anchor: fold, head: fold })?;
            return Ok(());
        }
        // Backspace at the start of a heading: back to a paragraph, keeping
        // the text and marks, wherever the heading sits.
        if !forward
            && range.is_collapsed()
            && range.start.offset == 0
            && matches!(
                self.doc.kind(range.start.block),
                Some(BlockKindData::Heading { .. })
            )
        {
            return self.heading_to_paragraph(range.start.block, "heading_backspace");
        }
        if range.is_collapsed() && self.select_adjacent_object(range.start, forward)? {
            return Ok(());
        }
        // Backspace at the start of a quote's first paragraph, a list item's
        // first paragraph, or a list item's trailing empty paragraph: strip the
        // marker / lift it out (one undo step) instead of merging.
        if !forward
            && range.is_collapsed()
            && range.start.offset == 0
            && (self.lift_first_in_quote(range.start)?
                || self.lift_first_in_list_item(range.start)?
                || self.lift_item_trailing(range.start, false)?
                || self.backspace_empty_first_fold_body(range.start)?
                || self.backspace_in_column(range.start)?)
        {
            return Ok(());
        }
        // Backspace at the start (Delete at the end) of a non-empty code
        // block: never merge text into or out of code; step the caret to the
        // neighbouring leaf instead.
        if range.is_collapsed()
            && let Some(code) = self.doc.plain(range.start.block)
            && !code.is_empty()
            && ((!forward && range.start.offset == 0)
                || (forward && range.start.offset == code.len()))
        {
            let leaves = self.doc.walk_leaves();
            let ix = leaves.iter().position(|id| *id == range.start.block);
            let target = ix.and_then(|ix| {
                if forward {
                    leaves.get(ix + 1).map(|id| (*id, 0))
                } else {
                    ix.checked_sub(1)
                        .and_then(|i| leaves.get(i))
                        .map(|id| (*id, self.doc.leaf_len(*id).unwrap_or(0)))
                }
            });
            if let Some((block, offset)) = target {
                self.set_selection(BlockSelection::caret(BlockPosition::new(block, offset)))?;
            }
            return Ok(());
        }
        let origin = match (forward, word) {
            (true, true) => EditOrigin::WordDelete,
            (false, true) => EditOrigin::WordBackspace,
            (true, false) => EditOrigin::DeleteForward,
            (false, false) => EditOrigin::Backspace,
        };
        self.transact(origin, |tx| {
            if !range.is_collapsed() {
                let pos = delete_range(tx, range)?;
                drop_empty_heading(tx, pos.block)?;
                return Ok(caret(pos));
            }
            let pos = range.start;
            let doc = &*tx.doc;
            if let Some(code) = doc.plain(pos.block) {
                if !forward && !word && pos.offset > 0 && pos.offset < code.len()
                    && matches!(&code.as_bytes()[pos.offset - 1..=pos.offset], b"()" | b"[]" | b"{}" | b"\"\"" | b"''")
                {
                    tx.replace_plain(pos.block, pos.offset - 1..pos.offset + 1, "")?;
                    return Ok(caret(BlockPosition::new(pos.block, pos.offset - 1)));
                }
                let prev = code[..pos.offset].chars().next_back().map(char::len_utf8);
                let next = code[pos.offset..].chars().next().map(char::len_utf8);
                match (forward, prev, next) {
                    (false, Some(n), _) => {
                        tx.replace_plain(pos.block, pos.offset - n..pos.offset, "")?;
                        return Ok(caret(BlockPosition::new(pos.block, pos.offset - n)));
                    }
                    (true, _, Some(n)) => {
                        tx.replace_plain(pos.block, pos.offset..pos.offset + n, "")?;
                        return Ok(caret(pos));
                    }
                    // Backspace at the start of an empty code block: back to
                    // a paragraph.
                    (false, None, None) => {
                        let (parent, index) = doc
                            .index_in_parent(pos.block)
                            .ok_or(PositionError::UnknownBlock(pos.block))?;
                        tx.remove_block(pos.block)?;
                        let paragraph = DetachedBlock::paragraph(InlineText::new());
                        let id = paragraph.id;
                        tx.insert(parent, index, vec![paragraph])?;
                        return Ok(caret(BlockPosition::new(id, 0)));
                    }
                    _ => return Ok(None),
                }
            }
            let Some(inline) = doc.inline(pos.block) else {
                // Caret on an atom block: remove it cleanly and keep the caret on an
                // immediate neighbour so deleting a formula never jumps to the top.
                let leaves = doc.walk_leaves();
                let ix = leaves.iter().position(|id| *id == pos.block);
                let prev_leaf = ix.and_then(|i| i.checked_sub(1).and_then(|p| leaves.get(p).copied()));
                let next_leaf = ix.and_then(|i| leaves.get(i + 1).copied());
                tx.remove_block(pos.block)?;
                tx.normalize()?;
                let target = if forward {
                    next_leaf
                        .filter(|id| tx.doc.get(*id).is_some())
                        .map(|id| BlockPosition::new(id, 0))
                        .or_else(|| {
                            prev_leaf
                                .filter(|id| tx.doc.get(*id).is_some())
                                .map(|id| BlockPosition::new(id, tx.doc.leaf_len(id).unwrap_or(0)))
                        })
                } else {
                    prev_leaf
                        .filter(|id| tx.doc.get(*id).is_some())
                        .map(|id| BlockPosition::new(id, tx.doc.leaf_len(id).unwrap_or(0)))
                        .or_else(|| {
                            next_leaf
                                .filter(|id| tx.doc.get(*id).is_some())
                                .map(|id| BlockPosition::new(id, 0))
                        })
                }
                .unwrap_or_else(|| tx.doc.first_leaf_in(tx.doc.root));
                return Ok(caret(target));
            };
            if !forward && pos.offset > 0 {
                let prev = inline.prev_grapheme(pos.offset).unwrap_or(0);
                tx.replace_text(pos.block, prev..pos.offset, InlineText::new())?;
                drop_empty_heading(tx, pos.block)?;
                return Ok(caret(BlockPosition::new(pos.block, prev)));
            }
            if forward && pos.offset < inline.len() {
                let next = inline.next_grapheme(pos.offset).unwrap_or(inline.len());
                tx.replace_text(pos.block, pos.offset..next, InlineText::new())?;
                drop_empty_heading(tx, pos.block)?;
                return Ok(caret(pos));
            }
            if doc.kind(pos.block).is_some_and(BlockKindData::is_table_cell) {
                return Ok(None);
            }
            // At a block edge: join with the neighbouring leaf.
            let leaves = doc.walk_leaves();
            let Some(ix) = leaves.iter().position(|id| *id == pos.block) else {
                return Ok(None);
            };
            let (first, second) = if forward {
                match leaves.get(ix + 1) {
                    Some(next) => (pos.block, *next),
                    None => return Ok(None),
                }
            } else {
                match ix.checked_sub(1).and_then(|i| leaves.get(i)) {
                    Some(prev) => (*prev, pos.block),
                    None => return Ok(None),
                }
            };
            if crosses_footnote_boundary(doc, first, second) {
                return Ok(None);
            }
            if doc.kind(first).is_some_and(BlockKindData::is_table_cell)
                || doc.kind(second).is_some_and(BlockKindData::is_table_cell)
            {
                return Ok(None);
            }
            if [first, second].iter().any(|id| {
                doc.index_in_parent(*id).is_some_and(|(parent, index)| {
                    index == 0 && matches!(doc.kind(parent), Some(BlockKindData::Fold { .. }))
                })
            }) {
                return Ok(None);
            }
            match (doc.inline(first), doc.inline(second)) {
                (Some(a), Some(b)) => {
                    let at = a.len();
                    let moved = b.clone();
                    tx.remove_block(second)?;
                    tx.replace_text(first, at..at, moved)?;
                    Ok(caret(BlockPosition::new(first, at)))
                }
                // A code block next door: step into it, never delete it.
                (None, Some(_)) if doc.plain(first).is_some() => {
                    let len = doc.leaf_len(first).unwrap_or(0);
                    Ok(caret(BlockPosition::new(first, len)))
                }
                (Some(_), None) if doc.plain(second).is_some() => {
                    Ok(caret(BlockPosition::new(second, 0)))
                }
                // Never delete a display formula / custom block from an adjacent line's
                // edge: step onto the custom block instead so deletion stays explicit.
                (None, Some(_)) if matches!(doc.kind(first), Some(BlockKindData::Custom)) => {
                    let len = doc.leaf_len(first).unwrap_or(0);
                    Ok(caret(BlockPosition::new(first, len)))
                }
                (Some(_), None) if matches!(doc.kind(second), Some(BlockKindData::Custom)) => {
                    Ok(caret(BlockPosition::new(second, 0)))
                }
                // The neighbour is another atom (e.g. horizontal rule): remove it.
                _ => {
                    let other = if forward { second } else { first };
                    tx.remove_block(other)?;
                    Ok(caret(pos))
                }
            }
        })?;
        Ok(())
    }

    /// Enter: split the text block (in a list, a new item; in an empty item, exit or outdent).
    pub fn split_block(&mut self) -> Result<(), CommandError> {
        let range = self.resolved()?;
        if range.is_collapsed() && matches!(self.doc.get(range.start.block).map(|entry| &entry.content), Some(BlockContent::Atom(_))) {
            // Atomic blocks have two caret sides; Enter opens a paragraph on that
            // side rather than trying to split a rule or a rendered formula as text.
            return self.transact(EditOrigin::Command("split_block"), |tx| {
                let (parent, index) = tx.doc.index_in_parent(range.start.block)
                    .ok_or(PositionError::UnknownBlock(range.start.block))?;
                let paragraph = DetachedBlock::paragraph(InlineText::new());
                let id = paragraph.id;
                tx.insert(parent, index + usize::from(range.start.offset > 0), vec![paragraph])?;
                Ok(caret(BlockPosition::new(id, 0)))
            }).map(|_| ());
        }
        if range.is_collapsed()
            && let Some((quote, 0)) = self.doc.index_in_parent(range.start.block)
            && self.doc.kind(quote) == Some(&BlockKindData::Blockquote)
            && let Some(inline) = self.doc.inline(range.start.block)
            && range.start.offset == inline.len()
            && let Some(rest) = inline.text().strip_prefix("[!")
            && inline.pieces().all(|(_, mark, atom)| !mark.code && atom.is_none())
            && let Some(end) = rest.find(']')
            && end > 0
            && let Some(sign) = rest.as_bytes().get(end + 1)
            && (*sign == b'+' || *sign == b'-')
            && rest[end + 2..].chars().next().is_none_or(|ch| ch == ' ' || ch == '\t')
        {
            let name = SharedString::from(rest[..end].to_ascii_lowercase());
            let initially_open = *sign == b'+';
            let start = 2 + end + 2;
            let title_start = start + inline.text()[start..].len() - inline.text()[start..].trim_start_matches([' ', '\t']).len();
            let title_len = inline.len().saturating_sub(title_start);
            let block = range.start.block;
            self.transact(EditOrigin::InputRule("fold"), |tx| {
                tx.replace_text(block, 0..title_start, InlineText::new())?;
                tx.set_kind(quote, BlockKindData::Fold { syntax: FoldSyntax::Alert { name }, initially_open })?;
                let body = DetachedBlock::paragraph(InlineText::new());
                let body_id = body.id;
                tx.insert(quote, 1, vec![body])?;
                let target = if initially_open {
                    BlockPosition::new(body_id, 0)
                } else {
                    BlockPosition::new(block, title_len)
                };
                Ok(caret(target))
            })?;
            return Ok(());
        }
        if range.is_collapsed()
            && let Some((quote, 0)) = self.doc.index_in_parent(range.start.block)
            && self.doc.kind(quote) == Some(&BlockKindData::Blockquote)
            && self.doc.parent(quote) == Some(self.doc.root)
            && let Some(inline) = self.doc.inline(range.start.block)
            && range.start.offset == inline.len()
            && let Some(name) = inline.text().strip_prefix("[!").and_then(|s| s.strip_suffix(']'))
            && self.callout_names.iter().any(|kind| name.eq_ignore_ascii_case(kind.as_str()))
        {
            let name = name.to_ascii_lowercase().into();
            let len = inline.len();
            let block = range.start.block;
            self.transact(EditOrigin::InputRule("alert"), |tx| {
                tx.replace_text(block, 0..len, InlineText::new())?;
                tx.set_kind(quote, BlockKindData::Alert { name })?;
                Ok(caret(BlockPosition::new(block, 0)))
            })?;
            return Ok(());
        }
        // Enter in an empty heading: a paragraph, not another heading.
        if range.is_collapsed()
            && matches!(
                self.doc.kind(range.start.block),
                Some(BlockKindData::Heading { .. })
            )
            && self.doc.leaf_len(range.start.block) == Some(0)
        {
            return self.heading_to_paragraph(range.start.block, "heading_enter");
        }
        if range.is_collapsed()
            && self.empty_paragraph_at(range.start)
            && let Some((fold, index)) = self.doc.index_in_parent(range.start.block)
            && index > 0 && index + 1 == self.doc.children(fold).len()
            && matches!(self.doc.kind(fold), Some(BlockKindData::Fold { .. }))
            && let Some((outer, fold_index)) = self.doc.index_in_parent(fold)
        {
            let leaf = range.start.block;
            self.transact(EditOrigin::Command("exit_fold"), |tx| {
                let paragraph = tx.remove_block(leaf)?;
                tx.insert(outer, fold_index + 1, vec![paragraph])?;
                Ok(caret(BlockPosition::new(leaf, 0)))
            })?;
            return Ok(());
        }
        if range.is_collapsed()
            && self.empty_paragraph_at(range.start)
            && let Some((column, _)) = self.doc.index_in_parent(range.start.block)
            && matches!(self.doc.kind(column), Some(BlockKindData::Column { .. }))
            && let Some((columns, _)) = self.doc.index_in_parent(column)
            && matches!(self.doc.kind(columns), Some(BlockKindData::Columns))
            && let Some((root, columns_index)) = self.doc.index_in_parent(columns)
        {
            let leaf = range.start.block;
            self.transact(EditOrigin::Command("exit_column"), |tx| {
                let paragraph = tx.remove_block(leaf)?;
                tx.insert(root, columns_index + 1, vec![paragraph])?;
                Ok(caret(BlockPosition::new(leaf, 0)))
            })?;
            return Ok(());
        }
        if range.is_collapsed() && self.exit_empty_item(range.start)? {
            return Ok(());
        }
        if range.is_collapsed() && self.lift_empty_trailing(range.start)? {
            return Ok(());
        }
        if self.doc.plain(range.start.block).is_some() {
            return self.code_enter(range).map(|_| ());
        }
        self.transact(EditOrigin::Command("split_block"), |tx| {
            let pos = if range.is_collapsed() {
                range.start
            } else {
                delete_range(tx, range)?
            };
            Ok(caret(split_at(tx, pos)?))
        })?;
        Ok(())
    }
    pub(crate) fn insert_after_fold(&mut self, fold: BlockId) -> Result<(), CommandError> {
        self.transact(EditOrigin::Command("exit_fold"), |tx| {
            Ok(caret(exit_below(tx, fold)?))
        }).map(|_| ())
    }


    /// A heading becomes a paragraph in one transaction; text, marks and
    /// the caret stay.
    pub(super) fn heading_to_paragraph(
        &mut self,
        block: BlockId,
        name: &'static str,
    ) -> Result<(), CommandError> {
        self.transact(EditOrigin::Command(name), |tx| {
            tx.set_kind(block, BlockKindData::Paragraph)?;
            Ok(None)
        })
        .map(|_| ())
    }

    /// Enter in a code block inserts a newline; Enter on a trailing empty
    /// line (caret at the end, text ending in a newline) leaves the block:
    /// the newline goes and an empty paragraph follows.
    pub(super) fn code_enter(&mut self, range: ResolvedSelection) -> Result<bool, CommandError> {
        self.transact(EditOrigin::Command("code_enter"), |tx| {
            let pos = if range.is_collapsed() {
                range.start
            } else {
                delete_range(tx, range)?
            };
            let Some(code) = tx.doc.plain(pos.block) else {
                return Err(CommandError::NotEditable(pos.block));
            };
            let (before, after) = code.split_at(pos.offset);
            let line = before.rsplit('\n').next().unwrap();
            let content = line.trim_start_matches([' ', '\t']);
            let indent = &line[..line.len() - content.len()];
            if after.is_empty() && content.is_empty() && before.len() > line.len() {
                tx.replace_plain(pos.block, pos.offset - line.len() - 1..pos.offset, "")?;
                return Ok(caret(exit_below(tx, pos.block)?));
            }
            let mut inserted = format!("\n{indent}");
            let closer = match content.trim_end().chars().next_back() {
                Some('(') => Some(')'),
                Some('[') => Some(']'),
                Some('{') => Some('}'),
                _ => None,
            };
            if closer.is_some() {
                inserted.push_str("    ");
            }
            let offset = pos.offset + inserted.len();
            if closer.is_some_and(|ch| after.starts_with(ch)) {
                inserted.push('\n');
                inserted.push_str(indent);
            }
            tx.replace_plain(pos.block, pos.offset..pos.offset, &inserted)?;
            Ok(caret(BlockPosition::new(pos.block, offset)))
        })
    }

    /// Let arrows leave a code or atomic block at either document edge.
    /// Create a real editable paragraph only when navigation reaches that edge.
    pub(crate) fn exit_block_edge(&mut self, after: bool) -> Result<bool, CommandError> {
        let Some(pos) = self.caret() else {
            return Ok(false);
        };
        if !matches!(self.doc.get(pos.block).map(|entry| &entry.content), Some(BlockContent::Plain(_) | BlockContent::Atom(_))) {
            return Ok(false);
        }
        self.transact(EditOrigin::Command("exit_block_edge"), |tx| {
            if after {
                return Ok(caret(exit_below(tx, pos.block)?));
            }
            let (parent, index) = tx.doc.index_in_parent(pos.block)
                .ok_or(PositionError::UnknownBlock(pos.block))?;
            let paragraph = DetachedBlock::paragraph(InlineText::new());
            let id = paragraph.id;
            tx.insert(parent, index, vec![paragraph])?;
            Ok(caret(BlockPosition::new(id, 0)))
        })
    }

    /// Turn the caret's paragraph into a code block holding its text (or
    /// insert an empty code block when the caret is elsewhere).
    pub(super) fn set_code_block(&mut self, lang: Option<String>) -> Result<bool, CommandError> {
        self.set_code_block_info(lang, None)
    }
    pub(crate) fn set_code_block_info(
        &mut self,
        lang: Option<String>,
        meta: Option<String>,
    ) -> Result<bool, CommandError> {
        let pos = self
            .caret()
            .ok_or(CommandError::Unsupported("block selection"))?;
        let lang = lang.filter(|l| !l.is_empty()).map(SharedString::from);
        let meta = meta.filter(|m| !m.is_empty()).map(SharedString::from);
        self.transact(EditOrigin::Command("code_block"), |tx| {
            let doc = &*tx.doc;
            let (parent, index) = doc
                .index_in_parent(pos.block)
                .ok_or(PositionError::UnknownBlock(pos.block))?;
            let (text, at) = match doc.kind(pos.block) {
                Some(BlockKindData::Paragraph | BlockKindData::Heading { .. }) => {
                    let text = doc
                        .inline(pos.block)
                        .map(|i| i.text().replace(super::inline::ATOM_CHAR, ""))
                        .unwrap_or_default();
                    tx.remove_block(pos.block)?;
                    (text, index)
                }
                Some(BlockKindData::CodeBlock { meta: old_meta, .. }) => {
                    let meta = meta.or_else(|| old_meta.clone());
                    tx.set_kind(pos.block, BlockKindData::CodeBlock { lang, meta })?;
                    return Ok(caret(pos));
                }
                _ => (String::new(), index + 1),
            };
            let offset = pos.offset.min(text.len());
            let code = DetachedBlock::leaf(
                BlockKindData::CodeBlock { lang, meta },
                BlockContent::Plain(text),
            );
            let id = code.id;
            tx.insert(parent, at, vec![code])?;
            Ok(caret(BlockPosition::new(id, offset)))
        })
    }

    /// Tab / Shift+Tab in a code block: indent or outdent the caret's line by
    /// four spaces.
    pub(super) fn code_indent(&mut self, pos: BlockPosition, outdent: bool) -> Result<bool, CommandError> {
        let Some(code) = self.doc.plain(pos.block) else {
            return Ok(false);
        };
        let line_start = code[..pos.offset].rfind('\n').map_or(0, |i| i + 1);
        if !outdent {
            return self.transact(EditOrigin::Command("indent"), |tx| {
                tx.replace_plain(pos.block, pos.offset..pos.offset, "    ")?;
                Ok(caret(BlockPosition::new(pos.block, pos.offset + 4)))
            });
        }
        let spaces = code[line_start..]
            .bytes()
            .take(4)
            .take_while(|b| *b == b' ')
            .count();
        if spaces == 0 {
            return Ok(false);
        }
        self.transact(EditOrigin::Command("outdent"), |tx| {
            tx.replace_plain(pos.block, line_start..line_start + spaces, "")?;
            let offset = pos.offset.saturating_sub(spaces).max(line_start);
            Ok(caret(BlockPosition::new(pos.block, offset)))
        })
    }

    /// Enter in an empty list item whose only child is the caret's empty
    /// paragraph: a nested item outdents one level, a top-level item becomes
    /// a paragraph after the list (splitting it when mid-list). One
    /// transaction, so one undo step. Returns `false` when it does not apply.
    /// Enter on an empty paragraph that is a trailing child of a list item
    /// or any child of a blockquote (D16): lift it out, like an empty item.
    pub(super) fn lift_empty_trailing(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        if self.lift_item_trailing(pos, true)? {
            return Ok(true);
        }
        self.exit_quote(pos)
    }

    pub(super) fn empty_paragraph_at(&self, pos: BlockPosition) -> bool {
        self.doc.kind(pos.block) == Some(&BlockKindData::Paragraph)
            && self.doc.inline(pos.block).is_some_and(|i| i.is_empty())
    }

    /// An (empty, when `empty`) paragraph that is the last, not the first,
    /// child of a list item becomes an empty item of its own after that
    /// item. From there Enter / Shift+Tab outdent and leave the list as
    /// for any empty item.
    pub(super) fn lift_item_trailing(
        &mut self,
        pos: BlockPosition,
        empty: bool,
    ) -> Result<bool, CommandError> {
        let doc = &self.doc;
        if doc.kind(pos.block) != Some(&BlockKindData::Paragraph)
            || (empty && !self.empty_paragraph_at(pos))
        {
            return Ok(false);
        }
        let Some((item, index)) = doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if index == 0
            || !doc.kind(item).is_some_and(is_list_item)
            || index + 1 != doc.children(item).len()
            || !self.empty_paragraph_at(pos)
        {
            return Ok(false);
        }
        let Some((list, item_index)) = doc.index_in_parent(item) else {
            return Ok(false);
        };
        let checked = match doc.kind(item) {
            Some(BlockKindData::ListItem { checked, .. }) => checked.map(|_| false),
            _ => None,
        };
        let leaf = pos.block;
        self.transact(EditOrigin::Command("lift_paragraph"), |tx| {
            let para = tx.remove_block(leaf)?;
            // The item was loose only because of the trailing paragraph.
            if tx.doc.children(item).len() == 1
                && let Some(BlockKindData::ListItem { checked, .. }) = tx.doc.kind(item).cloned()
            {
                tx.set_kind(
                    item,
                    BlockKindData::ListItem {
                        checked,
                        spread: false,
                    },
                )?;
            }
            let new_item = DetachedBlock::container(
                BlockKindData::ListItem {
                    checked,
                    spread: false,
                },
                vec![para],
            );
            tx.insert(list, item_index + 1, vec![new_item])?;
            Ok(caret(BlockPosition::new(leaf, 0)))
        })?;
        Ok(true)
    }

    /// Enter on an empty paragraph in a blockquote: the last child moves
    /// after the quote; one in the middle splits the quote around it.
    pub(super) fn exit_quote(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        if !self.empty_paragraph_at(pos) {
            return Ok(false);
        }
        let doc = &self.doc;
        let Some((quote, index)) = doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if !matches!(doc.kind(quote), Some(BlockKindData::Blockquote | BlockKindData::Alert { .. })) {
            return Ok(false);
        }
        let Some((outer, quote_index)) = doc.index_in_parent(quote) else {
            return Ok(false);
        };
        let count = doc.children(quote).len();
        let quote_kind = doc.kind(quote).unwrap().clone();
        let leaf = pos.block;
        self.transact(EditOrigin::Command("exit_quote"), |tx| {
            let rest = tx.remove(quote, index + 1..count)?;
            let para = tx.remove_block(leaf)?;
            let mut at = quote_index + 1;
            if index == 0 {
                tx.remove(outer, quote_index..quote_index + 1)?;
                at = quote_index;
            }
            tx.insert(outer, at, vec![para])?;
            if !rest.is_empty() {
                let tail = DetachedBlock::container(quote_kind, rest);
                tx.insert(outer, at + 1, vec![tail])?;
            }
            Ok(caret(BlockPosition::new(leaf, 0)))
        })?;
        Ok(true)
    }

    /// Backspace at the start of a blockquote's first paragraph: move it
    /// out before the quote (the quote goes when it empties).
    pub(super) fn lift_first_in_quote(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        let doc = &self.doc;
        if doc.kind(pos.block) != Some(&BlockKindData::Paragraph) {
            return Ok(false);
        }
        let Some((quote, 0)) = doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if !matches!(doc.kind(quote), Some(BlockKindData::Blockquote | BlockKindData::Alert { .. })) {
            return Ok(false);
        }
        let Some((outer, quote_index)) = doc.index_in_parent(quote) else {
            return Ok(false);
        };
        let only = doc.children(quote).len() == 1;
        let leaf = pos.block;
        self.transact(EditOrigin::Command("lift_quote"), |tx| {
            let para = tx.remove_block(leaf)?;
            if only {
                tx.remove(outer, quote_index..quote_index + 1)?;
            }
            tx.insert(outer, quote_index, vec![para])?;
            Ok(caret(BlockPosition::new(leaf, 0)))
        })?;
        Ok(true)
    }

    /// Backspace at the start of a list item's first paragraph: outdent a
    /// nested item, or unwrap a top-level item into a plain paragraph while
    /// keeping its text and any following children/sublists intact.
    pub(super) fn lift_first_in_list_item(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        let doc = &self.doc;
        if doc.kind(pos.block) != Some(&BlockKindData::Paragraph) {
            return Ok(false);
        }
        let Some((item, 0)) = doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if !doc.kind(item).is_some_and(is_list_item) {
            return Ok(false);
        }
        let leaf = pos.block;
        self.transact(EditOrigin::Command("lift_list_item"), |tx| {
            lift_list_item_one_level_in_tx(tx, item)?;
            Ok(caret(BlockPosition::new(leaf, 0)))
        })
    }

    pub(super) fn backspace_empty_first_fold_body(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        if !self.empty_paragraph_at(pos) {
            return Ok(false);
        }
        let Some((fold, 1)) = self.doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if !matches!(self.doc.kind(fold), Some(BlockKindData::Fold { .. })) {
            return Ok(false);
        }
        let Some(title) = self.doc.children(fold).first().copied() else {
            return Ok(false);
        };
        let title_len = self.doc.leaf_len(title).unwrap_or(0);
        let leaf = pos.block;
        self.transact(EditOrigin::Command("fold_backspace"), |tx| {
            tx.remove_block(leaf)?;
            Ok(caret(BlockPosition::new(title, title_len)))
        })?;
        Ok(true)
    }

    pub(super) fn backspace_in_column(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        let Some((col, 0)) = self.doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if !matches!(self.doc.kind(col), Some(BlockKindData::Column { .. })) {
            return Ok(false);
        }
        let col_children = self.doc.children(col);
        if col_children.len() == 1 && self.empty_paragraph_at(pos) {
            // Backspace on the sole empty paragraph in a column removes that column
            // (and normalization unwraps the row if only one column remains).
            let leaves = self.doc.walk_leaves();
            let ix = leaves.iter().position(|id| *id == pos.block);
            let fallback_caret = ix
                .and_then(|i| {
                    i.checked_sub(1)
                        .and_then(|p| leaves.get(p))
                        .map(|id| BlockPosition::new(*id, self.doc.leaf_len(*id).unwrap_or(0)))
                        .or_else(|| leaves.get(i + 1).map(|id| BlockPosition::new(*id, 0)))
                });
            self.transact(EditOrigin::Backspace, |tx| {
                tx.remove_block(col)?;
                tx.normalize()?;
                let next = fallback_caret
                    .filter(|p| tx.doc.get(p.block).is_some())
                    .unwrap_or_else(|| tx.doc.first_caret());
                Ok(caret(next))
            })?;
            return Ok(true);
        }
        if col_children.len() > 1 && self.empty_paragraph_at(pos) {
            let next_block = col_children[1];
            let next_caret = self.doc.first_leaf_in(next_block);
            let leaf = pos.block;
            self.transact(EditOrigin::Backspace, |tx| {
                tx.remove_block(leaf)?;
                Ok(caret(next_caret))
            })?;
            return Ok(true);
        }
        // Non-empty first block of a column: do not merge text backwards across columns.
        Ok(true)
    }

    /// Check or uncheck the task item whose first leaf is `leaf`, keeping
    /// the selection. One undo step.
    pub(crate) fn set_item_checked(
        &mut self,
        leaf: BlockId,
        on: bool,
    ) -> Result<bool, CommandError> {
        let Some((item, _)) = self.doc.index_in_parent(leaf) else {
            return Ok(false);
        };
        let Some(BlockKindData::ListItem { spread, .. }) = self.doc.kind(item).cloned() else {
            return Ok(false);
        };
        self.transact(EditOrigin::Command("set_task_checked"), |tx| {
            tx.set_kind(
                item,
                BlockKindData::ListItem {
                    checked: Some(on),
                    spread,
                },
            )?;
            Ok(None)
        })
    }

    pub(super) fn exit_empty_item(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        let doc = &self.doc;
        if doc.kind(pos.block) != Some(&BlockKindData::Paragraph)
            || doc
                .inline(pos.block)
                .is_none_or(|inline| !inline.is_empty())
        {
            return Ok(false);
        }
        let Some((item, 0)) = doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if !doc.kind(item).is_some_and(is_list_item) || doc.children(item).len() != 1 {
            return Ok(false);
        }
        let Some((list, index)) = doc.index_in_parent(item) else {
            return Ok(false);
        };
        let Some(BlockKindData::List { ordered, .. }) = doc.kind(list).cloned() else {
            return Ok(false);
        };
        let Some((outer, list_index)) = doc.index_in_parent(list) else {
            return Ok(false);
        };
        if doc.kind(outer).is_some_and(is_list_item) {
            self.outdent()?;
            return Ok(true);
        }
        let leaf = pos.block;
        self.transact(EditOrigin::Command("exit_list"), |tx| {
            let count = tx.doc.children(list).len();
            let mut removed = tx.remove(list, index..count)?;
            let rest: Vec<_> = removed.drain(1..).collect();
            let item = removed.pop().ok_or(StepError::OutOfRange)?;
            let DetachedContent::Children(content) = item.content else {
                return Err(StepError::KindMismatch.into());
            };
            let mut at = list_index + 1;
            if index == 0 {
                tx.remove(outer, list_index..list_index + 1)?;
                at = list_index;
            }
            let inserted = content.len();
            tx.insert(outer, at, content)?;
            if !rest.is_empty() {
                let tail = DetachedBlock::container(
                    BlockKindData::List {
                        ordered,
                        start: None,
                    },
                    rest,
                );
                tx.insert(outer, at + inserted, vec![tail])?;
            }
            Ok(caret(BlockPosition::new(leaf, 0)))
        })?;
        Ok(true)
    }
}

/// Split the text block at `pos`; returns the caret at the start of the new
/// block. In a list item's first paragraph this creates a new list item.
pub(super) fn split_at(
    tx: &mut TransactionBuilder<'_>,
    pos: BlockPosition,
) -> Result<BlockPosition, CommandError> {
    let doc = &*tx.doc;
    let Some(inline) = doc.inline(pos.block) else {
        return Err(CommandError::NotEditable(pos.block));
    };
    let kind = doc.kind(pos.block).cloned();
    if kind.as_ref().is_some_and(BlockKindData::is_table_cell) {
        return Err(CommandError::NotEditable(pos.block));
    }
    let tail = inline.slice(pos.offset..inline.len());
    let len = inline.len();
    let (parent, index) = doc
        .index_in_parent(pos.block)
        .ok_or(PositionError::UnknownBlock(pos.block))?;
    let new_kind = match kind {
        Some(BlockKindData::Heading { level }) if pos.offset < len => {
            BlockKindData::Heading { level }
        }
        _ => BlockKindData::Paragraph,
    };
    let parent_kind = doc.kind(parent).cloned();
    tx.replace_text(pos.block, pos.offset..len, InlineText::new())?;
    let block = DetachedBlock::leaf(new_kind, BlockContent::Inline(tail));
    let id = block.id;
    match parent_kind {
        Some(BlockKindData::ListItem { checked, spread }) if index == 0 => {
            let item = DetachedBlock::container(
                BlockKindData::ListItem {
                    checked: checked.map(|_| false),
                    spread,
                },
                vec![block],
            );
            let (list, item_index) = tx
                .doc
                .index_in_parent(parent)
                .ok_or(StepError::UnknownBlock(parent))?;
            tx.insert(list, item_index + 1, vec![item])?;
        }
        _ => tx.insert(parent, index + 1, vec![block])?,
    }
    Ok(BlockPosition::new(id, 0))
}

/// Insert an empty paragraph right after `block` and return its caret.
pub(super) fn exit_below(
    tx: &mut TransactionBuilder<'_>,
    block: BlockId,
) -> Result<BlockPosition, CommandError> {
    let (parent, index) = tx
        .doc
        .index_in_parent(block)
        .ok_or(PositionError::UnknownBlock(block))?;
    let paragraph = DetachedBlock::paragraph(InlineText::new());
    let id = paragraph.id;
    tx.insert(parent, index + 1, vec![paragraph])?;
    Ok(BlockPosition::new(id, 0))
}

/// A heading that a delete has emptied becomes a paragraph, in the same
/// transaction (one undo step restores both text and level).
pub(super) fn drop_empty_heading(tx: &mut TransactionBuilder<'_>, block: BlockId) -> Result<(), CommandError> {
    if matches!(tx.doc.kind(block), Some(BlockKindData::Heading { .. }))
        && tx.doc.leaf_len(block) == Some(0)
    {
        tx.set_kind(block, BlockKindData::Paragraph)?;
    }
    Ok(())
}
