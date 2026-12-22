//! Source coordinates are UTF-8 byte offsets. Parser transforms never own file bytes.
use super::id::{BlockId, FastMap};
use super::{
    document::EditorDocument, kind::BlockKindData, serialize, step::Step, transaction::Transaction,
};
use ropey::Rope;
use std::{ops::Range, sync::Arc};

#[derive(Clone, Debug)]
pub(crate) struct SourceEdit {
    pub unit: BlockId,
    pub range: Range<usize>,
    pub value: String,
}

#[derive(Default)]
pub(crate) struct ProjectionOffsets(Vec<(Range<usize>, Range<usize>)>);

impl ProjectionOffsets {
    pub fn record(&mut self, projected: Range<usize>, raw: Range<usize>) {
        self.0.push((projected, raw));
    }

    pub fn original(&self, range: Range<usize>) -> Range<usize> {
        let offset = |at, end| {
            let i = self.0.partition_point(|(view, _)| view.start < at);
            if i == 0 {
                return at;
            }
            let (view, raw) = &self.0[i - 1];
            if at >= view.end {
                raw.end + (at - view.end)
            } else if end {
                raw.end
            } else {
                raw.start
            }
        };
        offset(range.start, false)..offset(range.end, true)
    }
}

#[derive(Default)]
pub(crate) struct ImportRanges {
    pub math: ProjectionOffsets,
    pub columns: ProjectionOffsets,
    pub details: ProjectionOffsets,
    pub body: usize,
    pub blocks: FastMap<BlockId, Range<usize>>,
}

impl ImportRanges {
    pub fn record(&mut self, id: BlockId, range: Range<usize>) {
        let raw = self
            .math
            .original(self.columns.original(self.details.original(range)));
        self.blocks
            .insert(id, self.body + raw.start..self.body + raw.end);
    }
}

/// Persistent prefix lengths. Typing changes one path, even when it shifts
/// every following block. History shares the rest with the live revision.
#[derive(Clone, Debug)]
struct Lengths {
    bytes: usize,
    children: Option<Arc<[Lengths; 2]>>,
}

impl Lengths {
    fn build(lengths: &[usize]) -> Self {
        let children = (lengths.len() > 1).then(|| {
            let (left, right) = lengths.split_at(lengths.len() / 2);
            Arc::new([Self::build(left), Self::build(right)])
        });
        Self {
            bytes: children.as_deref().map_or_else(
                || lengths.first().copied().unwrap_or(0),
                |[left, right]| left.bytes + right.bytes,
            ),
            children,
        }
    }

    fn prefix(&self, count: usize, index: usize) -> usize {
        if index == 0 {
            return 0;
        }
        if index == count {
            return self.bytes;
        }
        let [left, right] = self.children.as_deref().unwrap();
        let mid = count / 2;
        if index <= mid {
            left.prefix(mid, index)
        } else {
            left.bytes + right.prefix(count - mid, index - mid)
        }
    }

    fn resize(&mut self, count: usize, index: usize, delta: isize) {
        self.bytes = self.bytes.checked_add_signed(delta).unwrap();
        if let Some(children) = &mut self.children {
            let [left, right] = Arc::make_mut(children);
            let mid = count / 2;
            if index < mid {
                left.resize(mid, index, delta);
            } else {
                right.resize(count - mid, index - mid, delta);
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SourceDocument {
    text: Rope,
    pub nonspace_chars: usize,
    // The last literal insertion establishes an exact visual/source boundary.
    // Invalidated by every other edit, including any change of marks.
    continuation: Option<(BlockId, usize, usize)>,
    // Each entry owns the preceding gap separately from the editable syntax.
    index: Arc<FastMap<BlockId, (usize, usize)>>,
    lengths: Lengths,
}

impl SourceDocument {
    pub(super) fn unit(doc: &EditorDocument, mut id: BlockId) -> Option<BlockId> {
        while let Some(parent) = doc.parent(id) {
            if parent == doc.root
                || matches!(doc.kind(parent), Some(BlockKindData::FootnoteSection))
            {
                return Some(id);
            }
            id = parent;
        }
        None
    }

    pub fn commit(&mut self, doc: &EditorDocument, tx: &Transaction) {
        if tx.steps.is_empty() {
            return;
        }
        let previous = self.continuation.take();
        let literal = match tx.steps.as_slice() {
            [
                Step::ReplaceText {
                    block,
                    range,
                    insert,
                },
            ] if range.is_empty()
                && insert.pieces().all(|(_, marks, atom)| atom.is_none() && *marks == Default::default())
                && insert.text().chars().all(char::is_alphanumeric) =>
            {
                Some((*block, range.start, insert.text()))
            }
            _ => None,
        };
        if let Some((block, at, value)) = literal
            && let Some((last, caret, offset)) = previous
            && block == last
            && at == caret
        {
            let unit = Self::unit(doc, block).unwrap();
            self.replace(unit, offset..offset, value);
            self.continuation = Some((block, at + value.len(), offset + value.len()));
            return;
        }
        if !tx.source_edits.is_empty() {
            for edit in tx.source_edits.iter().rev() {
                self.replace(edit.unit, edit.range.clone(), &edit.value);
            }
            return;
        }
        let mut changed = Vec::new();
        let mut reorder = false;
        for step in &tx.steps {
            let id = match step {
                Step::ReplaceText { block, .. }
                | Step::ReplacePlain { block, .. }
                | Step::SetKind { block, .. } => *block,
                Step::InsertBlocks { parent, .. } | Step::RemoveBlocks { parent, .. } => {
                    if *parent == doc.root
                        || matches!(doc.kind(*parent), Some(BlockKindData::FootnoteSection))
                    {
                        reorder = true;
                        continue;
                    }
                    *parent
                }
            };
            if let Some(unit) = Self::unit(doc, id)
                && self.index.contains_key(&unit)
                && !changed.contains(&unit)
            {
                changed.push(unit);
            }
        }
        let mut split_tail = None;
        for id in changed {
            let range = self.range(id);
            let original = self.text.byte_slice(range.clone()).to_string();
            if let [
                Step::ReplaceText {
                    block,
                    range: cut,
                    insert,
                },
                Step::InsertBlocks { parent, blocks, .. },
            ] = tx.steps.as_slice()
                && *parent == doc.root
                && *block == id
                && insert.is_empty()
                && let [tail] = blocks.as_slice()
                && matches!(doc.kind(id), Some(BlockKindData::Paragraph))
                && let Some(right) = doc.inline(tail.id)
                && right.len() == cut.len()
                && let Some(offset) = super::source_edit::split_offset(doc, id, &original, right)
            {
                split_tail = Some((tail.id, original[offset..].to_owned()));
                self.replace(id, range.start + offset..range.end, "");
                continue;
            }
            let (edit, value) = super::source_edit::plan(doc, tx, id, &original);
            if let Some((block, at, inserted)) = literal
                && edit.is_empty()
                && value == inserted
            {
                self.continuation = Some((
                    block,
                    at + inserted.len(),
                    range.start + edit.start + value.len(),
                ));
            }
            self.replace(id, range.start + edit.start..range.start + edit.end, &value);
        }
        if reorder {
            self.reorder(doc, split_tail);
        }
    }

    fn reorder(&mut self, doc: &EditorDocument, split_tail: Option<(BlockId, String)>) {
        let mut units = Vec::new();
        let mut notes = Vec::new();
        for &id in doc.children(doc.root) {
            if matches!(doc.kind(id), Some(BlockKindData::FootnoteSection)) {
                for &note in doc.children(id) {
                    if self.index.contains_key(&note) {
                        notes.push(note);
                    } else {
                        units.push(note);
                    }
                }
            } else {
                units.push(id);
            }
        }
        // Definitions are displayed in reference order but retain their file positions.
        notes.sort_by_key(|id| self.index[id].0);
        for id in notes {
            let pos = units
                .iter()
                .position(|unit| {
                    self.index
                        .get(unit)
                        .is_some_and(|v| v.0 > self.index[&id].0)
                })
                .unwrap_or(units.len());
            units.insert(pos, id);
        }
        let mut text = Rope::new();
        let mut ranges = Vec::with_capacity(units.len());
        let mut previous = None;
        let mut by_index = vec![None; self.index.len()];
        for (&id, &(ix, _)) in self.index.iter() {
            by_index[ix] = Some(id);
        }
        let end = self.lengths.bytes;
        let first = self.text.line(0);
        let crlf = first.len_chars() >= 2 && first.slice(first.len_chars() - 2..) == "\r\n";
        let separator = if crlf { "\r\n\r\n" } else { "\n\n" };
        // Consecutive unchanged units are a single shared rope slice. Inserting
        // one paragraph in a long file needs at most two original runs.
        let mut run = 0..0;
        for (ix, id) in units.into_iter().enumerate() {
            let existing = self.index.get(&id).copied();
            if let Some((i, _)) = existing
                && i > 0
                && previous == by_index[i - 1]
            {
                let block = self.range(id);
                let start = text.len_bytes() + block.start - run.start;
                ranges.push((id, start..start + block.len()));
                run.end = block.end;
                previous = Some(id);
                continue;
            }
            if !run.is_empty() {
                text.append(self.text.byte_slice(run.clone()).into());
            }
            run = 0..0;
            if ix == 0 {
                if let Some(Some(first)) = by_index.first() {
                    text.append(self.text.byte_slice(..self.index[first].1).into());
                }
            } else if let Some(prev) = previous {
                let sep = match doc.kind(prev) {
                    Some(BlockKindData::FrontMatter { closing, .. }) => {
                        serialize::frontmatter_body_separator(closing)
                    }
                    _ => separator,
                };
                text.insert(text.len_chars(), sep);
            }
            let start = text.len_bytes();
            if existing.is_some() {
                run = self.range(id);
            } else if let Some((_, tail)) = split_tail.as_ref().filter(|(key, _)| *key == id) {
                text.insert(text.len_chars(), tail);
            } else {
                let fragment = serialize::block(doc, id);
                text.insert(text.len_chars(), &fragment);
            }
            ranges.push((id, start..text.len_bytes() + run.len()));
            previous = Some(id);
        }
        if !run.is_empty() {
            text.append(self.text.byte_slice(run).into());
        }
        text.append(self.text.byte_slice(end..).into());
        *self = Self::new(text, ranges);
    }

    pub fn new(text: Rope, ranges: Vec<(BlockId, Range<usize>)>) -> Self {
        let mut index = FastMap::default();
        let mut lengths = Vec::with_capacity(ranges.len());
        let mut end = 0;
        for (id, range) in ranges {
            index.insert(id, (lengths.len(), range.start - end));
            lengths.push(range.end - end);
            end = range.end;
        }
        let nonspace_chars = text
            .chunks()
            .map(|s| s.chars().filter(|ch| !ch.is_whitespace()).count())
            .sum();
        Self {
            text,
            nonspace_chars,
            continuation: None,
            index: Arc::new(index),
            lengths: Lengths::build(&lengths),
        }
    }

    pub fn text(&self) -> String {
        self.text.to_string()
    }

    pub(super) fn range(&self, id: BlockId) -> Range<usize> {
        let (ix, gap) = self.index[&id];
        self.lengths.prefix(self.index.len(), ix) + gap
            ..self.lengths.prefix(self.index.len(), ix + 1)
    }

    fn replace(&mut self, id: BlockId, range: Range<usize>, insert: &str) {
        let start = self.text.byte_to_char(range.start);
        let end = self.text.byte_to_char(range.end);
        if start != end {
            self.nonspace_chars -= self
                .text
                .slice(start..end)
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .count();
            self.text.remove(start..end);
        }
        self.nonspace_chars += insert.chars().filter(|ch| !ch.is_whitespace()).count();
        self.text.insert(start, insert);
        self.lengths.resize(
            self.index.len(),
            self.index[&id].0,
            insert.len() as isize - range.len() as isize,
        );
    }
}
