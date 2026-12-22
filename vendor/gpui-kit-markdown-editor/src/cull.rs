//! Off-screen culling of top-level blocks (light virtualization).
//!
//! Each frame, rendered top-level blocks are wrapped in a pass-through
//! [`Measured`] element that records their window-space top and bottom.
//! The next render lays out only the blocks within one viewport of the
//! visible part of the editor (the content mask at prepaint) plus the blocks
//! holding the selection ends. Runs of the others become one spacer sized
//! from the measured heights (or an estimate). Navigation into a culled
//! block falls back to the model (`BlockEditorState::vertical`).

use std::{cell::RefCell, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, Font, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, TextOverflow, TextStyle, WhiteSpace, Window, px,
};

use super::{
    document::{AtomData, BlockContent, EditorDocument},
    id::{BlockId, FastMap},
    inline::InlineAtom,
    kind::BlockKindData,
};

/// Fallback estimated height of a never-measured top-level block when no better
/// metadata is available.
pub(crate) const ESTIMATE: Pixels = px(28.);

/// Estimate wrapped visual lines for a UTF-8 string given the approximate
/// column capacity in `em` units. Zero allocations, linear byte scan.
fn estimate_wrapped_lines(text: &str, line_em: f32) -> f32 {
    if text.is_empty() {
        return 1.0;
    }
    let line_em = line_em.max(12.0);
    let mut lines = 0.0_f32;
    let mut cur_em = 0.0_f32;
    for &b in text.as_bytes() {
        if b == b'\n' {
            lines += (cur_em / line_em).ceil().max(1.0);
            cur_em = 0.0;
        } else if b < 0x80 {
            cur_em += 0.55;
        } else if b >= 0xC0 {
            cur_em += 1.0;
        }
    }
    lines + (cur_em / line_em).ceil().max(1.0)
}

/// Heuristic height in logical pixels for a display math block (`$$...$$`).
/// Matches Folio's pending display-math placeholder sizing to minimize layout
/// shift when async typesetting completes.
pub(crate) fn estimate_display_math_height(latex: &str, font_size: f32) -> f32 {
    let display_size = (font_size * 1.1).clamp(14.0, 28.0);
    let rows = latex.matches("\\\\").count() + 1;
    let tall = latex.contains("\\frac")
        || latex.contains("\\dfrac")
        || latex.contains("\\sum")
        || latex.contains("\\int")
        || latex.contains("\\prod")
        || latex.contains("\\lim")
        || latex.contains("\\begin{");
    let base = (display_size * 2.4).clamp(44.0, 72.0) + if tall { display_size * 0.9 } else { 0.0 };
    (base + (rows.saturating_sub(1) as f32) * (display_size * 1.65)).clamp(44.0, 280.0)
}

/// Heuristic height in logical pixels for a Mermaid diagram preview block.
/// Matches Folio's pending Mermaid placeholder sizing to minimize layout shift.
pub(crate) fn estimate_mermaid_height(source: &str) -> f32 {
    let mut lines = 0usize;
    let mut horizontal = false;
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("%%") {
            continue;
        }
        if lines == 0 {
            let upper = trimmed.to_ascii_uppercase();
            horizontal = upper.contains(" LR") || upper.contains(" RL");
        }
        lines += 1;
    }
    if horizontal {
        (140.0 + (lines as f32) * 8.0).clamp(140.0, 240.0)
    } else {
        (160.0 + (lines as f32) * 14.0).clamp(160.0, 320.0)
    }
}

/// Lightweight per-block height heuristic for never-measured cull units so
/// `HeightIndex` approximates document height within ~20% instead of 28px/block.
pub(crate) fn estimate_unit_height(
    doc: &EditorDocument,
    block_id: BlockId,
    items: Option<&[BlockId]>,
    fold_open: &impl Fn(BlockId) -> bool,
    font_size: f32,
    line_height: f32,
    content_width: f32,
    paragraph_gap: f32,
) -> Pixels {
    let font_size = font_size.max(10.0);
    let line_height = line_height.max(font_size * 1.2);
    let line_em = (content_width / font_size).clamp(20.0, 90.0);
    let est = match items {
        Some(slice) => slice
            .iter()
            .map(|&id| estimate_block_px(doc, id, fold_open, font_size, line_height, line_em, paragraph_gap, 0))
            .sum::<f32>(),
        None => estimate_block_px(doc, block_id, fold_open, font_size, line_height, line_em, paragraph_gap, 0),
    };
    px(est.max(0.0))
}

#[allow(clippy::too_many_arguments)]
fn estimate_block_px(
    doc: &EditorDocument,
    id: BlockId,
    fold_open: &impl Fn(BlockId) -> bool,
    font_size: f32,
    line_height: f32,
    line_em: f32,
    paragraph_gap: f32,
    depth: u8,
) -> f32 {
    let Some(entry) = doc.get(id) else {
        return f32::from(ESTIMATE);
    };
    let in_container = depth > 0;
    let gap = if in_container { 0.0 } else { paragraph_gap };
    match &entry.kind {
        BlockKindData::Paragraph => {
            if let BlockContent::Inline(inline) = &entry.content {
                let mut piece_count = 0usize;
                let mut standalone_image_h: Option<f32> = None;
                for (_, _, atom) in inline.pieces() {
                    piece_count += 1;
                    if piece_count == 1
                        && let Some(InlineAtom::Image(img)) = atom
                    {
                        standalone_image_h = Some(
                            img.height
                                .map(|h| match h {
                                    gpui::DefiniteLength::Absolute(gpui::AbsoluteLength::Pixels(p)) => f32::from(p),
                                    gpui::DefiniteLength::Absolute(gpui::AbsoluteLength::Rems(r)) => r.0 * font_size,
                                    _ => 240.0,
                                })
                                .unwrap_or(240.0)
                                .clamp(48.0, 640.0),
                        );
                    } else if piece_count > 1 {
                        standalone_image_h = None;
                        break;
                    }
                }
                if let Some(img_h) = standalone_image_h {
                    return img_h + gap;
                }
                let lines = estimate_wrapped_lines(inline.text(), line_em);
                lines * line_height + gap
            } else {
                line_height + gap
            }
        }
        BlockKindData::Heading { level } => {
            let (scale, top_margin) = match level {
                1 => (1.85_f32, 18.0_f32),
                2 => (1.50, 14.0),
                3 => (1.28, 10.0),
                _ => (1.12, 6.0),
            };
            let lines = match &entry.content {
                BlockContent::Inline(inline) => estimate_wrapped_lines(inline.text(), (line_em / scale).max(12.0)),
                _ => 1.0,
            };
            lines * line_height * scale + top_margin + gap
        }
        BlockKindData::CodeBlock { lang, .. } => {
            let code = match &entry.content {
                BlockContent::Plain(code) => code.as_str(),
                _ => "",
            };
            if !fold_open(id) {
                return 42.0 + gap;
            }
            if let Some(lang) = lang.as_deref() {
                if lang.eq_ignore_ascii_case("mermaid") {
                    return estimate_mermaid_height(code) + 42.0 + gap;
                }
                if lang.eq_ignore_ascii_case("bookmark") || lang.eq_ignore_ascii_case("tweet") {
                    return 124.0 + gap;
                }
            }
            let code_lines = code.as_bytes().iter().filter(|&&b| b == b'\n').count() + 1;
            let code_lh = (font_size * 0.9 * 1.6).max(18.0);
            (40.0 + 28.0 + (code_lines as f32) * code_lh + gap).min(12000.0)
        }
        BlockKindData::FrontMatter { .. } => 44.0 + gap,
        BlockKindData::Table { .. } => {
            let rows = doc.children(id).len().max(1);
            if !fold_open(id) {
                return 46.0 + gap;
            }
            42.0 + (rows.saturating_sub(1) as f32) * (line_height + 16.0) + gap
        }
        BlockKindData::HtmlTable(_) => 160.0 + gap,
        BlockKindData::HorizontalRule => 24.0 + gap,
        BlockKindData::Break { .. } | BlockKindData::Definition { .. } => 0.0,
        BlockKindData::Custom => {
            let body = match &entry.content {
                BlockContent::Atom(AtomData::Custom(node)) if node.name() == "folio-display-math" => {
                    estimate_display_math_height(node.as_text(), font_size) + 16.0
                }
                _ => 64.0,
            };
            body + gap
        }
        BlockKindData::Fold { .. } => {
            if !fold_open(id) || depth >= 3 {
                return 48.0 + gap;
            }
            let children_sum: f32 = doc
                .children(id)
                .iter()
                .map(|&c| estimate_block_px(doc, c, fold_open, font_size, line_height, (line_em - 4.0).max(14.0), paragraph_gap, depth + 1))
                .sum();
            36.0 + children_sum + gap
        }
        BlockKindData::Blockquote | BlockKindData::Alert { .. } => {
            if depth >= 3 {
                return line_height * 2.0 + gap;
            }
            let children_sum: f32 = doc
                .children(id)
                .iter()
                .map(|&c| estimate_block_px(doc, c, fold_open, font_size, line_height, (line_em - 4.0).max(14.0), paragraph_gap, depth + 1))
                .sum();
            16.0 + children_sum.max(line_height) + gap
        }
        BlockKindData::List { .. } | BlockKindData::FootnoteSection => {
            if depth >= 3 {
                return (doc.children(id).len().max(1) as f32) * (line_height + 6.0) + gap;
            }
            let children_sum: f32 = doc
                .children(id)
                .iter()
                .map(|&c| estimate_block_px(doc, c, fold_open, font_size, line_height, (line_em - 3.0).max(14.0), paragraph_gap, depth + 1))
                .sum();
            children_sum.max(line_height) + gap
        }
        BlockKindData::ListItem { .. } | BlockKindData::Footnote { .. } => {
            if depth >= 3 {
                return line_height + 6.0;
            }
            let children_sum: f32 = doc
                .children(id)
                .iter()
                .map(|&c| estimate_block_px(doc, c, fold_open, font_size, line_height, (line_em - 3.0).max(14.0), paragraph_gap, depth + 1))
                .sum();
            children_sum.max(line_height) + 4.0
        }
        BlockKindData::Columns => {
            if depth >= 3 {
                return 120.0 + gap;
            }
            let col_count = doc.children(id).len().max(1) as f32;
            let col_em = (line_em / col_count).max(14.0);
            let tallest = doc
                .children(id)
                .iter()
                .map(|&c| estimate_block_px(doc, c, fold_open, font_size, line_height, col_em, paragraph_gap, depth + 1))
                .fold(line_height, f32::max);
            tallest + gap
        }
        BlockKindData::Column { .. } => {
            doc.children(id)
                .iter()
                .map(|&c| estimate_block_px(doc, c, fold_open, font_size, line_height, line_em, paragraph_gap, depth + 1))
                .sum::<f32>()
                .max(line_height)
        }
        _ => f32::from(ESTIMATE) + gap,
    }
}

/// Prefix sums of the cull units' heights (a Fenwick tree), so a frame
/// finds the visible units and sizes the spacers in `O(log n)` instead of
/// summing every unit (Phase 5, step 1). Rebuilt when the unit list changes
const HEIGHT_CHUNK_TARGET: usize = 64;
const HEIGHT_CHUNK_MAX: usize = 128;

struct HeightChunk {
    id: u32,
    sum: f32,
    units: Vec<UnitDesc>,
    heights: Vec<Pixels>,
}

/// Chunked prefix sums over the top-level cull units and their heights.
///
/// Supports O(1) incremental single-unit insert/remove on Enter/Backspace
/// without rebuilding all N units, shifting a flat `Vec<UnitDesc>`, or
/// re-hashing every `BlockId`.
#[derive(Default)]
pub(crate) struct HeightIndex {
    /// Frame revision the units were built for.
    revision: Option<u64>,
    /// Maps every block id covered by a unit (its own id, or every item of a
    /// list chunk) to its owning `HeightChunk::id` (never shifted on sibling edits).
    unit_of_chunk: FastMap<BlockId, u32>,
    /// Maps chunk_id -> current index in `chunks` (`u32::MAX` if retired).
    chunk_pos: Vec<u32>,
    chunks: Vec<HeightChunk>,
    total_units: usize,
    /// Rebuild/update count (tests: a frame without an edit must not rebuild).
    pub(crate) rebuilds: usize,
}

impl HeightIndex {
    pub(crate) fn len(&self) -> usize {
        self.total_units
    }

    pub(crate) fn revision(&self) -> Option<u64> {
        self.revision
    }

    pub(crate) fn is_current(&self, revision: u64) -> bool {
        self.revision == Some(revision)
    }

    pub(crate) fn mark_revision(&mut self, revision: u64) {
        self.revision = Some(revision);
        self.rebuilds += 1;
    }

    pub(crate) fn unit(&self, ix: usize) -> &UnitDesc {
        let mut seen = 0usize;
        for chunk in &self.chunks {
            if ix < seen + chunk.units.len() {
                return &chunk.units[ix - seen];
            }
            seen += chunk.units.len();
        }
        panic!("unit index {ix} out of bounds (len {})", self.total_units)
    }

    pub(crate) fn set_flow(
        &mut self,
        ix: usize,
        flow: gpui_kit::base::text::editor_host::FlowPosition,
    ) {
        let mut seen = 0usize;
        for chunk in &mut self.chunks {
            if ix < seen + chunk.units.len() {
                chunk.units[ix - seen].flow = flow;
                return;
            }
            seen += chunk.units.len();
        }
    }

    /// Look up the global unit index covering `block_id` (own id or list-chunk item id).
    pub(crate) fn unit_index(&self, block_id: BlockId) -> Option<usize> {
        let &cid = self.unit_of_chunk.get(&block_id)?;
        let pos = *self.chunk_pos.get(cid as usize)? as usize;
        let chunk = self.chunks.get(pos)?;
        let base: usize = self.chunks[..pos].iter().map(|c| c.units.len()).sum();
        if let Some(local) = chunk.units.iter().position(|u| u.id == block_id) {
            return Some(base + local);
        }
        // Covered item inside a chunked list unit.
        for (local, unit) in chunk.units.iter().enumerate() {
            if let Some((range, ids)) = &unit.items
                && ids[range.clone()].contains(&block_id)
            {
                return Some(base + local);
            }
        }
        None
    }

    /// Rebuild for `units` (each unit descriptor, covered block ids, and height).
    pub(crate) fn rebuild_units(
        &mut self,
        revision: u64,
        units: impl Iterator<Item = (UnitDesc, Pixels)>,
    ) {
        self.revision = Some(revision);
        self.rebuilds += 1;
        self.unit_of_chunk.clear();
        self.chunk_pos.clear();
        self.chunks.clear();
        self.total_units = 0;

        let (lower, _) = units.size_hint();
        if lower > self.unit_of_chunk.capacity() {
            self.unit_of_chunk.reserve(lower);
        }

        let mut cur_units = Vec::with_capacity(HEIGHT_CHUNK_TARGET);
        let mut cur_heights = Vec::with_capacity(HEIGHT_CHUNK_TARGET);
        let mut cur_sum = 0.0f32;
        let mut cur_cid = 0u32;

        for (desc, h) in units {
            if cur_units.len() >= HEIGHT_CHUNK_TARGET {
                let pos = self.chunks.len() as u32;
                self.chunks.push(HeightChunk {
                    id: cur_cid,
                    sum: cur_sum,
                    units: std::mem::replace(
                        &mut cur_units,
                        Vec::with_capacity(HEIGHT_CHUNK_TARGET),
                    ),
                    heights: std::mem::replace(
                        &mut cur_heights,
                        Vec::with_capacity(HEIGHT_CHUNK_TARGET),
                    ),
                });
                self.chunk_pos.push(pos);
                cur_cid = self.chunk_pos.len() as u32;
                cur_sum = 0.0;
            }
            cur_sum += f32::from(h);
            self.unit_of_chunk.insert(desc.id, cur_cid);
            if let Some((range, ids)) = &desc.items {
                for &block in &ids[range.clone()] {
                    self.unit_of_chunk.insert(block, cur_cid);
                }
            }
            cur_units.push(desc);
            cur_heights.push(h);
            self.total_units += 1;
        }
        if !cur_units.is_empty() {
            let pos = self.chunks.len() as u32;
            self.chunks.push(HeightChunk {
                id: cur_cid,
                sum: cur_sum,
                units: cur_units,
                heights: cur_heights,
            });
            self.chunk_pos.push(pos);
        }
    }

    #[cfg(test)]
    pub(crate) fn rebuild<'a>(
        &mut self,
        revision: u64,
        units: impl Iterator<Item = (BlockId, &'a [BlockId], Pixels)>,
        heights: &FastMap<BlockId, Pixels>,
    ) {
        self.rebuild_units(
            revision,
            units.map(|(id, _covered, estimate)| {
                let h = heights.get(&id).copied().unwrap_or(estimate);
                (
                    UnitDesc {
                        id,
                        block_id: id,
                        node_ix: id.as_u64() as usize,
                        items: None,
                        flow: gpui_kit::base::text::editor_host::FlowPosition::from_prev(
                            true, false, None, false,
                        ),
                    },
                    h,
                )
            }),
        );
    }

    /// Incrementally insert a single non-chunked unit at global index `at`.
    pub(crate) fn insert_unit(&mut self, at: usize, desc: UnitDesc, height: Pixels) {
        let id = desc.id;
        self.total_units += 1;
        if self.chunks.is_empty() {
            let cid = self.alloc_chunk_id(0);
            self.chunks.push(HeightChunk {
                id: cid,
                sum: f32::from(height),
                units: vec![desc],
                heights: vec![height],
            });
            self.unit_of_chunk.insert(id, cid);
            return;
        }
        let mut seen = 0usize;
        let mut c_ix = self.chunks.len() - 1;
        let mut local = self.chunks[c_ix].units.len();
        for (ix, chunk) in self.chunks.iter().enumerate() {
            if at <= seen + chunk.units.len() {
                c_ix = ix;
                local = at - seen;
                break;
            }
            seen += chunk.units.len();
        }
        let cid = self.chunks[c_ix].id;
        self.chunks[c_ix].units.insert(local, desc);
        self.chunks[c_ix].heights.insert(local, height);
        self.chunks[c_ix].sum += f32::from(height);
        self.unit_of_chunk.insert(id, cid);
        self.maybe_split(c_ix);
    }

    /// Incrementally remove a single non-chunked unit at global index `at`.
    pub(crate) fn remove_unit(&mut self, at: usize) -> Option<BlockId> {
        let mut seen = 0usize;
        let mut found = None;
        for (ix, chunk) in self.chunks.iter().enumerate() {
            if at < seen + chunk.units.len() {
                found = Some((ix, at - seen));
                break;
            }
            seen += chunk.units.len();
        }
        let (c_ix, local) = found?;
        let removed_desc = self.chunks[c_ix].units.remove(local);
        let removed_id = removed_desc.id;
        let removed_h = self.chunks[c_ix].heights.remove(local);
        self.chunks[c_ix].sum = (self.chunks[c_ix].sum - f32::from(removed_h)).max(0.0);
        self.unit_of_chunk.remove(&removed_id);
        self.total_units -= 1;
        if self.chunks[c_ix].units.is_empty() {
            let dead_id = self.chunks.remove(c_ix).id;
            self.chunk_pos[dead_id as usize] = u32::MAX;
            for (pos, ch) in self.chunks.iter().enumerate().skip(c_ix) {
                self.chunk_pos[ch.id as usize] = pos as u32;
            }
        }
        Some(removed_id)
    }

    fn alloc_chunk_id(&mut self, pos: usize) -> u32 {
        let id = self.chunk_pos.len() as u32;
        self.chunk_pos.push(pos as u32);
        id
    }

    fn maybe_split(&mut self, c_ix: usize) {
        if self.chunks[c_ix].units.len() <= HEIGHT_CHUNK_MAX {
            return;
        }
        let mid = self.chunks[c_ix].units.len() / 2;
        let right_units = self.chunks[c_ix].units.split_off(mid);
        let right_heights = self.chunks[c_ix].heights.split_off(mid);
        let right_sum: f32 = right_heights.iter().map(|&h| f32::from(h)).sum();
        self.chunks[c_ix].sum = self.chunks[c_ix]
            .heights
            .iter()
            .map(|&h| f32::from(h))
            .sum();
        let right_cid = self.alloc_chunk_id(c_ix + 1);
        for desc in &right_units {
            self.unit_of_chunk.insert(desc.id, right_cid);
            if let Some((range, ids)) = &desc.items {
                for &block in &ids[range.clone()] {
                    self.unit_of_chunk.insert(block, right_cid);
                }
            }
        }
        self.chunks.insert(
            c_ix + 1,
            HeightChunk {
                id: right_cid,
                sum: right_sum,
                units: right_units,
                heights: right_heights,
            },
        );
        for (pos, ch) in self.chunks.iter().enumerate().skip(c_ix + 1) {
            self.chunk_pos[ch.id as usize] = pos as u32;
        }
    }

    pub(crate) fn height(&self, ix: usize) -> Pixels {
        let mut seen = 0usize;
        for chunk in &self.chunks {
            if ix < seen + chunk.heights.len() {
                return chunk.heights[ix - seen];
            }
            seen += chunk.heights.len();
        }
        px(0.)
    }

    /// Set the height of the unit whose id is `id`.
    pub(crate) fn set(&mut self, id: BlockId, height: Pixels) {
        let Some(&cid) = self.unit_of_chunk.get(&id) else {
            return;
        };
        let Some(&pos) = self.chunk_pos.get(cid as usize) else {
            return;
        };
        let Some(chunk) = self.chunks.get_mut(pos as usize) else {
            return;
        };
        let Some(local) = chunk.units.iter().position(|u| u.id == id) else {
            return;
        };
        let delta = f32::from(height) - f32::from(chunk.heights[local]);
        chunk.heights[local] = height;
        chunk.sum += delta;
    }

    /// Sum of the heights of units `0..ix`.
    pub(crate) fn prefix(&self, ix: usize) -> Pixels {
        let target = ix.min(self.total_units);
        let mut seen = 0usize;
        let mut sum = 0.0f32;
        for chunk in &self.chunks {
            let len = chunk.heights.len();
            if seen + len <= target {
                sum += chunk.sum;
                seen += len;
                if seen == target {
                    break;
                }
            } else {
                for &h in &chunk.heights[..target - seen] {
                    sum += f32::from(h);
                }
                break;
            }
        }
        px(sum)
    }

    /// The unit containing editor-local `y`: the first `ix` whose bottom
    /// (`prefix(ix + 1)`) is past `y`; `len()` when `y` is past the end.
    pub(crate) fn find(&self, y: Pixels) -> usize {
        let mut rest = f32::from(y);
        let mut pos = 0usize;
        for chunk in &self.chunks {
            if chunk.sum <= rest {
                rest -= chunk.sum;
                pos += chunk.heights.len();
            } else {
                for &h in &chunk.heights {
                    let hf = f32::from(h);
                    if hf <= rest {
                        rest -= hf;
                        pos += 1;
                    } else {
                        return pos;
                    }
                }
                return pos;
            }
        }
        pos
    }
}

/// One cull unit, cached per document revision (Phase 5, step 2) so a
/// frame does not walk every top-level block: a top-level node, or a chunk
/// of a long top-level list.
pub(crate) struct UnitDesc {
    pub(crate) id: BlockId,
    /// Owning top-level block id (same as `id` except for chunks of a long list).
    pub(crate) block_id: BlockId,
    /// Index of the node among all top-level nodes.
    pub(crate) node_ix: usize,
    /// For a list chunk: its item range and the list's item ids.
    pub(crate) items: Option<(std::ops::Range<usize>, Rc<[BlockId]>)>,
    pub(crate) flow: gpui_kit::base::text::editor_host::FlowPosition,
}

#[derive(Default)]
pub(crate) struct CullState {
    pub(crate) index: HeightIndex,
    /// Top-level node count of that revision.
    pub(crate) node_count: usize,
    /// Top-to-next-top distance of each measured top-level block.
    pub(crate) heights: FastMap<BlockId, Pixels>,
    /// Measured outer gap after each block (next_top - bottom), so boundary
    /// measurements keep accurate spacing while still allowing blocks to shrink.
    pub(crate) gaps: FastMap<BlockId, Pixels>,
    /// Visible span of the editor in editor-local y, from the last prepaint.
    pub(crate) visible: Option<(Pixels, Pixels)>,
    /// Scroll offset y recorded at the last prepaint, used to derive the
    /// current frame's visible viewport in `render()` with 0-frame lag.
    pub(crate) last_scroll_y: Option<Pixels>,
    /// Last observed scroll delta y (negative = scrolling down), used to bias
    /// overscan toward the direction of travel.
    pub(crate) last_scroll_delta_y: Pixels,
    /// Blocks laid out in the current frame: (id, index, layout_id), used to
    /// inspect post-Taffy bounds for zero-flash scroll anchoring before prepaint.
    pub(crate) laid_out: Vec<(BlockId, usize, LayoutId)>,
    /// LayoutId of the inner content container for the current frame.
    pub(crate) content_layout_id: Option<LayoutId>,
    /// Scroll anchor from the previous frame: (unit_id, editor-local top y).
    pub(crate) anchor: Option<(BlockId, Pixels)>,
    /// Document revision when `anchor` was captured. Anchoring is skipped on
    /// frames where the document was edited so typing never fights caret layout.
    pub(crate) anchor_doc_revision: Option<u64>,
    /// Blocks measured in the current frame: (id, index, top, bottom).
    pub(crate) measured: Vec<(BlockId, usize, Pixels, Pixels)>,
    /// Contiguous viewport range `[first_viewport_unit, last_viewport_unit)`,
    /// excluding distant pinned units.
    pub(crate) first_viewport_unit: usize,
    pub(crate) last_viewport_unit: usize,
    /// Number of top-level blocks laid out in the last render (perf tests).
    pub(crate) rendered: usize,
    /// Layout metrics only: paint changes must not discard heights or scroll.
    geometry: Option<Geometry>,
}

#[derive(PartialEq)]
struct Geometry {
    width: Pixels,
    rem_size: Pixels,
    font: Font,
    font_size: Pixels,
    line_height: Pixels,
    white_space: WhiteSpace,
    text_overflow: Option<TextOverflow>,
    line_clamp: Option<usize>,
}

impl CullState {
    /// Detect new wrapping metrics. The unit order and scroll position are
    /// still valid, and offscreen heights remain estimates until remeasured.
    pub(crate) fn set_geometry(
        &mut self,
        width: Pixels,
        rem_size: Pixels,
        typography: &TextStyle,
    ) -> bool {
        let geometry = Geometry {
            width,
            rem_size,
            font: typography.font(),
            font_size: typography.font_size.to_pixels(rem_size),
            line_height: typography.line_height_in_pixels(rem_size),
            white_space: typography.white_space,
            text_overflow: typography.text_overflow.clone(),
            line_clamp: typography.line_clamp,
        };
        let changed = self
            .geometry
            .as_ref()
            .is_some_and(|previous| previous != &geometry);
        self.geometry = Some(geometry);
        changed
    }

    /// Compute how much the previous frame's viewport anchor shifted vertically
    /// in editor-local coordinates after Taffy laid out this frame (before
    /// `child.prepaint` runs). Positive delta means content above the anchor
    /// grew taller and pushed the anchor downward.
    pub(crate) fn compute_anchor_delta(&self, window: &mut Window, doc_revision: u64) -> Pixels {
        if self.anchor_doc_revision != Some(doc_revision) {
            return px(0.);
        }
        let (Some((anchor_id, prev_local_y)), Some(content_layout_id)) =
            (self.anchor, self.content_layout_id)
        else {
            return px(0.);
        };
        let Some(&(_, unit_ix, anchor_layout_id)) = self
            .laid_out
            .iter()
            .find(|(id, _, _)| *id == anchor_id)
        else {
            return px(0.);
        };
        if unit_ix == 0 || unit_ix < self.first_viewport_unit || unit_ix >= self.last_viewport_unit {
            return px(0.);
        }
        let content_top = window.layout_bounds(content_layout_id).top();
        let anchor_top = window.layout_bounds(anchor_layout_id).top();
        (anchor_top - content_top) - prev_local_y
    }

    /// After prepaint: fold this frame's measurements into the heights,
    /// record the visible span and scroll anchor. Returns whether the visible
    /// span left the laid-out span (the caller then requests another frame).
    pub(crate) fn finish_frame(
        &mut self,
        editor: Bounds<Pixels>,
        mask: Bounds<Pixels>,
        geometry_changed: bool,
        scroll_y: Option<Pixels>,
        doc_revision: u64,
    ) -> bool {
        let measured = std::mem::take(&mut self.measured);
        for (ix, (id, index, top, bottom)) in measured.iter().enumerate() {
            let own = (*bottom - *top).max(px(0.));
            let height = match measured.get(ix + 1) {
                Some((_, next_index, next_top, _)) if *next_index == index + 1 => {
                    let gap = (*next_top - *bottom).max(px(0.));
                    if gap > px(0.) {
                        self.gaps.insert(*id, gap);
                    } else {
                        self.gaps.remove(id);
                    }
                    (*next_top - *top).max(px(0.))
                }
                _ if geometry_changed => own,
                _ => own + self.gaps.get(id).copied().unwrap_or(px(0.)),
            };
            self.heights.insert(*id, height);
            self.index.set(*id, height);
        }
        let top = (mask.top() - editor.top()).max(px(0.));
        let bottom = (mask.bottom() - editor.top()).min(editor.size.height);
        self.visible = Some((top, bottom.max(top)));
        self.last_scroll_y = scroll_y;
        self.anchor = measured
            .iter()
            .find(|(_, index, _, bottom)| {
                *index >= self.first_viewport_unit
                    && *index < self.last_viewport_unit
                    && *bottom > mask.top() + px(1.)
            })
            .map(|(id, _, top, _)| (*id, *top - editor.top()));
        self.anchor_doc_revision = Some(doc_revision);
        match (measured.first(), measured.last()) {
            (Some(first), Some(last)) => {
                let span = (first.2 - editor.top(), last.3 - editor.top());
                top < span.0 - px(1.) || bottom > span.1 + px(1.)
            }
            _ => false,
        }
    }
}

/// Pass-through wrapper for the editor's inner content container that records
/// its `LayoutId` (for pre-prepaint scroll anchoring) and final `Bounds`.
pub(crate) struct ContentTracked {
    pub(crate) state: Rc<RefCell<CullState>>,
    pub(crate) bounds_out: Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(crate) child: Option<AnyElement>,
}

impl Element for ContentTracked {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let mut child = self
            .child
            .take()
            .unwrap_or_else(|| gpui::Empty.into_any_element());
        let layout_id = child.request_layout(window, cx);
        self.state.borrow_mut().content_layout_id = Some(layout_id);
        (layout_id, child)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.bounds_out.set(bounds);
        child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        child: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        child.paint(window, cx);
    }
}

/// Pass-through wrapper that reports its child's layout id and bounds.
pub(crate) struct Measured {
    pub(crate) id: BlockId,
    pub(crate) index: usize,
    pub(crate) state: Rc<RefCell<CullState>>,
    pub(crate) child: Option<AnyElement>,
}

impl Element for Measured {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let mut child = self
            .child
            .take()
            .unwrap_or_else(|| gpui::Empty.into_any_element());
        let layout_id = child.request_layout(window, cx);
        self.state
            .borrow_mut()
            .laid_out
            .push((self.id, self.index, layout_id));
        (layout_id, child)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.state
            .borrow_mut()
            .measured
            .push((self.id, self.index, bounds.top(), bounds.bottom()));
        child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        child: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_index_prefix_find_and_update() {
        let ids: Vec<BlockId> = (0..100).map(|_| BlockId::next()).collect();
        let mut heights = FastMap::default();
        for (i, id) in ids.iter().enumerate() {
            heights.insert(*id, px(10. + (i % 3) as f32));
        }
        let mut index = HeightIndex::default();
        index.rebuild(1, ids.iter().map(|id| (*id, &[][..], ESTIMATE)), &heights);
        let naive = |hs: &[f32], ix: usize| hs[..ix].iter().sum::<f32>();
        let mut hs: Vec<f32> = (0..100).map(|i| 10. + (i % 3) as f32).collect();
        for ix in [0, 1, 7, 50, 99, 100] {
            assert!((f32::from(index.prefix(ix)) - naive(&hs, ix)).abs() < 0.01);
        }
        index.set(ids[42], px(500.));
        hs[42] = 500.;
        for ix in [42, 43, 100] {
            assert!((f32::from(index.prefix(ix)) - naive(&hs, ix)).abs() < 0.01);
        }
        for y in [0., 5., 10.5, 400., 1000., 1050., 1500., 99999.] {
            let found = index.find(px(y));
            let want = (0..100).find(|ix| naive(&hs, ix + 1) > y).unwrap_or(100);
            assert_eq!(found, want, "y = {y}");
        }
        assert!(index.is_current(1) && !index.is_current(2));
    }

    #[test]
    fn finish_frame_allows_boundary_unit_to_shrink() {
        let mut cull = CullState::default();
        let a = BlockId::next();
        let b = BlockId::next();
        cull.index.rebuild(
            1,
            [(a, &[][..], px(100.)), (b, &[][..], px(100.))].into_iter(),
            &cull.heights,
        );
        cull.first_viewport_unit = 0;
        cull.last_viewport_unit = 2;
        let editor = Bounds::new(gpui::point(px(0.), px(0.)), gpui::size(px(600.), px(400.)));
        let mask = Bounds::new(gpui::point(px(0.), px(0.)), gpui::size(px(600.), px(300.)));
        // First frame: a has own=100, gap=10 -> total 110; b has own=200.
        cull.measured = vec![(a, 0, px(0.), px(100.)), (b, 1, px(110.), px(310.))];
        cull.finish_frame(editor, mask, false, Some(px(0.)), 1);
        assert_eq!(cull.heights[&a], px(110.));
        assert_eq!(cull.heights[&b], px(200.));
        // Second frame: b shrinks to 60px as the last measured unit.
        cull.measured = vec![(a, 0, px(0.), px(100.)), (b, 1, px(110.), px(170.))];
        cull.finish_frame(editor, mask, false, Some(px(0.)), 1);
        assert_eq!(cull.heights[&b], px(60.));
        // Third frame: a alone is measured and shrinks to 50px; retains its known 10px gap.
        cull.measured = vec![(a, 0, px(0.), px(50.))];
        cull.finish_frame(editor, mask, false, Some(px(0.)), 1);
        assert_eq!(cull.heights[&a], px(60.));
    }

    #[test]
    fn height_index_incremental_insert_remove_and_chunk_split() {
        let mut index = HeightIndex::default();
        let mut expected: Vec<(BlockId, f32)> = Vec::new();
        let make_desc = |id: BlockId| UnitDesc {
            id,
            block_id: id,
            node_ix: id.as_u64() as usize,
            items: None,
            flow: gpui_kit::base::text::editor_host::FlowPosition::from_prev(
                true, false, None, false,
            ),
        };
        // Insert 200 units (forcing multiple chunk splits past HEIGHT_CHUNK_MAX = 128).
        for i in 0..200usize {
            let id = BlockId::next();
            let h = 20.0 + (i % 7) as f32 * 5.0;
            let pos = if expected.is_empty() { 0 } else { i / 2 };
            index.insert_unit(pos, make_desc(id), px(h));
            expected.insert(pos, (id, h));
        }
        assert_eq!(index.len(), 200);
        for (ix, &(id, h)) in expected.iter().enumerate() {
            assert_eq!(index.unit_index(id), Some(ix));
            assert_eq!(index.unit(ix).id, id);
            assert!((f32::from(index.height(ix)) - h).abs() < 0.01);
        }
        // Remove 50 units from the middle and verify prefix/find match naive sums.
        for _ in 0..50 {
            let (removed_id, _) = expected.remove(40);
            assert_eq!(index.remove_unit(40), Some(removed_id));
            assert_eq!(index.unit_index(removed_id), None);
        }
        assert_eq!(index.len(), 150);
        let naive = |ix: usize| expected[..ix].iter().map(|(_, h)| *h).sum::<f32>();
        for ix in [0, 1, 39, 40, 75, 149, 150] {
            assert!((f32::from(index.prefix(ix)) - naive(ix)).abs() < 0.01);
        }
        for y in [0.0, 25.0, 500.0, 2000.0, 99999.0] {
            let want = (0..expected.len())
                .find(|&ix| naive(ix + 1) > y)
                .unwrap_or(expected.len());
            assert_eq!(index.find(px(y)), want, "y = {y}");
        }
    }
}
