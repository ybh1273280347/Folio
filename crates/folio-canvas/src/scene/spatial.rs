use super::{Element, ElementKind, WBounds};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

type Cell = (i32, i32);

#[derive(Debug, Clone, Copy, PartialEq)]
struct Cells(Cell, Cell);

impl Cells {
    fn covering(b: WBounds) -> Option<Self> {
        let cell = |v: f64| (v / 128.).floor() as i32;
        let (x, y) = (cell(b.x), cell(b.y));
        let (r, d) = (cell(b.right()), cell(b.bottom()));
        let count = (1 + u64::from(x.abs_diff(r))).saturating_mul(1 + u64::from(y.abs_diff(d)));
        (count <= 64).then_some(Self((x, y), (r, d)))
    }

    fn iter(self) -> impl Iterator<Item = Cell> {
        let Self((x, y), (r, d)) = self;
        (x..=r).flat_map(move |i| (y..=d).map(move |j| (i, j)))
    }
}

#[derive(Debug, Default)]
pub(super) struct Grid {
    buckets: HashMap<Cell, Vec<usize>>,
    large: Vec<usize>,
    entries: Vec<(Option<Cells>, f64)>,
    dirty: HashSet<usize>,
}

impl Grid {
    pub fn mark(&mut self, index: usize) {
        if index < self.entries.len() {
            self.dirty.insert(index);
        }
    }

    fn update(&mut self, i: usize, el: &Element) {
        let padding = (el.effective_stroke_width() * 0.5).max(2.);
        let b = el.bounds;
        // Query expansion is twice the tolerance. More eccentric ellipses use the overflow list.
        let cells = if matches!(el.kind, ElementKind::Ellipse) && b.w.max(b.h) > 2. * b.w.min(b.h) {
            None
        } else {
            Cells::covering(el.hit_bounds(padding))
        };
        if let Some(entry) = self.entries.get_mut(i) {
            let (old, _) = std::mem::replace(entry, (cells, padding));
            if old == cells {
                return;
            }
            if let Some(old) = old {
                for key in old.iter() {
                    let bucket = self.buckets.get_mut(&key).unwrap();
                    bucket.retain(|&j| j != i);
                    if bucket.is_empty() {
                        self.buckets.remove(&key);
                    }
                }
            } else {
                self.large.retain(|&j| j != i);
            }
        } else {
            self.entries.push((cells, padding));
        }
        if let Some(cells) = cells {
            for key in cells.iter() {
                self.buckets.entry(key).or_default().push(i);
            }
        } else {
            self.large.push(i);
        }
    }

    pub fn candidates(&mut self, elements: &[Arc<Element>], area: WBounds) -> Vec<usize> {
        let mut dirty = std::mem::take(&mut self.dirty);
        for i in dirty.drain() {
            self.update(i, &elements[i]);
        }
        self.dirty = dirty;
        for (i, el) in elements.iter().enumerate().skip(self.entries.len()) {
            self.update(i, el);
        }
        let Some(cells) = Cells::covering(area) else {
            return (0..elements.len()).collect();
        };
        let mut ids = self.large.clone();
        for key in cells.iter() {
            if let Some(bucket) = self.buckets.get(&key) {
                ids.extend_from_slice(bucket);
            }
        }
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    pub fn padding(&self, i: usize) -> f64 {
        self.entries[i].1
    }
}
