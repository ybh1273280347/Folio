//! Search ticks share the scrollbar's vertical extent, leaving the thumb draggable.
use gpui_kit::{component::input::EditorState, prelude::FluentBuilder, *};
use markdown_editor::{BlockEditorState, BlockPosition, SearchOptions};
use std::{cell::Cell, ops::Range, rc::Rc};

type Matches = Rc<Vec<Range<usize>>>;

#[derive(Default)]
struct SourceCache {
    version: usize,
    ranges: Matches,
    positions: Rc<Vec<f32>>,
}

#[derive(Default)]
struct VisualCache {
    query: String,
    options: SearchOptions,
    revision: u64,
    height: Pixels,
    matches: Rc<Vec<(f32, BlockPosition, usize)>>,
    positions: Rc<Vec<f32>>,
}

pub(crate) fn source(
    editor: &Entity<EditorState>,
    on_jump: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id = editor.entity_id().as_u64() as usize;
    let cache =
        window.use_keyed_state(("source-search-map", id), cx, |_, _| SourceCache::default());
    let state = editor.read(cx);
    let matcher = &state.search_session().matcher;
    let Some(current) = matcher.current() else {
        return Empty.into_any_element();
    };
    let ranges = matcher.matched_ranges();
    let map = state.display_map();
    let version = map.version();
    let positions =
        if Rc::ptr_eq(&ranges, &cache.read(cx).ranges) && version == cache.read(cx).version {
            cache.read(cx).positions.clone()
        } else {
            let rows = map.display_row_count().max(1) as f32;
            let positions = Rc::new(
                ranges
                    .iter()
                    .map(|r| (map.offset_to_display_row(r.start, false) as f32 + 0.5) / rows)
                    .collect::<Vec<_>>(),
            );
            cache.update(cx, |cache, _| {
                *cache = SourceCache {
                    version,
                    ranges: ranges.clone(),
                    positions: positions.clone(),
                };
            });
            positions
        };
    let preview = editor.clone();
    let editor = editor.clone();
    rail(
        id,
        px(1.),
        positions,
        current,
        move |i, cx| {
            let text = preview.read(cx).text();
            let start = ranges[i].start;
            // Bound the rope read even for a single very long line or match.
            let from = text.floor_char_boundary(start.saturating_sub(64));
            let to = text.ceil_char_boundary((start + 128).min(text.len()));
            snippet(
                &text.slice(from..to).to_string(),
                start - from..ranges[i].end.min(to) - from,
            )
        },
        move |i, cx| {
            editor.update(cx, |editor, cx| {
                let matcher = &editor.search_session().matcher;
                let count = matcher.len();
                let forward = (i + count - matcher.current_match_index()) % count;
                // EditorState owns both the active replacement and the scroll target.
                if forward == 0 {
                    editor.previous_search_match(cx);
                    editor.next_search_match(cx);
                } else if forward <= count / 2 {
                    for _ in 0..forward {
                        editor.next_search_match(cx);
                    }
                } else {
                    for _ in forward..count {
                        editor.previous_search_match(cx);
                    }
                }
            });
            on_jump(cx);
        },
        window,
        cx,
    )
}

pub(crate) fn visual(
    editor: &Entity<BlockEditorState>,
    query: &str,
    options: SearchOptions,
    current: usize,
    height: Pixels,
    jump: impl Fn(usize, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id = editor.entity_id().as_u64() as usize;
    let cache =
        window.use_keyed_state(("visual-search-map", id), cx, |_, _| VisualCache::default());
    let state = editor.read(cx);
    let revision = state.revision();
    let old = cache.read(cx);
    if old.revision != revision
        || old.query != query
        || old.options != options
        || old.height != height
    {
        let matches = state.search_markers(query, options);
        let positions = Rc::new(matches.iter().map(|m| m.0).collect());
        cache.update(cx, |cache, _| {
            *cache = VisualCache {
                query: query.into(),
                options,
                revision,
                height,
                matches: Rc::new(matches),
                positions,
            };
        });
    }
    let matches = cache.read(cx).matches.clone();
    let editor = editor.clone();
    rail(
        id,
        px(10.),
        cache.read(cx).positions.clone(),
        current,
        move |i, cx| {
            let (_, pos, end) = matches[i];
            snippet(editor.read(cx).search_leaf_text(pos.block), pos.offset..end)
        },
        jump,
        window,
        cx,
    )
}

fn snippet(text: &str, range: Range<usize>) -> (String, String, String) {
    let before = &text[..range.start];
    let from = before.char_indices().rev().nth(7).map_or(0, |(i, _)| i);
    let hit = &text[range.clone()];
    let after = &text[range.end..];
    let to = after.char_indices().nth(8).map_or(after.len(), |(i, _)| i);
    let clean = |s: &str| s.replace(['\r', '\n', '\t'], " ");
    let label = match hit.char_indices().nth(16) {
        Some((end, _)) => format!("{}…", clean(&hit[..end])),
        None => clean(hit),
    };
    let left = before[from..].rsplit(['\r', '\n']).next().unwrap();
    let right = after[..to].split(['\r', '\n']).next().unwrap();
    (clean(left.trim_start()), label, clean(right.trim_end()))
}

fn rail(
    id: usize,
    inset: Pixels,
    positions: Rc<Vec<f32>>,
    current: usize,
    preview: impl Fn(usize, &App) -> (String, String, String),
    jump: impl Fn(usize, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    if positions.is_empty() {
        return Empty.into_any_element();
    }
    let geometry = window.use_keyed_state(("find-track-bounds", id), cx, |_, _| {
        Rc::new(Cell::new(Bounds::<Pixels>::default()))
    });
    let bounds = geometry.read(cx).clone();
    let track = bounds.get();
    let mouse = window.mouse_position();
    let palette = crate::theme::palette();
    let accent = rgb(palette.accent);
    let targets = positions.clone();
    let hit = move |mouse: Point<Pixels>| {
        if !track.contains(&mouse) || track.size.height <= px(0.) {
            return None;
        }
        let y = f32::from(mouse.y - track.top());
        let h = f32::from(track.size.height);
        targets
            .iter()
            .enumerate()
            .map(|(i, f)| (i, (y - f * h).abs()))
            .filter(|(_, d)| *d <= 4.)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    };
    let hovered = hit(mouse);
    let tip = hovered.map(|i| {
        let (before, matched, after) = preview(i, cx);
        div()
            .absolute()
            .right(px(17.))
            .top(
                (track.size.height * positions[i] - px(15.))
                    .min(track.size.height - px(64.))
                    .max(px(52.)),
            )
            .flex()
            .items_center()
            .px_2()
            .h(px(30.))
            .rounded_md()
            .shadow_md()
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .text_size(px(12.))
            .text_color(rgb(palette.text))
            .whitespace_nowrap()
            .child(before)
            .child(
                div()
                    .text_color(accent)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(matched),
            )
            .child(after)
    });
    div()
        .id(("find-track", id))
        .absolute()
        .top(px(6.))
        .bottom(px(6.))
        .right(inset)
        .w(px(10.))
        .on_mouse_move(|_, window, _| window.refresh())
        .on_hover(|_, window, _| window.refresh())
        .when(hovered.is_some(), |track| track.cursor_pointer())
        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
            if let Some(i) = hit(event.position) {
                cx.stop_propagation();
                jump(i, cx);
            }
        })
        .child(
            canvas(
                move |rect, _, _| bounds.set(rect),
                move |rect, (), window, _| {
                    let mut last = -2.;
                    for &f in positions.iter() {
                        let y = (f32::from(rect.size.height) * f).round();
                        if y == last {
                            continue;
                        }
                        last = y;
                        window.paint_quad(fill(
                            Bounds::new(
                                point(rect.left(), rect.top() + px(y - 1.)),
                                size(px(10.), px(2.)),
                            ),
                            accent.opacity(0.65),
                        ));
                    }
                    for i in [Some(current), hovered].into_iter().flatten() {
                        if let Some(&f) = positions.get(i) {
                            let width = if hovered == Some(i) { 16. } else { 13. };
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(
                                        rect.right() - px(width),
                                        rect.top() + rect.size.height * f - px(1.5),
                                    ),
                                    size(px(width), px(3.)),
                                ),
                                accent,
                            ));
                        }
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .children(tip)
        .into_any_element()
}
