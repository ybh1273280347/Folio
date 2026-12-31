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

const SOURCE_CHUNK_TARGET: usize = 64;
const SOURCE_CHUNK_MAX: usize = 128;
const SOURCE_BUCKETS: usize = 64;

static NEXT_SOURCE_CHUNK_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_chunk_id() -> u64 {
    NEXT_SOURCE_CHUNK_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[inline]
fn bucket_of(id: BlockId) -> usize {
    let raw = id.as_u64();
    ((raw ^ (raw >> 16)).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 58) as usize & (SOURCE_BUCKETS - 1)
}

#[derive(Clone, Copy, Debug)]
struct UnitEntry {
    id: BlockId,
    gap: usize,
    len: usize,
}

impl UnitEntry {
    #[inline]
    fn total(self) -> usize {
        self.gap + self.len
    }
}

#[derive(Clone, Debug)]
struct UnitChunk {
    chunk_id: u64,
    bytes: usize,
    entries: Vec<UnitEntry>,
}

/// Persistent 64-bucket map `BlockId -> chunk_id`. Cloning is a single `Arc::clone`
/// (~10 ns, zero heap allocations); mutating 1 entry CoWs only the outer array
/// pointer and ~1/64th of the map (~110 entries on a 7k-block doc).
#[derive(Clone, Debug)]
struct BucketMap {
    buckets: Arc<[Arc<FastMap<BlockId, u64>>; SOURCE_BUCKETS]>,
}

impl BucketMap {
    fn empty_shared() -> Self {
        static EMPTY: std::sync::OnceLock<Arc<[Arc<FastMap<BlockId, u64>>; SOURCE_BUCKETS]>> =
            std::sync::OnceLock::new();
        let buckets = EMPTY.get_or_init(|| {
            let vec: Vec<Arc<FastMap<BlockId, u64>>> = (0..SOURCE_BUCKETS)
                .map(|_| Arc::new(FastMap::default()))
                .collect();
            let boxed: Box<[Arc<FastMap<BlockId, u64>>; SOURCE_BUCKETS]> =
                vec.try_into().expect("64 buckets");
            Arc::from(boxed)
        });
        Self {
            buckets: buckets.clone(),
        }
    }

    fn new() -> Self {
        Self::empty_shared()
    }

    #[inline]
    fn get(&self, id: BlockId) -> Option<u64> {
        self.buckets[bucket_of(id)].get(&id).copied()
    }

    #[inline]
    fn contains(&self, id: BlockId) -> bool {
        self.buckets[bucket_of(id)].contains_key(&id)
    }

    #[inline]
    fn insert(&mut self, id: BlockId, chunk_id: u64) {
        let buckets = Arc::make_mut(&mut self.buckets);
        Arc::make_mut(&mut buckets[bucket_of(id)]).insert(id, chunk_id);
    }

    #[inline]
    fn remove(&mut self, id: BlockId) {
        let buckets = Arc::make_mut(&mut self.buckets);
        Arc::make_mut(&mut buckets[bucket_of(id)]).remove(&id);
    }
}

#[derive(Clone, Copy, Debug)]
struct Continuation {
    block: BlockId,
    caret: usize,
    offset: usize,
    /// Lowest byte offset in `text` guaranteed to belong to literal plain text
    /// inserted along this continuation run (enables O(log N) Backspace).
    floor: usize,
}

fn is_safe_cjk_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。' | '、' | '；' | '？' | '！' | '（' | '）' | '《' | '》' | '“' | '”' | '‘' | '’'
            | '【' | '】'
    )
}

fn is_syntax_sensitive_neighbor(ch: char) -> bool {
    matches!(
        ch,
        '_' | '*' | '~' | '`' | '[' | ']' | '(' | ')' | '$' | '\\' | '<' | '>' | '!' | '&' | '|'
    )
}

#[inline]
fn count_nonspace(s: &str) -> usize {
    s.chars().filter(|ch| !ch.is_whitespace()).count()
}

#[derive(Clone, Debug)]
pub(crate) struct SourceDocument {
    text: Rope,
    pub nonspace_chars: usize,
    // The last literal insertion establishes an exact visual/source boundary.
    // Invalidated by every other edit, including any change of marks.
    continuation: Option<Continuation>,
    // Chunked persistent table of top-level units (each entry owns its preceding gap).
    chunks: Arc<Vec<Arc<UnitChunk>>>,
    id_to_chunk: BucketMap,
    unit_count: usize,
    total_units_bytes: usize,
}

impl SourceDocument {
    /// Lightweight placeholder used when releasing a coalesced undo snapshot.
    pub(crate) fn empty() -> Self {
        static EMPTY_CHUNKS: std::sync::OnceLock<Arc<Vec<Arc<UnitChunk>>>> =
            std::sync::OnceLock::new();
        Self {
            text: Rope::new(),
            nonspace_chars: 0,
            continuation: None,
            chunks: EMPTY_CHUNKS.get_or_init(|| Arc::new(Vec::new())).clone(),
            id_to_chunk: BucketMap::empty_shared(),
            unit_count: 0,
            total_units_bytes: 0,
        }
    }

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

    /// Locate `id` -> `(chunk_idx, entry_idx, byte_prefix_before_gap, entry)`.
    fn locate(&self, id: BlockId) -> Option<(usize, usize, usize, UnitEntry)> {
        let cid = self.id_to_chunk.get(id)?;
        let mut prefix = 0usize;
        for (c_ix, chunk) in self.chunks.iter().enumerate() {
            if chunk.chunk_id == cid {
                for (e_ix, &entry) in chunk.entries.iter().enumerate() {
                    if entry.id == id {
                        return Some((c_ix, e_ix, prefix, entry));
                    }
                    prefix += entry.total();
                }
                return None;
            }
            prefix += chunk.bytes;
        }
        None
    }

    /// Locate the unit at global unit position `unit_pos`.
    fn locate_pos(&self, unit_pos: usize) -> Option<(usize, usize, usize, UnitEntry)> {
        let mut seen = 0usize;
        let mut prefix = 0usize;
        for (c_ix, chunk) in self.chunks.iter().enumerate() {
            if unit_pos < seen + chunk.entries.len() {
                let e_ix = unit_pos - seen;
                for &entry in &chunk.entries[..e_ix] {
                    prefix += entry.total();
                }
                return Some((c_ix, e_ix, prefix, chunk.entries[e_ix]));
            }
            seen += chunk.entries.len();
            prefix += chunk.bytes;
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
                && !insert.is_empty()
                && insert
                    .pieces()
                    .all(|(_, marks, atom)| atom.is_none() && *marks == Default::default())
                && insert
                    .text()
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || is_safe_cjk_punctuation(ch) || ch == ' ') =>
            {
                Some((*block, range.start, insert.text()))
            }
            _ => None,
        };
        if let Some((block, at, value)) = literal
            && let Some(prev) = previous
            && block == prev.block
            && at == prev.caret
            && self.can_continue_literal(at, prev.offset, value)
        {
            let unit = Self::unit(doc, block).unwrap();
            self.replace(unit, prev.offset..prev.offset, value);
            self.continuation = Some(Continuation {
                block,
                caret: at + value.len(),
                offset: prev.offset + value.len(),
                floor: prev.floor,
            });
            return;
        }
        // O(log N) Backspace continuation when deleting back inside the plain
        // literal run we just inserted.
        if let [
            Step::ReplaceText {
                block,
                range,
                insert,
            },
        ] = tx.steps.as_slice()
            && !range.is_empty()
            && insert.is_empty()
            && let Some(prev) = previous
            && *block == prev.block
            && range.end == prev.caret
            && range.len() <= prev.offset.saturating_sub(prev.floor)
            && let [
                Step::ReplaceText {
                    block: inv_block,
                    insert: deleted,
                    ..
                },
            ] = tx.inverse.as_slice()
            && inv_block == block
            && deleted.len() == range.len()
            && deleted
                .pieces()
                .all(|(_, marks, atom)| atom.is_none() && *marks == Default::default())
            && self
                .text
                .byte_slice(prev.offset - deleted.len()..prev.offset)
                == deleted.text()
        {
            let unit = Self::unit(doc, *block).unwrap();
            let next_offset = prev.offset - deleted.len();
            self.replace(unit, next_offset..prev.offset, "");
            self.continuation = Some(Continuation {
                block: *block,
                caret: range.start,
                offset: next_offset,
                floor: prev.floor,
            });
            return;
        }
        if !tx.source_edits.is_empty() {
            for edit in tx.source_edits.iter().rev() {
                self.replace(edit.unit, edit.range.clone(), &edit.value);
            }
            return;
        }
        let mut changed: Vec<BlockId> = Vec::new();
        let mut changed_index: FastMap<BlockId, usize> = FastMap::default();
        let mut unit_steps: Vec<Vec<&Step>> = Vec::new();
        let mut reorder = false;
        for step in &tx.steps {
            let id = match step {
                Step::ReplaceText { block, .. }
                | Step::ReplacePlain { block, .. }
                | Step::SetKind { block, .. }
                | Step::SetStyle { block, .. } => *block,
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
                && self.id_to_chunk.contains(unit)
            {
                let slot = *changed_index.entry(unit).or_insert_with(|| {
                    let ix = changed.len();
                    changed.push(unit);
                    unit_steps.push(Vec::new());
                    ix
                });
                unit_steps[slot].push(step);
            }
        }
        let mut unit_inverse: Vec<Vec<&Step>> = Vec::new();
        if changed.len() > 1 {
            unit_inverse.resize_with(changed.len(), Vec::new);
            for step in &tx.inverse {
                let id = match step {
                    Step::ReplaceText { block, .. }
                    | Step::ReplacePlain { block, .. }
                    | Step::SetKind { block, .. }
                    | Step::SetStyle { block, .. } => *block,
                    Step::InsertBlocks { parent, .. } | Step::RemoveBlocks { parent, .. } => *parent,
                };
                if let Some(unit) = Self::unit(doc, id)
                    && let Some(&slot) = changed_index.get(&unit)
                {
                    unit_inverse[slot].push(step);
                }
            }
        }
        let mut fragments = super::source_structure::plan(self, doc, tx);
        let multi_unit = changed.len() > 1;
        for (slot, id) in changed.into_iter().enumerate() {
            let range = self.range(id);
            if let Some(value) = fragments.remove(&id) {
                self.replace(id, range, &value);
                continue;
            }
            let original = self.text.byte_slice(range.clone()).to_string();
            let (edit, value) = if multi_unit {
                super::source_edit::plan_unit(
                    doc,
                    &unit_steps[slot],
                    &unit_inverse[slot],
                    id,
                    &original,
                )
            } else {
                super::source_edit::plan(doc, tx, id, &original)
            };
            if let Some((block, at, inserted)) = literal
                && edit.is_empty()
                && value == inserted
            {
                let start_offset = range.start + edit.start;
                self.continuation = Some(Continuation {
                    block,
                    caret: at + inserted.len(),
                    offset: start_offset + value.len(),
                    floor: start_offset,
                });
            }
            self.replace(id, range.start + edit.start..range.start + edit.end, &value);
        }
        if reorder {
            if !self.try_local_reorder(doc, tx, &fragments) {
                self.reorder_full(doc, fragments);
            }
        }
    }

    pub(super) fn fragment(&self, id: BlockId) -> Option<String> {
        self.id_to_chunk.get(id)?;
        Some(self.text.byte_slice(self.range(id)).to_string())
    }

    pub(super) fn line_ending(&self) -> &'static str {
        let first = self.text.line(0);
        if first.len_chars() >= 2 && first.slice(first.len_chars() - 2..) == "\r\n" {
            "\r\n"
        } else {
            "\n"
        }
    }

    /// O(log N) incremental reorder for the 99% structural cases (Enter split,
    /// Backspace paragraph merge, single-point root block insert/remove).
    /// Returns `false` to fall back to `reorder_full` for footnotes, moves, or
    /// complex multi-point edits.
    fn try_local_reorder(
        &mut self,
        doc: &EditorDocument,
        tx: &Transaction,
        fragments: &FastMap<BlockId, String>,
    ) -> bool {
        if doc.footnote_section.is_some() {
            return false;
        }
        let mut root_insert: Option<(usize, usize)> = None;
        let mut root_remove: Option<Range<usize>> = None;
        for step in &tx.steps {
            match step {
                Step::InsertBlocks {
                    parent,
                    index,
                    blocks,
                } if *parent == doc.root => {
                    if root_insert.is_some() || root_remove.is_some() || blocks.is_empty() {
                        return false;
                    }
                    root_insert = Some((*index, blocks.len()));
                }
                Step::RemoveBlocks { parent, range } if *parent == doc.root => {
                    if root_insert.is_some() || root_remove.is_some() || range.is_empty() {
                        return false;
                    }
                    root_remove = Some(range.clone());
                }
                Step::InsertBlocks { parent, .. } | Step::RemoveBlocks { parent, .. }
                    if matches!(doc.kind(*parent), Some(BlockKindData::FootnoteSection)) =>
                {
                    return false;
                }
                _ => {}
            }
        }
        let root_children = doc.children(doc.root);
        let separator = if self.line_ending() == "\r\n" {
            "\r\n\r\n"
        } else {
            "\n\n"
        };

        // Case 1: Single contiguous insert at `index > 0` (e.g. Enter split).
        if let Some((index, count)) = root_insert {
            if index == 0
                || self.unit_count + count != root_children.len()
                || index + count > root_children.len()
            {
                return false;
            }
            let prev_id = root_children[index - 1];
            let Some((c_ix, e_ix, prev_prefix, prev_entry)) = self.locate(prev_id) else {
                return false;
            };
            // Verify prev_id actually sits at global index `index - 1`.
            let prev_global: usize = self.chunks[..c_ix]
                .iter()
                .map(|c| c.entries.len())
                .sum::<usize>()
                + e_ix;
            if prev_global != index - 1 {
                return false;
            }
            let inserted_ids = &root_children[index..index + count];
            if inserted_ids.iter().any(|&id| self.id_to_chunk.contains(id)) {
                return false;
            }
            let mut buf = String::new();
            let mut new_entries = Vec::with_capacity(count);
            let mut prev = prev_id;
            for &id in inserted_ids {
                let sep = match doc.kind(prev) {
                    Some(BlockKindData::FrontMatter { closing, .. }) => {
                        serialize::frontmatter_body_separator(closing)
                    }
                    _ => separator,
                };
                buf.push_str(sep);
                let frag_start = buf.len();
                if let Some(frag) = fragments.get(&id) {
                    buf.push_str(frag);
                } else {
                    buf.push_str(&serialize::block(doc, id));
                }
                new_entries.push(UnitEntry {
                    id,
                    gap: sep.len(),
                    len: buf.len() - frag_start,
                });
                prev = id;
            }
            let insert_byte = prev_prefix + prev_entry.total();
            let insert_char = self.text.byte_to_char(insert_byte);
            self.nonspace_chars += count_nonspace(&buf);
            self.text.insert(insert_char, &buf);
            let added_bytes = buf.len();
            self.total_units_bytes += added_bytes;
            self.unit_count += count;

            let chunks = Arc::make_mut(&mut self.chunks);
            let chunk = Arc::make_mut(&mut chunks[c_ix]);
            let cid = chunk.chunk_id;
            for &entry in &new_entries {
                self.id_to_chunk.insert(entry.id, cid);
            }
            chunk.entries.splice(e_ix + 1..e_ix + 1, new_entries);
            chunk.bytes += added_bytes;
            self.maybe_split_chunk(c_ix);
            return true;
        }

        // Case 2: Single contiguous remove at `range.start > 0` (e.g. Backspace merge).
        if let Some(range) = root_remove {
            if range.start == 0
                || self.unit_count != root_children.len() + range.len()
                || range.end > self.unit_count
            {
                return false;
            }
            let prev_id = root_children[range.start - 1];
            if matches!(doc.kind(prev_id), Some(BlockKindData::FrontMatter { .. })) {
                return false;
            }
            let Some((first_c, first_e, byte_start, first_entry)) = self.locate_pos(range.start)
            else {
                return false;
            };
            let Some((last_c, last_e, last_prefix, last_entry)) = self.locate_pos(range.end - 1)
            else {
                return false;
            };
            // Fast path: removal fits inside a single chunk (99%+ of Backspace merges).
            if first_c != last_c {
                return false;
            }
            let byte_end = last_prefix + last_entry.total();
            let _ = first_entry;
            let start_char = self.text.byte_to_char(byte_start);
            let end_char = self.text.byte_to_char(byte_end);
            if start_char != end_char {
                self.nonspace_chars -= self
                    .text
                    .slice(start_char..end_char)
                    .chars()
                    .filter(|ch| !ch.is_whitespace())
                    .count();
                self.text.remove(start_char..end_char);
            }
            let removed_bytes = byte_end - byte_start;
            self.total_units_bytes -= removed_bytes;
            self.unit_count -= range.len();

            let chunks = Arc::make_mut(&mut self.chunks);
            let chunk = Arc::make_mut(&mut chunks[first_c]);
            for entry in chunk.entries.drain(first_e..=last_e) {
                self.id_to_chunk.remove(entry.id);
            }
            chunk.bytes -= removed_bytes;
            if chunk.entries.is_empty() {
                chunks.remove(first_c);
            }
            return true;
        }

        false
    }

    fn maybe_split_chunk(&mut self, mut c_ix: usize) {
        loop {
            if self.chunks[c_ix].entries.len() <= SOURCE_CHUNK_MAX {
                break;
            }
            let chunks = Arc::make_mut(&mut self.chunks);
            let left = Arc::make_mut(&mut chunks[c_ix]);
            let mid = left.entries.len() / 2;
            let right_entries = left.entries.split_off(mid);
            let right_bytes: usize = right_entries.iter().map(|e| e.total()).sum();
            left.bytes -= right_bytes;
            let right_cid = next_chunk_id();
            for &entry in &right_entries {
                self.id_to_chunk.insert(entry.id, right_cid);
            }
            chunks.insert(
                c_ix + 1,
                Arc::new(UnitChunk {
                    chunk_id: right_cid,
                    bytes: right_bytes,
                    entries: right_entries,
                }),
            );
            if chunks[c_ix + 1].entries.len() > SOURCE_CHUNK_MAX {
                c_ix += 1;
            }
        }
    }

    fn reorder_full(&mut self, doc: &EditorDocument, fragments: FastMap<BlockId, String>) {
        // Build flat position map of existing units for exact order preservation.
        let mut old_index: FastMap<BlockId, (usize, usize, Range<usize>)> =
            FastMap::with_capacity_and_hasher(self.unit_count, Default::default());
        let mut by_index: Vec<BlockId> = Vec::with_capacity(self.unit_count);
        let mut prefix = 0usize;
        for chunk in self.chunks.iter() {
            for &entry in &chunk.entries {
                let ix = by_index.len();
                let start = prefix + entry.gap;
                let end = start + entry.len;
                old_index.insert(entry.id, (ix, entry.gap, start..end));
                by_index.push(entry.id);
                prefix = end;
            }
        }

        let mut units = Vec::new();
        let mut notes = Vec::new();
        for &id in doc.children(doc.root) {
            if matches!(doc.kind(id), Some(BlockKindData::FootnoteSection)) {
                for &note in doc.children(id) {
                    if old_index.contains_key(&note) {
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
        notes.sort_by_key(|id| old_index[id].0);
        for id in notes {
            let note_ix = old_index[&id].0;
            let pos = units
                .iter()
                .position(|unit| old_index.get(unit).is_some_and(|v| v.0 > note_ix))
                .unwrap_or(units.len());
            units.insert(pos, id);
        }
        let mut text = Rope::new();
        let mut ranges = Vec::with_capacity(units.len());
        let mut previous = None;
        let end = self.total_units_bytes;
        let separator = if self.line_ending() == "\r\n" {
            "\r\n\r\n"
        } else {
            "\n\n"
        };
        // Consecutive unchanged units are a single shared rope slice. Inserting
        // one paragraph in a long file needs at most two original runs.
        let mut run = 0..0;
        for (ix, id) in units.into_iter().enumerate() {
            let existing = old_index.get(&id);
            if let Some(&(i, _, ref block)) = existing
                && i > 0
                && previous == Some(by_index[i - 1])
            {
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
                if let Some(&first) = by_index.first() {
                    text.append(self.text.byte_slice(..old_index[&first].1).into());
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
            if let Some(&(_, _, ref block)) = existing {
                run = block.clone();
            } else if let Some(fragment) = fragments.get(&id) {
                text.insert(text.len_chars(), fragment);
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
        let mut id_to_chunk = BucketMap::new();
        let mut chunks = Vec::with_capacity(ranges.len().div_ceil(SOURCE_CHUNK_TARGET));
        let mut end = 0usize;
        let unit_count = ranges.len();
        let mut iter = ranges.into_iter().peekable();
        while iter.peek().is_some() {
            let cid = next_chunk_id();
            let mut entries = Vec::with_capacity(SOURCE_CHUNK_TARGET);
            let mut chunk_bytes = 0usize;
            for _ in 0..SOURCE_CHUNK_TARGET {
                let Some((id, range)) = iter.next() else {
                    break;
                };
                let gap = range.start - end;
                let len = range.end - range.start;
                end = range.end;
                chunk_bytes += gap + len;
                id_to_chunk.insert(id, cid);
                entries.push(UnitEntry { id, gap, len });
            }
            chunks.push(Arc::new(UnitChunk {
                chunk_id: cid,
                bytes: chunk_bytes,
                entries,
            }));
        }
        let nonspace_chars = text
            .chunks()
            .map(|s| s.chars().filter(|ch| !ch.is_whitespace()).count())
            .sum();
        Self {
            text,
            nonspace_chars,
            continuation: None,
            chunks: Arc::new(chunks),
            id_to_chunk,
            unit_count,
            total_units_bytes: end,
        }
    }

    #[allow(dead_code)]
    pub fn text(&self) -> String {
        self.text.to_string()
    }

    /// Map every tracked unit id to its UTF-8 byte range in the raw source text.
    pub(crate) fn block_ranges(&self) -> std::collections::HashMap<BlockId, Range<usize>> {
        let mut out = std::collections::HashMap::with_capacity(self.unit_count);
        let mut offset = 0usize;
        for chunk in self.chunks.iter() {
            for &entry in &chunk.entries {
                let start = offset + entry.gap;
                let end = start + entry.len;
                out.insert(entry.id, start..end);
                offset = end;
            }
        }
        out
    }

    fn can_continue_literal(&self, at: usize, offset: usize, value: &str) -> bool {
        if value.chars().all(char::is_alphanumeric) {
            return true;
        }
        if value == " " {
            if at == 0 || offset == 0 {
                return false;
            }
            let char_ix = self.text.byte_to_char(offset);
            let prev = self.text.char(char_ix - 1);
            if prev.is_whitespace() {
                return false;
            }
            if char_ix < self.text.len_chars() {
                let next = self.text.char(char_ix);
                if matches!(next, ' ' | '\t') {
                    return false;
                }
            }
            return true;
        }
        if value
            .chars()
            .all(|ch| ch.is_alphanumeric() || is_safe_cjk_punctuation(ch))
        {
            let char_ix = self.text.byte_to_char(offset);
            if char_ix < self.text.len_chars() {
                let next = self.text.char(char_ix);
                if is_syntax_sensitive_neighbor(next) {
                    return false;
                }
            }
            return true;
        }
        false
    }

    /// O(1) copy-on-write snapshot handle to the authoritative Rope.
    pub(super) fn rope(&self) -> Rope {
        self.text.clone()
    }

    pub(super) fn range(&self, id: BlockId) -> Range<usize> {
        let (_, _, prefix, entry) = self.locate(id).expect("unit exists in SourceDocument");
        prefix + entry.gap..prefix + entry.total()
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
        self.nonspace_chars += count_nonspace(insert);
        self.text.insert(start, insert);
        let delta = insert.len() as isize - range.len() as isize;
        if delta != 0 {
            let (c_ix, e_ix, _, _) = self.locate(id).expect("unit exists in SourceDocument");
            self.total_units_bytes = self.total_units_bytes.checked_add_signed(delta).unwrap();
            let chunks = Arc::make_mut(&mut self.chunks);
            let chunk = Arc::make_mut(&mut chunks[c_ix]);
            chunk.bytes = chunk.bytes.checked_add_signed(delta).unwrap();
            chunk.entries[e_ix].len = chunk.entries[e_ix].len.checked_add_signed(delta).unwrap();
        }
    }
}
