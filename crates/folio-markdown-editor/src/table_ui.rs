//! Table hover controls:
//! - Dashed `+` insertion areas along the bottom/right edges and between rows/columns;
//! - Row/column grips: click (or right-click) opens a compact icon pill (row: delete;
//!   column: left/center/right align + delete) without selecting cell text; dragging
//!   past threshold reorders the row or column with a quiet source veil + drop line.

use std::time::Duration;
use gpui::prelude::FluentBuilder as _;

use folio_ui::FolioTooltipExt as _;
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, Entity, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, Task, Window,
    div, point, px, size,
};
use gpui_kit::{
    base::text::editor_host::ColumnAlign,
    component::{
        ActiveTheme as _, Icon, IconName, Sizable as _,
        button::{Button, ButtonVariants},
    },
};

use super::{
    document::EditorDocument,
    id::BlockId,
    state::BlockEditorState,
    table::{TableEdit, TableLine},
};

/// Extra reach around a table where its grips still show.
const REACH: f32 = 28.;
/// Row grips sit this far left of the table frame. The whole table is
/// selected / dragged by its separate corner handle (`table_handles`).
const ROW_GRIP_X: f32 = 8.;
/// Pointer movement threshold before a press on a table grip becomes a reorder drag.
const TABLE_DRAG_SLOP: f32 = 4.;
/// Hitbox dilation around dashed `+` add areas.
pub(crate) const TABLE_ADD_HIT_DILATE: f32 = 2.;

const ICON_ALIGN_LEFT: &[u8] = include_bytes!("../assets/icons/text-align-start.svg");
const ICON_ALIGN_CENTER: &[u8] = include_bytes!("../assets/icons/text-align-center.svg");
const ICON_ALIGN_RIGHT: &[u8] = include_bytes!("../assets/icons/text-align-end.svg");
const ICON_TRASH: &[u8] = include_bytes!("../assets/icons/trash-2.svg");
const ICON_MAXIMIZE_2: &[u8] = include_bytes!("../assets/icons/maximize-2.svg");

fn svg_icon(svg: &[u8]) -> Icon {
    Icon::default().data(svg).w(px(14.)).h(px(14.))
}

/// The open compact grip action pill.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TableMenu {
    pub(crate) table: BlockId,
    pub(crate) line: TableLine,
    /// Window point the pill hangs from (above the column grip or left/beside the row grip).
    pub(crate) at: Point<Pixels>,
}

/// One action entry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MenuItem {
    Edit(TableEdit),
}

/// Which row/column insertion boundary an add area represents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TableAddKind {
    Row(usize),
    Column(usize),
}

/// One visible dashed `+` insertion area around or between table lines.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TableAddArea {
    pub(crate) table: BlockId,
    pub(crate) kind: TableAddKind,
    pub(crate) bounds: Bounds<Pixels>,
    /// Optional dashed guide hairline drawn across the table for between-line inserts.
    pub(crate) guide: Option<Bounds<Pixels>>,
    /// Compact gutter/edge pill vs centered bottom pill (`+` with opaque backing).
    pub(crate) compact: bool,
}

/// An armed or active drag of a row or column grip to reorder lines.
#[derive(Clone, Debug)]
pub(crate) struct TableLineDrag {
    pub(crate) table: BlockId,
    pub(crate) line: TableLine,
    pub(crate) grip: Bounds<Pixels>,
    pub(crate) start: Point<Pixels>,
    pub(crate) current: Point<Pixels>,
    pub(crate) follower: folio_ui::PointerFollower,
    pub(crate) started_at: Option<std::time::Instant>,
    pub(crate) active: bool,
    pub(crate) outside: bool,
    /// Insertion boundary index (`0..=rows` or `0..=cols`).
    pub(crate) slot: usize,
}

/// Post-release settle feedback for a reordered or cancelled table row/column drag.
#[derive(Clone, Debug)]
pub(crate) struct TableLineDropSettle {
    pub(crate) table: BlockId,
    pub(crate) line: TableLine,
    /// Card bounds at the moment of release (for smooth snap-in ghost).
    pub(crate) release_bounds: Bounds<Pixels>,
    pub(crate) started_at: std::time::Instant,
}

/// Snapshot of a floating row/column preview card while dragging.
pub(crate) struct TableLineDragCard {
    pub(crate) table: BlockId,
    pub(crate) origin: Point<Pixels>,
    pub(crate) size: gpui::Size<Pixels>,
    pub(crate) is_row: bool,
    pub(crate) is_header: bool,
    /// `(cell_span, row_ix, col_ix)` for each cell along the row (widths) or column (heights).
    pub(crate) cells: Vec<(Pixels, usize, usize)>,
    pub(crate) lift: f32,
}

impl BlockEditorState {
    /// The grips to show for the pointer at `at`: the hovered column's grip
    /// above its header cell and the hovered row's grip at its left edge.
    pub fn table_grips_at(&self, at: Point<Pixels>) -> Vec<(BlockId, TableLine, Bounds<Pixels>)> {
        let frame = self.frame.borrow();
        let mut out = Vec::new();
        for g in &frame.grids {
            let b = g.bounds;
            let reach = px(REACH);
            if at.x < b.left() - reach
                || at.x >= b.right() + px(8.)
                || at.y < b.top() - reach
                || at.y >= b.bottom() + px(8.)
            {
                continue;
            }
            let x = at.x.clamp(b.left(), b.right() - px(1.));
            let y = at.y.clamp(b.top(), b.bottom() - px(1.));
            let col = g
                .cols
                .iter()
                .position(|(l, r)| x >= *l && x < *r)
                .or_else(|| (x >= b.right() - px(2.)).then(|| g.cols.len() - 1))
                .or_else(|| (x < g.cols[0].0).then_some(0));
            if let Some(c) = col {
                let (l, r) = g.cols[c];
                let vis_l = l.max(b.left());
                let vis_r = r.min(b.right());
                if vis_r > vis_l {
                    let mid = (vis_l + vis_r) / 2.;
                    out.push((
                        g.table,
                        TableLine::Column(c),
                        Bounds::new(point(mid - px(8.), b.top() - px(8.)), size(px(16.), px(4.))),
                    ));
                }
            }
            let row = g
                .rows
                .iter()
                .position(|(t, bt)| y >= *t && y < *bt)
                .or_else(|| (y >= b.bottom() - px(2.)).then(|| g.rows.len() - 1))
                .or_else(|| (y < g.rows[0].0).then_some(0));
            if let Some(r) = row {
                let (t, bt) = g.rows[r];
                let h = px(16.).min(bt - t);
                let mid = (t + bt) / 2.;
                out.push((
                    g.table,
                    TableLine::Row(r),
                    Bounds::new(
                        point(b.left() - px(ROW_GRIP_X), mid - h / 2.),
                        size(px(4.), h),
                    ),
                ));
            }
            break;
        }
        out
    }

    /// The grip under `at`, if the pointer is on one (a little slack).
    pub(crate) fn table_grip_hit(
        &self,
        at: Point<Pixels>,
    ) -> Option<(BlockId, TableLine, Bounds<Pixels>)> {
        self.table_grips_at(at).into_iter().find(|(_, line, b)| {
            let slack = match line {
                TableLine::Row(_) => Bounds::new(
                    point(b.left() - px(4.), b.top() - px(3.)),
                    size(b.size.width + px(6.), b.size.height + px(6.)),
                ),
                TableLine::Column(_) => b.dilate(px(5.)),
            };
            slack.contains(&at)
        })
    }

    /// Open the compact action pill for `line` of `table` without selecting cell text.
    /// Markdown header row (`Row(0)`) has no pill actions (dragging still reorders it).
    pub fn open_table_menu(
        &mut self,
        table: BlockId,
        line: TableLine,
        grip: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let is_html = matches!(
            self.model.doc.kind(table),
            Some(super::kind::BlockKindData::HtmlTable(_))
        );
        if !is_html && line == TableLine::Row(0) {
            self.table_menu = None;
            cx.notify();
            return;
        }
        let at = match line {
            TableLine::Column(_) => point(grip.center().x - px(56.), grip.top() - px(36.)),
            TableLine::Row(_) => point(grip.left() - px(34.), grip.center().y - px(15.)),
        };
        self.table_menu = Some(TableMenu { table, line, at });
        cx.notify();
    }

    /// Open the pill of `line` of `table` (for tests and hosts that drive it directly).
    pub fn open_table_menu_for(&mut self, table: BlockId, line: TableLine, cx: &mut Context<Self>) {
        let grip = self
            .frame
            .borrow()
            .tables
            .iter()
            .find(|(t, _)| *t == table)
            .map(|(_, b)| *b)
            .unwrap_or_default();
        self.open_table_menu(table, line, grip, cx);
    }

    pub fn table_menu_anchor(&self) -> Option<Point<Pixels>> {
        self.table_menu.as_ref().map(|m| m.at)
    }

    pub fn table_menu_open(&self) -> bool {
        self.table_menu.is_some()
    }

    pub(crate) fn close_table_menu(&mut self, cx: &mut Context<Self>) {
        if self.table_menu.take().is_some() {
            cx.notify();
        }
    }

    /// Whether an action applies to the currently open grip pill.
    pub(crate) fn table_menu_item_state(&self, item: MenuItem) -> Result<(), &'static str> {
        let Some(menu) = &self.table_menu else {
            return Err("no menu");
        };
        if matches!(
            self.model.doc.kind(menu.table),
            Some(super::kind::BlockKindData::HtmlTable(_))
        ) {
            return match item {
                MenuItem::Edit(TableEdit::SetColumnAlign(_)) => Err("HTML 表格保留单元格的对齐属性"),
                _ => Ok(()),
            };
        }
        match (menu.line, item) {
            (TableLine::Row(0), MenuItem::Edit(TableEdit::RemoveRow)) => Err("表头行不可删除"),
            _ => Ok(()),
        }
    }

    /// The current alignment of the pill's column.
    pub(crate) fn table_menu_align(&self) -> Option<ColumnAlign> {
        let menu = self.table_menu.as_ref()?;
        let TableLine::Column(c) = menu.line else {
            return None;
        };
        match self.model.doc.kind(menu.table) {
            Some(super::kind::BlockKindData::Table { aligns }) => {
                Some(aligns.get(c).copied().unwrap_or_default())
            }
            _ => None,
        }
    }

    /// Run a pill action directly on its row / column (one undo step) without
    /// selecting cell text. Alignment keeps the pill open so toggles preview live.
    pub fn table_menu_action(&mut self, edit: TableEdit, cx: &mut Context<Self>) {
        let Some(menu) = self.table_menu.clone() else {
            return;
        };
        if self.table_menu_item_state(MenuItem::Edit(edit)).is_err() {
            return;
        }
        self.end_composition();
        self.model.break_coalescing();
        if matches!(
            self.model.doc.kind(menu.table),
            Some(super::kind::BlockKindData::HtmlTable(_))
        ) {
            self.edit_html_table_line(menu.table, menu.line, edit, cx);
        } else {
            let table = menu.table;
            match (menu.line, edit) {
                (TableLine::Row(r), TableEdit::RemoveRow) => {
                    self.edit(
                        super::transaction::EditOrigin::Command("table_remove_row"),
                        |model| model.remove_table_row(table, r).map(|_| ()),
                        cx,
                    );
                }
                (TableLine::Column(c), TableEdit::RemoveColumn) => {
                    self.edit(
                        super::transaction::EditOrigin::Command("table_remove_column"),
                        |model| model.remove_table_column(table, c).map(|_| ()),
                        cx,
                    );
                }
                (TableLine::Column(c), TableEdit::SetColumnAlign(align)) => {
                    self.edit(
                        super::transaction::EditOrigin::Command("table_align_column"),
                        |model| model.set_table_column_align(table, c, align).map(|_| ()),
                        cx,
                    );
                }
                (TableLine::Row(r), TableEdit::AddRowAbove) => {
                    self.edit(
                        super::transaction::EditOrigin::Command("table_insert_row"),
                        |model| model.insert_table_row_at(table, r).map(|_| ()),
                        cx,
                    );
                }
                (TableLine::Row(r), TableEdit::AddRowBelow) => {
                    self.edit(
                        super::transaction::EditOrigin::Command("table_insert_row"),
                        |model| model.insert_table_row_at(table, r + 1).map(|_| ()),
                        cx,
                    );
                }
                (TableLine::Column(c), TableEdit::AddColumnLeft) => {
                    self.edit(
                        super::transaction::EditOrigin::Command("table_insert_column"),
                        |model| model.insert_table_column_at(table, c).map(|_| ()),
                        cx,
                    );
                }
                (TableLine::Column(c), TableEdit::AddColumnRight) => {
                    self.edit(
                        super::transaction::EditOrigin::Command("table_insert_column"),
                        |model| model.insert_table_column_at(table, c + 1).map(|_| ()),
                        cx,
                    );
                }
                _ => {}
            }
        }
        self.model.break_coalescing();
        if !matches!(edit, TableEdit::SetColumnAlign(_)) {
            self.table_menu = None;
        }
        // Table actions keep the existing caret and menu location. The generic
        // edit path marks the selection for reveal, which makes a row/column
        // action pull the document viewport upward after the table reflows.
        self.reveal.set(false);
        self.scroll_glide.borrow_mut().cancel();
        cx.notify();
    }

    /// Subtle visual highlight bounds for the row or column whose grip pill is open.
    pub(crate) fn highlighted_table_line_bounds(&self) -> Option<Bounds<Pixels>> {
        let menu = self.table_menu.as_ref()?;
        let frame = self.frame.borrow();
        let g = frame.grids.iter().find(|g| g.table == menu.table)?;
        let b = g.bounds;
        match menu.line {
            TableLine::Row(r) => {
                let (t, bt) = *g.rows.get(r)?;
                Some(Bounds::from_corners(point(b.left(), t), point(b.right(), bt)))
            }
            TableLine::Column(c) => {
                let (l, r) = *g.cols.get(c)?;
                Some(Bounds::from_corners(point(l, b.top()), point(r, b.bottom())))
            }
        }
    }

    /// Dashed `+` insertion areas visible for the pointer at `at`:
    /// - bottom centered pill (`+`) when near or over the table's foot;
    /// - right edge bar (`+`) when near or over the table's right side;
    /// - between-row `+` pill in the left gutter when near an internal row boundary;
    /// - between-column `+` pill in the top gutter when near an internal column boundary.
    pub(crate) fn table_add_areas_at(&self, at: Point<Pixels>) -> Vec<TableAddArea> {
        if self.readonly
            || self.table_menu.is_some()
            || self.table_line_drag.as_ref().is_some_and(|d| d.active)
        {
            return Vec::new();
        }
        let frame = self.frame.borrow();
        let mut out = Vec::new();
        for g in &frame.grids {
            let b = g.bounds;
            if g.rows.is_empty() || g.cols.is_empty() {
                continue;
            }
            if at.x < b.left() - px(32.)
                || at.x > b.right() + px(32.)
                || at.y < b.top() - px(32.)
                || at.y > b.bottom() + px(32.)
            {
                continue;
            }
            // Bottom centered pill: append a new row below the table without
            // intruding into the text block immediately underneath.
            let near_bottom = at.x >= b.left() - px(4.)
                && at.x <= b.right() + px(4.)
                && at.y >= b.bottom() - px(12.)
                && at.y <= b.bottom() + px(14.);
            if near_bottom {
                let pill_w = px(28.).min(b.size.width);
                let pill_h = px(18.);
                let pill_x = b.left() + (b.size.width - pill_w) / 2.;
                out.push(TableAddArea {
                    table: g.table,
                    kind: TableAddKind::Row(g.rows.len()),
                    bounds: Bounds::new(
                        point(pill_x, b.bottom() - px(6.)),
                        size(pill_w, pill_h),
                    ),
                    guide: Some(Bounds::new(
                        point(b.left(), b.bottom() - px(1.)),
                        size(b.size.width, px(2.)),
                    )),
                    compact: false,
                });
            }
            // Right edge bar: append a new column beside the table.
            let near_right = at.y >= b.top() - px(4.)
                && at.y <= b.bottom() + px(4.)
                && at.x >= b.right() - px(14.)
                && at.x <= b.right() + px(28.);
            if near_right {
                out.push(TableAddArea {
                    table: g.table,
                    kind: TableAddKind::Column(g.cols.len()),
                    bounds: Bounds::new(
                        point(b.right() + px(4.), b.top()),
                        size(px(22.), b.size.height),
                    ),
                    guide: None,
                    compact: true,
                });
            }
            // Left gutter between two rows: insert row between them.
            if at.x >= b.left() - px(30.) && at.x <= b.left() + px(6.) {
                for r in 1..g.rows.len() {
                    let y = g.rows[r].0;
                    if (at.y - y).abs() <= px(7.) {
                        out.push(TableAddArea {
                            table: g.table,
                            kind: TableAddKind::Row(r),
                            bounds: Bounds::new(
                                point(b.left() - px(24.), y - px(8.)),
                                size(px(16.), px(16.)),
                            ),
                            guide: Some(Bounds::new(
                                point(b.left(), y - px(1.)),
                                size(b.size.width, px(2.)),
                            )),
                            compact: true,
                        });
                        break;
                    }
                }
            }
            // Top gutter between two columns: insert column between them.
            if at.y >= b.top() - px(18.) && at.y <= b.top() + px(6.) {
                for c in 1..g.cols.len() {
                    let x = g.cols[c].0;
                    if (at.x - x).abs() <= px(7.) {
                        out.push(TableAddArea {
                            table: g.table,
                            kind: TableAddKind::Column(c),
                            bounds: Bounds::new(
                                point(x - px(7.), b.top() - px(14.)),
                                size(px(14.), px(14.)),
                            ),
                            guide: Some(Bounds::new(
                                point(x - px(1.), b.top()),
                                size(px(2.), b.size.height),
                            )),
                            compact: true,
                        });
                        break;
                    }
                }
            }
            break;
        }
        out
    }

    pub(crate) fn table_add_area_hit(&self, at: Point<Pixels>) -> Option<TableAddArea> {
        self.table_add_areas_at(at)
            .into_iter()
            .find(|area| area.bounds.dilate(px(TABLE_ADD_HIT_DILATE)).contains(&at))
    }

    pub(crate) fn click_table_add_area(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(area) = self.table_add_area_hit(at) else {
            return false;
        };
        self.end_composition();
        self.close_table_menu(cx);
        self.model.break_coalescing();
        let table = area.table;
        match area.kind {
            TableAddKind::Row(index) => {
                self.edit(
                    super::transaction::EditOrigin::Command("table_insert_row"),
                    |model| model.insert_table_row_at(table, index).map(|_| ()),
                    cx,
                );
            }
            TableAddKind::Column(index) => {
                self.edit(
                    super::transaction::EditOrigin::Command("table_insert_column"),
                    |model| model.insert_table_column_at(table, index).map(|_| ()),
                    cx,
                );
            }
        }
        self.model.break_coalescing();
        true
    }

    /// Arm a press on a row/column grip without selecting cell text:
    /// a short click opens the compact action pill on mouse-up; dragging past
    /// threshold reorders that row or column.
    pub(crate) fn arm_table_line_drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some((table, line, grip)) = self.table_grip_hit(at) else {
            return false;
        };
        if matches!(
            self.model.doc.kind(table),
            Some(super::kind::BlockKindData::HtmlTable(_))
        ) {
            self.open_table_menu(table, line, grip, cx);
            return true;
        }
        self.end_composition();
        self.close_table_menu(cx);
        let slot = match line {
            TableLine::Row(r) => r,
            TableLine::Column(c) => c,
        };
        let now = std::time::Instant::now();
        self.table_line_drag = Some(TableLineDrag {
            table,
            line,
            grip,
            start: at,
            current: at,
            follower: folio_ui::PointerFollower::new(at, now),
            started_at: None,
            active: false,
            outside: false,
            slot,
        });
        cx.notify();
        true
    }

    pub(crate) fn right_click_table_grip(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some((table, line, grip)) = self.table_grip_hit(at) else {
            return false;
        };
        self.table_line_drag = None;
        self.open_table_menu(table, line, grip, cx);
        true
    }

    pub(crate) fn move_table_line_drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.table_line_drag.as_mut() else {
            return false;
        };
        let now = std::time::Instant::now();
        if !drag.active {
            let dx = (at.x - drag.start.x).abs();
            let dy = (at.y - drag.start.y).abs();
            if dx.max(dy) < px(TABLE_DRAG_SLOP) {
                return true;
            }
            drag.active = true;
            drag.started_at = Some(now);
            drag.follower = folio_ui::PointerFollower::new(at, now);
            self.table_line_drop_settle = None;
            self.table_drop_indicator.borrow_mut().reset();
        }
        let drag = self.table_line_drag.as_mut().expect("table_line_drag active");
        drag.current = at;
        drag.follower.set_target(at);
        let table = drag.table;
        let line = drag.line;
        let (outside, slot) = self
            .frame
            .borrow()
            .grids
            .iter()
            .find(|g| g.table == table)
            .map(|g| {
                let out = folio_ui::is_outside_cancel_bounds(
                    at,
                    g.bounds,
                    px(folio_ui::CANCEL_OUTSIDE_MARGIN_PX),
                );
                let next_slot = if out {
                    drag.slot
                } else {
                    match line {
                        TableLine::Row(_) => g
                            .rows
                            .iter()
                            .filter(|(t, bt)| (*t + *bt) / 2. < at.y)
                            .count(),
                        TableLine::Column(_) => g
                            .cols
                            .iter()
                            .filter(|(l, r)| (*l + *r) / 2. < at.x)
                            .count(),
                    }
                };
                (out, next_slot)
            })
            .unwrap_or((false, drag.slot));
        drag.outside = outside;
        drag.slot = slot;
        cx.notify();
        true
    }

    pub(crate) fn step_table_line_drag_follower(
        &mut self,
        now: std::time::Instant,
        reduce_motion: bool,
    ) -> Option<(Point<Pixels>, bool)> {
        let drag = self.table_line_drag.as_mut().filter(|d| d.active)?;
        Some(drag.follower.step(now, reduce_motion))
    }

    pub(crate) fn finish_table_line_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.table_line_drag.take() else {
            return false;
        };
        if !drag.active {
            self.open_table_menu(drag.table, drag.line, drag.grip, cx);
            return true;
        }
        let release_bounds = self
            .table_line_drag_card_for(&drag, false)
            .map(|c| Bounds::new(c.origin, c.size));
        if drag.outside {
            if let Some(release_bounds) = release_bounds {
                self.table_line_drop_settle = Some(TableLineDropSettle {
                    table: drag.table,
                    line: drag.line,
                    release_bounds,
                    started_at: std::time::Instant::now(),
                });
            }
            cx.notify();
            return true;
        }
        let before_rev = self.model.structure_revision();
        let landed_line = match drag.line {
            TableLine::Row(from) => {
                let target = if drag.slot > from { drag.slot - 1 } else { drag.slot };
                TableLine::Row(target)
            }
            TableLine::Column(from) => {
                let target = if drag.slot > from { drag.slot - 1 } else { drag.slot };
                TableLine::Column(target)
            }
        };
        self.model.break_coalescing();
        match drag.line {
            TableLine::Row(from) => {
                self.edit(
                    super::transaction::EditOrigin::Command("table_move_row"),
                    |model| model.move_table_row(drag.table, from, drag.slot).map(|_| ()),
                    cx,
                );
            }
            TableLine::Column(from) => {
                self.edit(
                    super::transaction::EditOrigin::Command("table_move_column"),
                    |model| model.move_table_column(drag.table, from, drag.slot).map(|_| ()),
                    cx,
                );
            }
        }
        self.model.break_coalescing();
        // Mouse drag happens inside the current viewport; do not snap back to an offscreen caret.
        self.reveal.set(false);
        let moved = self.model.structure_revision() != before_rev;
        if let Some(release_bounds) = release_bounds {
            self.table_line_drop_settle = Some(TableLineDropSettle {
                table: drag.table,
                line: if moved { landed_line } else { drag.line },
                release_bounds,
                started_at: std::time::Instant::now(),
            });
        }
        cx.notify();
        true
    }

    pub(crate) fn cancel_table_interactions(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(drag) = self.table_line_drag.take() {
            if drag.active
                && let Some(card) = self.table_line_drag_card_for(&drag, false)
            {
                self.table_line_drop_settle = Some(TableLineDropSettle {
                    table: drag.table,
                    line: drag.line,
                    release_bounds: Bounds::new(card.origin, card.size),
                    started_at: std::time::Instant::now(),
                });
            }
            cx.notify();
            true
        } else {
            false
        }
    }

    pub(crate) fn table_line_drag_lift(&self, reduce_motion: bool) -> (f32, bool) {
        let Some(started) = self
            .table_line_drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|d| d.started_at)
        else {
            return (1., false);
        };
        if reduce_motion {
            return (1., false);
        }
        folio_ui::lift_pop_curve(started.elapsed().as_secs_f32())
    }

    pub(crate) fn table_line_drag_card(&self, reduce_motion: bool) -> Option<TableLineDragCard> {
        let drag = self.table_line_drag.as_ref().filter(|d| d.active)?;
        self.table_line_drag_card_for(drag, reduce_motion)
    }

    fn table_line_drag_card_for(
        &self,
        drag: &TableLineDrag,
        reduce_motion: bool,
    ) -> Option<TableLineDragCard> {
        let frame = self.frame.borrow();
        let g = frame.grids.iter().find(|g| g.table == drag.table)?;
        let b = g.bounds;
        let lift = if reduce_motion {
            1.
        } else {
            drag.started_at
                .map(|t0| folio_ui::lift_pop_curve(t0.elapsed().as_secs_f32()).0)
                .unwrap_or(1.)
        };
        let pointer = drag.follower.current();
        match drag.line {
            TableLine::Row(from) => {
                let (t, bt) = *g.rows.get(from)?;
                let h = (bt - t).max(px(28.));
                let scale = 1.0 - (1.0 - folio_ui::VERTICAL_LIFT_SCALE) * lift.clamp(0.0, 1.0);
                let grab_y = (drag.start.y - t).clamp(px(0.), h);
                let y = pointer.y - grab_y * scale;
                let x = b.left() + px(folio_ui::VERTICAL_LIFT_SIDE_OFFSET_PX * lift);
                let cells = g
                    .cols
                    .iter()
                    .enumerate()
                    .map(|(c, (l, r))| (((*r - *l).max(px(24.))) * scale, from, c))
                    .collect();
                Some(TableLineDragCard {
                    table: drag.table,
                    origin: point(x, y),
                    size: size((b.size.width.max(px(64.))) * scale, h * scale),
                    is_row: true,
                    is_header: from == 0,
                    cells,
                    lift,
                })
            }
            TableLine::Column(from) => {
                let (l, r) = *g.cols.get(from)?;
                let w = (r - l).max(px(48.));
                let grab_x = (drag.start.x - l).clamp(px(0.), w);
                let x = pointer.x - grab_x;
                let h = b.size.height.min(px(360.)).max(px(32.));
                let mut acc_h = px(0.);
                let mut cells = Vec::new();
                for (r_ix, (rt, rbt)) in g.rows.iter().enumerate() {
                    let rh = (*rbt - *rt).max(px(26.));
                    if acc_h >= h {
                        break;
                    }
                    cells.push((rh, r_ix, from));
                    acc_h += rh;
                }
                Some(TableLineDragCard {
                    table: drag.table,
                    origin: point(x, b.top() - px(folio_ui::HORIZONTAL_LIFT_TOP_OFFSET_PX * lift)),
                    size: size(w, h),
                    is_row: false,
                    is_header: false,
                    cells,
                    lift,
                })
            }
        }
    }

    /// Returns `(interpolated_card, target_bounds, remaining_0_to_1)` while a
    /// released table row/column springs smoothly into its landed (or original) slot.
    /// Returns `Some(None)` when the animation has finished and can be cleared.
    pub(crate) fn table_line_settle_card(
        &self,
        reduce_motion: bool,
    ) -> Option<Option<(TableLineDragCard, Bounds<Pixels>, f32)>> {
        let settle = self.table_line_drop_settle.as_ref()?;
        if reduce_motion {
            return Some(None);
        }
        let elapsed_secs = settle.started_at.elapsed().as_secs_f32();
        let (spring_p, active) = folio_ui::spring_settle_progress(elapsed_secs);
        if !active {
            return Some(None);
        }
        let frame = self.frame.borrow();
        let g = frame.grids.iter().find(|g| g.table == settle.table)?;
        let b = g.bounds;
        let remaining = (1. - spring_p).clamp(0., 1.);
        match settle.line {
            TableLine::Row(r) => {
                let (t, bt) = *g.rows.get(r)?;
                let target = Bounds::from_corners(point(b.left(), t), point(b.right(), bt));
                let origin = point(
                    settle.release_bounds.origin.x
                        + (target.origin.x - settle.release_bounds.origin.x) * spring_p,
                    settle.release_bounds.origin.y
                        + (target.origin.y - settle.release_bounds.origin.y) * spring_p,
                );
                let width = settle.release_bounds.size.width
                    + (target.size.width - settle.release_bounds.size.width) * spring_p.clamp(0., 1.);
                let height = settle.release_bounds.size.height
                    + (target.size.height - settle.release_bounds.size.height) * spring_p.clamp(0., 1.);
                let scale = if f32::from(target.size.width) > 1. {
                    f32::from(width) / f32::from(target.size.width)
                } else {
                    1.
                };
                let cells = g
                    .cols
                    .iter()
                    .enumerate()
                    .map(|(c, (l, r_edge))| (((*r_edge - *l).max(px(24.))) * scale, r, c))
                    .collect();
                Some(Some((
                    TableLineDragCard {
                        table: settle.table,
                        origin,
                        size: size(width, height),
                        is_row: true,
                        is_header: r == 0,
                        cells,
                        lift: remaining,
                    },
                    target,
                    remaining,
                )))
            }
            TableLine::Column(c) => {
                let (l, r_edge) = *g.cols.get(c)?;
                let h = b.size.height.min(px(360.)).max(px(32.));
                let target = Bounds::new(point(l, b.top()), size((r_edge - l).max(px(48.)), h));
                let origin = point(
                    settle.release_bounds.origin.x
                        + (target.origin.x - settle.release_bounds.origin.x) * spring_p,
                    settle.release_bounds.origin.y
                        + (target.origin.y - settle.release_bounds.origin.y) * spring_p,
                );
                let mut acc_h = px(0.);
                let mut cells = Vec::new();
                for (r_ix, (rt, rbt)) in g.rows.iter().enumerate() {
                    let rh = (*rbt - *rt).max(px(26.));
                    if acc_h >= h {
                        break;
                    }
                    cells.push((rh, r_ix, c));
                    acc_h += rh;
                }
                Some(Some((
                    TableLineDragCard {
                        table: settle.table,
                        origin,
                        size: target.size,
                        is_row: false,
                        is_header: false,
                        cells,
                        lift: remaining,
                    },
                    target,
                    remaining,
                )))
            }
        }
    }

    pub(crate) fn is_table_interacting(&self) -> bool {
        self.table_line_drag.is_some()
    }

    /// Returns `(source_veil_bounds, drop_indicator_bounds)` while dragging a row/column.
    pub(crate) fn table_line_drag_visuals(&self) -> Option<(Bounds<Pixels>, Option<Bounds<Pixels>>)> {
        let drag = self.table_line_drag.as_ref().filter(|d| d.active)?;
        let frame = self.frame.borrow();
        let g = frame.grids.iter().find(|g| g.table == drag.table)?;
        let b = g.bounds;
        let thick = px(folio_ui::DROP_INDICATOR_THICKNESS_PX);
        match drag.line {
            TableLine::Row(from) => {
                let (t, bt) = *g.rows.get(from)?;
                let veil = Bounds::from_corners(point(b.left(), t), point(b.right(), bt));
                let unchanged = drag.outside || drag.slot == from || drag.slot == from + 1;
                let line = (!unchanged).then(|| {
                    let y = if drag.slot >= g.rows.len() {
                        b.bottom()
                    } else {
                        g.rows[drag.slot].0
                    };
                    Bounds::new(point(b.left(), y - thick * 0.5), size(b.size.width, thick))
                });
                Some((veil, line))
            }
            TableLine::Column(from) => {
                let (l, r) = *g.cols.get(from)?;
                let veil = Bounds::from_corners(point(l, b.top()), point(r, b.bottom()));
                let unchanged = drag.outside || drag.slot == from || drag.slot == from + 1;
                let line = (!unchanged).then(|| {
                    let x = if drag.slot >= g.cols.len() {
                        b.right()
                    } else {
                        g.cols[drag.slot].0
                    };
                    Bounds::new(point(x - thick * 0.5, b.top()), size(thick, b.size.height))
                });
                Some((veil, line))
            }
        }
    }

    /// Track which grips and dashed add areas the pointer shows; repaint on change.
    pub(crate) fn hover_table(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let hovered: Vec<(BlockId, TableLine)> = self
            .table_grips_at(at)
            .into_iter()
            .map(|(t, l, _)| (t, l))
            .collect();
        let add_visible: Vec<(BlockId, TableAddKind)> = self
            .table_add_areas_at(at)
            .into_iter()
            .map(|a| (a.table, a.kind))
            .collect();
        let add_hover = self.table_add_area_hit(at).map(|a| (a.table, a.kind));
        let on_grip = self.table_grip_hit(at).is_some() || self.drag_handle_at(at).is_some();
        if hovered != self.table_hover
            || on_grip != self.grip_hover
            || add_visible != self.table_add_visible
            || add_hover != self.table_add_hover
        {
            self.table_hover = hovered;
            self.grip_hover = on_grip;
            self.table_add_visible = add_visible;
            self.table_add_hover = add_hover;
            cx.notify();
        }
    }

    pub(crate) fn is_table_active_for_controls(&self, table: BlockId) -> bool {
        self.table_hover.iter().any(|(t, _)| *t == table)
            || self.table_add_visible.iter().any(|(t, _)| *t == table)
            || self.table_menu.as_ref().is_some_and(|m| m.table == table)
            || self.table_line_drag.as_ref().is_some_and(|d| d.table == table)
            || self.model.selected_blocks().is_some_and(|(parent, range)| {
                self.model
                    .doc
                    .children(parent)
                    .get(range)
                    .is_some_and(|ids| ids.contains(&table))
            })
    }
}

/// Compact floating icon pill anchored beside the clicked row or column grip.
/// - Row: single delete-row icon button (header row does not open a pill).
/// - Column: left / center / right alignment icons (clicking active resets to default)
///   + delete-column icon button.
pub(crate) fn render_menu(
    state: &Entity<BlockEditorState>,
    cx: &App,
) -> Option<AnyElement> {
    use gpui::{anchored, deferred};

    let s = state.read(cx);
    let menu = s.table_menu.clone()?;
    let theme = cx.theme();
    let colors = &gpui_kit::base::Theme::global(cx).tokens.colors;
    let (fg, hover, border, bg, accent, danger) = (
        theme.popover_foreground,
        theme.list_hover,
        theme.border,
        theme.popover,
        colors.primary,
        colors.destructive,
    );
    let divider = theme.divider;

    let mut children: Vec<AnyElement> = Vec::new();
    match menu.line {
        TableLine::Column(_) => {
            if let Some(current) = s.table_menu_align() {
                for (id, icon, tip, align) in [
                    ("tm-align-left", ICON_ALIGN_LEFT, "左对齐", ColumnAlign::Left),
                    ("tm-align-center", ICON_ALIGN_CENTER, "居中", ColumnAlign::Center),
                    ("tm-align-right", ICON_ALIGN_RIGHT, "右对齐", ColumnAlign::Right),
                ] {
                    let entity = state.clone();
                    let active = current == align;
                    let next_align = if active { ColumnAlign::None } else { align };
                    children.push(
                        folio_ui::with_folio_tooltip(
                            format!("{id}-tip"),
                            "md-table-tools",
                            tip,
                            Button::new(id)
                                .ghost()
                                .compact()
                                .small()
                                .w(px(26.))
                                .h(px(26.))
                                .rounded(px(5.))
                                .when(active, |b| b.bg(accent.opacity(0.14)).text_color(accent))
                                .icon(svg_icon(icon))
                                .accessibility_label(tip)
                                .on_click(move |_, _, cx| {
                                    entity.update(cx, |state, cx| {
                                        state.table_menu_action(
                                            TableEdit::SetColumnAlign(next_align),
                                            cx,
                                        );
                                    });
                                }),
                        )
                        .into_any_element(),
                    );
                }
                children.push(
                    div()
                        .w(px(1.))
                        .h(px(14.))
                        .mx_0p5()
                        .bg(divider)
                        .into_any_element(),
                );
            }
            let entity = state.clone();
            children.push(
                div()
                    .id("tm-col-delete")
                    .w(px(26.))
                    .h(px(26.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(fg)
                    .hover(move |s| s.bg(danger.opacity(0.14)).text_color(danger))
                    .folio_tooltip("md-table-tools", "删除列")
                    .child(svg_icon(ICON_TRASH))
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        entity.update(cx, |state, cx| {
                            state.table_menu_action(TableEdit::RemoveColumn, cx);
                        });
                    })
                    .into_any_element(),
            );
        }
        TableLine::Row(_) => {
            if s.table_menu_item_state(MenuItem::Edit(TableEdit::RemoveRow))
                .is_err()
            {
                return None;
            }
            let entity = state.clone();
            children.push(
                div()
                    .id("tm-row-delete")
                    .w(px(26.))
                    .h(px(26.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(fg)
                    .hover(move |s| s.bg(danger.opacity(0.14)).text_color(danger))
                    .folio_tooltip("md-table-tools", "删除行")
                    .child(svg_icon(ICON_TRASH))
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        entity.update(cx, |state, cx| {
                            state.table_menu_action(TableEdit::RemoveRow, cx);
                        });
                    })
                    .into_any_element(),
            );
        }
    }

    let _ = hover;
    let entity = state.clone();
    Some(
        deferred(
            anchored()
                .position(menu.at)
                .position_mode(gpui::AnchoredPositionMode::Window)
                .snap_to_window_with_margin(px(8.))
                .child(
                    div()
                        .id("block-editor-table-menu")
                        .occlude()
                        .flex()
                        .items_center()
                        .gap_0p5()
                        .p(px(3.))
                        .bg(bg)
                        .text_color(fg)
                        .border_1()
                        .border_color(border)
                        .rounded(px(8.))
                        .shadow_md()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down_out(move |_, _, cx| {
                            entity.update(cx, |state, cx| state.close_table_menu(cx));
                        })
                        .children(children),
                ),
        )
        .with_priority(2)
        .into_any_element(),
    )
}

/// Floating `+` labels inside visible dashed add areas.
pub(crate) fn render_overlays(
    state: &Entity<BlockEditorState>,
    window: &Window,
    cx: &App,
) -> Vec<AnyElement> {
    use gpui::{anchored, deferred};

    let s = state.read(cx);
    let theme = cx.theme();
    let mut out = Vec::new();
    let mouse = window.mouse_position();

    for area in s.table_add_areas_at(mouse) {
        let lit = s.table_add_hover == Some((area.table, area.kind));
        let ink = if lit {
            theme.accent_foreground
        } else {
            theme.muted_foreground
        };
        let label = "+";
        out.push(
            deferred(
                anchored()
                    .position(area.bounds.origin)
                    .position_mode(gpui::AnchoredPositionMode::Window)
                    .child(
                        div()
                            .w(area.bounds.size.width)
                            .h(area.bounds.size.height)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(ink)
                            .child(label),
                    ),
            )
            .with_priority(1)
            .into_any_element(),
        );
    }

    out
}

struct TableCopyTools {
    hovered: bool,
    copied: bool,
    reset_copy: Task<()>,
}

impl TableCopyTools {
    fn new() -> Self {
        Self {
            hovered: false,
            copied: false,
            reset_copy: Task::ready(()),
        }
    }

    fn set_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.hovered != hovered {
            self.hovered = hovered;
            cx.notify();
        }
    }

    fn copied(&mut self, cx: &mut Context<Self>) {
        self.copied = true;
        cx.notify();
        self.reset_copy = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.copied = false;
                cx.notify();
            });
        });
    }
}

pub(crate) fn table_markdown(doc: &EditorDocument, table: BlockId) -> String {
    super::serialize::join_blocks(doc, &[table])
}

/// Foldable tables keep the toggle outside the header cells. Copy controls
/// still appear on hover, selection or while showing post-copy feedback.
pub(crate) fn controls(
    state: &Entity<BlockEditorState>,
    table: BlockId,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let tools = window.use_keyed_state(("table-copy-tools", table.as_u64() as usize), cx, |_, _| {
        TableCopyTools::new()
    });
    let tools_state = tools.read(cx);
    let copied = tools_state.copied;
    let controls_hovered = tools_state.hovered;
    let editor = state.read(cx);
    let is_markdown_table = matches!(
        editor.model.doc.kind(table),
        Some(super::kind::BlockKindData::Table { .. })
    );
    let foldable = editor.content_folding && editor.model.doc.children(table).len() > 1;
    let show_copy =
        editor.is_table_active_for_controls(table) || controls_hovered || copied;
    if !foldable && !show_copy {
        return None;
    }

    let theme = cx.theme();
    let table_key = table.as_u64() as usize;
    let copy_button = {
        let editor = state.clone();
        let tools = tools.clone();
        let copy_tip = if copied {
            "已复制 Markdown"
        } else {
            "复制为 Markdown 表格"
        };
        folio_ui::with_folio_tooltip(
            ("copy-table-md-tip", table_key),
            "md-table-tools",
            copy_tip,
            Button::new(("copy-table-md", table_key))
                .ghost()
                .compact()
                .small()
                .w(px(20.))
                .h(px(20.))
                .rounded_full()
                .icon(
                    Icon::new(if copied {
                        IconName::Check
                    } else {
                        IconName::Copy
                    })
                    .w(px(12.))
                    .h(px(12.)),
                )
                .accessibility_label(copy_tip)
                .on_click(move |_, _, cx| {
                    let text = {
                        let doc = &editor.read(cx).model.doc;
                        table_markdown(doc, table)
                    };
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    tools.update(cx, |tools, cx| tools.copied(cx));
                }),
        )
    };
    let preview_button = is_markdown_table.then(|| {
        let editor = state.clone();
        folio_ui::with_folio_tooltip(
            ("preview-table-md-tip", table_key),
            "md-table-tools",
            "展开预览表格",
            Button::new(("preview-table-md", table_key))
                .ghost()
                .compact()
                .small()
                .w(px(20.))
                .h(px(20.))
                .rounded_full()
                .icon(Icon::default().data(ICON_MAXIMIZE_2).w(px(12.)).h(px(12.)))
                .accessibility_label("展开预览表格")
                .on_click(move |_, _, cx| {
                    let text = {
                        let doc = &editor.read(cx).model.doc;
                        table_markdown(doc, table)
                    };
                    editor.update(cx, |_, cx| {
                        cx.emit(super::state::BlockEditorEvent::TablePreviewRequested {
                            markdown: text.into(),
                        });
                    });
                }),
        )
    });

    let hover_tools = tools.clone();
    let controls = div()
        .id(("table-copy-controls", table_key))
        .occlude()
        .on_hover(move |&hovered, _, cx| {
            hover_tools.update(cx, |tools, cx| tools.set_hovered(hovered, cx));
        })
        .flex()
        .items_center()
        .gap(px(2.))
        .px(px(4.))
        .py(px(2.))
        .rounded_full()
        .bg(theme.popover.opacity(0.65))
        .border_1()
        .border_color(theme.border.opacity(0.65))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(show_copy, |row| {
            row.child(copy_button).children(preview_button)
        });
    Some(if foldable {
        div()
            .flex()
            .justify_end()
            .pb(px(14.))
            .child(controls.child(super::element::content_fold_button_sized(
                state,
                table,
                "表格",
                window,
                cx,
                px(20.),
                px(12.),
            )))
            .into_any_element()
    } else {
        controls
            .absolute()
            .top(px(4.))
            .right(px(4.))
            .into_any_element()
    })
}
