//! Keyboard action handlers, smart pair insertion, indent/outdent, clipboard copy/cut/paste, and input rules.

use super::*;

impl BlockEditorState {
    pub(super) fn toggle_mark(&mut self, kind: MarkKind, cx: &mut Context<Self>) {
        let _ = self.run(EditorCommand::ToggleMark(kind), cx);
    }

    /// The selection as clipboard text, and whether it is the editor's own
    /// inline Markdown (D17): then the copy is tagged with
    /// [`COPY_TAG`] so paste parses it back.
    pub(super) fn selected_text(&self) -> (String, CopyKind) {
        if let Some(table) = self.model.cells_markdown() {
            return (table, CopyKind::Blocks);
        }
        if let Some(ids) = self.model.selected_block_targets() {
            return (
                super::serialize::join_blocks(&self.model.doc, &ids),
                CopyKind::Blocks,
            );
        }
        let Ok(range) = self.model.doc.resolve_selection(self.model.selection()) else {
            return (String::new(), CopyKind::External);
        };
        // Several blocks: Markdown for the whole selection (D18).
        if range.start.block != range.end.block
            && let Some(markdown) = super::slice::selection_markdown(&self.model.doc, range)
        {
            return (markdown, CopyKind::Blocks);
        }
        let mut inline_only = true;
        let text = self
            .model
            .text_ranges(range)
            .into_iter()
            .filter_map(|(id, lo, hi)| {
                // Marks and inline atoms copy as Markdown (an image as
                // `![alt](url)`, never the U+FFFC placeholder, #3113). A
                // partial selection serializes as its own inline, so
                // delimiters are always balanced at the cut edges.
                if let Some(inline) = self.model.doc.inline(id) {
                    return Some(super::serialize::inline_markdown(&inline.slice(lo..hi)));
                }
                inline_only = false;
                let text = self.model.doc.leaf_text(id)?;
                text.get(lo..hi).map(str::to_string)
            })
            .collect::<Vec<_>>()
            .join("\n");
        (
            text,
            if inline_only {
                CopyKind::Inline
            } else {
                CopyKind::External
            },
        )
    }

    // ---- action handlers --------------------------------------------------

    pub(super) fn detect_armed_delete(&self, forward: bool) -> Option<crate::support::ArmedDelete> {
        let pos = self.model.caret()?;
        if !self.selection_ranges().is_empty() || self.model.doc.plain(pos.block).is_some() {
            return None;
        }
        // Caret directly on a block-level display formula / custom object:
        // arm the formula block itself before removing it.
        if matches!(self.model.doc.kind(pos.block), Some(BlockKindData::Custom)) {
            return Some(crate::support::ArmedDelete {
                caret: pos,
                forward,
                target: crate::support::ArmedTarget::AdjacentBlock { block: pos.block },
            });
        }
        let inline = self.model.doc.inline(pos.block)?;
        let text = inline.text();

        // 1. Empty balanced delimiter pair around the caret on Backspace.
        if !forward && let Some(range) = empty_pair_around(text, pos.offset) {
            return Some(crate::support::ArmedDelete {
                caret: pos,
                forward,
                target: crate::support::ArmedTarget::EmptyPair {
                    block: pos.block,
                    range,
                },
            });
        }

        // 2. Inline atom (inline formula / image) or outer edge of a link/citation.
        if !forward && pos.offset > 0 {
            if let Some((prev_ix, prev_ch)) = text[..pos.offset].char_indices().next_back() {
                if prev_ch == super::inline::ATOM_CHAR {
                    return Some(crate::support::ArmedDelete {
                        caret: pos,
                        forward,
                        target: crate::support::ArmedTarget::InlineSpan {
                            block: pos.block,
                            range: prev_ix..pos.offset,
                        },
                    });
                }
                if let Some(url) = link_url_at(inline, prev_ix) {
                    let inside_same = pos.offset < text.len()
                        && link_url_at(inline, pos.offset).as_ref() == Some(&url);
                    if !inside_same
                        && let Some(range) = link_extent(inline, prev_ix, &url)
                    {
                        return Some(crate::support::ArmedDelete {
                            caret: pos,
                            forward,
                            target: crate::support::ArmedTarget::InlineSpan {
                                block: pos.block,
                                range,
                            },
                        });
                    }
                }
            }
        } else if forward && pos.offset < text.len() {
            if let Some(next_ch) = text[pos.offset..].chars().next() {
                if next_ch == super::inline::ATOM_CHAR {
                    return Some(crate::support::ArmedDelete {
                        caret: pos,
                        forward,
                        target: crate::support::ArmedTarget::InlineSpan {
                            block: pos.block,
                            range: pos.offset..pos.offset + next_ch.len_utf8(),
                        },
                    });
                }
                if let Some(url) = link_url_at(inline, pos.offset) {
                    let inside_same = pos.offset > 0
                        && text[..pos.offset]
                            .char_indices()
                            .next_back()
                            .and_then(|(ix, _)| link_url_at(inline, ix))
                            .as_ref()
                            == Some(&url);
                    if !inside_same
                        && let Some(range) = link_extent(inline, pos.offset, &url)
                    {
                        return Some(crate::support::ArmedDelete {
                            caret: pos,
                            forward,
                            target: crate::support::ArmedTarget::InlineSpan {
                                block: pos.block,
                                range,
                            },
                        });
                    }
                }
            }
        }

        None
    }

    pub(super) fn try_armed_delete(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        if self.readonly {
            return false;
        }
        let detected = self.detect_armed_delete(forward);
        if self.armed_delete.is_some() && self.armed_delete == detected {
            let Some(armed) = self.armed_delete.take() else {
                return false;
            };
            let origin = if forward {
                EditOrigin::DeleteForward
            } else {
                EditOrigin::Backspace
            };
            match armed.target {
                crate::support::ArmedTarget::InlineSpan { block, range }
                | crate::support::ArmedTarget::EmptyPair { block, range } => {
                    let _ = self.model.set_selection(BlockSelection::Text {
                        anchor: BlockPosition::new(block, range.start),
                        head: BlockPosition::new(block, range.end),
                    });
                    self.edit(origin, |m| m.delete(forward), cx);
                }
                crate::support::ArmedTarget::AdjacentBlock { block } => {
                    if self.model.caret().is_some_and(|c| c.block == block) {
                        self.edit(origin, |m| m.delete(forward), cx);
                    } else {
                        self.delete_block_target(block, cx);
                    }
                }
            }
            return true;
        }
        if let Some(armed) = detected {
            self.armed_delete = Some(armed);
            self.pause_blink(cx);
            cx.notify();
            return true;
        }
        if self.armed_delete.take().is_some() {
            cx.notify();
        }
        false
    }

    pub(crate) fn on_backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_handle.is_focused(window) {
            return;
        }
        self.end_composition();
        if let Some(caret) = self.model.caret()
            && caret.offset == 0
            && self.remove_if_empty_frontmatter(caret.block, cx)
        {
            return;
        }
        if self.reveal_delete_neighbour(false) { cx.notify(); return; }
        if self.try_armed_delete(false, cx) { return; }
        self.edit(EditOrigin::Backspace, |m| m.delete(false), cx);
    }
    pub(crate) fn on_delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_handle.is_focused(window) {
            return;
        }
        self.end_composition();
        if self.reveal_delete_neighbour(true) { cx.notify(); return; }
        if self.try_armed_delete(true, cx) { return; }
        self.edit(EditOrigin::DeleteForward, |m| m.delete(true), cx);
    }
    pub(crate) fn on_enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_handle.is_focused(window) || self.readonly || self.is_composing() {
            return;
        }
        if let Some(block) = self.model.selected_blocks().and_then(|(parent, range)| {
            let ids = &self.model.doc.children(parent)[range];
            (ids.len() == 1).then_some(ids[0])
        }) && self.code_preview_matches(block)
        {
            if self.code_preview_hides_source(block) {
                let origin = EditOrigin::Command("insert_paragraph_after");
                self.edit(
                    origin,
                    |m| {
                        m.transact(origin, |tx| {
                            let parent = tx.doc.parent(block).unwrap_or(tx.doc.root);
                            let idx = tx
                                .doc
                                .children(parent)
                                .iter()
                                .position(|&id| id == block)
                                .map_or_else(|| tx.doc.children(parent).len(), |i| i + 1);
                            let para = crate::step::DetachedBlock::paragraph(InlineText::default());
                            let para_id = para.id;
                            tx.insert(parent, idx, vec![para])?;
                            Ok(Some(BlockSelection::caret(BlockPosition::new(para_id, 0))))
                        })?;
                        Ok(())
                    },
                    cx,
                );
            } else {
                self.enter_code_preview_source(block, cx);
            }
            return;
        }
        if let Some(h) = self.slash_key_handler.clone()
            && h(self, "enter", window, cx)
        {
            return;
        }
        if self.submit_policy == SubmitPolicy::Enter {
            cx.emit(BlockEditorEvent::SubmitRequested);
            return;
        }
        self.newline(cx);
    }
    pub(crate) fn on_structural_enter(
        &mut self,
        _: &StructuralEnter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus_handle.is_focused(window) || self.readonly || self.is_composing() {
            return;
        }
        self.newline(cx);
    }
    pub(super) fn newline(&mut self, cx: &mut Context<Self>) {
        self.end_composition();
        if !self.readonly
            && matches!(self.model.selection(), BlockSelection::Text { anchor, head } if anchor == head)
            && let Some(caret) = self.model.caret()
            && let Some((fold, 0)) = self.model.doc.index_in_parent(caret.block)
            && matches!(self.model.doc.kind(fold), Some(super::kind::BlockKindData::Fold { .. }))
            && !self.is_fold_open(fold)
            && self.model.doc.leaf_len(caret.block) == Some(caret.offset)
        {
            self.edit(EditOrigin::Command("exit_fold"), |model| model.insert_after_fold(fold), cx);
            return;
        }
        // "```lang" then Enter: a code block.
        if !self.readonly
            && self.rule_on(RuleKind::CodeFence)
            && let Some(caret) = self.model.caret()
            && self.model.doc.kind(caret.block) == Some(&super::kind::BlockKindData::Paragraph)
            && caret.offset == self.model.doc.leaf_len(caret.block).unwrap_or(0)
            && let Some(lang) = self
                .model
                .doc
                .inline(caret.block)
                .and_then(|i| code_fence(i.text()))
        {
            self.fence_to_code_block(caret.block, lang, cx);
            return;
        }
        // Enter in a table cell (D13).
        if !self.readonly && self.model.current_cell().is_some() {
            self.model.break_coalescing();
            self.edit(
                EditOrigin::Command("table_enter"),
                |m| m.table_enter().map(|_| ()),
                cx,
            );
            self.model.break_coalescing();
            return;
        }
        // "| a | b |" then Enter at the end of a paragraph: a table.
        if !self.readonly
            && self.rule_on(RuleKind::Table)
            && let Some(caret) = self.model.caret()
            && caret.offset == self.model.doc.leaf_len(caret.block).unwrap_or(0)
            && self
                .model
                .doc
                .inline(caret.block)
                .is_some_and(|i| super::table::table_row_cells(i.text()).is_some())
        {
            let block = caret.block;
            self.model.break_coalescing();
            self.edit(
                EditOrigin::InputRule("table"),
                |m| m.paragraph_to_table(block).map(|_| ()),
                cx,
            );
            self.model.break_coalescing();
            return;
        }
        // Typing "---" + Enter on a line inside a FrontMatter block closes it
        // and moves the caret into the body paragraph below.
        if !self.readonly
            && let Some(caret) = self.model.caret()
            && matches!(
                self.model.doc.kind(caret.block),
                Some(super::kind::BlockKindData::FrontMatter { .. })
            )
            && let Some(text) = self.model.doc.plain(caret.block)
            && caret.offset == text.len()
        {
            let line_start = text.rfind('\n').map_or(0, |idx| idx + 1);
            let last_line = text[line_start..].trim();
            if last_line == "---" || last_line == "..." {
                let block = caret.block;
                let trimmed = if line_start > 0 {
                    text[..line_start - 1].to_owned()
                } else {
                    String::new()
                };
                if trimmed.trim().is_empty() {
                    self.code_preview_source = None;
                    self.edit(
                        EditOrigin::InputRule("frontmatter_close"),
                        |m| m.remove_block_cleanly(block).map(|_| ()),
                        cx,
                    );
                } else {
                    self.code_preview_source = None;
                    self.edit(
                        EditOrigin::InputRule("frontmatter_close"),
                        |m| {
                            m.replace_plain_block(block, &trimmed)?;
                            let _ = m.set_selection(BlockSelection::caret(BlockPosition::new(
                                block,
                                trimmed.len(),
                            )));
                            m.exit_block_edge(true).map(|_| ())
                        },
                        cx,
                    );
                }
                return;
            }
        }
        // "---" then Enter in an otherwise empty paragraph: Front Matter at the
        // very start of the document, horizontal rule everywhere else.
        if !self.readonly
            && self.rule_on(RuleKind::HorizontalRule)
            && let Some(caret) = self.model.caret()
            && self.model.doc.kind(caret.block) == Some(&super::kind::BlockKindData::Paragraph)
            && self.model.doc.inline(caret.block).map(|i| i.text()) == Some("---")
        {
            let block = caret.block;
            let at_doc_start = self
                .model
                .doc
                .children(self.model.doc.root)
                .first()
                == Some(&block);
            self.model.break_coalescing();
            self.model.history.begin_transaction();
            let _ = self.model.set_selection(BlockSelection::Text {
                anchor: BlockPosition::new(block, 0),
                head: BlockPosition::new(block, 3),
            });
            let _ = self.model.delete(false);
            let created_fm = if at_doc_start {
                self.model.paragraph_to_frontmatter().ok()
            } else {
                let _ = self.model.paragraph_to_rule();
                None
            };
            self.model.history.commit_transaction();
            self.model.break_coalescing();
            if let Some(fm_id) = created_fm {
                self.code_preview_source = Some(fm_id);
                self.after_edit(EditOrigin::InputRule("frontmatter"), cx);
            } else {
                self.after_edit(EditOrigin::InputRule("horizontal_rule"), cx);
            }
            return;
        }
        self.edit(EditOrigin::Command("split_block"), |m| m.split_block(), cx);
    }
    /// Shift+Enter (Ctrl+Enter in composer mode): a cell soft break;
    /// structural Enter elsewhere, without submission.
    pub(crate) fn on_soft_break(
        &mut self,
        _: &SoftBreak,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly || self.is_composing() {
            return;
        }
        if let Some(h) = self.slash_key_handler.clone()
            && h(self, "shift-enter", window, cx)
        {
            return;
        }
        self.end_composition();
        if self.model.current_cell().is_some() {
            self.model.break_coalescing();
            self.edit(
                EditOrigin::Command("cell_soft_break"),
                |m| m.cell_soft_break().map(|_| ()),
                cx,
            );
            self.model.break_coalescing();
        } else {
            self.newline(cx);
        }
    }

    /// Cmd/Ctrl+Enter: leave a table to the block after it.
    pub(crate) fn on_exit_block(&mut self, _: &ExitBlock, _: &mut Window, cx: &mut Context<Self>) {
        if self.readonly || self.is_composing() {
            return;
        }
        if matches!(
            self.submit_policy,
            SubmitPolicy::Enter | SubmitPolicy::ModifiedEnter
        ) {
            cx.emit(BlockEditorEvent::SubmitRequested);
            return;
        }
        self.end_composition();
        if self.readonly || self.model.current_cell().is_none() {
            cx.propagate();
            return;
        }
        self.model.break_coalescing();
        self.edit(
            EditOrigin::Command("table_exit"),
            |m| m.exit_table().map(|_| ()),
            cx,
        );
        self.model.break_coalescing();
    }
    pub(crate) fn on_exit_code_block_source(
        &mut self,
        _: &ExitCodeBlockSource,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.armed_delete.take().is_some() {
            cx.notify();
            return;
        }
        if self.code_preview_source.is_some() {
            self.exit_code_preview_source(cx);
        } else {
            cx.propagate();
        }
    }
    pub(crate) fn on_move_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(false, false, cx);
    }
    pub(crate) fn on_move_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(true, false, cx);
    }
    pub(crate) fn on_move_up(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(h) = self.slash_key_handler.clone()
            && h(self, "up", window, cx)
        {
            return;
        }
        self.vertical(false, false, cx);
    }
    pub(crate) fn on_move_down(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(h) = self.slash_key_handler.clone()
            && h(self, "down", window, cx)
        {
            return;
        }
        self.vertical(true, false, cx);
    }
    pub(crate) fn on_move_home(&mut self, _: &MoveHome, _: &mut Window, cx: &mut Context<Self>) {
        self.line_edge(false, false, cx);
    }
    pub(crate) fn on_move_end(&mut self, _: &MoveEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.line_edge(true, false, cx);
    }
    pub(crate) fn on_select_left(
        &mut self,
        _: &SelectLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.horizontal(false, true, cx);
    }
    pub(crate) fn on_select_right(
        &mut self,
        _: &SelectRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.horizontal(true, true, cx);
    }
    pub(crate) fn on_select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(false, true, cx);
    }
    pub(crate) fn on_select_down(
        &mut self,
        _: &SelectDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.vertical(true, true, cx);
    }
    pub(crate) fn on_select_home(
        &mut self,
        _: &SelectHome,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.line_edge(false, true, cx);
    }
    pub(crate) fn on_select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.line_edge(true, true, cx);
    }
    pub(crate) fn on_move_doc_start(
        &mut self,
        _: &MoveDocStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goal_x = None;
        self.move_to(self.model.doc.first_caret(), false, cx);
    }
    pub(crate) fn on_move_doc_end(
        &mut self,
        _: &MoveDocEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goal_x = None;
        self.move_to(self.model.doc.last_caret(), false, cx);
    }
    pub(crate) fn on_select_doc_start(
        &mut self,
        _: &SelectDocStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goal_x = None;
        self.move_to(self.model.doc.first_caret(), true, cx);
    }
    pub(crate) fn on_select_doc_end(
        &mut self,
        _: &SelectDocEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goal_x = None;
        self.move_to(self.model.doc.last_caret(), true, cx);
    }
    pub(crate) fn on_select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.end_composition();
        let _ = self.model.run(EditorCommand::SelectAll);
        self.selection_changed(cx);
        // The selection head is at the end of the document. Keep the current viewport.
        self.reveal.set(false);
    }
    pub(crate) fn on_expand_selection(
        &mut self,
        _: &ExpandSelection,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_composition();
        let current = self.model.selection().clone();
        let Some(next) = next_expanded_selection(&self.model.doc, &current) else {
            return;
        };
        if next == current {
            return;
        }
        self.selection_ladder.push(current);
        self.in_ladder = true;
        let _ = self.model.set_selection(next);
        self.selection_changed(cx);
        self.in_ladder = false;
    }
    pub(crate) fn on_shrink_selection(
        &mut self,
        _: &ShrinkSelection,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_composition();
        let Some(prev) = self.selection_ladder.pop() else {
            return;
        };
        self.in_ladder = true;
        if self.model.set_selection(prev).is_ok() {
            self.selection_changed(cx);
        }
        self.in_ladder = false;
    }
    pub(crate) fn on_undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.end_composition();
        self.undo(cx);
    }
    pub(crate) fn on_redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        self.end_composition();
        self.redo(cx);
    }
    pub(crate) fn on_normal_text(
        &mut self,
        _: &NormalText,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        self.end_composition();
        self.model.break_coalescing();
        let _ = self.run(EditorCommand::SetBlockKind(BlockKind::Paragraph), cx);
        self.model.break_coalescing();
    }
    pub(crate) fn on_close_table_menu(
        &mut self,
        _: &CloseTableMenu,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cancel_block_drag(cx) {
            return;
        }
        if self.cancel_image_resize(cx) {
            return;
        }
        if self.cancel_column_resize(cx) {
            return;
        }
        if self.cancel_table_interactions(cx) {
            return;
        }
        self.close_table_menu(cx);
    }
    pub(super) fn table_key(&mut self, edit: Option<crate::TableEdit>, cx: &mut Context<Self>) {
        if self.readonly || self.model.current_cell().is_none() {
            cx.propagate();
            return;
        }
        self.end_composition();
        self.close_table_menu(cx);
        if let Some(edit) = edit {
            self.model.break_coalescing();
            let _ = self.run(EditorCommand::EditTable(edit), cx);
            self.model.break_coalescing();
        }
    }
    pub(crate) fn on_table_insert_column_left(
        &mut self,
        _: &TableInsertColumnLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.table_key(Some(crate::TableEdit::AddColumnLeft), cx);
    }
    pub(crate) fn on_table_insert_column_right(
        &mut self,
        _: &TableInsertColumnRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.table_key(Some(crate::TableEdit::AddColumnRight), cx);
    }
    pub(crate) fn on_table_insert_row_above(
        &mut self,
        _: &TableInsertRowAbove,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.table_key(Some(crate::TableEdit::AddRowAbove), cx);
    }
    pub(crate) fn on_table_insert_row_below(
        &mut self,
        _: &TableInsertRowBelow,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.table_key(Some(crate::TableEdit::AddRowBelow), cx);
    }
    /// Cmd/Ctrl+Alt+Backspace: whole column(s) selected → delete them;
    /// otherwise delete the row(s) of the caret / cell selection, unless
    /// that includes the header row (then nothing happens).
    pub(crate) fn on_table_delete_line(
        &mut self,
        _: &TableDeleteLine,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let edit = self.table_delete_edit();
        self.table_key(edit, cx);
    }
    /// What Cmd/Ctrl+Alt+Backspace does here (`None`: nothing).
    pub fn table_delete_edit(&self) -> Option<crate::TableEdit> {
        if self.model.whole_columns_selected() {
            return Some(crate::TableEdit::RemoveColumn);
        }
        let (table, rows, _) = self.model.table_span()?;
        (*rows.start() > 0 || matches!(self.model.doc.kind(table), Some(BlockKindData::HtmlTable(_))))
            .then_some(crate::TableEdit::RemoveRow)
    }
    pub(crate) fn on_toggle_bold(
        &mut self,
        _: &ToggleBold,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_mark(MarkKind::Bold, cx);
    }
    pub(crate) fn on_toggle_italic(
        &mut self,
        _: &ToggleItalic,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_mark(MarkKind::Italic, cx);
    }
    pub(crate) fn on_toggle_underline(
        &mut self,
        _: &ToggleUnderline,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_mark(MarkKind::Underline, cx);
    }
    pub(crate) fn on_toggle_strikethrough(
        &mut self,
        _: &ToggleStrikethrough,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_mark(MarkKind::Strikethrough, cx);
    }
    pub(crate) fn on_toggle_highlight(
        &mut self,
        _: &ToggleHighlight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_mark(MarkKind::Highlight, cx);
    }
    pub(crate) fn on_toggle_code(
        &mut self,
        _: &ToggleCode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_mark(MarkKind::Code, cx);
    }
    pub(super) fn try_tab_exit_scope(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pos) = self.model.caret() else {
            return false;
        };
        if !self.selection_ranges().is_empty()
            || self.model.doc.plain(pos.block).is_some()
            || self.model.doc.kind(pos.block).is_some_and(BlockKindData::is_table_cell)
        {
            return false;
        }
        let Some(inline) = self.model.doc.inline(pos.block) else {
            return false;
        };
        // 1. Inside or at trailing edge of an inline format mark (code/bold/italic/link/etc.).
        if let Some((_, scope_end)) =
            active_inline_mark_scope(inline, pos.offset, self.model.stored_marks.as_ref())
        {
            if pos.offset < scope_end {
                let _ = self
                    .model
                    .set_selection(BlockSelection::caret(BlockPosition::new(pos.block, scope_end)));
                self.model.stored_marks = Some(gpui_kit::base::text::editor_host::TextMark::default());
                self.selection_changed(cx);
                return true;
            }
            if has_any_inline_mark(&self.model.active_marks()) {
                self.model.stored_marks = Some(gpui_kit::base::text::editor_host::TextMark::default());
                self.pause_blink(cx);
                cx.notify();
                return true;
            }
        }
        // 2. Inside a balanced bracket/quote/inline-code pair: jump past closing delimiter.
        let text = inline.text();
        if let Some(pair) = enclosing_pair(text, pos.offset) {
            let _ = self
                .model
                .set_selection(BlockSelection::caret(BlockPosition::new(pos.block, pair.outer_end)));
            self.model.stored_marks = Some(gpui_kit::base::text::editor_host::TextMark::default());
            self.selection_changed(cx);
            return true;
        }
        false
    }

    pub(super) fn try_shift_tab_enter_scope(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pos) = self.model.caret() else {
            return false;
        };
        if !self.selection_ranges().is_empty()
            || self.model.doc.plain(pos.block).is_some()
            || self.model.doc.kind(pos.block).is_some_and(BlockKindData::is_table_cell)
        {
            return false;
        }
        let Some(inline) = self.model.doc.inline(pos.block) else {
            return false;
        };
        let text = inline.text();
        if let Some(inner_end) = pair_ending_at(text, pos.offset) {
            let _ = self
                .model
                .set_selection(BlockSelection::caret(BlockPosition::new(pos.block, inner_end)));
            self.selection_changed(cx);
            return true;
        }
        if pos.offset > 0
            && self.model.stored_marks.is_some()
            && let Some((prev_ix, _)) = text[..pos.offset].char_indices().next_back()
            && inline_mark_at(inline, prev_ix).is_some()
        {
            self.model.stored_marks = None;
            self.pause_blink(cx);
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn try_smart_pair(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let mut chars = text.chars();
        let (Some(ch), None) = (chars.next(), chars.next()) else {
            return false;
        };

        // 1. Wrap a single-block non-empty text selection in a balanced pair.
        if let BlockSelection::Text { anchor, head } = self.model.selection().clone()
            && anchor.block == head.block
            && anchor.offset != head.offset
            && let Some(close) = if ch == '\'' && self.model.doc.plain(head.block).is_some() {
                Some("'")
            } else {
                wrap_pair_closer(ch)
            }
        {
            let block = head.block;
            let lo = anchor.offset.min(head.offset);
            let hi = anchor.offset.max(head.offset);
            let open = text;
            let is_plain = self.model.doc.plain(block).is_some();
            let math_wrap = !is_plain && ch == '$' && self.rule_on(RuleKind::Math);
            let code_wrap = !is_plain && ch == '`' && self.rule_on(RuleKind::InlineMarks);
            self.edit(
                EditOrigin::Typing,
                |model| {
                    model.transact(EditOrigin::Typing, |tx| {
                        if is_plain {
                            tx.replace_plain(block, hi..hi, close)?;
                            tx.replace_plain(block, lo..lo, open)?;
                        } else {
                            let mark_hi = tx
                                .doc
                                .inline(block)
                                .and_then(|in_| in_.mark_after(hi).cloned())
                                .unwrap_or_default();
                            let mark_lo = tx
                                .doc
                                .inline(block)
                                .and_then(|in_| in_.mark_after(lo).cloned())
                                .unwrap_or_default();
                            tx.replace_text(
                                block,
                                hi..hi,
                                super::inline::InlineText::plain(close, mark_hi),
                            )?;
                            tx.replace_text(
                                block,
                                lo..lo,
                                super::inline::InlineText::plain(open, mark_lo),
                            )?;
                        }
                        let next_sel = if math_wrap || code_wrap {
                            BlockSelection::caret(BlockPosition::new(
                                block,
                                hi + open.len() + close.len(),
                            ))
                        } else {
                            BlockSelection::Text {
                                anchor: BlockPosition::new(block, lo + open.len()),
                                head: BlockPosition::new(block, hi + open.len()),
                            }
                        };
                        Ok(Some(next_sel))
                    })?;
                    Ok(())
                },
                cx,
            );
            if math_wrap {
                self.edit(EditOrigin::InputRule("math"), |m| m.apply_math_rule(), cx);
            } else if code_wrap {
                self.apply_mark_rule(cx);
            }
            return true;
        }

        // Remaining rules apply only at a collapsed caret.
        let Some(pos) = self.model.caret().filter(|_| self.selection_ranges().is_empty()) else {
            return false;
        };
        let is_plain = self.model.doc.plain(pos.block).is_some();
        let Some(leaf_text) = self.model.doc.leaf_text(pos.block) else {
            return false;
        };
        let before = &leaf_text[..pos.offset];
        let after = &leaf_text[pos.offset..];
        let prev_ch = before.chars().next_back();
        let next_ch = after.chars().next();

        // 2. Escape auto-closed `[|]` -> `[[|` (wiki-links) and `` `|` `` -> `` ``| `` (code fences).
        if !is_plain
            && ((ch == '[' && prev_ch == Some('[') && next_ch == Some(']'))
                || (ch == '`' && prev_ch == Some('`') && next_ch == Some('`')))
        {
            let close_len = next_ch.map_or(0, char::len_utf8);
            self.edit(
                EditOrigin::Typing,
                |model| {
                    model.transact(EditOrigin::Typing, |tx| {
                        let mark = tx
                            .doc
                            .inline(pos.block)
                            .and_then(|in_| in_.mark_after(pos.offset).cloned())
                            .unwrap_or_default();
                        tx.replace_text(
                            pos.block,
                            pos.offset..pos.offset + close_len,
                            super::inline::InlineText::plain(text, mark),
                        )?;
                        Ok(Some(BlockSelection::caret(BlockPosition::new(
                            pos.block,
                            pos.offset + text.len(),
                        ))))
                    })?;
                    Ok(())
                },
                cx,
            );
            return true;
        }

        // 3. Overtype matching closer (including ASCII `)` over full-width `）`).
        if let Some(next) = next_ch
            && ((ch == next && matches!(ch, ')' | ']' | '}' | '"' | '”' | '」' | '）' | '`'))
                || (is_plain && ch == '\'' && next == ch)
                || (ch == ')' && next == '）'))
        {
            let _ = self.model.set_selection(BlockSelection::caret(BlockPosition::new(
                pos.block,
                pos.offset + next.len_utf8(),
            )));
            self.selection_changed(cx);
            if !is_plain && ch == '`' && self.rule_on(RuleKind::InlineMarks) {
                self.apply_mark_rule(cx);
            } else if !is_plain && ch == ')' && self.rule_on(RuleKind::Link) {
                self.apply_link_rule(cx);
            } else if !is_plain && ch == ']' && self.rule_on(RuleKind::Footnote) {
                self.edit(
                    EditOrigin::InputRule("footnote"),
                    |model| model.apply_typed_footnote().map(|_| ()),
                    cx,
                );
            }
            return true;
        }

        // 4. Auto-close opener when not followed by a word char.
        // (`$` is intentionally excluded here so `apply_math_rule` won't fire on the first char.)
        let close = match ch {
            '(' => Some(")"),
            '[' => Some("]"),
            '{' => Some("}"),
            '“' => Some("”"),
            '「' => Some("」"),
            '（' => Some("）"),
            '"' => (!prev_ch.is_some_and(char::is_alphanumeric)).then_some("\""),
            '\'' if is_plain => (!prev_ch.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '\'')).then_some("'"),
            '`' if !is_plain => (!prev_ch.is_some_and(|c| c.is_alphanumeric() || c == '`')).then_some("`"),
            _ => None,
        };
        if let Some(close) = close
            && !next_ch.is_some_and(char::is_alphanumeric)
        {
            let pair_str = format!("{text}{close}");
            let open_len = text.len();
            self.edit(
                EditOrigin::Typing,
                |model| {
                    model.transact(EditOrigin::Typing, |tx| {
                        if is_plain {
                            tx.replace_plain(pos.block, pos.offset..pos.offset, &pair_str)?;
                        } else {
                            let mark = model_or_inherited_mark(tx.doc, pos);
                            tx.replace_text(
                                pos.block,
                                pos.offset..pos.offset,
                                super::inline::InlineText::plain(&pair_str, mark),
                            )?;
                        }
                        Ok(Some(BlockSelection::caret(BlockPosition::new(
                            pos.block,
                            pos.offset + open_len,
                        ))))
                    })?;
                    Ok(())
                },
                cx,
            );
            return true;
        }

        false
    }

    pub(crate) fn on_indent(&mut self, _: &Indent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(h) = self.slash_key_handler.clone()
            && h(self, "tab", window, cx)
        {
            return;
        }
        if self.try_tab_exit_scope(cx) {
            return;
        }
        let _ = self.run(EditorCommand::Indent, cx);
    }
    pub(crate) fn on_outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        if self.model.can_outdent() {
            let _ = self.run(EditorCommand::Outdent, cx);
            return;
        }
        if self.try_shift_tab_enter_scope(cx) {
            return;
        }
        let _ = self.run(EditorCommand::Outdent, cx);
    }
    /// Copy the current selection to the clipboard with its editor metadata tag.
    pub fn copy(&mut self, cx: &mut Context<Self>) {
        let (text, kind) = self.selected_text();
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(match kind.tag() {
            Some(tag) => ClipboardItem::new_string_with_metadata(text, tag.to_string()),
            None => ClipboardItem::new_string(text),
        });
    }

    /// Cut the current selection to the clipboard and delete it.
    pub fn cut(&mut self, cx: &mut Context<Self>) {
        self.end_composition();
        self.copy(cx);
        self.edit(
            EditOrigin::Cut,
            |m| m.run(EditorCommand::DeleteSelection).map(|_| ()),
            cx,
        );
    }

    pub(crate) fn on_copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.copy(cx);
    }
    pub(crate) fn on_cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        self.cut(cx);
    }
    pub(crate) fn on_paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        if let Some(item) = cx.read_from_clipboard() {
            self.paste(item, false, cx);
        }
    }
    pub(crate) fn on_native_paste(
        &mut self,
        _: &gpui_kit::base::input::Paste,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.on_paste(&Paste, window, cx);
    }
    pub(crate) fn on_paste_plain(
        &mut self,
        _: &PastePlain,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        if let Some(item) = cx.read_from_clipboard() {
            self.paste(item, true, cx);
        }
    }

    /// Deliver semantic clipboard content. `plain` bypasses Markdown import.
    /// With Host policy this emits one request; there is no fallback insertion
    /// until the owner resolves it, so mixed image/text entries cannot double
    /// insert. This method itself never reads the system clipboard.
    pub fn paste(&mut self, item: ClipboardItem, plain: bool, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        self.end_composition();
        if self.clipboard_policy == ClipboardPolicy::Host {
            self.paste_sequence += 1;
            self.pending_paste = Some(self.paste_sequence);
            let request = PasteRequest {
                range: self.model.capture(self.model.selection.clone()),
                plain,
                copy: CopyKind::of(&item),
                sequence: self.paste_sequence,
            };
            cx.emit(BlockEditorEvent::PasteRequested { request, item });
        } else if let Some(text) = item.text() {
            self.paste_text(&text, plain, CopyKind::of(&item), cx);
        }
    }

    /// Resolve an intercepted paste with text not consumed by the host's other
    /// admissions (e.g. image attachments). `None` means wholly handled or
    /// rejected. Returns false when navigation/edits made the request stale.
    pub fn is_paste_current(&self, request: &PasteRequest) -> bool {
        !self.readonly
            && self.pending_paste == Some(request.sequence)
            && self.model.is_capture_current(&request.range)
    }
    pub fn apply_paste(
        &mut self,
        request: &PasteRequest,
        text: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_paste_current(request) {
            return false;
        }
        self.pending_paste = None;
        if let Some(text) = text {
            self.paste_text(text, request.plain, request.copy, cx);
        }
        true
    }
    pub(super) fn paste_text(&mut self, text: &str, plain: bool, copy: CopyKind, cx: &mut Context<Self>) {
        let convert_footnotes =
            !plain && self.rule_on(RuleKind::Footnote) && text.contains("[^") && text.contains(']');
        self.edit(
            EditOrigin::Paste,
            |model| {
                let before_snapshot = convert_footnotes.then(|| {
                    let start_block = model.caret().map(|pos| pos.block);
                    let leaves: std::collections::HashSet<BlockId> =
                        model.doc.walk_leaves().into_iter().collect();
                    (start_block, leaves)
                });
                let apply_pasted_footnotes =
                    |model: &mut BlockEditorModel| -> Result<(), super::command::CommandError> {
                        if let Some((start_block, before_leaves)) = &before_snapshot {
                            let end_block = model.caret().map(|pos| pos.block);
                            let touched: Vec<BlockId> = model
                                .doc
                                .walk_leaves()
                                .into_iter()
                                .filter(|id| {
                                    !before_leaves.contains(id)
                                        || *start_block == Some(*id)
                                        || end_block == Some(*id)
                                })
                                .collect();
                            model.apply_footnote_rules_in_blocks(&touched, EditOrigin::Paste)?;
                        }
                        Ok(())
                    };
                if !plain && copy == CopyKind::Blocks && model.paste_blocks_markdown(text)? {
                    apply_pasted_footnotes(model)?;
                    return Ok(());
                }
                if !plain && copy != CopyKind::External && model.paste_inline_markdown(text)? {
                    model.apply_math_rule()?;
                    apply_pasted_footnotes(model)?;
                    return Ok(());
                }
                if !plain && model.paste_blocks(text)? {
                    apply_pasted_footnotes(model)?;
                    return Ok(());
                }
                model.insert_text(text, EditOrigin::Paste)?;
                model.apply_math_rule()?;
                apply_pasted_footnotes(model)
            },
            cx,
        );
    }

    /// Markdown input rules (design §5.3): `# `..`###### `, `- `/`* `/`+ `
    /// and `1. ` at the start of a plain paragraph. The conversion is its own
    /// undo group after the typing, so one undo reverts it and keeps the
    /// typed text.
    pub(super) fn apply_input_rule(&mut self, cx: &mut Context<Self>) {
        use super::kind::BlockKindData;
        let Some(caret) = self.model.caret() else {
            return;
        };
        let doc = &self.model.doc;
        if doc.kind(caret.block) != Some(&BlockKindData::Paragraph) {
            return;
        }
        // "```lang " typed into an otherwise empty paragraph.
        if self.rule_on(RuleKind::CodeFence)
            && let Some(lang) = doc
                .inline(caret.block)
                .and_then(|i| code_fence(i.text().strip_suffix(' ')?))
                .filter(|_| caret.offset == doc.leaf_len(caret.block).unwrap_or(0))
        {
            self.fence_to_code_block(caret.block, lang, cx);
            return;
        }
        let in_list = doc
            .parent(caret.block)
            .and_then(|parent| doc.kind(parent))
            .is_some_and(|kind| matches!(kind, BlockKindData::ListItem { .. }));
        let Some(text) = doc.inline(caret.block).map(|i| i.text().to_string()) else {
            return;
        };
        let prefix = &text[..caret.offset.min(text.len())];
        let Some(marker) = prefix.strip_suffix(' ') else {
            return;
        };
        let task = match marker {
            "[ ]" => Some(false),
            "[x]" | "[X]" => Some(true),
            _ => None,
        };
        let (commands, rule) = if self.rule_on(RuleKind::Heading)
            && !marker.is_empty()
            && marker.len() <= 6
            && marker.bytes().all(|b| b == b'#')
        {
            let level = marker.len() as u8;
            (
                vec![EditorCommand::SetBlockKind(BlockKind::Heading { level })],
                "heading",
            )
        } else if self.rule_on(RuleKind::BulletList)
            && !in_list
            && matches!(marker, "-" | "*" | "+")
        {
            (
                vec![EditorCommand::ToggleList { ordered: false }],
                "bullet_list",
            )
        } else if self.rule_on(RuleKind::OrderedList)
            && !in_list
            && marker.len() >= 2
            && marker.ends_with('.')
            && marker[..marker.len() - 1]
                .bytes()
                .all(|b| b.is_ascii_digit())
        {
            (
                vec![EditorCommand::ToggleList { ordered: true }],
                "ordered_list",
            )
        } else if self.rule_on(RuleKind::TaskItem)
            && let Some(checked) = task
        {
            let mut commands = Vec::new();
            if !in_list {
                commands.push(EditorCommand::ToggleList { ordered: false });
            }
            commands.push(EditorCommand::SetTaskChecked(checked));
            (commands, "task_item")
        } else if self.rule_on(RuleKind::Blockquote) && marker == ">" {
            (Vec::new(), "blockquote")
        } else {
            return;
        };
        let block = caret.block;
        let len = prefix.len();
        self.model.break_coalescing();
        self.model.history.begin_transaction();
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(block, 0),
            head: BlockPosition::new(block, len),
        });
        let _ = self.model.delete(false);
        if commands.is_empty() {
            let _ = self.model.wrap_in_blockquote();
        }
        for command in commands {
            let _ = self.model.run(command);
        }
        self.model.history.commit_transaction();
        self.model.break_coalescing();
        self.after_edit(EditOrigin::InputRule(rule), cx);
    }

    /// Link input rule: `[text](url)` typed, on the closing `)`, becomes
    /// `text` with a link mark. One undo group: undo restores the source.
    pub(super) fn apply_link_rule(&mut self, cx: &mut Context<Self>) {
        let Some(caret) = self.model.caret() else {
            return;
        };
        let Some(inline) = self.model.doc.inline(caret.block) else {
            return;
        };
        let Some((start, text, url)) = link_rule(inline.text(), caret.offset) else {
            return;
        };
        let block = caret.block;
        let pos = |offset| BlockPosition::new(block, offset);
        let text_end = start + 1 + text.len();
        self.model.break_coalescing();
        self.model.history.begin_transaction();
        // Drop "](url)" then "[".
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos(text_end),
            head: pos(caret.offset),
        });
        let _ = self.model.delete(false);
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos(start),
            head: pos(start + 1),
        });
        let _ = self.model.delete(false);
        let end = start + text.len();
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos(start),
            head: pos(end),
        });
        let _ = self.model.run(EditorCommand::ApplyMark(
            super::marks::MarkChange::new().with_link(url, None),
        ));
        let _ = self.model.set_selection(BlockSelection::caret(pos(end)));
        let after = super::marks::MarkChange::new()
            .clear(super::marks::MarkKind::Link)
            .apply(&self.model.active_marks().0);
        self.model.history.commit_transaction();
        self.model.break_coalescing();
        self.model.stored_marks = Some(after);
        self.after_edit(EditOrigin::InputRule("link"), cx);
    }

    /// Inline-mark input rules: a closing `` ` ``, `*`, `**` or `~~` typed
    /// after an opening one in the same leaf turns the text between into
    /// code, italic, bold or strikethrough and drops the delimiters. One undo
    /// group of its own: undo restores the literal delimiters.
    pub(super) fn apply_mark_rule(&mut self, cx: &mut Context<Self>) {
        let Some(caret) = self.model.caret() else {
            return;
        };
        let Some(inline) = self.model.doc.inline(caret.block) else {
            return;
        };
        let Some((open, close, kind, typed_opening)) = mark_rule(inline, caret.offset) else {
            return;
        };
        let block = caret.block;
        let d = close.len();
        let pos = |offset| BlockPosition::new(block, offset);
        self.model.break_coalescing();
        self.model.history.begin_transaction();
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos(close.start),
            head: pos(close.end),
        });
        let _ = self.model.delete(false);
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos(open.start),
            head: pos(open.end),
        });
        let _ = self.model.delete(false);
        let end = close.start - d;
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos(open.start),
            head: pos(end),
        });
        let _ = self.model.run(EditorCommand::ApplyMark(
            super::marks::MarkChange::new().set(kind),
        ));
        // The caret stays where the user typed: after the span when the
        // closing delimiter came last, before it when the opening one did.
        let caret_at = if typed_opening { open.start } else { end };
        let _ = self
            .model
            .set_selection(BlockSelection::caret(pos(caret_at)));
        // Text typed next is outside the new span.
        let after = super::marks::MarkChange::new()
            .clear(kind)
            .apply(&self.model.active_marks().0);
        self.model.history.commit_transaction();
        self.model.break_coalescing();
        self.model.stored_marks = Some(after);
        self.after_edit(EditOrigin::InputRule("inline_mark"), cx);
    }

    /// Replace a typed code fence with an empty code block, caret inside,
    /// as its own undo group (one undo restores the typed fence).
    pub(super) fn fence_to_code_block(&mut self, block: BlockId, lang: String, cx: &mut Context<Self>) {
        let len = self.model.doc.leaf_len(block).unwrap_or(0);
        self.model.break_coalescing();
        self.model.history.begin_transaction();
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(block, 0),
            head: BlockPosition::new(block, len),
        });
        let _ = self.model.delete(false);
        let (lang, meta) = lang
            .split_once(char::is_whitespace)
            .map_or((lang.as_str(), None), |(lang, meta)| {
                (lang, Some(meta.trim_start().to_owned()))
            });
        let _ = self.model.set_code_block_info(Some(lang.to_owned()), meta);
        self.model.history.commit_transaction();
        self.model.break_coalescing();
        self.after_edit(EditOrigin::InputRule("code_block"), cx);
    }

}
