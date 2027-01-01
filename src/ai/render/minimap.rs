//! Right-edge turn navigation rail / minimap and coordinate mapping helpers.

use super::super::*;
use crate::ui::{RADIUS, SPACING};

fn minimap_mark_index(item_index: usize, item_count: usize, mark_count: usize) -> usize {
    if item_count <= 1 || mark_count <= 1 {
        return 0;
    }
    ((item_index * (mark_count - 1) + (item_count - 1) / 2) / (item_count - 1))
        .min(mark_count - 1)
}

fn minimap_index_from_y(y: Pixels, bounds: Bounds<Pixels>, item_count: usize) -> usize {
    let height = f32::from(bounds.size.height);
    if item_count <= 1 || height <= 0.0 {
        return 0;
    }
    let ratio = ((f32::from(y) - f32::from(bounds.top())) / height).clamp(0.0, 1.0);
    (ratio * (item_count - 1) as f32).round() as usize
}

impl ChatPane {
    fn on_minimap_pointer_index(
        &mut self,
        idx: usize,
        pos: Point<Pixels>,
        instant: bool,
        cx: &mut Context<Self>,
    ) {
        let now = std::time::Instant::now();
        self.minimap_velocity.record(pos, now);
        self.minimap_pending_index = Some(idx);

        if self.minimap_dragging || instant {
            self.minimap_clock.cancel();
            self.minimap_hover_index = Some(idx);
            self.minimap_display_index = Some(idx);
            self.minimap_warm_until = None;
            return;
        }

        if self.minimap_hover_index == Some(idx) {
            self.minimap_clock.cancel();
            return;
        }

        let already_open = self.minimap_hover_index.is_some();
        let warm = self.minimap_warm_until.is_some_and(|until| now <= until);

        if already_open || warm {
            // Once open (or within the 400 ms grace/warm window), take over another row
            // in place after a short velocity-checked dwell (~60 ms when slow).
            let dwell_ms = self.minimap_velocity.swap_dwell_ms(now);
            self.schedule_minimap_swap(idx, dwell_ms, cx);
        } else {
            // Brisker open delay (350 ms) prevents edge sweep flicker over chat prose.
            self.minimap_clock.arm(|token| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(folio_ui::MINIMAP_OPEN_DELAY_MS))
                        .await;
                    let _ = this.update(cx, |pane, cx| {
                        if !pane.minimap_clock.is_current(token)
                            || !pane.minimap_rail_hovered
                            || pane.minimap_pending_index != Some(idx)
                        {
                            return;
                        }
                        pane.minimap_hover_index = Some(idx);
                        pane.minimap_display_index = Some(idx);
                        pane.minimap_warm_until = None;
                        cx.notify();
                    });
                })
            });
        }
    }

    fn schedule_minimap_swap(&mut self, idx: usize, dwell_ms: u64, cx: &mut Context<Self>) {
        self.minimap_clock.arm(|token| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(dwell_ms))
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    if !pane.minimap_clock.is_current(token)
                        || !pane.minimap_rail_hovered
                        || pane.minimap_pending_index != Some(idx)
                    {
                        return;
                    }
                    if pane.minimap_velocity.is_fast(std::time::Instant::now()) {
                        pane.schedule_minimap_swap(idx, folio_ui::SWAP_SLOW_DWELL_MS, cx);
                        return;
                    }
                    pane.minimap_hover_index = Some(idx);
                    pane.minimap_display_index = Some(idx);
                    pane.minimap_warm_until = None;
                    cx.notify();
                });
            })
        });
    }

    fn flush_pending_minimap(&mut self, cx: &mut Context<Self>) {
        if !self.minimap_rail_hovered || self.minimap_dragging {
            return;
        }
        let Some(idx) = self.minimap_pending_index else {
            return;
        };
        if self.minimap_hover_index == Some(idx) {
            return;
        }
        self.minimap_clock.cancel();
        self.minimap_hover_index = Some(idx);
        self.minimap_display_index = Some(idx);
        self.minimap_warm_until = None;
        cx.notify();
    }

    fn schedule_minimap_leave(&mut self, cx: &mut Context<Self>) {
        self.minimap_pending_index = None;
        if self.minimap_hover_index.is_none() {
            self.minimap_clock.cancel();
            return;
        }
        // Grace period (200 ms) keeps preview alive briefly if pointer nudges off the narrow rail.
        self.minimap_clock.arm(|token| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(folio_ui::MINIMAP_LEAVE_GRACE_MS))
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    if !pane.minimap_clock.is_current(token)
                        || pane.minimap_rail_hovered
                        || pane.minimap_dragging
                    {
                        return;
                    }
                    pane.minimap_hover_index = None;
                    pane.minimap_warm_until = Some(
                        std::time::Instant::now()
                            + Duration::from_millis(folio_ui::MINIMAP_LEAVE_GRACE_MS),
                    );
                    cx.notify();
                });
            })
        });
    }

    pub(super) fn render_turn_navigation(
        &self,
        turns: &[TurnAnchor],
        palette: Palette,
        typo: AiTypography,
        ui_font: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const ITEM_SPACING: f32 = 8.0;
        const MIN_MARK_SPACING: f32 = 5.0;
        const STRIP_W: f32 = 24.0;
        const STRIP_H: f32 = 2.0;
        const TARGET_OFFSET: f32 = 24.0;

        let count = turns.len();
        let view_bounds = self.scroll.bounds();
        let view_top = f32::from(view_bounds.top());
        let view_bottom = f32::from(view_bounds.bottom());
        let scroll_y = f32::from(self.scroll.offset().y);

        let mut in_view_flags = vec![false; count];
        let mut first_in_view = None;
        if view_bottom > view_top {
            for (i, turn) in turns.iter().enumerate() {
                let Some((top, _)) = self.turn_bounds_y(turn.item) else {
                    continue;
                };
                let next_top = turns
                    .get(i + 1)
                    .and_then(|next| self.turn_bounds_y(next.item))
                    .map(|(t, _)| t)
                    .unwrap_or(f32::INFINITY);
                if next_top > view_top + TARGET_OFFSET && top < view_bottom {
                    in_view_flags[i] = true;
                    if first_in_view.is_none() {
                        first_in_view = Some(i);
                    }
                }
            }
        }
        let current_index = first_in_view.unwrap_or_else(|| {
            turns
                .partition_point(|turn| {
                    self.turn_scroll_offset(turn.item)
                        .is_some_and(|target| scroll_y <= target + 0.5)
                })
                .saturating_sub(1)
        });
        let previous_item = current_index.checked_sub(1).map(|i| turns[i].item);
        let next_item = (current_index + 1 < count).then(|| turns[current_index + 1].item);

        let natural_height = ((count.saturating_sub(1)) as f32 * ITEM_SPACING).max(1.0);
        let max_rail_height = (f32::from(view_bounds.size.height) - 160.0).max(64.0);
        let rail_height = natural_height.min(max_rail_height);
        let capacity = (rail_height / MIN_MARK_SPACING).floor() as usize + 1;
        let mark_count = count.min(capacity.max(2));

        // A compressed strip can cover several turns. Keep the strongest hit.
        let mut hits = vec![0u8; mark_count];
        for message in self.find.matching_messages() {
            let item = self.message_to_item[message];
            if let Some(turn) = turns.partition_point(|t| t.item <= item).checked_sub(1) {
                let mark = minimap_mark_index(turn, count, mark_count);
                let strength = if self.find.current_message() == Some(message) { 2 } else { 1 };
                hits[mark] = hits[mark].max(strength);
            }
        }

        let mut marks: Vec<Vec<usize>> = vec![Vec::new(); mark_count];
        for i in 0..count {
            let m = minimap_mark_index(i, count, mark_count);
            marks[m].push(i);
        }

        let hover_index = self.minimap_hover_index.filter(|&i| i < count);
        let display_index = hover_index.or_else(|| self.minimap_display_index.filter(|&i| i < count));
        let hover_mark = self
            .minimap_pending_index
            .or(hover_index)
            .filter(|&i| i < count)
            .map(|i| minimap_mark_index(i, count, mark_count));

        let motion_policy = gpui_kit::base::Transition::new(Duration::from_millis(150))
            .easing(gpui_kit::base::Easing::EaseOut);
        let entity_id = cx.entity_id().as_u64();

        let nav_alpha = gpui_kit::base::transition_with_status(
            format!("ai-mm-nav-{entity_id}"),
            if self.minimap_rail_hovered || self.minimap_dragging {
                1.0_f32
            } else {
                0.0_f32
            },
            motion_policy.clone(),
            window,
            cx,
        )
        .value
        .clamp(0.0, 1.0);

        let rail_bounds_cell = Rc::clone(&self.minimap_rail_bounds);
        let rail_bounds_move = Rc::clone(&self.minimap_rail_bounds);
        let rail_bounds_down = Rc::clone(&self.minimap_rail_bounds);
        let turn_items: Vec<usize> = turns.iter().map(|t| t.item).collect();
        let turn_items_move = turn_items.clone();

        let strips: Vec<_> = (0..mark_count)
            .map(|m| {
                let active_distance = hover_mark.map(|h| m.abs_diff(h));
                let matched = hits[m] > 0;
                let current = hits[m] == 2;
                let target_scale = match active_distance {
                    Some(0) => 1.0_f32,
                    _ if current => 0.92,
                    _ if matched => 0.667,
                    Some(1) => 0.667_f32,
                    Some(2) => 0.417_f32,
                    _ => 0.333_f32,
                };
                let scale = gpui_kit::base::transition_with_status(
                    format!("ai-mm-s-{entity_id}-{m}"),
                    target_scale,
                    motion_policy.clone(),
                    window,
                    cx,
                )
                .value
                .clamp(0.2, 1.0);

                let mark_in_view = marks[m].iter().any(|&ti| in_view_flags[ti]);
                let in_view_alpha = gpui_kit::base::transition_with_status(
                    format!("ai-mm-v-{entity_id}-{m}"),
                    if mark_in_view { 1.0_f32 } else { 0.0_f32 },
                    motion_policy.clone(),
                    window,
                    cx,
                )
                .value
                .clamp(0.0, 1.0);

                let base_a = if active_distance == Some(0) { 0.50 } else { 0.22 };
                let alpha = (base_a + (0.68 - base_a) * in_view_alpha).clamp(0.0, 1.0);
                let top_px = if mark_count <= 1 {
                    0.0
                } else {
                    (m as f32 / (mark_count - 1) as f32) * rail_height
                } - STRIP_H * 0.5;

                div()
                    .absolute()
                    .left_0()
                    .top(px(top_px))
                    .w(px(STRIP_W * scale))
                    .h(px(if current { 3.0 } else { STRIP_H }))
                    .rounded_full()
                    .bg(if matched {
                        fg_alpha(palette.accent, if current { 1.0 } else { 0.72 + 0.22 * in_view_alpha })
                    } else {
                        fg_alpha(palette.text, alpha)
                    })
            })
            .collect();

        let preview_open = hover_index.is_some();
        let reduce_motion = cx.reduce_motion();
        let preview_sample = {
            let mut presence = self.minimap_presence.borrow_mut();
            if presence.should_render(preview_open) {
                let sample = crate::ui::sample_presence(
                    &mut presence,
                    preview_open,
                    crate::ui::motion::HOVER_MINIMAP,
                    window,
                );
                if preview_open || sample.active || sample.raw > 0.0 {
                    Some(sample)
                } else {
                    None
                }
            } else {
                None
            }
        };

        let preview_card = preview_sample.and_then(|sample| {
            let idx = display_index?;
            let turn = &turns[idx];
            let top_px = if count <= 1 {
                0.0
            } else {
                (idx as f32 / (count - 1) as f32) * rail_height
            };
            let card_bg: Hsla = gpui_kit::rgb(palette.surface).into();
            let slide_x = if reduce_motion {
                0.0
            } else {
                8.0 * (1.0 - sample.geometry)
            };
            Some(
                div()
                    .absolute()
                    .left(px(30. + slide_x))
                    .top(px(22.0 + (top_px - 22.0).clamp(-16.0, (rail_height - 44.0).max(0.0))))
                    .w(px(300.))
                    .p(SPACING.inset)
                    .rounded(RADIUS.card)
                    .border_1()
                    .border_color(subtle_border(palette.border))
                    .bg(card_bg.opacity(0.96))
                    .shadow(popover_shadow(palette.is_dark()))
                    .font_family(ui_font.clone())
                    .opacity(sample.opacity.clamp(0.0, 1.0))
                    .child(
                        div()
                            .w_full()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(typo.sm)
                            .font_weight(FontWeight::MEDIUM)
                            .line_height(relative(1.4))
                            .text_color(gpui_kit::rgb(palette.text))
                            .child(turn.preview.clone()),
                    )
                    .when_some(turn.assistant_preview.as_ref(), |card, reply| {
                        card.child(
                            div()
                                .mt(SPACING.inline_tight)
                                .w_full()
                                .max_h(typo.sm * 1.45 * 3.0)
                                .overflow_hidden()
                                .text_size(typo.sm)
                                .line_height(relative(1.45))
                                .text_color(gpui_kit::rgb(palette.muted))
                                .child(reply.clone()),
                        )
                    }),
            )
        });

        let nav_button = |id: &'static str, icon: IconName, target: Option<usize>| {
            div()
                .id(id)
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(RADIUS.chip)
                .opacity(nav_alpha)
                .when(target.is_some(), |el| {
                    el.cursor_pointer()
                        .text_color(gpui_kit::rgb(palette.text))
                        .hover(|s| s.bg(gpui_kit::rgb(palette.hover)))
                })
                .when(target.is_none(), |el| {
                    el.text_color(fg_alpha(palette.muted, 0.45))
                })
                .child(crate::ui::icon(icon).size(px(13.)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |pane, _, _, cx| {
                    if let Some(item) = target {
                        pane.smooth_scroll_to_item(item, cx);
                    }
                    cx.stop_propagation();
                }))
        };

        let rail = div()
            .id("ai-timeline-minimap")
            .relative()
            .w(px(32.))
            .h(px(rail_height))
            .flex_shrink_0()
            .cursor_pointer()
            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                if !*hovered && !pane.minimap_dragging {
                    pane.schedule_minimap_leave(cx);
                }
            }))
            .on_mouse_move(cx.listener(move |pane, ev: &MouseMoveEvent, _, cx| {
                if !pane.minimap_dragging && ev.pressed_button.is_some() {
                    return;
                }
                let idx = minimap_index_from_y(ev.position.y, rail_bounds_move.get(), count);
                let mark_changed = pane.minimap_pending_index != Some(idx);
                let instant = crate::ui::is_instant_hover_modifier(ev.modifiers);
                pane.on_minimap_pointer_index(idx, ev.position, instant, cx);
                if pane.minimap_dragging {
                    pane.smooth_scroll_to_item(turn_items_move[idx], cx);
                } else if mark_changed || instant {
                    cx.notify();
                }
            }))
            .child({
                let pane_weak = cx.entity().downgrade();
                crate::ui::on_instant_hover_press(move |_, cx| {
                    if let Some(pane) = pane_weak.upgrade() {
                        pane.update(cx, |pane, cx| pane.flush_pending_minimap(cx));
                    }
                })
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |pane, ev: &MouseDownEvent, _, cx| {
                    pane.minimap_dragging = true;
                    pane.minimap_clock.cancel();
                    let idx = minimap_index_from_y(ev.position.y, rail_bounds_down.get(), count);
                    pane.minimap_hover_index = Some(idx);
                    pane.minimap_pending_index = Some(idx);
                    pane.minimap_display_index = Some(idx);
                    pane.smooth_scroll_to_item(turn_items[idx], cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|pane, _, _, cx| {
                    if pane.minimap_dragging {
                        pane.minimap_dragging = false;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|pane, _, _, cx| {
                    if pane.minimap_dragging {
                        pane.minimap_dragging = false;
                        pane.minimap_hover_index = None;
                        pane.minimap_rail_hovered = false;
                        cx.notify();
                    }
                }),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        rail_bounds_cell.set(bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(strips);

        let zone = div()
            .id("ai-timeline-minimap-zone")
            .w(px(32.))
            .flex()
            .flex_col()
            .items_start()
            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                pane.minimap_rail_hovered = *hovered;
                if !*hovered && !pane.minimap_dragging {
                    pane.schedule_minimap_leave(cx);
                }
                cx.notify();
            }))
            .child(
                div()
                    .w(px(20.))
                    .h(px(20.))
                    .ml(px(-6.))
                    .mb(SPACING.inline_tight)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(nav_button("ai-mm-prev", IconName::ChevronUp, previous_item)),
            )
            .child(rail)
            .child(
                div()
                    .w(px(20.))
                    .h(px(20.))
                    .ml(px(-6.))
                    .mt(SPACING.inline_tight)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(nav_button("ai-mm-next", IconName::ChevronDown, next_item)),
            );

        div()
            .absolute()
            .left(px(14.))
            .top_2()
            .bottom_2()
            .flex()
            .items_center()
            .child(
                div()
                    .relative()
                    .child(zone)
                    .children(preview_card),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{minimap_index_from_y, minimap_mark_index};
    use crate::gpui::{Bounds, point, px, size};

    #[test]
    fn minimap_mark_index_maps_endpoints_and_merges_dense_items() {
        assert_eq!(minimap_mark_index(0, 10, 4), 0);
        assert_eq!(minimap_mark_index(9, 10, 4), 3);
        assert_eq!(minimap_mark_index(0, 1, 1), 0);
        assert!(minimap_mark_index(4, 10, 4) <= 3);
    }

    #[test]
    fn minimap_index_from_y_clamps_within_bounds() {
        let bounds = Bounds::new(point(px(10.), px(100.)), size(px(32.), px(80.)));
        assert_eq!(minimap_index_from_y(px(80.), bounds, 5), 0);
        assert_eq!(minimap_index_from_y(px(100.), bounds, 5), 0);
        assert_eq!(minimap_index_from_y(px(140.), bounds, 5), 2);
        assert_eq!(minimap_index_from_y(px(180.), bounds, 5), 4);
        assert_eq!(minimap_index_from_y(px(220.), bounds, 5), 4);
    }
}
