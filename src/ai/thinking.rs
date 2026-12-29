//! The thinking scroll box keeps native text shaping off the UI thread for long streams,
//! caching shaped paragraph segments and painting only lines intersecting the viewport.

use super::{
    ProcessStyle,
    stream::{SOFT_EDGE_CHARS, soft_edge_color},
};
use crate::ui::SPACING;
use gpui_kit::{base::ElementExt, *};
use std::sync::Arc;

const INLINE_LAYOUT_BYTES: usize = 8 * 1024;
const SEGMENT_TARGET_BYTES: usize = 2 * 1024;

pub(super) fn render_thinking_detail(
    id: SharedString,
    text: String,
    streaming: bool,
    front_chars: Option<f32>,
    is_dark: bool,
    reduced_motion: bool,
    ui_font: &SharedString,
    ps: ProcessStyle,
) -> AnyElement {
    ThinkingScrollBox {
        id,
        source: text.into(),
        streaming,
        front_chars,
        is_dark,
        reduced_motion,
        ui_font: ui_font.clone(),
        ps,
    }
    .into_any_element()
}

#[derive(IntoElement)]
struct ThinkingScrollBox {
    id: SharedString,
    source: SharedString,
    streaming: bool,
    front_chars: Option<f32>,
    is_dark: bool,
    reduced_motion: bool,
    ui_font: SharedString,
    ps: ProcessStyle,
}

impl RenderOnce for ThinkingScrollBox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let content = window.use_keyed_state((self.id.clone(), 44usize), cx, |_, _| ThinkingText {
            source: self.source.clone(),
            streaming: self.streaming,
            front_chars: self.front_chars,
            is_dark: self.is_dark,
            reduced_motion: self.reduced_motion,
            scroll: ScrollHandle::default(),
            geometry: None,
            prepared: None,
            worker: None,
        });
        let current = content.read(cx);
        let scroll = current.scroll.clone();
        if current.source != self.source
            || current.streaming != self.streaming
            || current.front_chars != self.front_chars
            || current.is_dark != self.is_dark
            || current.reduced_motion != self.reduced_motion
        {
            content.update(cx, |content, cx| {
                if content
                    .prepared
                    .as_ref()
                    .is_some_and(|prepared| !self.source.starts_with(prepared.source.as_str()))
                {
                    content.prepared = None;
                }
                content.source = self.source;
                content.streaming = self.streaming;
                content.front_chars = self.front_chars;
                content.is_dark = self.is_dark;
                content.reduced_motion = self.reduced_motion;
                cx.notify();
            });
        }
        if self.streaming {
            scroll.scroll_to_bottom();
        }
        div()
            .relative()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id(self.id)
                    .track_scroll(&scroll)
                    .pl(SPACING.inset_compact)
                    .pr(px(16.))
                    .py(SPACING.inline_tight)
                    .max_h(px(160.))
                    .overflow_y_scroll()
                    .font_family(self.ui_font)
                    .text_size(self.ps.detail_size)
                    .line_height(relative(1.55))
                    .text_color(self.ps.fg_secondary)
                    .child(content),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(crate::ui::scrollbar_vertical(&scroll)),
            )
    }
}

fn build_soft_edge_runs(
    source: &str,
    base_style: &TextStyle,
    front_chars: f32,
    is_dark: bool,
) -> Vec<TextRun> {
    let total_chars = if source.is_ascii() {
        source.len()
    } else {
        source
            .as_bytes()
            .iter()
            .filter(|&&b| (b & 0xC0) != 0x80)
            .count()
    };
    let max_effect_dist = 2.4 * SOFT_EDGE_CHARS;
    let first_effect_char = (front_chars - max_effect_dist).floor().max(0.0) as usize;
    if first_effect_char >= total_chars {
        return vec![base_style.to_run(source.len())];
    }

    let tail_chars = total_chars - first_effect_char;
    let split_byte = if source.is_ascii() {
        first_effect_char
    } else if tail_chars <= total_chars / 2 {
        source
            .char_indices()
            .rev()
            .nth(tail_chars - 1)
            .map_or(0, |(idx, _)| idx)
    } else {
        source
            .char_indices()
            .nth(first_effect_char)
            .map_or(source.len(), |(idx, _)| idx)
    };

    let base_rgba: Rgba = base_style.color.into();
    let mut runs = Vec::with_capacity(tail_chars.min(64) + 1);
    if split_byte > 0 {
        runs.push(base_style.to_run(split_byte));
    }
    for (offset, ch) in source[split_byte..].chars().enumerate() {
        let char_ix = first_effect_char + offset;
        let distance = (front_chars - char_ix as f32).max(0.0);
        let mut style = base_style.clone();
        style.color = soft_edge_color(base_rgba, distance, is_dark).into();
        runs.push(style.to_run(ch.len_utf8()));
    }

    if runs.is_empty() && !source.is_empty() {
        runs.push(base_style.to_run(source.len()));
    }
    runs
}

/// Partition `source` into stable ~2 KiB line-aligned ranges.
/// Because breaks always happen right after `\n` (or at UTF-8 boundaries when a single
/// line exceeds 2× target), appending to `source` never alters any completed prefix segment.
fn segment_ranges(source: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let len = source.len();
    while start < len {
        let remaining = len - start;
        if remaining <= SEGMENT_TARGET_BYTES {
            out.push(start..len);
            break;
        }
        let search_from = source.ceil_char_boundary(start + SEGMENT_TARGET_BYTES);
        let hard_cap = source.floor_char_boundary((start + SEGMENT_TARGET_BYTES * 2).min(len));
        let end = if let Some(rel_nl) = source[search_from..hard_cap].find('\n') {
            search_from + rel_nl + 1
        } else if let Some(rel_nl) = source[start..search_from].rfind('\n') {
            start + rel_nl + 1
        } else {
            hard_cap.max(source.ceil_char_boundary((start + 1).min(len)))
        };
        out.push(start..end);
        start = end;
    }
    out
}

/// Return the range of segment indices whose vertical span `[y_offset, y_offset + height]`
/// intersects `[clip_top, clip_bottom]`.
fn visible_segment_range(
    segments: &[Arc<PreparedThinkingSegment>],
    origin_y: f32,
    clip_top: f32,
    clip_bottom: f32,
) -> std::ops::Range<usize> {
    if segments.is_empty() {
        return 0..0;
    }
    let rel_top = clip_top - origin_y;
    let rel_bottom = clip_bottom - origin_y;
    let start = segments.partition_point(|seg| {
        f32::from(seg.y_offset) + f32::from(seg.height) < rel_top
    });
    let mut end = start;
    while end < segments.len() && f32::from(segments[end].y_offset) <= rel_bottom {
        end += 1;
    }
    start..end
}

#[derive(Clone, PartialEq)]
struct TextGeometry {
    width: Pixels,
    style: TextStyle,
    font_size: Pixels,
    line_height: Pixels,
}

struct PreparedThinkingSegment {
    byte_range: std::ops::Range<usize>,
    lines: Vec<WrappedLine>,
    height: Pixels,
    y_offset: Pixels,
}

struct PreparedThinkingText {
    source: SharedString,
    geometry: TextGeometry,
    segments: Vec<Arc<PreparedThinkingSegment>>,
    height: Pixels,
}

struct ThinkingText {
    source: SharedString,
    streaming: bool,
    front_chars: Option<f32>,
    is_dark: bool,
    reduced_motion: bool,
    scroll: ScrollHandle,
    geometry: Option<TextGeometry>,
    prepared: Option<Arc<PreparedThinkingText>>,
    worker: Option<Task<()>>,
}

impl ThinkingText {
    fn prepare_latest(&mut self, cx: &mut Context<Self>) {
        let Some(geometry) = self.geometry.as_ref() else {
            return;
        };
        if self.source.len() <= INLINE_LAYOUT_BYTES
            || self.worker.is_some()
            || self.prepared.as_ref().is_some_and(|prepared| {
                prepared.source == self.source && prepared.geometry == *geometry
            })
        {
            return;
        }
        let source = self.source.clone();
        let geometry = geometry.clone();
        let previous = self
            .prepared
            .as_ref()
            .filter(|prev| {
                prev.geometry == geometry && source.starts_with(prev.source.as_str())
            })
            .cloned();
        let text_system = cx.text_system().clone();

        let prepare = cx.background_spawn(async move {
            let ranges = segment_ranges(source.as_str());
            let mut segments: Vec<Arc<PreparedThinkingSegment>> =
                Vec::with_capacity(ranges.len());
            let mut reuse_count = 0usize;
            if let Some(prev) = previous.as_ref() {
                // Reuse every completed prefix segment whose byte range is unchanged.
                // Stop before the last previous segment unless it ended on a newline and
                // its exact range matches the new partition.
                for (prev_seg, new_range) in prev.segments.iter().zip(ranges.iter()) {
                    if prev_seg.byte_range == *new_range
                        && source.as_bytes().get(new_range.end.saturating_sub(1)) == Some(&b'\n')
                    {
                        segments.push(prev_seg.clone());
                        reuse_count += 1;
                    } else {
                        break;
                    }
                }
            }

            let mut y_offset = segments
                .last()
                .map_or(px(0.), |last| last.y_offset + last.height);
            let window_text_system = WindowTextSystem::new(text_system);
            for range in &ranges[reuse_count..] {
                // Strip the single trailing newline between segments so `shape_text` does not
                // emit a spurious blank line at every segment boundary.
                let slice = &source[range.clone()];
                let display = slice.strip_suffix('\n').unwrap_or(slice);
                let run = geometry.style.to_run(display.len());
                let lines: Vec<_> = window_text_system
                    .shape_text(
                        SharedString::from(display.to_owned()),
                        geometry.font_size,
                        &[run],
                        Some(geometry.width),
                        None,
                    )
                    .expect("thinking segment has one style run covering all bytes")
                    .into_iter()
                    .collect();
                let seg_height: Pixels = lines
                    .iter()
                    .map(|line| line.size(geometry.line_height).height)
                    .sum();
                segments.push(Arc::new(PreparedThinkingSegment {
                    byte_range: range.clone(),
                    lines,
                    height: seg_height,
                    y_offset,
                }));
                y_offset += seg_height;
            }

            Arc::new(PreparedThinkingText {
                source,
                geometry,
                segments,
                height: y_offset,
            })
        });
        self.worker = Some(cx.spawn(async move |text, cx| {
            let prepared = prepare.await;
            let _ = text.update(cx, |text, cx| {
                text.worker = None;
                // A completed prefix remains useful during a fast stream. Replacements
                // and geometry changes invalidate results. The next pass uses the latest input.
                if text.geometry.as_ref() == Some(&prepared.geometry)
                    && text.source.starts_with(prepared.source.as_str())
                {
                    text.prepared = Some(prepared);
                    if text.streaming {
                        text.scroll.scroll_to_bottom();
                    }
                    cx.notify();
                }
                text.prepare_latest(cx);
            });
        }));
    }
}

impl Render for ThinkingText {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = div().relative().w_full();
        if self.source.len() <= INLINE_LAYOUT_BYTES {
            if let Some(front) = self.front_chars.filter(|_| !self.reduced_motion) {
                let style = window.text_style();
                let runs = build_soft_edge_runs(&self.source, &style, front, self.is_dark);
                return body.child(StyledText::new(self.source.clone()).with_runs(runs));
            }
            return body.child(self.source.clone());
        }

        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.pixel_snap(
            style
                .line_height
                .to_pixels(font_size.into(), window.rem_size()),
        );
        let entity = cx.entity();
        let body = body.on_prepaint(move |bounds, _, cx| {
            let geometry = TextGeometry {
                width: bounds.size.width,
                style,
                font_size,
                line_height,
            };
            let current = entity.read(cx);
            if current.geometry.as_ref() != Some(&geometry)
                || (current.worker.is_none()
                    && current.prepared.as_ref().is_none_or(|prepared| {
                        prepared.source != current.source || prepared.geometry != geometry
                    }))
            {
                entity.update(cx, |text, cx| {
                    text.geometry = Some(geometry);
                    text.prepare_latest(cx);
                });
            }
        });

        if let Some(prepared) = self.prepared.clone() {
            let height = prepared.height;
            body.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        let line_height = prepared.geometry.line_height;
                        let clip = window.content_mask().bounds;
                        let pad = f32::from(line_height);
                        let clip_top = f32::from(clip.top()) - pad;
                        let clip_bottom = f32::from(clip.bottom()) + pad;
                        let vis_range = visible_segment_range(
                            &prepared.segments,
                            f32::from(bounds.origin.y),
                            clip_top,
                            clip_bottom,
                        );
                        for seg in &prepared.segments[vis_range] {
                            let mut origin = point(bounds.origin.x, bounds.origin.y + seg.y_offset);
                            for line in &seg.lines {
                                let line_h = line.size(line_height).height;
                                let top_y = f32::from(origin.y);
                                let bot_y = top_y + f32::from(line_h);
                                if bot_y >= clip_top && top_y <= clip_bottom {
                                    line.paint(
                                        origin,
                                        line_height,
                                        prepared.geometry.style.text_align,
                                        Some(bounds),
                                        window,
                                        cx,
                                    )
                                    .expect("paint prepared thinking text");
                                }
                                origin.y += line_h;
                                if f32::from(origin.y) > clip_bottom {
                                    break;
                                }
                            }
                        }
                    },
                )
                .w_full()
                .h(height),
            )
        } else {
            // A bounded prefix keeps the first paint immediate while the full layout is pending.
            let end = self.source.floor_char_boundary(INLINE_LAYOUT_BYTES);
            body.child(SharedString::from(&self.source[..end]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn segment_ranges_cover_input_cleanly_and_keep_completed_prefix_stable_on_append() {
        let mut s = String::new();
        for i in 0..80 {
            s.push_str(&format!("第 {i:02} 步思考：分析矩阵对偶与稀疏收敛性边界。\n"));
        }
        let first = segment_ranges(&s);
        assert!(first.len() >= 2);
        let mut cursor = 0;
        for range in &first {
            assert_eq!(range.start, cursor);
            assert!(s.is_char_boundary(range.start));
            assert!(s.is_char_boundary(range.end));
            cursor = range.end;
        }
        assert_eq!(cursor, s.len());

        // Appending more lines must preserve all completed prefix segment boundaries.
        let mut extended = s.clone();
        for i in 80..110 {
            extended.push_str(&format!("追加第 {i} 步推理验证。\n"));
        }
        let second = segment_ranges(&extended);
        assert!(second.len() >= first.len());
        for (a, b) in first.iter().take(first.len() - 1).zip(second.iter()) {
            assert_eq!(a, b);
        }
    }

    #[::core::prelude::v1::test]
    fn visible_segment_range_clips_offscreen_segments() {
        let segments: Vec<Arc<PreparedThinkingSegment>> = (0..20)
            .map(|i| {
                Arc::new(PreparedThinkingSegment {
                    byte_range: 0..1,
                    lines: Vec::new(),
                    height: px(100.),
                    y_offset: px(i as f32 * 100.),
                })
            })
            .collect();
        // Scrolled down by 850px (origin_y = -850), viewport 0..160.
        let vis = visible_segment_range(&segments, -850.0, 0.0, 160.0);
        assert_eq!(vis, 8..11);
    }
}
