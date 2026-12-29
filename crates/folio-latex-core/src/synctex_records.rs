//! Raw `.synctex` / `.synctex.gz` record parser for box corrections, fallback
//! inverse/forward lookups, and heading page extraction.
//!
//! Adapted from Lattice (`src-tauri/lattice-core/src/latex/synctex/records.rs`, Apache-2.0).

use crate::PdfSyncTarget;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::io::{BufReader, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

/// SyncTeX scaled points per PDF big point (1/72 in): 65536 sp/pt * 72.27/72.
const SP_PER_BP: f64 = 65_781.76;
const SYNCTEX_CACHE_SLOTS: usize = 2;
const SYNCTEX_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
struct SyncTexStamp {
    path: PathBuf,
    mtime_ns: i128,
    size: u64,
}

/// Decompressed SyncTeX map with a single-pass header/input/page byte-range index.
pub(crate) struct ParsedSyncTex {
    pub(crate) raw: String,
    scale: Scale,
    /// `(tag, byte_range_in_raw)` for every `Input:` record across the file.
    inputs: Vec<(u32, Range<usize>)>,
    /// Number of `inputs` that appeared before `"Content:"`.
    header_input_count: usize,
    /// Byte ranges of `{page`..`}page` bodies inside `raw`, in page order.
    page_ranges: Vec<(u32, Range<usize>)>,
    page_lookup: HashMap<u32, usize>,
}

impl ParsedSyncTex {
    fn build(raw: String) -> Self {
        let mut scale = Scale::default();
        let mut inputs: Vec<(u32, Range<usize>)> = Vec::new();
        let mut header_input_count = 0usize;
        let mut seen_content = false;
        let mut page_ranges: Vec<(u32, Range<usize>)> = Vec::new();
        let mut page_lookup: HashMap<u32, usize> = HashMap::new();
        let mut open_page: Option<(u32, usize)> = None;

        let base_ptr = raw.as_ptr() as usize;
        for line in raw.lines() {
            let line_start = line.as_ptr() as usize - base_ptr;
            let bytes = line.as_bytes();
            let Some(&first) = bytes.first() else {
                continue;
            };
            match first {
                b'I' => {
                    if let Some(rest) = line.strip_prefix("Input:")
                        && let Some((tag_s, path)) = rest.split_once(':')
                        && let Ok(tag) = tag_s.parse::<u32>()
                    {
                        let p_start = path.as_ptr() as usize - base_ptr;
                        let p_end = p_start + path.len();
                        inputs.push((tag, p_start..p_end));
                        if !seen_content {
                            header_input_count = inputs.len();
                        }
                    }
                }
                b'C' if !seen_content && line == "Content:" => {
                    seen_content = true;
                }
                b'{' => {
                    if let Ok(page) = line[1..].parse::<u32>() {
                        let body_start = (line_start + line.len()).min(raw.len());
                        open_page = Some((page, body_start));
                    }
                }
                b'}' => {
                    if let Some((page, body_start)) = open_page.take() {
                        let idx = page_ranges.len();
                        page_ranges.push((page, body_start..line_start));
                        page_lookup.entry(page).or_insert(idx);
                    }
                }
                b'U' | b'M' | b'X' | b'Y' if open_page.is_none() => {
                    scale.read(line);
                }
                _ => {}
            }
        }
        if let Some((page, body_start)) = open_page {
            let idx = page_ranges.len();
            page_ranges.push((page, body_start..raw.len()));
            page_lookup.entry(page).or_insert(idx);
        }

        Self {
            raw,
            scale,
            inputs,
            header_input_count,
            page_ranges,
            page_lookup,
        }
    }

    pub(crate) fn header_input_paths(&self) -> impl Iterator<Item = &str> {
        self.inputs[..self.header_input_count]
            .iter()
            .map(|(_, r)| &self.raw[r.clone()])
    }

    pub(crate) fn all_input_paths(&self) -> impl Iterator<Item = &str> {
        self.inputs.iter().map(|(_, r)| &self.raw[r.clone()])
    }

    pub(crate) fn page_body(&self, page: u32) -> Option<&str> {
        let &idx = self.page_lookup.get(&page)?;
        Some(&self.raw[self.page_ranges[idx].1.clone()])
    }
}

static SYNCTEX_CACHE: Mutex<Vec<(SyncTexStamp, Arc<ParsedSyncTex>)>> = Mutex::new(Vec::new());

fn map_stamp(map: &Path) -> Option<SyncTexStamp> {
    let meta = std::fs::metadata(map).ok()?;
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as i128);
    Some(SyncTexStamp {
        path: map.to_path_buf(),
        mtime_ns,
        size: meta.len(),
    })
}

/// Evict cached SyncTeX maps (e.g. on project switch to release RAM promptly).
pub fn clear_synctex_cache() {
    if let Ok(mut cache) = SYNCTEX_CACHE.lock() {
        cache.clear();
    }
}

/// Read and decompress a `.synctex.gz` or plain `.synctex` file using a 64 KiB buffered reader.
pub fn read_synctex_file(map: &Path) -> Option<String> {
    if map.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("gz")) {
        let file = std::fs::File::open(map).ok()?;
        let gz_len = file.metadata().map(|m| m.len() as usize).unwrap_or(0);
        let reader = BufReader::with_capacity(64 * 1024, file);
        let mut text = String::with_capacity(gz_len.saturating_mul(4).min(8 * 1024 * 1024));
        flate2::read::MultiGzDecoder::new(reader)
            .read_to_string(&mut text)
            .ok()?;
        return Some(text);
    }
    std::fs::read_to_string(map).ok()
}

/// Load a SyncTeX map with `(path, mtime, size)` 2-slot LRU caching (capped at 64 MiB uncompressed).
pub(crate) fn load_synctex_cached(map: &Path) -> Option<Arc<ParsedSyncTex>> {
    let stamp = map_stamp(map)?;
    if let Ok(mut cache) = SYNCTEX_CACHE.lock()
        && let Some(pos) = cache.iter().position(|(s, _)| *s == stamp)
    {
        if pos != 0 {
            let entry = cache.remove(pos);
            cache.insert(0, entry);
        }
        return Some(cache[0].1.clone());
    }

    let raw = read_synctex_file(map)?;
    let raw_len = raw.len();
    let parsed = Arc::new(ParsedSyncTex::build(raw));
    if raw_len <= SYNCTEX_CACHE_MAX_BYTES
        && let Ok(mut cache) = SYNCTEX_CACHE.lock()
    {
        cache.retain(|(s, _)| s.path != stamp.path);
        cache.insert(0, (stamp, parsed.clone()));
        cache.truncate(SYNCTEX_CACHE_SLOTS);
    }
    Some(parsed)
}

#[derive(Default)]
struct SmallTagSet {
    inline: [u32; 4],
    inline_len: usize,
    overflow: Vec<u32>,
}

impl SmallTagSet {
    fn insert(&mut self, tag: u32) {
        if self.contains(tag) {
            return;
        }
        if self.inline_len < self.inline.len() {
            self.inline[self.inline_len] = tag;
            self.inline_len += 1;
        } else {
            self.overflow.push(tag);
        }
    }

    #[inline]
    fn contains(&self, tag: u32) -> bool {
        for i in 0..self.inline_len {
            if self.inline[i] == tag {
                return true;
            }
        }
        !self.overflow.is_empty() && self.overflow.contains(&tag)
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.inline_len == 0
    }
}

/// Fast prefix parse of `<tag>,<line>:` before parsing any floating-point coordinates.
#[inline]
fn parse_tag_line(record_body: &str) -> Option<(u32, u32, &str)> {
    let (source, rest) = record_body.split_once(':')?;
    let (tag_s, line_s) = source.split_once(',')?;
    let tag = tag_s.parse::<u32>().ok()?;
    let line = line_s.parse::<u32>().ok()?;
    Some((tag, line, rest))
}

/// One horizontal box on a page: what `synctex view` reports vs what TeX actually laid out.
pub struct Correction {
    pub reported: PdfSyncTarget,
    pub laid_out: PdfSyncTarget,
}

pub(crate) fn corrections_cached(parsed: &ParsedSyncTex, page: u32) -> Vec<Correction> {
    let Some(body) = parsed.page_body(page) else {
        return Vec::new();
    };
    corrections_in_page_body(body, &parsed.scale, page)
}

fn corrections_in_page_body(body: &str, scale: &Scale, page: u32) -> Vec<Correction> {
    let mut stack: Vec<Frame> = Vec::new();
    let mut boxes: Vec<(Visible, Option<Visible>)> = Vec::new();

    for record in body.lines() {
        let Some(&kind_b) = record.as_bytes().first() else {
            continue;
        };
        let kind = kind_b as char;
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

        if !matches!(kind, '(' | '[' | 'h' | 'k' | 'g' | '$' | 'x') {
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
                let Some(width) = node.first_length() else {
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

/// Fast cached inverse lookup using pre-indexed inputs and O(1) page byte range.
pub(crate) fn source_at_cached(
    parsed: &ParsedSyncTex,
    page: u32,
    (x, y): (f64, f64),
    counts: impl Fn(&str) -> bool,
) -> Option<(String, u32, u32)> {
    let body = parsed.page_body(page)?;
    let mut inputs: HashMap<u32, &str> = HashMap::with_capacity(parsed.inputs.len());
    for &(tag, ref range) in &parsed.inputs {
        let path = &parsed.raw[range.clone()];
        if counts(path) {
            inputs.insert(tag, path);
        }
    }
    if inputs.is_empty() {
        return None;
    }

    let mut depth = 0_usize;
    let mut best: Option<(Rank, u32, u32)> = None;
    for record in body.lines() {
        let Some(&kind_b) = record.as_bytes().first() else {
            continue;
        };
        let kind = kind_b as char;
        if matches!(kind, ')' | ']') {
            depth = depth.saturating_sub(1);
            continue;
        }
        let is_open = matches!(kind, '(' | '[');
        let Some((tag, line, rest)) = parse_tag_line(&record[1..]) else {
            continue;
        };
        if is_open {
            depth += 1;
        }
        if line == 0 || !inputs.contains_key(&tag) {
            continue;
        }
        let Some(node) = Node::parse_after_source(tag, line, rest) else {
            continue;
        };
        let target = parsed
            .scale
            .target(page, Visible::new(&node, node.size().unwrap_or_default()));
        let key = (target.distance(x, y), target.area(), Reverse(depth));
        if best.as_ref().is_none_or(|(best, ..)| key < *best) {
            best = Some((key, node.tag, node.line));
        }
    }
    let (_, tag, line) = best?;
    Some((inputs.get(&tag)?.to_string(), line, tag))
}

/// Fast cached forward range lookup using pre-indexed inputs and integer tag pre-filtering.
pub(crate) fn forward_all_at_cached(
    parsed: &ParsedSyncTex,
    lines: std::ops::RangeInclusive<u32>,
    mut matches_file: impl FnMut(&str) -> bool,
) -> Vec<PdfSyncTarget> {
    let mut matching_tags = SmallTagSet::default();
    for &(tag, ref range) in &parsed.inputs {
        if matches_file(&parsed.raw[range.clone()]) {
            matching_tags.insert(tag);
        }
    }
    if matching_tags.is_empty() {
        return Vec::new();
    }

    let lo = *lines.start();
    let hi = *lines.end();
    let mut hits: Vec<PdfSyncTarget> = Vec::new();
    let mut min_diff = u32::MAX;

    for &(current_page, ref range) in &parsed.page_ranges {
        // Once we have exact matches on a page, later pages cannot improve or join `hits`.
        if min_diff == 0 && hits.first().is_some_and(|hit| hit.page != current_page) {
            break;
        }
        let body = &parsed.raw[range.clone()];
        for record in body.lines() {
            let Some(&kind_b) = record.as_bytes().first() else {
                continue;
            };
            if !matches!(kind_b, b'(' | b'[' | b'h' | b'v' | b'x' | b'k' | b'g' | b'$') {
                continue;
            }
            let Some((tag, line, rest)) = parse_tag_line(&record[1..]) else {
                continue;
            };
            if line == 0 || !matching_tags.contains(tag) {
                continue;
            }
            let line_diff = line.abs_diff(line.clamp(lo, hi));
            if line_diff < min_diff {
                min_diff = line_diff;
                hits.clear();
            }
            if line_diff > min_diff || hits.first().is_some_and(|hit| hit.page != current_page) {
                continue;
            }
            let Some(node) = Node::parse_after_source(tag, line, rest) else {
                continue;
            };
            let size = node
                .size()
                .unwrap_or((24.0 * SP_PER_BP, 12.0 * SP_PER_BP, 0.0));
            let mut target = parsed.scale.target(current_page, Visible::new(&node, size));
            if target.width <= 0.5 {
                target.width = 48.0;
            }
            if target.height <= 0.5 {
                target.height = 12.0;
                target.y = (target.y - 12.0).max(0.0);
            }
            target.y = target.y.max(0.0);
            hits.push(target);
        }
    }

    hits
}

/// Fast cached heading-page scan: resolves only `(tag, line)` integers with zero float parsing.
pub(crate) fn heading_pages_cached(
    parsed: &ParsedSyncTex,
    count: usize,
    mut headings: impl FnMut(&str) -> Vec<(usize, u32)>,
) -> Vec<Option<u32>> {
    let mut asked: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    let mut relevant_tags = SmallTagSet::default();
    for &(tag, ref range) in &parsed.inputs {
        for (index, line) in headings(&parsed.raw[range.clone()]) {
            if index < count {
                relevant_tags.insert(tag);
                asked.entry((tag, line)).or_default().push(index);
            }
        }
    }
    if asked.is_empty() {
        return vec![None; count];
    }

    let mut pages = vec![None; count];
    let mut recorded = vec![None; count];
    let mut waiting: Vec<(usize, u32, u32)> = Vec::new();
    let mut remaining = count;

    for &(page, ref range) in &parsed.page_ranges {
        if remaining == 0 {
            break;
        }
        waiting.clear();
        let body = &parsed.raw[range.clone()];
        for record in body.lines() {
            let Some(&kind_b) = record.as_bytes().first() else {
                continue;
            };
            if matches!(kind_b, b')' | b']' | b'I' | b'!') {
                continue;
            }
            let Some((tag, line, _)) = parse_tag_line(&record[1..]) else {
                continue;
            };
            if line == 0 || !relevant_tags.contains(tag) {
                continue;
            }
            waiting.retain(|&(index, w_tag, w_line)| {
                let followed = w_tag == tag && line > w_line;
                if followed && pages[index].is_none() {
                    pages[index] = Some(page);
                    remaining = remaining.saturating_sub(1);
                }
                !followed
            });
            for &index in asked.get(&(tag, line)).into_iter().flatten() {
                if pages[index].is_none() && recorded[index].is_none_or(|(t, _)| t == tag) {
                    recorded[index] = Some((tag, page));
                    if !waiting.iter().any(|&(w, t, _)| w == index && t == tag) {
                        waiting.push((index, tag, line));
                    }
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
    lengths: [f64; 3],
    len_count: u8,
}

impl Node {
    fn parse(record: &str) -> Option<Self> {
        let (tag, line, rest) = parse_tag_line(record)?;
        Self::parse_after_source(tag, line, rest)
    }

    #[inline]
    fn parse_after_source(tag: u32, line: u32, rest: &str) -> Option<Self> {
        let (coords, lengths_part) = match rest.split_once(':') {
            Some((c, l)) => (c, Some(l)),
            None => (rest, None),
        };
        let (h, v) = coords.split_once(',')?;
        let mut lengths = [0.0f64; 3];
        let mut len_count = 0u8;
        if let Some(lengths_str) = lengths_part {
            for part in lengths_str.split(',') {
                if (len_count as usize) >= lengths.len() {
                    return None;
                }
                lengths[len_count as usize] = part.parse().ok()?;
                len_count += 1;
            }
        }
        Some(Self {
            tag,
            line,
            h: h.parse().ok()?,
            v: v.parse().ok()?,
            lengths,
            len_count,
        })
    }

    #[inline]
    fn first_length(&self) -> Option<f64> {
        (self.len_count >= 1).then_some(self.lengths[0])
    }

    #[inline]
    fn size(&self) -> Option<(f64, f64, f64)> {
        (self.len_count == 3).then_some((self.lengths[0], self.lengths[1], self.lengths[2]))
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
