//! Raw `.synctex` / `.synctex.gz` record parser for box corrections, fallback
//! inverse/forward lookups, and heading page extraction.
//!
//! Adapted from Lattice (`src-tauri/lattice-core/src/latex/synctex/records.rs`, Apache-2.0).

use crate::PdfSyncTarget;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

/// SyncTeX scaled points per PDF big point (1/72 in): 65536 sp/pt * 72.27/72.
const SP_PER_BP: f64 = 65_781.76;

/// Read and decompress a `.synctex.gz` or plain `.synctex` file.
pub fn read_synctex_file(map: &Path) -> Option<String> {
    if map.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("gz")) {
        let file = std::fs::File::open(map).ok()?;
        let mut text = String::new();
        flate2::read::MultiGzDecoder::new(file)
            .read_to_string(&mut text)
            .ok()?;
        return Some(text);
    }
    std::fs::read_to_string(map).ok()
}

/// One horizontal box on a page: what `synctex view` reports vs what TeX actually laid out.
pub struct Correction {
    pub reported: PdfSyncTarget,
    pub laid_out: PdfSyncTarget,
}

pub fn corrections(synctex: &str, page: u32) -> Vec<Correction> {
    let (page_open, page_close) = (format!("{{{page}"), format!("}}{page}"));
    let mut scale = Scale::default();
    let mut in_page = false;
    let mut stack: Vec<Frame> = Vec::new();
    let mut boxes: Vec<(Visible, Option<Visible>)> = Vec::new();

    for record in synctex.lines() {
        if !in_page {
            scale.read(record);
            in_page = record == page_open;
            continue;
        }
        if record == page_close {
            break;
        }
        let Some(kind) = record.chars().next() else {
            continue;
        };
        if matches!(kind, ')' | ']') {
            let Some(frame) = stack.pop() else {
                continue;
            };
            let resolved = if frame.hbox {
                frame.laid
            } else {
                frame.declared
            };
            for &(index, own) in &frame.waiting {
                let own = own.filter(|own| resolved.extent().holds(own.extent()));
                boxes[index].1 = Some(own.unwrap_or(resolved));
            }
            if let Some(index) = frame.index {
                boxes[index].0 = frame.seen;
                let own = if frame.solid { frame.laid } else { frame.seen };
                match frame.trust() {
                    Place::LaidOut => boxes[index].1 = Some(own),
                    trust => {
                        let around = stack
                            .iter_mut()
                            .rev()
                            .find(|f| f.place == Place::LaidOut && f.solid);
                        if let Some(around) = around {
                            around
                                .waiting
                                .push((index, (trust == Place::Anchored).then_some(own)));
                        }
                    }
                }
            }
            if frame.hbox {
                if let Some(parent) = stack.last_mut() {
                    parent.contain_box(frame.seen.extent(), frame.laid.extent());
                }
            }
            continue;
        }

        let Some(node) = Node::parse(&record[1..]) else {
            continue;
        };
        let place = stack.last().map_or(Place::LaidOut, Frame::content);
        match (kind, node.size()) {
            ('(' | '[', Some(size)) => {
                let declared = Visible::new(&node, size);
                let index = (kind == '(').then(|| {
                    boxes.push((declared, None));
                    boxes.len() - 1
                });
                stack.push(Frame {
                    hbox: kind == '(',
                    declared,
                    seen: declared,
                    laid: declared,
                    solid: size.0 > 0.0 && size.1 + size.2 > 0.0,
                    empty: size.0 == 0.0 && size.1 + size.2 == 0.0,
                    place,
                    index,
                    waiting: Vec::new(),
                });
            }
            ('h', Some(size)) => {
                let extent = Visible::new(&node, size).extent();
                if let Some(parent) = stack.last_mut() {
                    parent.contain_box(extent, extent);
                }
            }
            ('k', _) => {
                let Some(&width) = node.lengths.first() else {
                    continue;
                };
                let (start, end) = (node.h.min(node.h - width), node.h.max(node.h - width));
                if let Some(parent) = stack.last_mut() {
                    let extent = Extent {
                        min: (start, node.v),
                        max: (end, node.v),
                    };
                    parent.contain_box(extent, extent);
                }
            }
            ('g' | '$' | 'x', _) => {
                let point = Extent {
                    min: (node.h, node.v),
                    max: (node.h, node.v),
                };
                if let Some(parent) = stack.last_mut() {
                    parent.contain_box(point, point);
                }
            }
            _ => {}
        }
    }

    boxes
        .into_iter()
        .filter_map(|(seen, laid)| {
            Some(Correction {
                reported: scale.target(page, seen),
                laid_out: scale.target(page, laid?),
            })
        })
        .collect()
}

/// Pure-Rust inverse lookup: find the source input & line at `(x, y)` (in PDF points) on `page`.
pub fn source_at(
    synctex: &str,
    page: u32,
    (x, y): (f64, f64),
    counts: impl Fn(&str) -> bool,
) -> Option<(String, u32, u32)> {
    let (page_open, page_close) = (format!("{{{page}"), format!("}}{page}"));
    let mut scale = Scale::default();
    let mut inputs = HashMap::new();
    let mut in_page = false;
    let mut depth = 0_usize;
    let mut best: Option<(Rank, u32, u32)> = None;

    for record in synctex.lines() {
        if let Some((tag, path)) = record
            .strip_prefix("Input:")
            .and_then(|rest| rest.split_once(':'))
        {
            if let Some(tag) = tag.parse::<u32>().ok().filter(|_| counts(path)) {
                inputs.insert(tag, path);
            }
            continue;
        }
        if !in_page {
            scale.read(record);
            in_page = record == page_open;
            continue;
        }
        if record == page_close {
            break;
        }
        let Some(kind) = record.chars().next() else {
            continue;
        };
        if matches!(kind, ')' | ']') {
            depth = depth.saturating_sub(1);
            continue;
        }
        let Some(node) = Node::parse(&record[1..]) else {
            continue;
        };
        if matches!(kind, '(' | '[') {
            depth += 1;
        }
        if node.line == 0 || !inputs.contains_key(&node.tag) {
            continue;
        }
        let target = scale.target(page, Visible::new(&node, node.size().unwrap_or_default()));
        let key = (target.distance(x, y), target.area(), Reverse(depth));
        if best.as_ref().is_none_or(|(best, ..)| key < *best) {
            best = Some((key, node.tag, node.line));
        }
    }

    let (_, tag, line) = best?;
    Some((inputs.get(&tag)?.to_string(), line, tag))
}

/// Pure-Rust forward lookup fallback when the `synctex` CLI is unavailable.
#[allow(dead_code)]
pub fn forward_at(
    synctex: &str,
    target_line: u32,
    matches_input: impl Fn(&str) -> bool,
) -> Option<PdfSyncTarget> {
    let mut scale = Scale::default();
    let mut matching_tags = HashMap::<u32, ()>::new();
    let mut page: Option<u32> = None;
    let mut best: Option<(u32, f64, PdfSyncTarget)> = None;

    for record in synctex.lines() {
        if let Some((tag, path)) = record
            .strip_prefix("Input:")
            .and_then(|rest| rest.split_once(':'))
        {
            if let Ok(tag) = tag.parse::<u32>() {
                if matches_input(path) {
                    matching_tags.insert(tag, ());
                }
            }
            continue;
        }
        if page.is_none() {
            scale.read(record);
        }
        if let Some(num) = record.strip_prefix('{') {
            page = num.parse::<u32>().ok();
            continue;
        }
        if record.starts_with('}') {
            page = None;
            continue;
        }
        let Some(current_page) = page else {
            continue;
        };
        let Some(kind) = record.chars().next() else {
            continue;
        };
        if !matches!(kind, '(' | '[' | 'h' | 'v' | 'x' | 'k' | 'g' | '$') {
            continue;
        }
        let Some(node) = Node::parse(&record[1..]) else {
            continue;
        };
        if node.line == 0 || !matching_tags.contains_key(&node.tag) {
            continue;
        }
        let line_diff = node.line.abs_diff(target_line);
        let size = node.size().unwrap_or((24.0 * SP_PER_BP, 12.0 * SP_PER_BP, 0.0));
        let mut target = scale.target(current_page, Visible::new(&node, size));
        if target.width <= 0.5 {
            target.width = 48.0;
        }
        if target.height <= 0.5 {
            target.height = 12.0;
            target.y = (target.y - 12.0).max(0.0);
        }
        target.y = target.y.max(0.0);
        let area = target.width * target.height;
        if best
            .as_ref()
            .is_none_or(|(best_diff, best_area, _)| (line_diff, area) < (*best_diff, *best_area))
        {
            best = Some((line_diff, area, target));
        }
    }

    best.map(|(_, _, target)| target)
}

/// Pure-Rust forward search returning all PDF rectangles on the matched page for `target_line`.
pub(crate) fn forward_all_at(
    synctex: &str,
    target_line: u32,
    mut matches_file: impl FnMut(&str) -> bool,
) -> Vec<PdfSyncTarget> {
    let mut matching_tags = HashMap::new();
    let mut scale = Scale::default();
    let mut page = None;
    let mut hits: Vec<(u32, PdfSyncTarget)> = Vec::new();

    for record in synctex.lines() {
        if let Some((tag, path)) = record
            .strip_prefix("Input:")
            .and_then(|rest| rest.split_once(':'))
        {
            if let Ok(tag) = tag.parse::<u32>() {
                if matches_file(path) {
                    matching_tags.insert(tag, ());
                }
            }
            continue;
        }
        if page.is_none() {
            scale.read(record);
        }
        if let Some(num) = record.strip_prefix('{') {
            page = num.parse::<u32>().ok();
            continue;
        }
        if record.starts_with('}') {
            page = None;
            continue;
        }
        let Some(current_page) = page else {
            continue;
        };
        let Some(kind) = record.chars().next() else {
            continue;
        };
        if !matches!(kind, '(' | '[' | 'h' | 'v' | 'x' | 'k' | 'g' | '$') {
            continue;
        }
        let Some(node) = Node::parse(&record[1..]) else {
            continue;
        };
        if node.line == 0 || !matching_tags.contains_key(&node.tag) {
            continue;
        }
        let line_diff = node.line.abs_diff(target_line);
        let size = node
            .size()
            .unwrap_or((24.0 * SP_PER_BP, 12.0 * SP_PER_BP, 0.0));
        let mut target = scale.target(current_page, Visible::new(&node, size));
        if target.width <= 0.5 {
            target.width = 48.0;
        }
        if target.height <= 0.5 {
            target.height = 12.0;
            target.y = (target.y - 12.0).max(0.0);
        }
        target.y = target.y.max(0.0);
        hits.push((line_diff, target));
    }

    let Some(min_diff) = hits.iter().map(|(d, _)| *d).min() else {
        return Vec::new();
    };
    let mut best: Vec<PdfSyncTarget> = hits
        .into_iter()
        .filter(|(d, _)| *d == min_diff)
        .map(|(_, t)| t)
        .collect();
    if let Some(first_page) = best.first().map(|t| t.page) {
        best.retain(|t| t.page == first_page);
    }
    best
}

/// Resolve the compiled PDF page for each heading in a single pass over SyncTeX data.
pub fn heading_pages(
    synctex: &str,
    count: usize,
    mut headings: impl FnMut(&str) -> Vec<(usize, u32)>,
) -> Vec<Option<u32>> {
    let mut asked: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    let mut pages = vec![None; count];
    let mut recorded = vec![None; count];
    let mut waiting: Vec<(usize, u32, u32)> = Vec::new();
    let mut page = None;

    for record in synctex.lines() {
        if let Some((tag, path)) = record
            .strip_prefix("Input:")
            .and_then(|rest| rest.split_once(':'))
        {
            let Ok(tag) = tag.parse::<u32>() else {
                continue;
            };
            for (index, line) in headings(path) {
                if index < count {
                    asked.entry((tag, line)).or_default().push(index);
                }
            }
            continue;
        }
        if let Some(number) = record.strip_prefix('{') {
            page = number.parse::<u32>().ok();
            waiting.clear();
            continue;
        }
        if record.starts_with('}') {
            page = None;
            continue;
        }
        let Some(page) = page else {
            continue;
        };
        let Some(node) = record.get(1..).and_then(Node::parse) else {
            continue;
        };
        if node.line == 0 {
            continue;
        }
        waiting.retain(|&(index, tag, line)| {
            let followed = tag == node.tag && node.line > line;
            if followed && pages[index].is_none() {
                pages[index] = Some(page);
            }
            !followed
        });
        for &index in asked.get(&(node.tag, node.line)).into_iter().flatten() {
            if pages[index].is_none() && recorded[index].is_none_or(|(tag, _)| tag == node.tag) {
                recorded[index] = Some((node.tag, page));
                if !waiting
                    .iter()
                    .any(|&(w, tag, _)| w == index && tag == node.tag)
                {
                    waiting.push((index, node.tag, node.line));
                }
            }
        }
    }

    pages
        .into_iter()
        .zip(recorded)
        .map(|(page, rec)| page.or(rec.map(|(_, p)| p)))
        .collect()
}

type Rank = (f64, f64, Reverse<usize>);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    LaidOut,
    Anchored,
    Unplaced,
}

struct Frame {
    hbox: bool,
    declared: Visible,
    seen: Visible,
    laid: Visible,
    solid: bool,
    empty: bool,
    place: Place,
    index: Option<usize>,
    waiting: Vec<(usize, Option<Visible>)>,
}

impl Frame {
    fn content(&self) -> Place {
        let own = if self.solid {
            Place::LaidOut
        } else if self.empty {
            Place::Anchored
        } else {
            Place::Unplaced
        };
        self.place.max(own)
    }

    fn trust(&self) -> Place {
        if self.solid {
            self.place
        } else {
            self.content()
        }
    }

    fn contain_box(&mut self, seen: Extent, laid: Extent) {
        if !self.hbox {
            return;
        }
        self.seen.contain(seen);
        if self.solid {
            self.laid.contain(laid);
        }
    }
}

#[derive(Clone, Copy)]
struct Visible {
    h: f64,
    v: f64,
    width: f64,
    height: f64,
    depth: f64,
}

#[derive(Clone, Copy)]
struct Extent {
    min: (f64, f64),
    max: (f64, f64),
}

impl Extent {
    fn holds(&self, other: Extent) -> bool {
        const SLACK: f64 = 0.5 * SP_PER_BP;
        other.min.0 >= self.min.0 - SLACK
            && other.min.1 >= self.min.1 - SLACK
            && other.max.0 <= self.max.0 + SLACK
            && other.max.1 <= self.max.1 + SLACK
    }
}

impl Visible {
    fn new(node: &Node, (width, height, depth): (f64, f64, f64)) -> Self {
        Self {
            h: node.h,
            v: node.v,
            width,
            height,
            depth,
        }
    }

    fn extent(self) -> Extent {
        let (left, right) = if self.width < 0.0 {
            (self.h + self.width, self.h)
        } else {
            (self.h, self.h + self.width)
        };
        Extent {
            min: (left, self.v - self.height),
            max: (right, self.v + self.depth),
        }
    }

    fn contain(&mut self, extent: Extent) {
        if self.width < 0.0 {
            let (max, min) = (self.h, self.h + self.width);
            if extent.min.0 < min {
                self.width = extent.min.0 - max;
            } else if extent.max.0 > max {
                self.h = extent.max.0;
                self.width = min - extent.max.0;
            }
        } else {
            let (min, max) = (self.h, self.h + self.width);
            if extent.min.0 < min {
                self.h = extent.min.0;
                self.width = max - extent.min.0;
            } else if extent.max.0 > max {
                self.width = extent.max.0 - min;
            }
        }
        let (min, max) = (self.v - self.height, self.v + self.depth);
        if extent.min.1 < min {
            self.height = self.v - extent.min.1;
        } else if extent.max.1 > max {
            self.depth = extent.max.1 - self.v;
        }
    }
}

struct Node {
    tag: u32,
    line: u32,
    h: f64,
    v: f64,
    lengths: Vec<f64>,
}

impl Node {
    fn parse(record: &str) -> Option<Self> {
        let mut parts = record.split(':');
        let mut source = parts.next()?.split(',');
        let tag = source.next()?.parse().ok()?;
        let line = source.next()?.parse().ok()?;
        let (h, v) = parts.next()?.split_once(',')?;
        let lengths = match parts.next() {
            Some(lengths) => lengths
                .split(',')
                .map(|v| v.parse().ok())
                .collect::<Option<_>>()?,
            None => Vec::new(),
        };
        Some(Self {
            tag,
            line,
            h: h.parse().ok()?,
            v: v.parse().ok()?,
            lengths,
        })
    }

    fn size(&self) -> Option<(f64, f64, f64)> {
        match self.lengths[..] {
            [width, height, depth] => Some((width, height, depth)),
            _ => None,
        }
    }
}

struct Scale {
    unit: f64,
    magnification: f64,
    offset: (f64, f64),
}

impl Default for Scale {
    fn default() -> Self {
        Self {
            unit: 1.0,
            magnification: 1000.0,
            offset: (0.0, 0.0),
        }
    }
}

impl Scale {
    fn read(&mut self, record: &str) {
        let value = |prefix: &str| record.strip_prefix(prefix)?.trim().parse::<f64>().ok();
        if let Some(unit) = value("Unit:").filter(|u| *u > 0.0) {
            self.unit = unit;
        } else if let Some(mag) = value("Magnification:").filter(|m| *m > 0.0) {
            self.magnification = mag;
        } else if let Some(x) = value("X Offset:") {
            self.offset.0 = x;
        } else if let Some(y) = value("Y Offset:") {
            self.offset.1 = y;
        }
    }

    fn target(&self, page: u32, visible: Visible) -> PdfSyncTarget {
        let length = self.unit * self.magnification / 1000.0 / SP_PER_BP;
        let offset = |value: f64| value * self.unit / SP_PER_BP;
        PdfSyncTarget {
            page,
            x: visible.h * length + offset(self.offset.0),
            y: (visible.v - visible.height) * length + offset(self.offset.1),
            width: visible.width.abs() * length,
            height: (visible.height + visible.depth) * length,
        }
    }
}

impl PdfSyncTarget {
    pub(crate) fn area(&self) -> f64 {
        self.width * self.height
    }

    pub(crate) fn same_box(&self, other: &PdfSyncTarget) -> bool {
        const EPS: f64 = 0.01;
        self.page == other.page
            && (self.x - other.x).abs() < EPS
            && (self.y - other.y).abs() < EPS
            && (self.width - other.width).abs() < EPS
            && (self.height - other.height).abs() < EPS
    }

    #[allow(dead_code)]
    pub(crate) fn contains(&self, x: f64, y: f64) -> bool {
        const SLACK: f64 = 0.5;
        x >= self.x - SLACK
            && x <= self.x + self.width + SLACK
            && y >= self.y - SLACK
            && y <= self.y + self.height + SLACK
    }

    pub(crate) fn distance(&self, x: f64, y: f64) -> f64 {
        let dx = (self.x - x).max(x - (self.x + self.width)).max(0.0);
        let dy = (self.y - y).max(y - (self.y + self.height)).max(0.0);
        dx.hypot(dy)
    }
}
