//! Block selection, block paste/delete/duplicate, block type conversion, and list indentation.

use super::*;

impl BlockEditorModel {
    /// the caller then inserts plain text).
    pub fn paste_blocks(&mut self, text: &str) -> Result<bool, CommandError> {
        self.paste_block_markdown(text, false)
    }

    /// Paste the editor's own block copy: always parsed as blocks, even a
    /// single line (`# Title`).
    pub(crate) fn paste_blocks_markdown(&mut self, text: &str) -> Result<bool, CommandError> {
        self.paste_block_markdown(text, true)
    }

    pub(super) fn paste_block_markdown(&mut self, text: &str, own: bool) -> Result<bool, CommandError> {
        if self.paste_html_region(text)? {
            return Ok(true);
        }
        // Single-line text is normally plain. Let the importer recognize
        // inline atoms and raw HTML blocks such as tables on one line.
        if !own
            && !text.trim_end_matches('\n').contains('\n')
            && !text.contains("![")
            && !text.contains('`')
            && !text.contains('$')
            && !text.contains("\\(")
            && !text.contains("\\[")
            && !text.to_ascii_lowercase().contains("<details")
            && !super::html_table::starts_with_html_block(text)
        {
            return Ok(false);
        }
        let normalized = super::math::normalize_math(text);
        let Ok(blocks) = super::import::import_markdown_blocks(&normalized, self.doc.extensions.clone()) else {
            return Ok(false);
        };
        // Nothing structural (one paragraph, soft line breaks only): plain
        // text, where each line becomes a block as typed.
        let has_atoms = |block: &DetachedBlock| {
            matches!(
                &block.content,
                DetachedContent::Leaf(BlockContent::Inline(inline))
                    if inline.text().contains(super::inline::ATOM_CHAR)
                        || inline.pieces().any(|(_, mark, _)| mark.code)
            )
        };
        if blocks.is_empty()
            || (blocks.len() == 1
                && blocks[0].kind == BlockKindData::Paragraph
                && !has_atoms(&blocks[0]))
        {
            return Ok(false);
        }
        let ends_with_custom_block = matches!(
            blocks.last().map(|block| &block.content),
            Some(DetachedContent::Leaf(BlockContent::Atom(super::document::AtomData::Custom(_))))
        );
        if self.is_block_selection() {
            if let Some((parent, range)) = self.selected_blocks() {
                self.transact(EditOrigin::Paste, |tx| {
                    let start = range.start;
                    let last = blocks.last().expect("parsed paste has blocks").id;
                    tx.remove(parent, range)?;
                    tx.insert(parent, start, blocks)?;
                    if ends_with_custom_block {
                        let (_, index) = tx.doc.index_in_parent(last).expect("inserted block has parent");
                        let next = tx.doc.children(parent).get(index + 1).copied();
                        if let Some(next) = next.filter(|id| tx.doc.inline(*id).is_some()) {
                            return Ok(caret(BlockPosition::new(next, 0)));
                        }
                        // A formula is atomic; give the caret an editable place even
                        // when the following block is another formula or the document ends.
                        let paragraph = DetachedBlock::paragraph(InlineText::new());
                        let id = paragraph.id;
                        tx.insert(parent, index + 1, vec![paragraph])?;
                        return Ok(caret(BlockPosition::new(id, 0)));
                    }
                    Ok(caret(tx.doc.last_leaf_in(last)))
                })?;
                return Ok(true);
            }
            if let Some(targets) = self.selected_block_targets()
                && !targets.is_empty()
            {
                self.transact(EditOrigin::Paste, |tx| {
                    let first_root_ix = targets
                        .first()
                        .and_then(|id| tx.doc.path(*id).get(1).copied())
                        .and_then(|top| tx.doc.index_in_parent(top).map(|(_, ix)| ix))
                        .unwrap_or(0);
                    let last = blocks.last().expect("parsed paste has blocks").id;
                    remove_block_targets_in_tx(tx, &targets)?;
                    tx.normalize()?;
                    let root = tx.doc.root;
                    let insert_at = first_root_ix.min(tx.doc.children(root).len());
                    tx.insert(root, insert_at, blocks)?;
                    if ends_with_custom_block {
                        let (_, index) = tx.doc.index_in_parent(last).expect("inserted block has parent");
                        let next = tx.doc.children(root).get(index + 1).copied();
                        if let Some(next) = next.filter(|id| tx.doc.inline(*id).is_some()) {
                            return Ok(caret(BlockPosition::new(next, 0)));
                        }
                        let paragraph = DetachedBlock::paragraph(InlineText::new());
                        let id = paragraph.id;
                        tx.insert(root, index + 1, vec![paragraph])?;
                        return Ok(caret(BlockPosition::new(id, 0)));
                    }
                    Ok(caret(tx.doc.last_leaf_in(last)))
                })?;
                return Ok(true);
            }
        }
        let range = self.resolved()?;
        let editable = |doc: &EditorDocument, pos: BlockPosition| {
            doc.inline(pos.block).is_some()
                && !doc.kind(pos.block).is_some_and(BlockKindData::is_table_cell)
        };
        if !editable(&self.doc, range.start) || !editable(&self.doc, range.end) {
            return Ok(false);
        }
        let paragraph_inline = |block: &DetachedBlock| match (&block.kind, &block.content) {
            (BlockKindData::Paragraph, DetachedContent::Leaf(BlockContent::Inline(inline))) => {
                Some(inline.clone())
            }
            _ => None,
        };
        self.transact(EditOrigin::Paste, |tx| {
            let pos = if range.is_collapsed() {
                range.start
            } else {
                delete_range(tx, range)?
            };
            let mut blocks = blocks;
            let head = blocks.first().and_then(paragraph_inline);
            if head.is_some() {
                blocks.remove(0);
            }
            let tail = if blocks.is_empty() {
                None
            } else {
                blocks.last().and_then(paragraph_inline)
            };
            if tail.is_some() {
                blocks.pop();
            }
            // Only one paragraph: plain inline insertion with its marks.
            if blocks.is_empty() && tail.is_none() {
                let inline = head.unwrap_or_default();
                let len = inline.len();
                tx.replace_text(pos.block, pos.offset..pos.offset, inline)?;
                return Ok(caret(BlockPosition::new(pos.block, pos.offset + len)));
            }
            let at_doc_end = pos == tx.doc.last_caret();
            let left = pos.block;
            let right = split_at(tx, pos)?.block;
            let merged_head = head.is_some();
            if let Some(head) = head {
                let at = tx.doc.leaf_len(left).unwrap_or(0);
                tx.replace_text(left, at..at, head)?;
            }
            let mut caret_at = BlockPosition::new(right, 0);
            if let Some(tail) = tail.clone() {
                caret_at.offset = tail.len();
                tx.replace_text(right, 0..0, tail)?;
            }
            let (parent, index) = tx
                .doc
                .index_in_parent(left)
                .ok_or(PositionError::UnknownBlock(left))?;
            let last = blocks.last().map(|b| b.id);
            tx.insert(parent, index + 1, blocks)?;
            // Halves that stayed empty go away unless needed for typing on.
            if !merged_head && tx.doc.leaf_len(left) == Some(0) {
                tx.remove_block(left)?;
            }
            // An atomic custom block needs the empty right paragraph for further typing.
            if tail.is_none()
                && !ends_with_custom_block
                && tx.doc.leaf_len(right) == Some(0)
                && let Some(last) = last
            {
                if at_doc_end && tx.doc.kind(last).is_some_and(BlockKindData::is_container) {
                    let root = tx.doc.root;
                    if parent != root {
                        tx.move_block(right, root, tx.doc.children(root).len())?;
                    }
                } else {
                    tx.remove_block(right)?;
                    caret_at = tx.doc.last_leaf_in(last);
                }
            }
            Ok(caret(caret_at))
        })?;
        Ok(true)
    }

    /// Whether the current selection is a `BlockSelection::Blocks` (same-parent or cross-parent).
    pub(crate) fn is_block_selection(&self) -> bool {
        matches!(self.selection, BlockSelection::Blocks { .. })
    }

    /// A same-parent `BlockSelection::Blocks` as its parent and child index range.
    pub(crate) fn selected_blocks(&self) -> Option<(BlockId, std::ops::Range<usize>)> {
        let BlockSelection::Blocks { anchor, head } = &self.selection else {
            return None;
        };
        let (parent_a, a) = self.doc.index_in_parent(*anchor)?;
        let (parent_b, b) = self.doc.index_in_parent(*head)?;
        if parent_a != parent_b {
            return None;
        }
        Some((parent_a, a.min(b)..a.max(b) + 1))
    }

    /// Every actionable block covered by a `BlockSelection::Blocks` (supports both
    /// same-parent sibling ranges and cross-parent ranges mixing top-level blocks and `ListItem`s).
    pub fn selected_block_targets(&self) -> Option<Vec<BlockId>> {
        if let Some((parent, range)) = self.selected_blocks() {
            return Some(self.doc.children(parent)[range].to_vec());
        }
        let BlockSelection::Blocks { anchor, head } = &self.selection else {
            return None;
        };
        let units = walk_actionable_targets(&self.doc);
        let locate = |id: BlockId, pick_last: bool| -> Option<usize> {
            if let Some(ix) = units.iter().position(|&u| u == id) {
                return Some(ix);
            }
            let leaf = if pick_last {
                self.doc.last_leaf_in(id).block
            } else {
                self.doc.first_leaf_in(id).block
            };
            let mapped = actionable_block_for_leaf_in_doc(&self.doc, leaf)?;
            units.iter().position(|&u| u == mapped)
        };
        let a_first = locate(*anchor, false)?;
        let a_last = locate(*anchor, true).unwrap_or(a_first);
        let b_first = locate(*head, false)?;
        let b_last = locate(*head, true).unwrap_or(b_first);
        let lo = a_first.min(b_first);
        let hi = a_last.max(b_last);
        Some(units[lo..=hi].to_vec())
    }

    /// Remove the selected blocks; the caret goes to the block that took
    /// their place (an empty paragraph when nothing is left).
    pub(super) fn delete_blocks(&mut self) -> Result<bool, CommandError> {
        if let Some((parent, range)) = self.selected_blocks() {
            if self.doc.kind(parent) == Some(&BlockKindData::FootnoteSection) {
                let selected = self.doc.children(parent)[range].to_vec();
                let leaves = self.doc.walk_leaves();
                let removed = |leaf: &BlockId| self.doc.path(*leaf).iter().any(|id| selected.contains(id));
                let first_removed = leaves.iter().position(removed);
                let last_removed = leaves.iter().rposition(removed);
                let next_leaf = last_removed.and_then(|ix| leaves.get(ix + 1).copied());
                let prev_leaf = first_removed.and_then(|ix| ix.checked_sub(1).and_then(|p| leaves.get(p).copied()));
                return self.transact(EditOrigin::Command("delete_blocks"), |tx| {
                    remove_footnote_items_in_tx(tx, &selected)?;
                    tx.normalize()?;
                    let pos = if let Some(leaf) = next_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                        BlockPosition::new(leaf, 0)
                    } else if let Some(leaf) = prev_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                        BlockPosition::new(leaf, tx.doc.leaf_len(leaf).unwrap_or(0))
                    } else {
                        tx.doc.first_body_caret()
                    };
                    Ok(caret(pos))
                });
            }
            if self.doc.children(parent)[range.clone()]
                .iter()
                .any(|id| self.doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
            {
                return Ok(false);
            }
            return self.transact(EditOrigin::Command("delete_blocks"), |tx| {
                let start = range.start;
                let leaves = tx.doc.walk_leaves();
                let removed_ids = tx.doc.children(parent)[range.clone()].to_vec();
                let first_removed = leaves.iter().position(|leaf| {
                    let path = tx.doc.path(*leaf);
                    removed_ids.iter().any(|id| *id == *leaf || path.contains(id))
                });
                let last_removed = leaves.iter().rposition(|leaf| {
                    let path = tx.doc.path(*leaf);
                    removed_ids.iter().any(|id| *id == *leaf || path.contains(id))
                });
                let next_leaf = last_removed.and_then(|ix| leaves.get(ix + 1).copied());
                let prev_leaf = first_removed.and_then(|ix| ix.checked_sub(1).and_then(|p| leaves.get(p).copied()));

                tx.remove(parent, range)?;
                if parent == tx.doc.root {
                    let children = tx.doc.children(parent).to_vec();
                    let pos = if let Some(next) = children.get(start) {
                        tx.doc.first_leaf_in(*next)
                    } else if let Some(prev) = start.checked_sub(1).and_then(|i| children.get(i)) {
                        tx.doc.last_leaf_in(*prev)
                    } else {
                        let paragraph = DetachedBlock::paragraph(InlineText::new());
                        let id = paragraph.id;
                        tx.insert(parent, start, vec![paragraph])?;
                        BlockPosition::new(id, 0)
                    };
                    return Ok(caret(pos));
                }
                tx.normalize()?;
                let pos = if let Some(leaf) = next_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                    BlockPosition::new(leaf, 0)
                } else if let Some(leaf) = prev_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                    let len = tx.doc.leaf_len(leaf).unwrap_or(0);
                    BlockPosition::new(leaf, len)
                } else {
                    tx.doc.first_leaf_in(tx.doc.root)
                };
                Ok(caret(pos))
            });
        }
        let Some(targets) = self.selected_block_targets() else {
            return Ok(false);
        };
        if targets.is_empty() {
            return Ok(false);
        }
        if targets
            .iter()
            .any(|id| self.doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
        {
            return Ok(false);
        }
        self.transact(EditOrigin::Command("delete_blocks"), |tx| {
            let leaves = tx.doc.walk_leaves();
            let leaf_is_removed = |doc: &EditorDocument, leaf: BlockId| {
                if let Some(unit) = actionable_block_for_leaf_in_doc(doc, leaf)
                    && targets.contains(&unit)
                {
                    return true;
                }
                let path = doc.path(leaf);
                targets.iter().any(|&id| {
                    !matches!(doc.kind(id), Some(BlockKindData::ListItem { .. }))
                        && (id == leaf || path.contains(&id))
                })
            };
            let first_removed = leaves.iter().position(|&leaf| leaf_is_removed(&tx.doc, leaf));
            let last_removed = leaves.iter().rposition(|&leaf| leaf_is_removed(&tx.doc, leaf));
            let next_leaf = last_removed.and_then(|ix| leaves.get(ix + 1).copied());
            let prev_leaf = first_removed.and_then(|ix| ix.checked_sub(1).and_then(|p| leaves.get(p).copied()));

            remove_block_targets_in_tx(tx, &targets)?;
            tx.normalize()?;
            let pos = if let Some(leaf) = next_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                BlockPosition::new(leaf, 0)
            } else if let Some(leaf) = prev_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                let len = tx.doc.leaf_len(leaf).unwrap_or(0);
                BlockPosition::new(leaf, len)
            } else {
                tx.doc.first_leaf_in(tx.doc.root)
            };
            Ok(caret(pos))
        })
    }

    /// At a text boundary, select the adjacent table or code block as an object.
    /// A second delete removes it; navigation keys remain available for entering it.
    pub(super) fn select_adjacent_object(
        &mut self,
        pos: BlockPosition,
        forward: bool,
    ) -> Result<bool, CommandError> {
        let Some(len) = self.doc.leaf_len(pos.block) else {
            return Ok(false);
        };
        if self.doc.kind(pos.block).is_some_and(BlockKindData::is_table_cell)
            || (forward && pos.offset < len)
            || (!forward && pos.offset > 0)
        {
            return Ok(false);
        }
        let leaves = self.doc.walk_leaves();
        let Some(ix) = leaves.iter().position(|id| *id == pos.block) else {
            return Ok(false);
        };
        let neighbour = if forward {
            leaves.get(ix + 1)
        } else {
            ix.checked_sub(1).and_then(|i| leaves.get(i))
        };
        let Some(&next) = neighbour else {
            return Ok(false);
        };
        let Some(block) = self.table_of(next).or_else(|| self.doc.plain(next).map(|_| next)) else {
            return Ok(false);
        };
        self.set_selection(BlockSelection::Blocks {
            anchor: block,
            head: block,
        })?;
        Ok(true)
    }

    /// The table containing a cell.
    pub(crate) fn table_of(&self, cell: BlockId) -> Option<BlockId> {
        super::table::table_of(&self.doc, cell)
    }


    pub(super) fn set_block_kind(&mut self, kind: BlockKind) -> Result<bool, CommandError> {
        let data = match kind {
            BlockKind::Paragraph => BlockKindData::Paragraph,
            BlockKind::Heading { level } if (1..=6).contains(&level) => {
                BlockKindData::Heading { level }
            }
            _ => return Err(CommandError::Unsupported("set_block_kind target")),
        };
        if let Some(pos) = self.caret()
            && matches!(
                self.doc.kind(pos.block),
                Some(BlockKindData::CodeBlock { .. })
            )
        {
            return self.code_block_to_text(pos, data);
        }
        let range = self.resolved()?;
        let blocks: Vec<BlockId> = self
            .text_ranges(range)
            .into_iter()
            .map(|(id, _, _)| id)
            .filter(|id| {
                matches!(
                    self.doc.kind(*id),
                    Some(BlockKindData::Paragraph | BlockKindData::Heading { .. })
                )
            })
            .collect();
        self.transact(EditOrigin::Command("set_block_kind"), |tx| {
            for id in blocks {
                tx.set_kind(id, data.clone())?;
            }
            Ok(None)
        })
    }

    /// Turn the caret's code block back into text blocks of `data`'s kind,
    /// one per code line, so no content is lost; the caret keeps its line
    /// and column. The text stays literal (no Markdown re-parse).
    pub(super) fn code_block_to_text(
        &mut self,
        pos: BlockPosition,
        data: BlockKindData,
    ) -> Result<bool, CommandError> {
        let code = self.doc.plain(pos.block).unwrap_or_default().to_string();
        self.transact(EditOrigin::Command("set_block_kind"), |tx| {
            let (parent, index) = tx
                .doc
                .index_in_parent(pos.block)
                .ok_or(PositionError::UnknownBlock(pos.block))?;
            tx.remove_block(pos.block)?;
            let mut start = 0;
            let mut after = None;
            let blocks: Vec<DetachedBlock> = code
                .split('\n')
                .map(|line| {
                    let block = DetachedBlock::leaf(
                        data.clone(),
                        BlockContent::Inline(InlineText::plain(line, TextMark::default())),
                    );
                    let end = start + line.len();
                    if after.is_none() && pos.offset <= end {
                        after = Some(BlockPosition::new(block.id, pos.offset - start));
                    }
                    start = end + 1;
                    block
                })
                .collect();
            tx.insert(parent, index, blocks)?;
            Ok(after.map(BlockSelection::caret))
        })
    }

    pub(super) fn caret_resolved(&self) -> Result<ResolvedPosition, CommandError> {
        let pos = self
            .caret()
            .ok_or(CommandError::Unsupported("block selection"))?;
        Ok(ResolvedPosition::resolve(&self.doc, pos)?)
    }

    pub(super) fn with_item(
        &mut self,
        name: &'static str,
        f: impl FnOnce(&mut TransactionBuilder<'_>, BlockId) -> Result<(), CommandError>,
    ) -> Result<bool, CommandError> {
        let resolved = self.caret_resolved()?;
        let Some(item) = resolved.nearest(&self.doc, is_list_item) else {
            return Ok(false);
        };
        self.transact(EditOrigin::Command(name), |tx| {
            f(tx, item)?;
            Ok(None)
        })
    }

    pub(super) fn toggle_task_item(&mut self) -> Result<bool, CommandError> {
        self.with_item("toggle_task", |tx, item| {
            if let Some(BlockKindData::ListItem { checked, spread }) = tx.doc.kind(item).cloned() {
                let checked = if checked.is_some() { None } else { Some(false) };
                tx.set_kind(item, BlockKindData::ListItem { checked, spread })?;
            }
            Ok(())
        })
    }

    pub(super) fn toggle_list(&mut self, ordered: bool) -> Result<bool, CommandError> {
        let resolved = self.caret_resolved()?;
        let leaf = resolved.pos.block;
        let item = resolved.nearest(&self.doc, is_list_item);
        self.transact(EditOrigin::Command("toggle_list"), |tx| {
            match item {
                Some(item) => {
                    let (list, index) = tx
                        .doc
                        .index_in_parent(item)
                        .ok_or(StepError::UnknownBlock(item))?;
                    let Some(BlockKindData::List {
                        ordered: was,
                        start,
                    }) = tx.doc.kind(list).cloned()
                    else {
                        return Ok(None);
                    };
                    if was != ordered {
                        tx.set_kind(list, BlockKindData::List { ordered, start })?;
                        return Ok(None);
                    }
                    // Lift the item out of its list, splitting the list.
                    let (outer, list_index) = tx
                        .doc
                        .index_in_parent(list)
                        .ok_or(StepError::UnknownBlock(list))?;
                    let count = tx.doc.children(list).len();
                    let after = tx.remove(list, index + 1..count)?;
                    if !after.is_empty() {
                        let rest = DetachedBlock::container(
                            BlockKindData::List {
                                ordered,
                                start: None,
                            },
                            after,
                        );
                        tx.insert(outer, list_index + 1, vec![rest])?;
                    }
                    let content_len = tx.doc.children(item).len();
                    let content = tx.remove(item, 0..content_len)?;
                    tx.insert(outer, list_index + 1, content)?;
                }
                None => {
                    let (parent, index) = tx
                        .doc
                        .index_in_parent(leaf)
                        .ok_or(StepError::UnknownBlock(leaf))?;
                    let block = tx.remove_block(leaf)?;
                    let list = DetachedBlock::container(
                        BlockKindData::List {
                            ordered,
                            start: None,
                        },
                        vec![DetachedBlock::container(
                            BlockKindData::ListItem {
                                checked: None,
                                spread: false,
                            },
                            vec![block],
                        )],
                    );
                    tx.insert(parent, index, vec![list])?;
                }
            }
            Ok(None)
        })
    }

    /// The `---` input rule at the very start of the document: the caret's
    /// paragraph becomes a `FrontMatter` block (plus a trailing paragraph if
    /// it was the only block), holding the caret at offset 0.
    pub(crate) fn paragraph_to_frontmatter(&mut self) -> Result<BlockId, CommandError> {
        let leaf = self.caret_resolved()?.pos.block;
        let mut created = None;
        self.transact(EditOrigin::Command("frontmatter"), |tx| {
            let (parent, index) = tx
                .doc
                .index_in_parent(leaf)
                .ok_or(StepError::UnknownBlock(leaf))?;
            let only_block = tx.doc.children(parent).len() == 1;
            let fm = DetachedBlock::leaf(
                BlockKindData::FrontMatter {
                    opening: "---\n".into(),
                    yaml_ending: "".into(),
                    closing: "---\n\n".into(),
                },
                BlockContent::Plain(String::new()),
            );
            let fm_id = fm.id;
            created = Some(fm_id);
            tx.remove_block(leaf)?;
            let mut inserted = vec![fm];
            if only_block {
                inserted.push(DetachedBlock::paragraph(InlineText::new()));
            }
            tx.insert(parent, index, inserted)?;
            Ok(caret(BlockPosition::new(fm_id, 0)))
        })?;
        Ok(created.expect("frontmatter block created"))
    }

    pub(crate) fn replace_plain_block(
        &mut self,
        block: BlockId,
        next: &str,
    ) -> Result<bool, CommandError> {
        let len = self
            .doc
            .leaf_len(block)
            .ok_or(PositionError::UnknownBlock(block))?;
        self.transact(EditOrigin::Command("frontmatter_edit"), |tx| {
            tx.replace_plain(block, 0..len, next)?;
            Ok(None)
        })
    }

    pub(crate) fn remove_block_cleanly(&mut self, block: BlockId) -> Result<bool, CommandError> {
        self.transact(EditOrigin::Command("remove_frontmatter"), |tx| {
            let _ = tx.remove_block(block)?;
            tx.normalize()?;
            let first = tx.doc.first_leaf_in(tx.doc.root);
            Ok(caret(first))
        })
    }

    /// The `---` input rule: the caret's (empty) paragraph becomes a
    /// horizontal rule followed by an empty paragraph holding the caret.
    pub(crate) fn paragraph_to_rule(&mut self) -> Result<bool, CommandError> {
        let leaf = self.caret_resolved()?.pos.block;
        self.transact(EditOrigin::Command("horizontal_rule"), |tx| {
            let (parent, index) = tx
                .doc
                .index_in_parent(leaf)
                .ok_or(StepError::UnknownBlock(leaf))?;
            let rule = DetachedBlock::leaf(
                BlockKindData::HorizontalRule,
                BlockContent::Atom(super::document::AtomData::None),
            );
            let para = DetachedBlock::paragraph(InlineText::new());
            let id = para.id;
            tx.remove_block(leaf)?;
            tx.insert(parent, index, vec![rule, para])?;
            Ok(caret(BlockPosition::new(id, 0)))
        })
    }

    /// Wrap the caret's leaf in a blockquote (the `> ` input rule).
    pub(crate) fn wrap_in_blockquote(&mut self) -> Result<bool, CommandError> {
        let leaf = self.caret_resolved()?.pos.block;
        self.transact(EditOrigin::Command("blockquote"), |tx| {
            let (parent, index) = tx
                .doc
                .index_in_parent(leaf)
                .ok_or(StepError::UnknownBlock(leaf))?;
            let block = tx.remove_block(leaf)?;
            let quote = DetachedBlock::container(BlockKindData::Blockquote, vec![block]);
            tx.insert(parent, index, vec![quote])?;
            Ok(None)
        })
    }

    /// Whether the caret is inside a blockquote.
    pub fn in_blockquote(&self) -> bool {
        self.caret_resolved()
            .ok()
            .and_then(|r| r.nearest(&self.doc, |k| matches!(k, BlockKindData::Blockquote | BlockKindData::Alert { .. })))
            .is_some()
    }

    /// Whether [`EditorCommand::Indent`] would nest the caret's list item
    /// (it needs a previous sibling item to nest under).
    pub fn can_indent(&self) -> bool {
        let Ok(resolved) = self.caret_resolved() else {
            return false;
        };
        resolved
            .nearest(&self.doc, is_list_item)
            .is_some_and(|item| self.can_indent_list_item(item))
    }

    pub(crate) fn can_indent_list_item(&self, item: BlockId) -> bool {
        self.doc.index_in_parent(item).is_some_and(|(_, index)| index > 0)
    }

    /// Whether [`EditorCommand::Outdent`] would lift the caret's list item
    /// one level (nested items step out a level; top-level items unwrap to prose).
    pub fn can_outdent(&self) -> bool {
        let Ok(resolved) = self.caret_resolved() else {
            return false;
        };
        resolved.nearest(&self.doc, is_list_item).is_some()
    }

    pub(super) fn toggle_blockquote(&mut self) -> Result<bool, CommandError> {
        let resolved = self.caret_resolved()?;
        let pos = resolved.pos;
        if let Some(quote) = resolved.nearest(&self.doc, |k| {
            matches!(k, BlockKindData::Blockquote | BlockKindData::Alert { .. } | BlockKindData::Fold { .. })
        }) {
            let (outer, index) = self
                .doc
                .index_in_parent(quote)
                .ok_or(PositionError::UnknownBlock(quote))?;
            let count = self.doc.children(quote).len();
            return self.transact(EditOrigin::Command("unquote"), |tx| {
                let blocks = tx.remove(quote, 0..count)?;
                tx.remove(outer, index..index + 1)?;
                tx.insert(outer, index, blocks)?;
                Ok(caret(pos))
            });
        }
        if !matches!(
            self.doc.kind(pos.block),
            Some(
                BlockKindData::Paragraph
                    | BlockKindData::Heading { .. }
                    | BlockKindData::CodeBlock { .. }
            )
        ) {
            return Err(CommandError::Unsupported("blockquote here"));
        }
        self.wrap_in_blockquote()?;
        let _ = self.set_selection(BlockSelection::caret(pos));
        Ok(true)
    }

    pub(super) fn indent(&mut self) -> Result<bool, CommandError> {
        let resolved = self.caret_resolved()?;
        let Some(item) = resolved.nearest(&self.doc, is_list_item) else {
            return Ok(false);
        };
        self.indent_list_item(item)
    }

    pub(crate) fn indent_list_item(&mut self, item: BlockId) -> Result<bool, CommandError> {
        let Some((list, index)) = self.doc.index_in_parent(item) else {
            return Ok(false);
        };
        if index == 0 {
            return Ok(false);
        }
        let prev = self.doc.children(list)[index - 1];
        let ordered = matches!(
            self.doc.kind(list),
            Some(BlockKindData::List { ordered: true, .. })
        );
        self.transact(EditOrigin::Command("indent"), |tx| {
            let nested = tx
                .doc
                .children(prev)
                .last()
                .copied()
                .filter(|id| matches!(tx.doc.kind(*id), Some(BlockKindData::List { .. })));
            let block = tx.remove_block(item)?;
            match nested {
                Some(nested) => {
                    let len = tx.doc.children(nested).len();
                    tx.insert(nested, len, vec![block])?;
                }
                None => {
                    let len = tx.doc.children(prev).len();
                    let list = DetachedBlock::container(
                        BlockKindData::List {
                            ordered,
                            start: None,
                        },
                        vec![block],
                    );
                    tx.insert(prev, len, vec![list])?;
                }
            }
            Ok(None)
        })
    }

    pub(super) fn outdent(&mut self) -> Result<bool, CommandError> {
        // Shift+Tab on a list item's trailing empty paragraph lifts it.
        if let Ok(range) = self.resolved()
            && range.is_collapsed()
            && self.lift_item_trailing(range.start, true)?
        {
            return Ok(true);
        }
        let resolved = self.caret_resolved()?;
        let Some(item) = resolved.nearest(&self.doc, is_list_item) else {
            return Ok(false);
        };
        self.outdent_list_item(item, caret(resolved.pos))
    }

    pub(crate) fn outdent_list_item(
        &mut self,
        item: BlockId,
        selection_after: Option<BlockSelection>,
    ) -> Result<bool, CommandError> {
        self.transact(EditOrigin::Command("outdent"), |tx| {
            lift_list_item_one_level_in_tx(tx, item)?;
            Ok(selection_after)
        })
    }

    /// Move the top-level `block` to the gap `to` between the document's
    /// top-level blocks (0 = before the first, `len` = after the last),
    /// counted before the move (drag to reorder, D22). Nested blocks are
    /// refused with `Unsupported`; a move onto its own position is a no-op.
    #[cfg(test)]
    pub(crate) fn move_block_to(
        &mut self,
        block: BlockId,
        to: usize,
    ) -> Result<bool, CommandError> {
        self.move_blocks_to(&[block], to)
    }

    /// Move a contiguous slice of top-level `blocks` (in document order) to the
    /// gap `to` between the document's top-level blocks (0..=len, counted before
    /// the move) in one undoable transaction.
    pub(crate) fn move_blocks_to(
        &mut self,
        blocks: &[BlockId],
        to: usize,
    ) -> Result<bool, CommandError> {
        let Some(&first) = blocks.first() else {
            return Ok(false);
        };
        let Some(&last) = blocks.last() else {
            return Ok(false);
        };
        let root = self.doc.root;
        let Some((parent, start)) = self.doc.index_in_parent(first) else {
            return Err(CommandError::Position(PositionError::UnknownBlock(first)));
        };
        if parent != root {
            return Err(CommandError::Unsupported("move a nested block"));
        }
        if matches!(self.doc.kind(first), Some(BlockKindData::FootnoteSection)) {
            return Ok(false);
        }
        let children = self.doc.children(root);
        let len = children.len();
        let end = start + blocks.len();
        if end > len || children[start..end] != *blocks {
            return Err(CommandError::Unsupported("move non-contiguous blocks"));
        }
        if to > len {
            return Err(CommandError::Unsupported("gap out of range"));
        }
        if let Some(section) = children
            .iter()
            .position(|id| self.doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
            && to > section
        {
            return Ok(false);
        }
        if (start..=end).contains(&to) {
            return Ok(false);
        }
        // Moving either side across the first slot would turn metadata into prose on reload.
        if (start == 0 || to == 0)
            && matches!(self.doc.kind(children[0]), Some(BlockKindData::FrontMatter { .. }))
        {
            return Ok(false);
        }
        let selection = BlockSelection::Blocks {
            anchor: first,
            head: last,
        };
        self.transact(EditOrigin::Command("move_block_to"), |tx| {
            if to < start {
                for (offset, &block) in blocks.iter().enumerate() {
                    tx.move_block(block, root, to + offset)?;
                }
            } else {
                for &block in blocks {
                    tx.move_block(block, root, to - 1)?;
                }
            }
            Ok(Some(selection))
        })
    }

    pub(super) fn move_blocks(&mut self, down: bool) -> Result<bool, CommandError> {
        if let Some((parent, range)) = self.selected_blocks()
            && !range.is_empty()
        {
            if self.doc.kind(parent) == Some(&BlockKindData::FootnoteSection)
                || self.doc.children(parent)[range.clone()]
                    .iter()
                    .any(|id| matches!(self.doc.kind(*id), Some(BlockKindData::Footnote { .. })))
            {
                return Ok(false);
            }
            let children = self.doc.children(parent);
            let len = children.len();
            if parent == self.doc.root
                && children[range.clone()]
                    .iter()
                    .any(|id| self.doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
            {
                return Ok(false);
            }
            if parent == self.doc.root
                && (range.start == 0 || (!down && range.start == 1))
                && matches!(self.doc.kind(children[0]), Some(BlockKindData::FrontMatter { .. }))
            {
                return Ok(false);
            }
            if down {
                if range.end >= len {
                    return Ok(false);
                }
            } else if range.start == 0 {
                return Ok(false);
            }
            let moving: Vec<BlockId> = children[range.clone()].to_vec();
            let selection = self.selection.clone();
            return self.transact(EditOrigin::Command("move_blocks"), |tx| {
                if down {
                    for &block in &moving {
                        tx.move_block(block, parent, range.end)?;
                    }
                } else {
                    for (offset, &block) in moving.iter().enumerate() {
                        tx.move_block(block, parent, range.start - 1 + offset)?;
                    }
                }
                Ok(Some(selection))
            });
        }
        let resolved = self.caret_resolved()?;
        if footnote_item_for_leaf(&self.doc, resolved.pos.block).is_some() {
            return Ok(false);
        }
        let target = resolved
            .nearest(&self.doc, is_list_item)
            .unwrap_or(resolved.pos.block);
        let Some((parent, index)) = self.doc.index_in_parent(target) else {
            return Ok(false);
        };
        let len = self.doc.children(parent).len();
        let new_index = if down {
            if index + 1 >= len {
                return Ok(false);
            }
            index + 1
        } else {
            if index == 0 {
                return Ok(false);
            }
            index - 1
        };
        if parent == self.doc.root
            && (index == 0 || new_index == 0)
            && matches!(self.doc.kind(self.doc.children(parent)[0]), Some(BlockKindData::FrontMatter { .. }))
        {
            return Ok(false);
        }
        let selection = self.selection.clone();
        self.transact(EditOrigin::Command("move_blocks"), |tx| {
            tx.move_block(target, parent, new_index)?;
            Ok(Some(selection))
        })
    }
}

/// else the top-level document block (excluding `FrontMatter`).
pub(crate) fn actionable_block_for_leaf_in_doc(
    doc: &EditorDocument,
    leaf: BlockId,
) -> Option<BlockId> {
    let mut current = leaf;
    let mut top = leaf;
    while let Some(parent) = doc.parent(current) {
        if matches!(
            doc.kind(current),
            Some(BlockKindData::ListItem { .. } | BlockKindData::Footnote { .. })
        ) {
            return Some(current);
        }
        if parent == doc.root || matches!(doc.kind(parent), Some(BlockKindData::Column { .. })) {
            top = current;
            break;
        }
        current = parent;
    }
    if matches!(
        doc.kind(top),
        Some(BlockKindData::FrontMatter { .. } | BlockKindData::Columns | BlockKindData::Column { .. })
    ) {
        return None;
    }
    Some(top)
}

/// Every actionable block (`ListItem` or non-list top-level block) in document order.
pub(crate) fn walk_actionable_targets(doc: &EditorDocument) -> Vec<BlockId> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for leaf in doc.walk_leaves() {
        if let Some(block) = actionable_block_for_leaf_in_doc(doc, leaf)
            && seen.insert(block)
        {
            out.push(block);
        }
    }
    out
}

pub(super) fn remove_block_targets_in_tx(
    tx: &mut TransactionBuilder<'_>,
    targets: &[BlockId],
) -> Result<(), CommandError> {
    let footnote_targets: Vec<BlockId> = targets
        .iter()
        .copied()
        .filter(|id| matches!(tx.doc.kind(*id), Some(BlockKindData::Footnote { .. })))
        .collect();
    remove_footnote_items_in_tx(tx, &footnote_targets)?;
    for &id in targets.iter().rev() {
        if tx.doc.get(id).is_none() {
            continue;
        }
        if matches!(tx.doc.kind(id), Some(BlockKindData::FootnoteSection)) {
            continue;
        }
        let Some((parent, ix)) = tx.doc.index_in_parent(id) else {
            continue;
        };
        if matches!(tx.doc.kind(id), Some(BlockKindData::Footnote { .. }))
            && tx.doc.kind(parent) == Some(&BlockKindData::FootnoteSection)
        {
            continue;
        }
        if matches!(tx.doc.kind(id), Some(BlockKindData::ListItem { .. })) {
            let nested_lists: Vec<BlockId> = tx
                .doc
                .children(id)
                .iter()
                .copied()
                .filter(|child| matches!(tx.doc.kind(*child), Some(BlockKindData::List { .. })))
                .collect();
            let mut insert_at = ix + 1;
            for nested_list in nested_lists {
                let nested_items = tx.doc.children(nested_list).to_vec();
                for item in nested_items {
                    tx.move_block(item, parent, insert_at)?;
                    insert_at += 1;
                }
            }
        }
        if let Some((parent, ix)) = tx.doc.index_in_parent(id) {
            tx.remove(parent, ix..ix + 1)?;
        }
    }
    Ok(())
}

impl BlockEditorModel {
    /// The unified [`BlockTurnTarget`] represented by `block` (a `ListItem` or top-level block).
    pub fn block_turn_target(&self, block: BlockId) -> Option<BlockTurnTarget> {
        block_turn_target_in_doc(&self.doc, block)
    }

    /// Convert the active block / list item / block selection into `to` in one undoable transaction.
    pub fn turn_into(&mut self, to: BlockTurnTarget) -> Result<bool, CommandError> {
        if let Some(selected) = self.selected_block_targets() {
            let targets: Vec<BlockId> = selected
                .into_iter()
                .filter(|id| {
                    !matches!(
                        self.doc.kind(*id),
                        Some(
                            BlockKindData::FrontMatter { .. }
                                | BlockKindData::FootnoteSection
                                | BlockKindData::Footnote { .. }
                        )
                    )
                })
                .collect();
            if targets.is_empty() {
                return Ok(false);
            }
            return self.transact(EditOrigin::Command("turn_into"), |tx| {
                let mut first_result = None;
                let mut last_result = None;
                for id in targets {
                    let expanded: Vec<BlockId> =
                        if matches!(tx.doc.kind(id), Some(BlockKindData::List { .. })) {
                            tx.doc.children(id).to_vec()
                        } else {
                            vec![id]
                        };
                    for item in expanded {
                        if tx.doc.get(item).is_none() {
                            continue;
                        }
                        if let Some(res) = turn_into_block_in_tx(tx, item, to)? {
                            if first_result.is_none() {
                                first_result = Some(res);
                            }
                            last_result = Some(res);
                        }
                    }
                }
                if let Some(first) = first_result {
                    let _ = last_result;
                    let pos = tx.doc.first_leaf_in(first);
                    Ok(caret(pos))
                } else {
                    Ok(None)
                }
            });
        }
        let resolved = self.caret_resolved()?;
        let target = resolve_actionable_target(&self.doc, &resolved);
        self.turn_block_into(target, to)
    }

    /// Convert a specific `block` (a `ListItem` or top-level block) into `to` in one undoable transaction.
    pub fn turn_block_into(
        &mut self,
        block: BlockId,
        to: BlockTurnTarget,
    ) -> Result<bool, CommandError> {
        if self.doc.get(block).is_none() {
            return Ok(false);
        }
        let prev_caret = self.caret();
        self.transact(EditOrigin::Command("turn_into"), |tx| {
            let Some(result_block) = turn_into_block_in_tx(tx, block, to)? else {
                return Ok(None);
            };
            // Preserve the caret if its leaf survived and still lives under result_block;
            // otherwise land at the start of the converted block's first leaf.
            if let Some(pos) = prev_caret
                && tx.doc.get(pos.block).is_some()
                && tx.doc.path(pos.block).contains(&result_block)
            {
                let clamped = pos.offset.min(tx.doc.leaf_len(pos.block).unwrap_or(0));
                return Ok(caret(BlockPosition::new(pos.block, clamped)));
            }
            let pos = tx.doc.first_leaf_in(result_block);
            Ok(caret(pos))
        })
    }

    /// Return the block-level color style of `block`.
    pub fn block_style(&self, block: BlockId) -> crate::style::BlockStyle {
        self.doc.block_style(block)
    }

    /// Return the actionable block target at the current caret (a `ListItem` or top-level block).
    pub fn active_block_target(&self) -> Option<BlockId> {
        let resolved = self.caret_resolved().ok()?;
        Some(resolve_actionable_target(&self.doc, &resolved))
    }

    /// Set the block-level style (`text_color` / `bg_color`) on `blocks` in one undoable transaction.
    pub fn set_blocks_style(
        &mut self,
        blocks: &[BlockId],
        style: crate::style::BlockStyle,
    ) -> Result<bool, CommandError> {
        let valid: Vec<BlockId> = blocks
            .iter()
            .copied()
            .filter(|&id| {
                self.doc.get(id).is_some()
                    && !matches!(
                        self.doc.kind(id),
                        Some(
                            BlockKindData::Root
                                | BlockKindData::FrontMatter { .. }
                                | BlockKindData::FootnoteSection
                                | BlockKindData::Footnote { .. }
                                | BlockKindData::Column { .. }
                                | BlockKindData::TableRow
                                | BlockKindData::TableCell
                                | BlockKindData::HtmlTableRow(_)
                                | BlockKindData::HtmlTableCell(_)
                        )
                    )
            })
            .collect();
        if valid.is_empty() {
            return Ok(false);
        }
        let selection = self.selection().clone();
        self.transact(EditOrigin::Command("block_color"), |tx| {
            let mut changed = false;
            for block in valid {
                if tx.doc.block_style(block) != style {
                    tx.set_style(block, style.clone())?;
                    changed = true;
                }
            }
            if changed {
                Ok(Some(selection))
            } else {
                Ok(None)
            }
        })
    }

    /// Duplicate a specific `block` (a `ListItem` or top-level block) immediately below it.
    pub fn duplicate_block(&mut self, block: BlockId) -> Result<bool, CommandError> {
        if self.doc.get(block).is_none()
            || matches!(self.doc.kind(block), Some(BlockKindData::FrontMatter { .. }))
            || footnote_section_for(&self.doc, block).is_some()
        {
            return Ok(false);
        }
        self.transact(EditOrigin::Command("duplicate_block"), |tx| {
            let (parent, index) = tx
                .doc
                .index_in_parent(block)
                .ok_or(StepError::UnknownBlock(block))?;
            let copy = clone_subtree_fresh(tx.doc, block)?;
            let copy_id = copy.id;
            tx.insert(parent, index + 1, vec![copy])?;
            Ok(caret(tx.doc.first_leaf_in(copy_id)))
        })
    }

    /// Delete a specific `block` (a `ListItem` or top-level block) cleanly,
    /// removing empty parent containers and placing the caret on a neighbour.
    pub fn delete_block_target(&mut self, block: BlockId) -> Result<bool, CommandError> {
        if self.doc.get(block).is_none()
            || matches!(
                self.doc.kind(block),
                Some(BlockKindData::FrontMatter { .. } | BlockKindData::FootnoteSection)
            )
        {
            return Ok(false);
        }
        self.transact(EditOrigin::Command("delete_block"), |tx| {
            if footnote_section_for(&tx.doc, block).is_some() {
                let leaves = tx.doc.walk_leaves();
                let first_removed = leaves
                    .iter()
                    .position(|leaf| tx.doc.path(*leaf).contains(&block));
                let last_removed = leaves
                    .iter()
                    .rposition(|leaf| tx.doc.path(*leaf).contains(&block));
                let next_leaf = last_removed.and_then(|ix| leaves.get(ix + 1).copied());
                let prev_leaf = first_removed.and_then(|ix| ix.checked_sub(1).and_then(|p| leaves.get(p).copied()));
                remove_footnote_items_in_tx(tx, &[block])?;
                tx.normalize()?;
                let pos = if let Some(leaf) = next_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                    BlockPosition::new(leaf, 0)
                } else if let Some(leaf) = prev_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                    BlockPosition::new(leaf, tx.doc.leaf_len(leaf).unwrap_or(0))
                } else {
                    tx.doc.first_body_caret()
                };
                return Ok(caret(pos));
            }
            let leaves = tx.doc.walk_leaves();
            let first_removed = leaves
                .iter()
                .position(|leaf| tx.doc.path(*leaf).contains(&block));
            let last_removed = leaves
                .iter()
                .rposition(|leaf| tx.doc.path(*leaf).contains(&block));
            let next_leaf = last_removed.and_then(|ix| leaves.get(ix + 1).copied());
            let prev_leaf = first_removed.and_then(|ix| ix.checked_sub(1).and_then(|p| leaves.get(p).copied()));

            tx.remove_block(block)?;
            tx.normalize()?;

            let pos = if let Some(leaf) = next_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                BlockPosition::new(leaf, 0)
            } else if let Some(leaf) = prev_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                let len = tx.doc.leaf_len(leaf).unwrap_or(0);
                BlockPosition::new(leaf, len)
            } else {
                tx.doc.first_leaf_in(tx.doc.root)
            };
            Ok(caret(pos))
        })
    }

    /// Move a single `ListItem` to a list gap (same or different list) or out to
    /// a top-level document gap in one undoable transaction.
    pub fn move_list_item_to(
        &mut self,
        item: BlockId,
        target: BlockDropTarget,
    ) -> Result<bool, CommandError> {
        if !self.doc.kind(item).is_some_and(is_reorderable_item) {
            return Ok(false);
        }
        let Some((orig_list, orig_index)) = self.doc.index_in_parent(item) else {
            return Ok(false);
        };
        let Some(orig_list_kind) = self.doc.kind(orig_list).cloned() else {
            return Ok(false);
        };
        let source_is_footnote = self.doc.kind(orig_list)
            == Some(&BlockKindData::FootnoteSection);
        let orig_ordered = matches!(orig_list_kind, BlockKindData::List { ordered: true, .. });

        match target {
            BlockDropTarget::ListGap {
                list: target_list,
                index: target_index,
            } => {
                if !matches!(
                    self.doc.kind(target_list),
                    Some(BlockKindData::List { .. } | BlockKindData::FootnoteSection)
                ) {
                    return Ok(false);
                }
                // Never drop an item into a sublist inside itself.
                if self.doc.path(target_list).contains(&item) {
                    return Ok(false);
                }
                let target_is_footnote = self.doc.kind(target_list)
                    == Some(&BlockKindData::FootnoteSection);
                if source_is_footnote != target_is_footnote {
                    return Ok(false);
                }
                if orig_list == target_list
                    && (target_index == orig_index || target_index == orig_index + 1)
                {
                    return Ok(false);
                }
                let target_ordered = matches!(
                    self.doc.kind(target_list),
                    Some(BlockKindData::List { ordered: true, .. })
                );
                let target_len = self.doc.children(target_list).len();
                let clamped = target_index.min(target_len);
                self.transact(EditOrigin::Command("move_list_item"), |tx| {
                    if target_ordered
                        && let Some(BlockKindData::ListItem {
                            checked: Some(_),
                            spread,
                        }) = tx.doc.kind(item).cloned()
                    {
                        tx.set_kind(
                            item,
                            BlockKindData::ListItem {
                                checked: None,
                                spread,
                            },
                        )?;
                    }
                    let adjusted = if orig_list == target_list && clamped > orig_index {
                        clamped - 1
                    } else {
                        clamped
                    };
                    let detached = tx.remove_block(item)?;
                    tx.insert(target_list, adjusted, vec![detached])?;
                    Ok(Some(BlockSelection::Blocks {
                        anchor: item,
                        head: item,
                    }))
                })
            }
            BlockDropTarget::TopGap(top_gap) => {
                if self.doc.kind(orig_list) == Some(&BlockKindData::FootnoteSection) {
                    return Ok(false);
                }
                let root = self.doc.root;
                let root_children = self.doc.children(root);
                if root_children
                    .iter()
                    .position(|id| self.doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
                    .is_some_and(|section| top_gap > section)
                {
                    return Ok(false);
                }
                let has_header = root_children
                    .first()
                    .and_then(|id| self.doc.kind(*id))
                    .is_some_and(|k| matches!(k, BlockKindData::FrontMatter { .. }));
                let clamped = top_gap.clamp(usize::from(has_header), root_children.len());
                let orig_is_sole_top_list = self.doc.parent(orig_list) == Some(root)
                    && self.doc.children(orig_list).len() == 1;
                if orig_is_sole_top_list
                    && let Some((_, root_ix)) = self.doc.index_in_parent(orig_list)
                    && (root_ix..=root_ix + 1).contains(&clamped)
                {
                    return Ok(false);
                }
                let anchor_after = root_children.get(clamped).copied().and_then(|id| {
                    if id == orig_list && orig_is_sole_top_list {
                        root_children.get(clamped + 1).copied()
                    } else {
                        Some(id)
                    }
                });
                self.transact(EditOrigin::Command("move_list_item"), |tx| {
                    let detached = tx.remove_block(item)?;
                    tx.normalize()?;
                    let wrapped = DetachedBlock::container(
                        BlockKindData::List {
                            ordered: orig_ordered,
                            start: None,
                        },
                        vec![detached],
                    );
                    let insert_at = anchor_after
                        .and_then(|id| tx.doc.index_in_parent(id).map(|(_, ix)| ix))
                        .unwrap_or_else(|| tx.doc.children(tx.doc.root).len());
                    tx.insert(tx.doc.root, insert_at, vec![wrapped])?;
                    Ok(Some(BlockSelection::Blocks {
                        anchor: item,
                        head: item,
                    }))
                })
            }
            BlockDropTarget::ColumnGap { .. }
            | BlockDropTarget::BesideBlock { .. }
            | BlockDropTarget::ColumnSplit { .. } => {
                self.move_list_item_to_column_target(item, orig_ordered, target)
            }
        }
    }
}

pub(crate) fn block_turn_target_in_doc(
    doc: &EditorDocument,
    block: BlockId,
) -> Option<BlockTurnTarget> {
    match doc.kind(block)? {
        BlockKindData::Paragraph => Some(BlockTurnTarget::Paragraph),
        BlockKindData::Heading { level } if (1..=6).contains(level) => {
            Some(BlockTurnTarget::Heading { level: *level })
        }
        BlockKindData::Blockquote | BlockKindData::Alert { .. } | BlockKindData::Fold { .. } => {
            Some(BlockTurnTarget::Blockquote)
        }
        BlockKindData::CodeBlock { .. } => Some(BlockTurnTarget::CodeBlock),
        BlockKindData::ListItem { checked, .. } => {
            if checked.is_some() {
                Some(BlockTurnTarget::TaskList)
            } else if let Some(parent) = doc.parent(block)
                && let Some(BlockKindData::List { ordered, .. }) = doc.kind(parent)
            {
                Some(if *ordered {
                    BlockTurnTarget::OrderedList
                } else {
                    BlockTurnTarget::BulletList
                })
            } else {
                Some(BlockTurnTarget::BulletList)
            }
        }
        BlockKindData::List { ordered, .. } => {
            if !*ordered
                && let Some(&first_item) = doc.children(block).first()
                && matches!(
                    doc.kind(first_item),
                    Some(BlockKindData::ListItem {
                        checked: Some(_),
                        ..
                    })
                )
            {
                Some(BlockTurnTarget::TaskList)
            } else if *ordered {
                Some(BlockTurnTarget::OrderedList)
            } else {
                Some(BlockTurnTarget::BulletList)
            }
        }
        _ => None,
    }
}

pub(super) fn resolve_actionable_target(doc: &EditorDocument, resolved: &ResolvedPosition) -> BlockId {
    if let Some(item) = resolved.nearest(doc, is_list_item) {
        return item;
    }
    if let Some(quote) = resolved.nearest(doc, |k| {
        matches!(
            k,
            BlockKindData::Blockquote | BlockKindData::Alert { .. } | BlockKindData::Fold { .. }
        )
    }) {
        return quote;
    }
    resolved.pos.block
}

/// Lift `item` up one level: nested items outdent into their outer list;
/// top-level (or quote-level) items unwrap into their parent container,
/// splitting the list around them and preserving all children/sublists.
pub(super) fn lift_list_item_one_level_in_tx(
    tx: &mut TransactionBuilder<'_>,
    item: BlockId,
) -> Result<BlockId, StepError> {
    let (list, index) = tx
        .doc
        .index_in_parent(item)
        .ok_or(StepError::UnknownBlock(item))?;
    let list_kind = tx
        .doc
        .kind(list)
        .cloned()
        .ok_or(StepError::UnknownBlock(list))?;
    let (outer, list_index) = tx
        .doc
        .index_in_parent(list)
        .ok_or(StepError::UnknownBlock(list))?;
    if tx.doc.kind(outer).is_some_and(is_list_item) {
        let (outer_list, outer_index) = tx
            .doc
            .index_in_parent(outer)
            .ok_or(StepError::UnknownBlock(outer))?;
        let count = tx.doc.children(list).len();
        let following = tx.remove(list, index + 1..count)?;
        let mut block = tx.remove_block(item)?;
        if !following.is_empty()
            && let DetachedContent::Children(children) = &mut block.content
        {
            children.push(DetachedBlock::container(list_kind, following));
        }
        tx.insert(outer_list, outer_index + 1, vec![block])?;
        return Ok(item);
    }

    let count = tx.doc.children(list).len();
    let after = tx.remove(list, index + 1..count)?;
    let content_len = tx.doc.children(item).len();
    let content = tx.remove(item, 0..content_len)?;
    let first_id = content.first().map(|b| b.id).unwrap_or(outer);
    tx.remove_block(item)?;
    let insert_at = if index == 0 {
        tx.remove(outer, list_index..list_index + 1)?;
        list_index
    } else {
        list_index + 1
    };
    let inserted_len = content.len();
    tx.insert(outer, insert_at, content)?;
    if !after.is_empty() {
        tx.insert(
            outer,
            insert_at + inserted_len,
            vec![DetachedBlock::container(list_kind, after)],
        )?;
    }
    Ok(first_id)
}

/// Repeatedly lift `item` until it is no longer inside any `ListItem`, returning
/// the first unwrapped child block (and all unwrapped sibling ids in order).
pub(super) fn unwrap_list_item_fully_in_tx(
    tx: &mut TransactionBuilder<'_>,
    item: BlockId,
) -> Result<Vec<BlockId>, StepError> {
    while let Some(parent) = tx.doc.parent(item)
        && let Some(grandparent) = tx.doc.parent(parent)
        && tx.doc.kind(grandparent).is_some_and(is_list_item)
    {
        lift_list_item_one_level_in_tx(tx, item)?;
    }
    let child_ids = tx.doc.children(item).to_vec();
    lift_list_item_one_level_in_tx(tx, item)?;
    Ok(child_ids)
}

pub(super) fn collect_plain_lines(doc: &EditorDocument, id: BlockId, out: &mut Vec<String>) {
    if let Some(inline) = doc.inline(id) {
        out.push(inline.text().to_string());
    } else if let Some(plain) = doc.plain(id) {
        out.push(plain.to_string());
    } else {
        for &child in doc.children(id) {
            collect_plain_lines(doc, child, out);
        }
    }
}

pub(super) fn clone_subtree_fresh(doc: &EditorDocument, id: BlockId) -> Result<DetachedBlock, StepError> {
    let entry = doc.get(id).ok_or(StepError::UnknownBlock(id))?;
    match &entry.content {
        BlockContent::Children(children) => {
            let mut cloned = Vec::with_capacity(children.len());
            for &child in children {
                cloned.push(clone_subtree_fresh(doc, child)?);
            }
            Ok(DetachedBlock::container(entry.kind.clone(), cloned))
        }
        other => Ok(DetachedBlock::leaf(entry.kind.clone(), other.clone())),
    }
}

pub(super) fn plain_to_text_blocks(code: &str, kind: BlockKindData) -> Vec<DetachedBlock> {
    code.split('\n')
        .map(|line| {
            DetachedBlock::leaf(
                kind.clone(),
                BlockContent::Inline(InlineText::plain(line, TextMark::default())),
            )
        })
        .collect()
}

pub(super) fn turn_into_block_in_tx(
    tx: &mut TransactionBuilder<'_>,
    target: BlockId,
    to: BlockTurnTarget,
) -> Result<Option<BlockId>, CommandError> {
    if block_turn_target_in_doc(tx.doc, target) == Some(to) {
        return Ok(None);
    }
    let Some(current_kind) = tx.doc.kind(target).cloned() else {
        return Ok(None);
    };
    let convertible = matches!(
        current_kind,
        BlockKindData::Paragraph
            | BlockKindData::Heading { .. }
            | BlockKindData::ListItem { .. }
            | BlockKindData::Blockquote
            | BlockKindData::Alert { .. }
            | BlockKindData::Fold { .. }
            | BlockKindData::CodeBlock { .. }
    );
    if !convertible {
        return Ok(None);
    }

    match to {
        BlockTurnTarget::BulletList | BlockTurnTarget::OrderedList | BlockTurnTarget::TaskList => {
            let want_ordered = matches!(to, BlockTurnTarget::OrderedList);
            let want_checked = matches!(to, BlockTurnTarget::TaskList).then_some(false);
            if let BlockKindData::ListItem { spread, .. } = current_kind {
                let (list, index) = tx
                    .doc
                    .index_in_parent(target)
                    .ok_or(StepError::UnknownBlock(target))?;
                let list_kind = tx
                    .doc
                    .kind(list)
                    .cloned()
                    .ok_or(StepError::UnknownBlock(list))?;
                let was_ordered = matches!(list_kind, BlockKindData::List { ordered: true, .. });
                if was_ordered == want_ordered {
                    tx.set_kind(
                        target,
                        BlockKindData::ListItem {
                            checked: want_checked,
                            spread,
                        },
                    )?;
                    return Ok(Some(target));
                }
                let (outer, list_index) = tx
                    .doc
                    .index_in_parent(list)
                    .ok_or(StepError::UnknownBlock(list))?;
                let count = tx.doc.children(list).len();
                let after = tx.remove(list, index + 1..count)?;
                tx.set_kind(
                    target,
                    BlockKindData::ListItem {
                        checked: want_checked,
                        spread,
                    },
                )?;
                let detached = tx.remove_block(target)?;
                let insert_at = if index == 0 {
                    tx.remove(outer, list_index..list_index + 1)?;
                    list_index
                } else {
                    list_index + 1
                };
                let new_list = DetachedBlock::container(
                    BlockKindData::List {
                        ordered: want_ordered,
                        start: None,
                    },
                    vec![detached],
                );
                tx.insert(outer, insert_at, vec![new_list])?;
                if !after.is_empty() {
                    tx.insert(
                        outer,
                        insert_at + 1,
                        vec![DetachedBlock::container(list_kind, after)],
                    )?;
                }
                return Ok(Some(target));
            }

            let (parent, index) = tx
                .doc
                .index_in_parent(target)
                .ok_or(StepError::UnknownBlock(target))?;
            let inner_blocks: Vec<DetachedBlock> = match current_kind {
                BlockKindData::CodeBlock { .. } => {
                    let code = tx.doc.plain(target).unwrap_or_default().to_string();
                    tx.remove_block(target)?;
                    plain_to_text_blocks(&code, BlockKindData::Paragraph)
                }
                BlockKindData::Blockquote | BlockKindData::Alert { .. } | BlockKindData::Fold { .. } => {
                    let count = tx.doc.children(target).len();
                    let children = tx.remove(target, 0..count)?;
                    tx.remove_block(target)?;
                    children
                }
                BlockKindData::Heading { .. } => {
                    tx.set_kind(target, BlockKindData::Paragraph)?;
                    vec![tx.remove_block(target)?]
                }
                _ => vec![tx.remove_block(target)?],
            };
            let item = DetachedBlock::container(
                BlockKindData::ListItem {
                    checked: want_checked,
                    spread: false,
                },
                inner_blocks,
            );
            let item_id = item.id;
            let list = DetachedBlock::container(
                BlockKindData::List {
                    ordered: want_ordered,
                    start: None,
                },
                vec![item],
            );
            tx.insert(parent, index, vec![list])?;
            Ok(Some(item_id))
        }
        BlockTurnTarget::Paragraph | BlockTurnTarget::Heading { .. } => {
            let leaf_kind = match to {
                BlockTurnTarget::Paragraph => BlockKindData::Paragraph,
                BlockTurnTarget::Heading { level } => BlockKindData::Heading {
                    level: level.clamp(1, 6),
                },
                _ => unreachable!(),
            };
            match current_kind {
                BlockKindData::ListItem { .. } => {
                    let unwrapped = unwrap_list_item_fully_in_tx(tx, target)?;
                    let Some(&first) = unwrapped.first() else {
                        return Ok(None);
                    };
                    if matches!(
                        tx.doc.kind(first),
                        Some(BlockKindData::Paragraph | BlockKindData::Heading { .. })
                    ) {
                        tx.set_kind(first, leaf_kind)?;
                        Ok(Some(first))
                    } else if matches!(tx.doc.kind(first), Some(BlockKindData::CodeBlock { .. })) {
                        let (parent, index) = tx
                            .doc
                            .index_in_parent(first)
                            .ok_or(StepError::UnknownBlock(first))?;
                        let code = tx.doc.plain(first).unwrap_or_default().to_string();
                        tx.remove_block(first)?;
                        let blocks = plain_to_text_blocks(&code, leaf_kind);
                        let first_id = blocks.first().map(|b| b.id);
                        tx.insert(parent, index, blocks)?;
                        Ok(first_id)
                    } else {
                        Ok(Some(first))
                    }
                }
                BlockKindData::Blockquote | BlockKindData::Alert { .. } | BlockKindData::Fold { .. } => {
                    let (outer, index) = tx
                        .doc
                        .index_in_parent(target)
                        .ok_or(StepError::UnknownBlock(target))?;
                    let count = tx.doc.children(target).len();
                    let children = tx.remove(target, 0..count)?;
                    let first_id = children.first().map(|b| b.id);
                    tx.remove_block(target)?;
                    tx.insert(outer, index, children)?;
                    if let Some(first) = first_id
                        && matches!(
                            tx.doc.kind(first),
                            Some(BlockKindData::Paragraph | BlockKindData::Heading { .. })
                        )
                    {
                        tx.set_kind(first, leaf_kind)?;
                    }
                    Ok(first_id)
                }
                BlockKindData::CodeBlock { .. } => {
                    let (parent, index) = tx
                        .doc
                        .index_in_parent(target)
                        .ok_or(StepError::UnknownBlock(target))?;
                    let code = tx.doc.plain(target).unwrap_or_default().to_string();
                    tx.remove_block(target)?;
                    let blocks = plain_to_text_blocks(&code, leaf_kind);
                    let first_id = blocks.first().map(|b| b.id);
                    tx.insert(parent, index, blocks)?;
                    Ok(first_id)
                }
                BlockKindData::Paragraph | BlockKindData::Heading { .. } => {
                    tx.set_kind(target, leaf_kind)?;
                    Ok(Some(target))
                }
                _ => Ok(None),
            }
        }
        BlockTurnTarget::Blockquote => match current_kind {
            BlockKindData::ListItem { .. } => {
                let unwrapped = unwrap_list_item_fully_in_tx(tx, target)?;
                let Some(&first) = unwrapped.first() else {
                    return Ok(None);
                };
                let (outer, index) = tx
                    .doc
                    .index_in_parent(first)
                    .ok_or(StepError::UnknownBlock(first))?;
                let mut detached = Vec::with_capacity(unwrapped.len());
                for id in unwrapped {
                    if tx.doc.get(id).is_some() {
                        detached.push(tx.remove_block(id)?);
                    }
                }
                let quote = DetachedBlock::container(BlockKindData::Blockquote, detached);
                let quote_id = quote.id;
                tx.insert(outer, index, vec![quote])?;
                Ok(Some(quote_id))
            }
            BlockKindData::Alert { .. } | BlockKindData::Fold { .. } => {
                tx.set_kind(target, BlockKindData::Blockquote)?;
                Ok(Some(target))
            }
            BlockKindData::Paragraph | BlockKindData::Heading { .. } | BlockKindData::CodeBlock { .. } => {
                let (parent, index) = tx
                    .doc
                    .index_in_parent(target)
                    .ok_or(StepError::UnknownBlock(target))?;
                let detached = tx.remove_block(target)?;
                let quote = DetachedBlock::container(BlockKindData::Blockquote, vec![detached]);
                let quote_id = quote.id;
                tx.insert(parent, index, vec![quote])?;
                Ok(Some(quote_id))
            }
            _ => Ok(None),
        },
        BlockTurnTarget::CodeBlock => {
            let mut lines = Vec::new();
            collect_plain_lines(tx.doc, target, &mut lines);
            let code = lines.join("\n");
            let code_block = DetachedBlock::leaf(
                BlockKindData::CodeBlock {
                    lang: None,
                    meta: None,
                },
                BlockContent::Plain(code),
            );
            let code_id = code_block.id;
            if matches!(current_kind, BlockKindData::ListItem { .. }) {
                let unwrapped = unwrap_list_item_fully_in_tx(tx, target)?;
                let Some(&first) = unwrapped.first() else {
                    return Ok(None);
                };
                let (outer, index) = tx
                    .doc
                    .index_in_parent(first)
                    .ok_or(StepError::UnknownBlock(first))?;
                for id in unwrapped {
                    if tx.doc.get(id).is_some() {
                        tx.remove_block(id)?;
                    }
                }
                tx.insert(outer, index, vec![code_block])?;
                Ok(Some(code_id))
            } else {
                let (parent, index) = tx
                    .doc
                    .index_in_parent(target)
                    .ok_or(StepError::UnknownBlock(target))?;
                tx.remove_block(target)?;
                tx.insert(parent, index, vec![code_block])?;
                Ok(Some(code_id))
            }
        }
    }
}
