//! Screen-space label placement. The camera and simulation never depend on hover.
use super::*;
use std::collections::HashMap;

type Rect = Bounds<Pixels>;
const CELL: f32 = 36.0;
const ANCHORS: [(f32, f32); 8] = [
    (0., 1.),
    (0., -1.),
    (1., 0.),
    (-1., 0.),
    (1., 1.),
    (-1., 1.),
    (1., -1.),
    (-1., -1.),
];

#[derive(Default)]
struct CellData {
    occupied: Vec<Rect>,
    edge_cost: f32,
}

pub(super) struct LabelGrid {
    bounds: Rect,
    cols: usize,
    cells: Vec<CellData>,
}

impl LabelGrid {
    pub(super) fn new(bounds: Rect) -> Self {
        let cols = (f32::from(bounds.size.width) / CELL).ceil() as usize + 1;
        let rows = (f32::from(bounds.size.height) / CELL).ceil() as usize + 1;
        Self {
            bounds,
            cols,
            cells: (0..cols * rows).map(|_| CellData::default()).collect(),
        }
    }

    fn cells_for(&self, rect: Rect) -> impl Iterator<Item = usize> + use<> {
        let cols = self.cols;
        let rows = self.cells.len() / cols;
        let x = |v| ((f32::from(v - self.bounds.left()) / CELL) as usize).min(cols - 1);
        let y = |v| ((f32::from(v - self.bounds.top()) / CELL) as usize).min(rows - 1);
        let xs = x(rect.left())..=x(rect.right());
        (y(rect.top())..=y(rect.bottom()))
            .flat_map(move |row| xs.clone().map(move |col| row * cols + col))
    }

    fn reserve(&mut self, rect: Rect) {
        for i in self.cells_for(rect) {
            self.cells[i].occupied.push(rect);
        }
    }

    pub(super) fn reserve_node(&mut self, center: Point<Pixels>, radius: f32) {
        let r = px(radius + 2.);
        self.reserve(Bounds::new(center - point(r, r), size(r * 2., r * 2.)));
    }

    // Sample both halves so reciprocal arcs contribute on opposite sides.
    pub(super) fn trace_edge(&mut self, curve: &EdgeScreenCurve, highlighted: bool) {
        let mut last = None;
        for (a, b) in [(curve.p0, curve.mid), (curve.mid, curve.p1)] {
            let delta = b - a;
            let length = f32::from(delta.x).abs().max(f32::from(delta.y).abs());
            let steps = (length / (CELL * 0.5)).ceil().clamp(1., 128.) as usize;
            for i in 0..=steps {
                let p = a + delta * (i as f32 / steps as f32);
                if !self.bounds.contains(&p) {
                    continue;
                }
                let cell = self
                    .cells_for(Bounds::new(p, size(px(0.), px(0.))))
                    .next()
                    .unwrap();
                if last != Some(cell) {
                    self.cells[cell].edge_cost += if highlighted { 8. } else { 1. };
                    last = Some(cell);
                }
            }
        }
    }

    fn cost(&self, rect: Rect) -> Option<f32> {
        if rect.left() < self.bounds.left()
            || rect.right() > self.bounds.right()
            || rect.top() < self.bounds.top()
            || rect.bottom() > self.bounds.bottom()
        {
            return None;
        }
        let mut cost = 0.;
        for i in self.cells_for(rect) {
            let cell = &self.cells[i];
            if cell.occupied.iter().any(|b| rect.intersects(b)) {
                return None;
            }
            cost += cell.edge_cost;
        }
        Some(cost)
    }
}

#[derive(Default)]
pub(super) struct GraphLabelCache {
    snapshot: usize,
    lines: HashMap<(usize, usize, u32, u32, bool), Arc<Vec<ShapedLine>>>,
    anchors: HashMap<(usize, bool), usize>,
    fading: HashMap<usize, (Rect, Arc<Vec<ShapedLine>>, f32, Rgba)>,
    last_frame: Option<Instant>,
}

fn shape(
    text: SharedString,
    font: &Font,
    color: Rgba,
    font_size: Pixels,
    window: &Window,
) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color: color.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, font_size, &[run], None)
}

fn wrap(
    text: &str,
    max_width: Pixels,
    limit: usize,
    color: Rgba,
    font: &Font,
    font_size: Pixels,
    window: &Window,
) -> Vec<ShapedLine> {
    let measure = |s: &str| shape(s.to_owned().into(), font, color, font_size, window);
    let mut remaining = text;
    let mut rows = Vec::new();
    while !remaining.is_empty() {
        let line = measure(remaining);
        let Some(end) = line.index_for_x(max_width) else {
            rows.push(line);
            break;
        };
        if rows.len() + 1 == limit {
            let cut = line
                .index_for_x(max_width - measure("…").width())
                .unwrap_or(end);
            rows.push(measure(&format!("{}…", remaining[..cut].trim_end())));
            break;
        }
        let split = remaining[..end]
            .char_indices()
            .rev()
            .find(|(i, c)| *i >= end / 2 && " ，、：；。-_/".contains(*c))
            .map_or(end, |(i, c)| i + c.len_utf8())
            .max(remaining.chars().next().unwrap().len_utf8());
        rows.push(measure(remaining[..split].trim_end()));
        remaining = remaining[split..].trim_start();
    }
    rows
}

impl GraphLabelCache {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint(
        &mut self,
        mut grid: LabelGrid,
        mut nodes: Vec<usize>,
        snapshot: &GraphSnapshot,
        visible: &VisibleGraph,
        positions: &[(f32, f32)],
        camera: Camera,
        local: bool,
        searching: bool,
        hovered: Option<usize>,
        selected: Option<usize>,
        linking: Option<usize>,
        active: Option<usize>,
        neighbors: &HashSet<usize>,
        font: &Font,
        palette: Palette,
        window: &mut Window,
        cx: &mut App,
    ) {
        let ptr = std::ptr::from_ref(snapshot) as usize;
        if self.snapshot != ptr {
            *self = Self {
                snapshot: ptr,
                ..Self::default()
            };
        }
        let bounds = grid.bounds;
        if bounds.size.width < px(40.) || bounds.size.height < px(24.) {
            return;
        }
        let now = Instant::now();
        let step = self
            .last_frame
            .replace(now)
            .map_or(1., |last| (now - last).as_secs_f32().min(0.032) / 0.12);
        let focus = hovered.or(selected);
        let degree = |i: usize| visible.visible_in_degree[i] + visible.visible_out_degree[i];
        let priority = |i| {
            if hovered == Some(i) || linking == Some(i) {
                0
            } else if selected == Some(i) {
                1
            } else if active == Some(i) || (searching && visible.matched_nodes.contains(&i)) {
                2
            } else if neighbors.contains(&i) {
                3
            } else {
                4
            }
        };
        nodes.sort_by(|&a, &b| {
            priority(a)
                .cmp(&priority(b))
                .then_with(|| degree(b).cmp(&degree(a)))
                .then_with(|| snapshot.nodes[a].id.cmp(&snapshot.nodes[b].id))
        });
        let font_size = px(12.);
        let lh = px(15.);
        let max_width = if local {
            (bounds.size.width * 0.32).clamp(px(96.), px(204.))
        } else {
            px(204.)
        };
        let width = (bounds.size.width - px(12.)).min(max_width).floor();
        if self.lines.len() > 1024 {
            self.lines.clear();
        }
        let mut previous = std::mem::take(&mut self.fading);
        let mut overlay = None;
        for i in nodes {
            let important = priority(i) <= 1;
            if !important
                && (if focus.is_some() {
                    !neighbors.contains(&i)
                } else if searching {
                    !visible.matched_nodes.contains(&i)
                } else {
                    !local
                        && active != Some(i)
                        && ((camera.zoom < 0.38 && degree(i) < 3)
                            || (camera.zoom < 0.56 && degree(i) == 0))
                })
            {
                continue;
            }
            let node = &snapshot.nodes[i];
            let (x, y) = positions[i];
            let center = bounds.origin + camera.world_to_local(x, y);
            if !bounds.contains(&center) {
                continue;
            }
            let r = (visible.node_radius(i, node.kind) * camera.zoom).clamp(3., 34.) + 6.;
            let limit = if important {
                usize::MAX
            } else if !local && focus.is_none() && camera.zoom < 0.7 {
                1
            } else {
                2
            };
            let ink = if node.kind == GraphNodeKind::Unresolved && !important {
                palette.muted
            } else {
                palette.text
            };
            let bright = priority(i) < 4 || local;
            let color = with_alpha(gpui_kit::rgb(ink), if bright { 1. } else { 0.82 });
            let key = (i, limit, f32::from(width).to_bits(), ink, bright);
            let rows = self
                .lines
                .entry(key)
                .or_insert_with(|| {
                    Arc::new(wrap(
                        &node.label,
                        width,
                        limit,
                        color,
                        font,
                        font_size,
                        window,
                    ))
                })
                .clone();
            let w = rows
                .iter()
                .map(|line| line.width())
                .fold(px(0.), Pixels::max)
                + px(8.);
            let h = lh * rows.len() as f32 + px(4.);
            let anchor_key = (i, focus.is_some());
            let old = self
                .anchors
                .get(&anchor_key)
                .or_else(|| self.anchors.get(&(i, false)));
            let outward = if local {
                point(px(x), px(y))
            } else {
                center - bounds.center()
            };
            let norm = f32::from(outward.x).hypot(f32::from(outward.y)).max(1.);
            let best = ANCHORS
                .iter()
                .enumerate()
                .filter_map(|(idx, &(dx, dy))| {
                    let origin = center
                        + point(
                            px(dx * r) + w * ((dx - 1.) * 0.5),
                            px(dy * r) + h * ((dy - 1.) * 0.5),
                        );
                    let rect = Bounds::new(origin, size(w, h));
                    let mut cost = grid.cost(rect)?;
                    let dot = (f32::from(outward.x) * dx + f32::from(outward.y) * dy)
                        / (norm * dx.hypot(dy));
                    cost -= dot * if local { 6. } else { 2. };
                    if idx == 0 {
                        cost -= 1.;
                    }
                    if old == Some(&idx) {
                        cost -= 6.;
                    }
                    Some((cost, idx, rect))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let rect = if let Some((_, idx, rect)) = best {
                self.anchors.insert(anchor_key, idx);
                rect
            } else if Some(i) == focus && w <= bounds.size.width && h <= bounds.size.height {
                let left = (center.x - w * 0.5).clamp(bounds.left(), bounds.right() - w);
                let top = if center.y + px(r) + h <= bounds.bottom() {
                    center.y + px(r)
                } else {
                    (center.y - px(r) - h).max(bounds.top())
                };
                overlay = Some(i);
                Bounds::new(point(left, top), size(w, h))
            } else {
                continue;
            };
            grid.reserve(rect);
            let alpha = previous.remove(&i).map_or(0., |v| v.2);
            self.fading
                .insert(i, (rect, rows, (alpha + step).min(1.), color));
        }
        for (i, (rect, rows, alpha, color)) in previous {
            if alpha > step && grid.cost(rect).is_some() {
                grid.reserve(rect);
                self.fading.insert(i, (rect, rows, alpha - step, color));
            }
        }
        let mut animating = false;
        for (&i, (rect, rows, alpha, color)) in &self.fading {
            animating |= *alpha < 1.;
            let bg = if overlay == Some(i) { 0.98 } else { 0.82 };
            window.paint_quad(
                fill(
                    *rect,
                    with_alpha(gpui_kit::rgb(palette.background), bg * alpha),
                )
                .corner_radii(px(4.)),
            );
            for (j, row) in rows.iter().enumerate() {
                let origin = point(
                    rect.center().x - row.width() * 0.5,
                    rect.top() + px(2.) + lh * j as f32,
                );
                let faded;
                let line = if *alpha < 1. {
                    faded = shape(
                        row.text.clone(),
                        font,
                        with_alpha(*color, color.a * alpha),
                        font_size,
                        window,
                    );
                    &faded
                } else {
                    row
                };
                line.paint(origin, lh, TextAlign::Left, None, window, cx)
                    .expect("paint graph label");
            }
        }
        if animating {
            window.request_animation_frame();
        }
    }
}
