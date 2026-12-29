//! Variable-height prefix-sum index for AI message stream virtualization,
//! minimap coordinate projection, and upward-scroll anchoring.

use std::ops::Range;

/// Below this item count we mount all transcript entries directly while still
/// recording their measured heights so minimap coordinates stay exact.
pub(super) const VIRTUALIZE_MIN_ITEMS: usize = 16;

#[derive(Clone, Debug)]
pub(super) struct TranscriptHeightIndex {
    heights: Vec<f32>,
    measured: Vec<bool>,
    /// Start Y of each item relative to the start of the item stack (includes `gap`).
    tops: Vec<f32>,
    total_height: f32,
    gap: f32,
    measured_width: f32,
}

impl TranscriptHeightIndex {
    pub(super) fn new(gap: f32) -> Self {
        Self {
            heights: Vec::new(),
            measured: Vec::new(),
            tops: Vec::new(),
            total_height: 0.0,
            gap,
            measured_width: 0.0,
        }
    }

    pub(super) fn clear(&mut self) {
        self.heights.clear();
        self.measured.clear();
        self.tops.clear();
        self.total_height = 0.0;
        self.measured_width = 0.0;
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.heights.len()
    }

    /// Reconcile logical item count and unmeasured estimates. Existing measured heights
    /// are retained as warm estimates across width changes so continuous resizing never jumps.
    pub(super) fn sync(&mut self, estimates: &[f32], width: f32) {
        let count = estimates.len();
        if width > 1.0 && (self.measured_width - width).abs() > 2.0 {
            self.measured_width = width;
            self.measured.fill(false);
        }
        if self.heights.len() > count {
            self.heights.truncate(count);
            self.measured.truncate(count);
        } else if self.heights.len() < count {
            let prev = self.heights.len();
            self.heights.reserve(count - prev);
            self.measured.reserve(count - prev);
            for &est in &estimates[prev..] {
                self.heights.push(est.max(24.0));
                self.measured.push(false);
            }
        }
        for i in 0..count {
            if !self.measured[i] && self.heights[i] <= 0.0 {
                self.heights[i] = estimates[i].max(24.0);
            }
        }
        self.recompute_tops();
    }

    /// Record a freshly laid-out height for `index`. Returns `Some(new - old)` when the
    /// height changed meaningfully (> 0.5 px) so the caller can anchor scroll position.
    pub(super) fn record_measured(&mut self, index: usize, height: f32) -> Option<f32> {
        if index >= self.heights.len() || !height.is_finite() || height <= 0.0 {
            return None;
        }
        let prev = self.heights[index];
        self.measured[index] = true;
        let delta = height - prev;
        if delta.abs() <= 0.5 {
            return None;
        }
        self.heights[index] = height;
        self.recompute_tops();
        Some(delta)
    }

    pub(super) fn item_top(&self, index: usize) -> Option<f32> {
        self.tops.get(index).copied()
    }

    pub(super) fn item_height(&self, index: usize) -> Option<f32> {
        self.heights.get(index).copied()
    }

    pub(super) fn item_bottom(&self, index: usize) -> Option<f32> {
        Some(self.item_top(index)? + self.item_height(index)?)
    }

    /// Spacer height needed to represent an unmounted contiguous range `span` inside a flex
    /// column whose parent applies `self.gap` between every direct child.
    ///
    /// Replacing `k` items (which contribute `sum(h) + (k - 1) * gap` internally) with a
    /// single spacer child keeps the total column height exact.
    pub(super) fn spacer_height_for_range(&self, span: Range<usize>) -> f32 {
        if span.is_empty() || span.end > self.heights.len() {
            return 0.0;
        }
        let first_top = self.tops[span.start];
        let last_bottom = self.tops[span.end - 1] + self.heights[span.end - 1];
        (last_bottom - first_top).max(0.0)
    }

    /// Compute the contiguous logical item range intersecting `[scroll_top - overscan, scroll_top + viewport_h + overscan]`.
    pub(super) fn visible_range(
        &self,
        scroll_top: f32,
        viewport_h: f32,
        overscan: f32,
    ) -> Range<usize> {
        let count = self.heights.len();
        if count == 0 {
            return 0..0;
        }
        if count <= VIRTUALIZE_MIN_ITEMS {
            return 0..count;
        }
        let min_y = (scroll_top - overscan).max(0.0);
        let max_y = scroll_top + viewport_h.max(320.0) + overscan;

        let start = self
            .tops
            .partition_point(|&top| {
                // Find first item whose bottom >= min_y.
                // Using `top` alone can step 1 item too far, so back up by 1 below.
                top < min_y
            })
            .saturating_sub(1);
        let mut start = start;
        while start + 1 < count && self.tops[start] + self.heights[start] < min_y {
            start += 1;
        }

        let mut end = start;
        while end < count && self.tops[end] <= max_y {
            end += 1;
        }
        start..end.max((start + 1).min(count))
    }

    /// Merge `visible` with any additional `pinned` item indices (e.g. active streaming tail,
    /// inline edit, active selection/popover, active glide target) into sorted, disjoint
    /// contiguous ranges to mount.
    pub(super) fn build_mount_spans(
        total: usize,
        visible: Range<usize>,
        pinned: &[usize],
    ) -> Vec<Range<usize>> {
        if total == 0 {
            return Vec::new();
        }
        if total <= VIRTUALIZE_MIN_ITEMS {
            return vec![0..total];
        }
        let mut ranges: Vec<Range<usize>> = Vec::with_capacity(1 + pinned.len());
        if !visible.is_empty() {
            ranges.push(visible.start.min(total)..visible.end.min(total));
        }
        for &idx in pinned {
            if idx < total {
                ranges.push(idx..idx + 1);
            }
        }
        ranges.sort_by_key(|r| (r.start, r.end));
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
        for r in ranges {
            if let Some(last) = merged.last_mut()
                && r.start <= last.end
            {
                last.end = last.end.max(r.end);
            } else {
                merged.push(r);
            }
        }
        merged
    }

    fn recompute_tops(&mut self) {
        self.tops.clear();
        self.tops.reserve(self.heights.len());
        let mut y = 0.0_f32;
        for (i, &h) in self.heights.iter().enumerate() {
            if i > 0 {
                y += self.gap;
            }
            self.tops.push(y);
            y += h;
        }
        self.total_height = y;
    }
}

/// Collapse whitespace on the fly and stop immediately once `max_chars` characters
/// have been collected, avoiding full-message `split_whitespace().collect().join(" ")`.
pub(super) fn summarize_preview(text: &str, max_chars: usize) -> String {
    if max_chars == 0 || text.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(max_chars.min(text.len()));
    let mut count = 0usize;
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if count > 0 {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            if count >= max_chars {
                break;
            }
            out.push(' ');
            count += 1;
            pending_space = false;
        }
        if count >= max_chars {
            break;
        }
        out.push(ch);
        count += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_index_prefix_sums_and_spacers_preserve_exact_column_height() {
        let mut idx = TranscriptHeightIndex::new(12.0);
        let est = vec![100.0; 40];
        idx.sync(&est, 600.0);
        assert_eq!(idx.len(), 40);
        assert_eq!(idx.item_top(0), Some(0.0));
        assert_eq!(idx.item_top(1), Some(112.0));

        // Replacing items 0..10 with a spacer + mounting 10..20 + spacer 20..40
        // must match total column height when flex parent adds `gap` between children.
        let top_spacer = idx.spacer_height_for_range(0..10);
        let mid_height = idx.spacer_height_for_range(10..20);
        let bot_spacer = idx.spacer_height_for_range(20..40);
        let reconstructed = top_spacer + 12.0 + mid_height + 12.0 + bot_spacer;
        let expected_total = idx.item_bottom(39).unwrap();
        assert!((reconstructed - expected_total).abs() < 1e-3);

        // Measuring item 5 adjusts tops of downstream items and returns exact delta.
        let delta = idx.record_measured(5, 260.0).unwrap();
        assert!((delta - 160.0).abs() < 1e-3);
        assert!((idx.item_top(10).unwrap() - (10.0 * 112.0 + 160.0)).abs() < 1e-3);
    }

    #[test]
    fn visible_range_and_mount_spans_pin_distant_active_items() {
        let mut idx = TranscriptHeightIndex::new(12.0);
        idx.sync(&vec![100.0; 100], 600.0);
        let vis = idx.visible_range(3000.0, 720.0, 500.0);
        assert!(vis.start > 15 && vis.end < 50);

        let spans = TranscriptHeightIndex::build_mount_spans(100, vis.clone(), &[99, vis.start]);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0], vis);
        assert_eq!(spans[1], 99..100);
    }

    #[test]
    fn summarize_preview_collapses_whitespace_and_stops_at_budget() {
        assert_eq!(
            summarize_preview("  hello   world\n\tfoo  bar  ", 11),
            "hello world"
        );
        assert_eq!(summarize_preview("   \n\t  ", 10), "");
        assert_eq!(summarize_preview("中文\n  测试   摘要", 5), "中文 测试");
    }
}
