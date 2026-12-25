//! Per-frame geometry, collected through gpui-kit's editor host API.
//!
//! During the editor's prepaint every keyed text leaf reports a
//! [`LeafGeometry`] to `collect_leaf_geometry`, which also paints the
//! selection ranges handed to it. After prepaint the geometries become the
//! editor's [`FrameLayout`], which handlers hit-test against until the next
//! frame. Everything here maps between the model's offsets and the leaf
//! indices gpui-kit reports.

use std::{cell::RefCell, collections::HashMap, ops::Range};

use gpui::{Bounds, Pixels, Point, point, px, size};
use gpui_kit::base::text::editor_host::{
    Caret, CaretAffinity, ColumnAlign, LeafGeometry,
};

use super::{
    document::EditorDocument,
    id::BlockId,
    kind::BlockKindData,
    position::{Affinity, BlockPosition},
    projection::{LeafInfo, leaf_info},
};

fn caret_affinity(affinity: Affinity) -> CaretAffinity {
    match affinity {
        Affinity::Upstream => CaretAffinity::Upstream,
        Affinity::Downstream => CaretAffinity::Downstream,
    }
}

fn position_affinity(affinity: CaretAffinity) -> Affinity {
    match affinity {
        CaretAffinity::Upstream => Affinity::Upstream,
        CaretAffinity::Downstream => Affinity::Downstream,
    }
}

/// Builds the frame from what `collect_leaf_geometry` returned, resolving only
/// the visible measured leaves in O(V) directly against `doc`.
pub(crate) fn into_frame(
    geometries: HashMap<u64, LeafGeometry>,
    atoms: &HashMap<BlockId, Bounds<Pixels>>,
    previews: &HashMap<BlockId, Bounds<Pixels>>,
    doc: &EditorDocument,
) -> FrameLayout {
    let mut frame = FrameLayout::default();
    let mut table_bounds: HashMap<BlockId, Bounds<Pixels>> = HashMap::new();
    // Only measured leaves enter the frame. Order by the document rank so hit
    // testing and caret navigation still see text, atoms and previews in source order.
    let mut measured = Vec::with_capacity(geometries.len() + atoms.len() + previews.len());
    for (key, geometry) in geometries {
        let Some(id) = BlockId::from_raw(key) else {
            continue;
        };
        let Some(index) = doc.order.rank(id) else {
            continue;
        };
        let Some(info) = leaf_info(doc, id) else {
            continue;
        };
        if doc.kind(id) == Some(&BlockKindData::TableCell) {
            let mut cur = doc.parent(id);
            while let Some(b) = cur {
                if matches!(doc.kind(b), Some(BlockKindData::Table { .. })) {
                    let bounds = geometry.bounds();
                    table_bounds
                        .entry(b)
                        .and_modify(|acc| *acc = acc.union(&bounds))
                        .or_insert(bounds);
                    break;
                }
                cur = doc.parent(b);
            }
        }
        measured.push((
            index as usize,
            LeafGeom {
                info,
                bounds: geometry.bounds(),
                geometry: Some(geometry),
                align: ColumnAlign::None,
            },
        ));
    }
    if !table_bounds.is_empty() {
        frame.tables.extend(table_bounds);
    }
    for (&id, &bounds) in atoms.iter().chain(previews) {
        let Some(index) = doc.order.rank(id) else {
            continue;
        };
        let Some(info) = leaf_info(doc, id) else {
            continue;
        };
        measured.push((
            index as usize,
            LeafGeom {
                info,
                bounds,
                geometry: None,
                align: ColumnAlign::None,
            },
        ));
    }
    measured.sort_unstable_by_key(|(index, _)| *index);
    frame.leaves.reserve(measured.len());
    frame.index.reserve(measured.len());
    for (_, leaf) in measured {
        frame.index.insert(leaf.info.block, frame.leaves.len());
        frame.leaves.push(leaf);
    }
    frame
}

pub(crate) struct LeafGeom {
    pub(crate) info: LeafInfo,
    geometry: Option<LeafGeometry>,
    bounds: Bounds<Pixels>,
    /// A table cell's column alignment. Since gpui-kit 0.10 an aligned
    /// cell's text element is itself placed (centred / right) inside the
    /// cell, so `LeafGeometry` positions are where the text is painted and
    /// need no correction; the alignment only feeds `layout_tables`.
    pub(crate) align: ColumnAlign,
}

impl LeafGeom {

    pub(crate) fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }

    pub(crate) fn line_height(&self) -> Pixels {
        self.geometry.as_ref().map_or(self.bounds.size.height, |g| g.line_height())
    }

    /// Height of the caret: the font's ascent + descent (like a text
    /// input's caret), not the whole line box, which includes leading.
    pub(crate) fn caret_height(&self) -> Pixels {
        self.geometry.as_ref().map_or(self.bounds.size.height.min(px(20.)), |g| g.caret_height())
    }

    /// Rendered index for a model offset.
    fn index(&self, offset: usize) -> usize {
        let len = self.geometry.as_ref().map_or(1, |g| g.len());
        if self.info.atomic {
            if offset == 0 { 0 } else { len }
        } else {
            offset.min(self.info.len).min(len)
        }
    }

    /// Top of the caret at `offset`, window coordinates.
    pub(crate) fn caret_point(&self, offset: usize) -> Point<Pixels> {
        self.caret_point_with_affinity(offset, Affinity::Downstream)
    }

    /// Top of the caret at `offset` on the visual line named by `affinity`.
    pub(crate) fn caret_point_with_affinity(
        &self,
        offset: usize,
        affinity: Affinity,
    ) -> Point<Pixels> {
        if self.info.atomic || self.geometry.is_none() {
            return point(
                if offset == 0 { self.bounds.left() } else { self.bounds.right() },
                self.bounds.top(),
            );
        }
        self.geometry
            .as_ref()
            .expect("text leaf geometry")
            .position_for_caret(Caret {
                index: self.index(offset),
                affinity: caret_affinity(affinity),
            })
    }

    /// Closest model offset for a window point.
    pub(crate) fn offset_at(&self, at: Point<Pixels>) -> usize {
        if self.info.atomic || self.geometry.is_none() {
            return if at.x > self.bounds.center().x { self.info.len } else { 0 };
        }
        let geometry = self.geometry.as_ref().expect("text leaf geometry");
        geometry.index_for_position(at).min(self.info.len)
    }

    /// Closest caret position for a window point, keeping the visual line hit.
    pub(crate) fn position_at(&self, at: Point<Pixels>) -> BlockPosition {
        if self.info.atomic || self.geometry.is_none() {
            return BlockPosition::new(self.info.block, self.offset_at(at));
        }
        let caret = self
            .geometry
            .as_ref()
            .expect("text leaf geometry")
            .caret_for_position(at);
        BlockPosition {
            block: self.info.block,
            offset: caret.index.min(self.info.len),
            affinity: position_affinity(caret.affinity),
        }
    }

    /// The inline atom drawn under `at`, as its leaf byte range.
    pub(crate) fn atom_at(&self, at: Point<Pixels>) -> Option<Range<usize>> {
        self.geometry.as_ref()?.atom_at(at)
    }

    pub(crate) fn atom_bounds(&self, start: usize) -> Option<Bounds<Pixels>> {
        self.geometry.as_ref()?.atom_bounds(start)
    }

    /// Visual line boxes covering `range` in window coordinates (for directional
    /// pulse highlights and armed-structure outlines).
    pub(crate) fn range_rects(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
        if self.info.atomic || self.geometry.is_none() {
            return vec![self.bounds];
        }
        let line_h = self.line_height();
        let caret_h = self.caret_height();
        let y_pad = (line_h - caret_h) / 2.;
        if range.is_empty() {
            let p = self.caret_point(range.start);
            return vec![Bounds::new(point(p.x, p.y + y_pad), size(px(4.), caret_h))];
        }
        let p0 = self.caret_point_with_affinity(range.start, Affinity::Downstream);
        let p1 = self.caret_point_with_affinity(range.end, Affinity::Upstream);
        if (p1.y - p0.y).abs() < line_h * 0.5 {
            let left = p0.x.min(p1.x);
            let width = (p1.x - p0.x).abs().max(px(6.));
            return vec![Bounds::new(point(left, p0.y + y_pad), size(width, caret_h))];
        }
        let mut out = Vec::new();
        let first_w = (self.bounds.right() - p0.x).max(px(6.));
        out.push(Bounds::new(point(p0.x, p0.y + y_pad), size(first_w, caret_h)));
        let mut y = p0.y + line_h;
        while y + line_h * 0.5 < p1.y {
            out.push(Bounds::new(
                point(self.bounds.left(), y + y_pad),
                size(self.bounds.size.width.max(px(6.)), caret_h),
            ));
            y += line_h;
        }
        let last_w = (p1.x - self.bounds.left()).max(px(6.));
        out.push(Bounds::new(
            point(self.bounds.left(), p1.y + y_pad),
            size(last_w, caret_h),
        ));
        out
    }
}

/// The last complete frame's leaf geometry, in document order.
#[derive(Default)]
pub(crate) struct FrameLayout {
    pub(crate) leaves: Vec<LeafGeom>,
    pub(crate) index: HashMap<BlockId, usize>,
    /// Table bounds (union of its cells), for node selection by click.
    pub(crate) tables: Vec<(BlockId, Bounds<Pixels>)>,
    /// Reconstructed table grids (column / row boxes), see `layout_tables`.
    pub(crate) grids: Vec<TableGeom>,
    /// Cell boxes by cell id, for hit-testing between cells.
    pub(crate) cell_boxes: HashMap<BlockId, Bounds<Pixels>>,
    /// Visible viewport bounds for each scrolled table block.
    pub(crate) table_viewports: HashMap<BlockId, Bounds<Pixels>>,
    /// Owning table block for each cell leaf id.
    pub(crate) cell_table: HashMap<BlockId, BlockId>,
    /// Multi-column row bounds by `Columns` block id.
    pub(crate) columns_boxes: HashMap<BlockId, Bounds<Pixels>>,
    /// Individual column bounds by `Column` block id.
    pub(crate) column_boxes: HashMap<BlockId, Bounds<Pixels>>,
    /// Owning `Column` block id for each leaf inside a column.
    pub(crate) leaf_column: HashMap<BlockId, BlockId>,
    /// Owning `Columns` block id for each `Column` block id.
    pub(crate) column_parent: HashMap<BlockId, BlockId>,
    /// The editor's content area: tables span its width, while their cells'
    /// text bounds only cover the text.
    pub(crate) content: Option<Bounds<Pixels>>,
    /// Per-frame cached actionable block handle targets (built lazily once per frame).
    pub(crate) handle_targets_cache: RefCell<Option<Vec<super::state::BlockHandleTarget>>>,
}

impl FrameLayout {
    pub(crate) fn layout_html_tables(&mut self, tables: &HashMap<BlockId, super::html_table::Geometry>) {
        for (&table, layout) in tables {
            if layout.viewport.size.width <= px(0.) || layout.viewport.size.height <= px(0.) {
                continue;
            }
            let viewport = layout.viewport;
            self.tables.push((table, viewport));
            self.table_viewports.insert(table, viewport);
            self.grids.push(TableGeom {
                table,
                cols: layout.columns.clone(),
                rows: layout.rows.clone(),
                bounds: viewport,
            });
            for (&cell, bounds) in &layout.cells {
                self.cell_table.insert(cell, table);
                let visible = bounds.intersect(&viewport);
                if visible.size.width > px(0.) && visible.size.height > px(0.) {
                    self.cell_boxes.insert(cell, visible);
                }
            }
        }
    }

    pub(crate) fn layout_columns(
        &mut self,
        doc: &super::document::EditorDocument,
        columns_bounds: &HashMap<BlockId, Bounds<Pixels>>,
        col_bounds: &HashMap<BlockId, Bounds<Pixels>>,
    ) {
        self.columns_boxes.clear();
        self.column_boxes.clear();
        self.leaf_column.clear();
        self.column_parent.clear();
        if col_bounds.is_empty() && columns_bounds.is_empty() {
            return;
        }
        for (&id, &b) in columns_bounds {
            if b.size.width > px(0.) && b.size.height > px(0.) {
                self.columns_boxes.insert(id, b);
            }
        }
        for (&col_id, &b) in col_bounds {
            if b.size.width > px(0.) && b.size.height > px(0.) {
                self.column_boxes.insert(col_id, b);
                if let Some(parent) = doc.parent(col_id) {
                    self.column_parent.insert(col_id, parent);
                }
            }
        }
        for leaf in &self.leaves {
            let mut cur = leaf.info.block;
            while let Some(parent) = doc.parent(cur) {
                if self.column_boxes.contains_key(&parent) {
                    self.leaf_column.insert(leaf.info.block, parent);
                    break;
                }
                cur = parent;
            }
        }
    }

    pub(crate) fn column_bounds_for_block(&self, block: BlockId) -> Option<Bounds<Pixels>> {
        if let Some(&b) = self.column_boxes.get(&block) {
            return Some(b);
        }
        let col = self.leaf_column.get(&block)?;
        self.column_boxes.get(col).copied()
    }

    pub(crate) fn leaf(&self, block: BlockId) -> Option<&LeafGeom> {
        self.index.get(&block).map(|ix| &self.leaves[*ix])
    }

    pub(crate) fn table_viewport_for_block(&self, block: BlockId) -> Option<Bounds<Pixels>> {
        let table = self.cell_table.get(&block)?;
        self.table_viewports.get(table).copied()
    }

    pub(crate) fn caret_bounds(&self, pos: BlockPosition, width: Pixels) -> Option<Bounds<Pixels>> {
        let leaf = self.leaf(pos.block)?;
        let (line, h) = (leaf.line_height(), leaf.caret_height());
        let mut origin = leaf.caret_point_with_affinity(pos.offset, pos.affinity);
        // GPUI centres the glyphs in the line box: so does the caret.
        origin.y += (line - h) / 2.;
        Some(Bounds::new(origin, size(width, h)))
    }

    /// The table under a window point.
    /// Kept for the block handle (not built yet); clicks in a table place the caret.
    #[allow(dead_code)]
    pub(crate) fn table_at(&self, at: Point<Pixels>) -> Option<BlockId> {
        self.tables
            .iter()
            .find(|(_, bounds)| bounds.contains(&at))
            .map(|(id, _)| *id)
    }

    /// Nearest caret position to a window point.
    pub(crate) fn hit_test(&self, at: Point<Pixels>) -> Option<BlockPosition> {
        // Inside a table cell's box (padding and slack included): that
        // cell. Leaf bottoms are not monotonic across a table row whose
        // cells wrap to different heights, so the search below can miss.
        if let Some((cell, _)) = self.cell_boxes.iter().find(|(_, b)| b.contains(&at))
            && let Some(leaf) = self.leaf(*cell)
        {
            return Some(leaf.position_at(at));
        }
        if self.leaves.is_empty() {
            return None;
        }
        if !self.column_boxes.is_empty() {
            let horiz_dist = |b: Bounds<Pixels>, x: Pixels| {
                if x < b.left() {
                    b.left() - x
                } else if x > b.right() {
                    x - b.right()
                } else {
                    px(0.)
                }
            };
            let vert_dist = |b: Bounds<Pixels>, y: Pixels| {
                if y < b.top() {
                    b.top() - y
                } else if y > b.bottom() {
                    y - b.bottom()
                } else {
                    px(0.)
                }
            };
            // If pointer is inside a Columns container vertically, pick the column
            // under/nearest to `at.x` and hit-test strictly within that column's leaves.
            if let Some((&cols_id, _)) = self
                .columns_boxes
                .iter()
                .find(|(_, b)| at.y >= b.top() && at.y <= b.bottom())
            {
                let target_col = self
                    .column_boxes
                    .iter()
                    .filter(|(col_id, _)| self.column_parent.get(col_id) == Some(&cols_id))
                    .min_by(|(_, a), (_, b)| {
                        let da = (vert_dist(**a, at.y), horiz_dist(**a, at.x));
                        let db = (vert_dist(**b, at.y), horiz_dist(**b, at.x));
                        // Prefer horizontal containment first when side-by-side, else vertical (stacked).
                        let stacked = (a.left() - b.left()).abs() < px(4.);
                        if stacked {
                            da.0.partial_cmp(&db.0)
                                .unwrap_or(std::cmp::Ordering::Equal)
                                .then_with(|| da.1.partial_cmp(&db.1).unwrap_or(std::cmp::Ordering::Equal))
                        } else {
                            da.1.partial_cmp(&db.1)
                                .unwrap_or(std::cmp::Ordering::Equal)
                                .then_with(|| da.0.partial_cmp(&db.0).unwrap_or(std::cmp::Ordering::Equal))
                        }
                    })
                    .map(|(col_id, _)| *col_id);
                if let Some(col_id) = target_col {
                    if let Some(leaf) = self
                        .leaves
                        .iter()
                        .filter(|l| self.leaf_column.get(&l.info.block) == Some(&col_id))
                        .min_by(|a, b| {
                            let ba = a.bounds();
                            let bb = b.bounds();
                            vert_dist(ba, at.y)
                                .partial_cmp(&vert_dist(bb, at.y))
                                .unwrap_or(std::cmp::Ordering::Equal)
                                .then_with(|| {
                                    horiz_dist(ba, at.x)
                                        .partial_cmp(&horiz_dist(bb, at.x))
                                        .unwrap_or(std::cmp::Ordering::Equal)
                                })
                        })
                    {
                        return Some(leaf.position_at(at));
                    }
                }
            }
            // Outside any Columns box (or empty): scan leaves in 2D (vertical distance first, then horizontal).
            let leaf = self.leaves.iter().min_by(|a, b| {
                let ba = a.bounds();
                let bb = b.bounds();
                vert_dist(ba, at.y)
                    .partial_cmp(&vert_dist(bb, at.y))
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| {
                        horiz_dist(ba, at.x)
                            .partial_cmp(&horiz_dist(bb, at.x))
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
            })?;
            return Some(leaf.position_at(at));
        }
        let last = self.leaves.len().checked_sub(1)?;
        let ix = self
            .leaves
            .partition_point(|leaf| leaf.bounds().bottom() <= at.y)
            .min(last);
        let ix = self.nearest_in_band(ix, at.x);
        let leaf = &self.leaves[ix];
        Some(leaf.position_at(at))
    }

    /// Leaves side by side with `ix` (table cells in one row share a
    /// vertical band): the one horizontally nearest to `x`.
    fn nearest_in_band(&self, ix: usize, x: Pixels) -> usize {
        let band = self.leaves[ix].bounds();
        let col = self.leaf_column.get(&self.leaves[ix].info.block).copied();
        let overlaps = |i: usize| {
            if self.leaf_column.get(&self.leaves[i].info.block).copied() != col {
                return false;
            }
            let b = self.leaves[i].bounds();
            b.top() < band.bottom() && b.bottom() > band.top()
        };
        let mut lo = ix;
        while lo > 0 && overlaps(lo - 1) {
            lo -= 1;
        }
        let mut hi = ix;
        while hi + 1 < self.leaves.len() && overlaps(hi + 1) {
            hi += 1;
        }
        let distance = |i: usize| {
            let leaf = &self.leaves[i];
            let b = self
                .cell_boxes
                .get(&leaf.info.block)
                .copied()
                .unwrap_or_else(|| leaf.bounds());
            if x < b.left() {
                b.left() - x
            } else if x > b.right() {
                x - b.right()
            } else {
                px(0.)
            }
        };
        (lo..=hi)
            .min_by(|a, b| {
                distance(*a)
                    .partial_cmp(&distance(*b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap_or(ix)
    }

    /// One visual line above/below `pos`, keeping `x`.
    pub(crate) fn vertical(
        &self,
        pos: BlockPosition,
        x: Pixels,
        down: bool,
    ) -> Option<BlockPosition> {
        let ix = *self.index.get(&pos.block)?;
        let leaf = &self.leaves[ix];
        let caret = leaf.caret_point_with_affinity(pos.offset, pos.affinity);
        let lh = leaf.line_height();
        let y = if down {
            caret.y + lh * 1.5
        } else {
            caret.y - lh * 0.5
        };
        let bounds = leaf.bounds();
        if !leaf.info.atomic && y >= bounds.top() && y < bounds.bottom() {
            let next = leaf.position_at(point(x, y));
            // Code padding can still be inside the box after its last visual line.
            // A hit that maps back to the same caret must continue into the next block.
            if next != pos {
                return Some(next);
            }
        }
        let side_by_side = |i: usize| {
            let b = self.leaves[i].bounds();
            b.top() < bounds.bottom() && b.bottom() > bounds.top()
        };
        let cur_col = self.leaf_column.get(&pos.block).copied();
        let target_ix = if let Some(col_id) = cur_col {
            // Stay inside the current column first.
            let mut j = ix;
            let mut in_col = None;
            loop {
                j = if down {
                    if j + 1 < self.leaves.len() { j + 1 } else { break; }
                } else if let Some(prev) = j.checked_sub(1) {
                    prev
                } else {
                    break;
                };
                if self.leaf_column.get(&self.leaves[j].info.block) != Some(&col_id) {
                    continue;
                }
                if !side_by_side(j) {
                    in_col = Some(self.nearest_in_band(j, x));
                    break;
                }
            }
            if let Some(found) = in_col {
                found
            } else {
                // Exit this Columns container to the first leaf outside it.
                let cur_cols = self.column_parent.get(&col_id).copied();
                let mut k = ix;
                loop {
                    k = if down {
                        Some(k + 1).filter(|k| *k < self.leaves.len())?
                    } else {
                        k.checked_sub(1)?
                    };
                    let other_cols = self
                        .leaf_column
                        .get(&self.leaves[k].info.block)
                        .and_then(|c| self.column_parent.get(c))
                        .copied();
                    if other_cols != cur_cols {
                        break;
                    }
                }
                self.enter_vertical_target(k, x, down)
            }
        } else {
            let mut j = ix;
            loop {
                j = if down {
                    Some(j + 1).filter(|j| *j < self.leaves.len())?
                } else {
                    j.checked_sub(1)?
                };
                if !side_by_side(j) {
                    break;
                }
            }
            self.enter_vertical_target(j, x, down)
        };
        let next = &self.leaves[target_ix];
        let b = next.bounds();
        let y = if down {
            b.top() + next.line_height() / 2.
        } else {
            b.bottom() - next.line_height() / 2.
        };
        Some(next.position_at(point(x, y)))
    }

    fn enter_vertical_target(&self, j: usize, x: Pixels, down: bool) -> usize {
        if let Some(entered_col) = self.leaf_column.get(&self.leaves[j].info.block)
            && let Some(&entered_cols) = self.column_parent.get(entered_col)
        {
            let horiz_dist = |b: Bounds<Pixels>| {
                if x < b.left() {
                    b.left() - x
                } else if x > b.right() {
                    x - b.right()
                } else {
                    px(0.)
                }
            };
            if let Some((&best_col, _)) = self
                .column_boxes
                .iter()
                .filter(|(c, _)| self.column_parent.get(c) == Some(&entered_cols))
                .min_by(|(_, a), (_, b)| {
                    horiz_dist(**a)
                        .partial_cmp(&horiz_dist(**b))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
            {
                let mut indices = self
                    .leaves
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| self.leaf_column.get(&l.info.block) == Some(&best_col))
                    .map(|(idx, _)| idx);
                if let Some(idx) = if down { indices.next() } else { indices.next_back() } {
                    return self.nearest_in_band(idx, x);
                }
            }
        }
        self.nearest_in_band(j, x)
    }

    /// Start or end of the visual (soft-wrapped) line holding `pos`.
    pub(crate) fn line_edge(&self, pos: BlockPosition, end: bool) -> Option<BlockPosition> {
        let leaf = self.leaf(pos.block)?;
        let caret = leaf.caret_point_with_affinity(pos.offset, pos.affinity);
        let b = leaf.bounds();
        let x = if end {
            b.right() + px(10000.)
        } else {
            b.left() - px(1.)
        };
        let y = caret.y + leaf.line_height() / 2.;
        Some(leaf.position_at(point(x, y)))
    }
}

/// One table's laid-out grid, rebuilt from its cells' text geometry.
#[derive(Clone, Debug)]
pub(crate) struct TableGeom {
    pub(crate) table: BlockId,
    /// Column `(left, right)` edges, slack and divider included.
    pub(crate) cols: Vec<(Pixels, Pixels)>,
    /// Row `(top, bottom)` edges, padding included.
    pub(crate) rows: Vec<(Pixels, Pixels)>,
    /// The table's frame.
    pub(crate) bounds: Bounds<Pixels>,
}

/// A table as the layout pass needs it: cell ids by row and column aligns.
pub(crate) struct TableShape {
    pub(crate) table: BlockId,
    pub(crate) grid: Vec<Vec<BlockId>>,
    pub(crate) aligns: Vec<ColumnAlign>,
}

/// Cell box padding and rule widths of gpui-kit's table (`px_3`, `py(7)`,
/// `border_r_1` between columns, `border_1` frame).
const CELL_PAD_Y: f32 = 7.;
const RULE: f32 = 1.;

impl FrameLayout {
    /// Rebuild each table's column and row boxes from where its cells'
    /// text was laid out (D20 follow-up). gpui-kit lays a column out as
    /// `[lead slack][cell: px_3 + text + px_3][trail slack + divider]`, the
    /// slack split by the column alignment (Left: after, Centre: both
    /// sides, Right: before) and sized in proportion to the cell width.
    /// The text element of a cell is the cell's content box, so its left
    /// edge plus the alignment's slack share gives the column edge; the
    /// one unknown, slack per pixel of cell, comes from the gaps between
    /// neighbouring cells. Also records each cell's alignment.
    pub(crate) fn layout_tables(
        &mut self,
        shapes: &[TableShape],
        pad_x: Pixels,
        content_right: Option<Pixels>,
        viewports: &HashMap<BlockId, Bounds<Pixels>>,
    ) {
        self.grids.clear();
        self.cell_boxes.clear();
        self.cell_table.clear();
        self.table_viewports = viewports.clone();
        for shape in shapes {
            for row in &shape.grid {
                for (c, cell) in row.iter().enumerate() {
                    self.cell_table.insert(*cell, shape.table);
                    let align = shape.aligns.get(c).copied().unwrap_or_default();
                    if let Some(ix) = self.index.get(cell) {
                        self.leaves[*ix].align = align;
                    }
                }
            }
            let cols = shape.grid.iter().map(Vec::len).max().unwrap_or(0);
            // Each column's content box (left, width): its widest text element.
            let mut elems: Vec<Option<(Pixels, Pixels)>> = vec![None; cols];
            for row in &shape.grid {
                for (c, cell) in row.iter().enumerate() {
                    if let Some(leaf) = self.leaf(*cell) {
                        let b = leaf.bounds();
                        if elems[c].is_none_or(|(_, w)| b.size.width > w) {
                            elems[c] = Some((b.left(), b.size.width));
                        }
                    }
                }
            }
            let Some(elems) = elems.into_iter().collect::<Option<Vec<_>>>() else {
                continue;
            };
            if elems.is_empty() {
                continue;
            }
            let share = |c: usize| match shape.aligns.get(c).copied().unwrap_or_default() {
                ColumnAlign::Center => (0.5, 0.5),
                ColumnAlign::Right => (1., 0.),
                _ => (0., 1.),
            };
            let cell_w = |c: usize| elems[c].1 + pad_x * 2.;
            let rule = px(RULE);
            // Slack per pixel of cell width, from the first informative gap.
            let mut k: Option<f32> = None;
            for c in 0..cols.saturating_sub(1) {
                let gap = (elems[c + 1].0 - pad_x) - (elems[c].0 + elems[c].1 + pad_x) - rule;
                let denom =
                    share(c).1 * f32::from(cell_w(c)) + share(c + 1).0 * f32::from(cell_w(c + 1));
                if denom > 0. {
                    k = Some((f32::from(gap) / denom).max(0.));
                    break;
                }
            }
            if k.is_none()
                && let Some(right) = content_right
            {
                let last = cols - 1;
                let gap = (right - rule) - (elems[last].0 + elems[last].1 + pad_x);
                let denom = share(last).1 * f32::from(cell_w(last));
                if denom > 0. {
                    k = Some((f32::from(gap) / denom).max(0.));
                }
            }
            let k = k.unwrap_or(0.);
            let mut col_spans: Vec<(Pixels, Pixels)> = (0..cols)
                .map(|c| {
                    let (lead, trail) = share(c);
                    let slack = cell_w(c) * k;
                    let left = elems[c].0 - pad_x - slack * lead;
                    let right = elems[c].0 + elems[c].1 + pad_x + slack * trail;
                    let right = if c + 1 < cols { right + rule } else { right };
                    (left, right)
                })
                .collect();
            for c in 0..cols.saturating_sub(1) {
                let (right, next_left) = (col_spans[c].1, col_spans[c + 1].0);
                if (right - next_left).abs() > px(0.5) {
                    let mid = (right + next_left) / 2.;
                    col_spans[c].1 = mid;
                    col_spans[c + 1].0 = mid;
                }
            }
            let pad_y = px(CELL_PAD_Y);
            let row_spans: Vec<(Pixels, Pixels)> = shape
                .grid
                .iter()
                .enumerate()
                .filter_map(|(r, row)| {
                    let bounds: Vec<Bounds<Pixels>> = row
                        .iter()
                        .filter_map(|c| self.leaf(*c).map(|l| l.bounds()))
                        .collect();
                    let top = bounds.iter().map(|b| b.top()).reduce(|a, b| a.min(b))?;
                    let bottom = bounds.iter().map(|b| b.bottom()).reduce(|a, b| a.max(b))?;
                    let last = r + 1 == shape.grid.len();
                    Some((
                        top - pad_y,
                        bottom + pad_y + if last { px(0.) } else { rule },
                    ))
                })
                .collect();
            if row_spans.len() != shape.grid.len() {
                continue;
            }
            let viewport = viewports.get(&shape.table).copied();
            for (r, row) in shape.grid.iter().enumerate() {
                for (c, cell) in row.iter().enumerate() {
                    let (l, rt) = col_spans[c];
                    let (t, b) = row_spans[r];
                    let cell_bounds = Bounds::from_corners(point(l, t), point(rt, b));
                    let visible = match viewport {
                        Some(vp) => cell_bounds.intersect(&vp),
                        None => cell_bounds,
                    };
                    if visible.size.width > px(0.) && visible.size.height > px(0.) {
                        self.cell_boxes.insert(*cell, visible);
                    }
                }
            }
            let (l, r) = (col_spans[0].0, col_spans[cols - 1].1);
            let (t, b) = (row_spans[0].0, row_spans[row_spans.len() - 1].1);
            let raw_bounds = Bounds::from_corners(point(l - rule, t - rule), point(r + rule, b + rule));
            let bounds = match viewport {
                Some(vp) => {
                    let vis_left = raw_bounds.left().max(vp.left());
                    let vis_right = raw_bounds.right().min(vp.right()).max(vis_left);
                    Bounds::from_corners(
                        point(vis_left, raw_bounds.top()),
                        point(vis_right, raw_bounds.bottom()),
                    )
                }
                None => raw_bounds,
            };
            self.grids.push(TableGeom {
                table: shape.table,
                cols: col_spans,
                rows: row_spans,
                bounds,
            });
        }
    }
}
