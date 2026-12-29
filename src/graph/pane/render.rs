//! Graph viewport Render implementation: canvas node/edge painting, labels, and context menus.

use super::*;

impl Render for GraphPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = active_palette();
        let camera = self.camera;
        let bounds_cell = self.viewport_bounds.clone();
        let percent = (camera.zoom * 100.0).round() as u32;
        let has_search_query = !self.local_mode && !self.filter.search_query.trim().is_empty();

        let focus_node = self.hovered_node.or(self.selected_node);
        let focus_neighbors: HashSet<usize> = focus_node
            .map(|ni| self.visible.neighbors[ni].iter().copied().collect())
            .unwrap_or_default();

        let active_node = self.snapshot.node_index(&self.active_doc_path);
        let snapshot = self.snapshot.clone();
        let visible = self.visible.clone();
        let positions = self.sim.positions.clone();
        let color_mode = self.filter.color_mode;
        let dot_grid_cache = self.dot_grid_cache.clone();
        let label_cache = self.label_cache.clone();

        let badge_open = self.edge_badge_shown.is_some();
        let badge_alpha = {
            let mut presence = self.edge_badge_presence.borrow_mut();
            if presence.should_render(badge_open) {
                let sample = crate::ui::sample_presence(
                    &mut presence,
                    badge_open,
                    crate::ui::motion::TOOLTIP_LABEL,
                    window,
                );
                if badge_open || sample.active || sample.raw > 0.0 {
                    sample.opacity.clamp(0.0, 1.0)
                } else {
                    0.0
                }
            } else {
                0.0
            }
        };
        let active_badge_edge = if badge_alpha > 0.001 {
            self.edge_badge_shown.or(self.edge_badge_display)
        } else {
            None
        };

        let linking_line_world = self.linking_from.and_then(|src_idx| {
            let src_pos = *positions.get(src_idx)?;
            let snap_target = self
                .hovered_node
                .filter(|&hi| {
                    hi != src_idx
                        && snapshot
                            .nodes
                            .get(hi)
                            .is_some_and(|n| n.kind != GraphNodeKind::Attachment)
                })
                .and_then(|hi| positions.get(hi).copied());
            Some((src_pos, snap_target, self.linking_cursor))
        });

        let pane_entity = cx.entity();
        let needs_fit = self.needs_initial_fit;
        let local_mode = self.local_mode;
        let matched_empty = has_search_query && visible.matched_nodes.is_empty();
        let inbound_color = gpui_kit::rgb(if palette.is_dark() { 0x56b2ca } else { 0x2c8299 });
        let outbound_color = gpui_kit::rgb(palette.accent);
        let canvas_edge_color = gpui_kit::rgb(if palette.is_dark() { 0x55b896 } else { 0x2f8569 });
        let hovered_node = self.hovered_node;
        let hovered_edge = self.hovered_edge;
        let selected_node = self.selected_node;
        let linking_from = self.linking_from;

        let graph_canvas = canvas(
            move |bounds, _, cx| {
                bounds_cell.set(bounds);
                if needs_fit && f32::from(bounds.size.width) > 20.0 && f32::from(bounds.size.height) > 20.0 {
                    pane_entity.update(cx, |pane, cx| pane.fit_view(cx));
                }
            },
            move |bounds, _, window, cx| {
                let vw = f32::from(bounds.size.width);
                let vh = f32::from(bounds.size.height);
                if vw <= 4.0 || vh <= 4.0 {
                    return;
                }

                // 1. Row-batched cached dot grid at medium/high zoom.
                if camera.zoom >= 0.48 {
                    let dot_col = with_alpha(
                        gpui_kit::rgb(palette.border),
                        if palette.is_dark() { 0.42 } else { 0.55 },
                    );
                    dot_grid_cache.borrow_mut().paint(camera, bounds, dot_col, window);
                }

                let inv_zoom = 1.0 / camera.zoom.max(0.01);
                let world_min_x = -camera.pan_x * inv_zoom;
                let world_max_x = (vw - camera.pan_x) * inv_zoom;
                let world_min_y = -camera.pan_y * inv_zoom;
                let world_max_y = (vh - camera.pan_y) * inv_zoom;
                let edge_margin_w = 48.0 * inv_zoom;
                let node_margin_w = 50.0 * inv_zoom;
                let label_margin_x_w = 200.0 * inv_zoom;
                let label_margin_y_w = 60.0 * inv_zoom;

                let node_radius_w = |ni: usize| -> f32 {
                    let deg = visible.visible_in_degree[ni] + visible.visible_out_degree[ni];
                    let base = match snapshot.nodes[ni].kind {
                        GraphNodeKind::Canvas => 8.5,
                        GraphNodeKind::Unresolved => 6.0,
                        GraphNodeKind::Attachment => 5.5,
                        GraphNodeKind::Markdown => 6.8,
                    };
                    (base + (deg as f32).sqrt() * 2.6).min(20.0)
                };

                let node_color = |node: &GraphNode| -> Rgba {
                    node_color_for(color_mode, node, palette)
                };

                let to_screen = |wx: f32, wy: f32| bounds.origin + camera.world_to_local(wx, wy);
                let mut hovered_edge_badge: Option<(Point<Pixels>, String, Rgba)> = None;

                // 2. Viewport-culled curved Bezier edges (batch uniform background edges into single paths).
                let default_stroke_w = if focus_node.is_some() {
                    1.0 * camera.zoom.clamp(0.6, 1.0)
                } else if has_search_query {
                    1.0
                } else {
                    1.15 * camera.zoom.clamp(0.65, 1.15)
                };
                let default_alpha = if focus_node.is_some() {
                    0.09
                } else if has_search_query {
                    0.10
                } else if local_mode {
                    0.36
                } else {
                    (0.18 + (camera.zoom - 0.5).clamp(0.0, 0.5) * 0.24).clamp(0.14, 0.34)
                };
                let alpha_scale = if matched_empty { 0.4 } else { 1.0 };
                let batch_md_color = with_alpha(gpui_kit::rgb(palette.muted), default_alpha * alpha_scale);
                let batch_canvas_base = if focus_node.is_some() || has_search_query {
                    gpui_kit::rgb(palette.muted)
                } else {
                    mix_color(gpui_kit::rgb(palette.muted), canvas_edge_color, 0.45)
                };
                let batch_canvas_color = with_alpha(batch_canvas_base, default_alpha * alpha_scale);
                let mut batch_md = PathBuilder::stroke(px(default_stroke_w));
                let mut batch_md_count = 0usize;
                let mut batch_md_arrows = PathBuilder::fill();
                let mut batch_md_arrow_count = 0usize;
                let dash_px = px((5.0 * camera.zoom).clamp(2.5, 8.0));
                let gap_px = px((3.5 * camera.zoom).clamp(2.0, 6.0));
                let mut batch_canvas = PathBuilder::stroke(px(default_stroke_w)).dash_array(&[dash_px, gap_px]);
                let mut batch_canvas_count = 0usize;
                let mut batch_canvas_arrows = PathBuilder::fill();
                let mut batch_canvas_arrow_count = 0usize;
                let mut special_edges: Vec<(usize, EdgeScreenCurve, Rgba, f32, bool, GraphEdgeKind)> = Vec::new();

                let push_arrow = |builder: &mut PathBuilder, curve: &EdgeScreenCurve, target_r: f32| {
                    let tx = f32::from(curve.p1.x - curve.c2.x);
                    let ty = f32::from(curve.p1.y - curve.c2.y);
                    let tlen = (tx * tx + ty * ty).sqrt().max(1e-3);
                    let ux = tx / tlen;
                    let uy = ty / tlen;
                    let tip = point(
                        px(f32::from(curve.p1.x) - ux * (target_r + 2.0)),
                        px(f32::from(curve.p1.y) - uy * (target_r + 2.0)),
                    );
                    let arrow_len = (7.5 * camera.zoom).clamp(5.0, 10.0);
                    let wing = arrow_len * 0.52;
                    let bx = f32::from(tip.x) - ux * arrow_len;
                    let by = f32::from(tip.y) - uy * arrow_len;
                    builder.move_to(tip);
                    builder.line_to(point(px(bx - uy * wing), px(by + ux * wing)));
                    builder.line_to(point(px(bx + uy * wing), px(by - ux * wing)));
                    builder.close();
                };

                for &ei in &visible.visible_edges {
                    let Some(e) = snapshot.edges.get(ei) else {
                        continue;
                    };
                    let (Some(&p0), Some(&p1)) = (positions.get(e.source), positions.get(e.target)) else {
                        continue;
                    };
                    // World-space AABB + Liang-Barsky segment clip (before directed_pairs or Bezier math).
                    let min_x = p0.0.min(p1.0) - edge_margin_w;
                    let max_x = p0.0.max(p1.0) + edge_margin_w;
                    if max_x < world_min_x || min_x > world_max_x {
                        continue;
                    }
                    let min_y = p0.1.min(p1.1) - edge_margin_w;
                    let max_y = p0.1.max(p1.1) + edge_margin_w;
                    if max_y < world_min_y || min_y > world_max_y {
                        continue;
                    }
                    if !segment_intersects_rect(
                        p0,
                        p1,
                        world_min_x - edge_margin_w,
                        world_max_x + edge_margin_w,
                        world_min_y - edge_margin_w,
                        world_max_y + edge_margin_w,
                    ) {
                        continue;
                    }

                    let bidirectional = visible.directed_pairs.contains(&(e.target, e.source));
                    let Some(curve) = compute_edge_screen_curve(p0, p1, bidirectional, &camera, bounds) else {
                        continue;
                    };
                    let is_hovered_edge = hovered_edge == Some(ei);
                    let touches_focus = focus_node.is_some_and(|fn_idx| e.source == fn_idx || e.target == fn_idx);
                    let touches_match = has_search_query
                        && (visible.matched_nodes.contains(&e.source)
                            || visible.matched_nodes.contains(&e.target));

                    let is_default_edge = !is_hovered_edge && !touches_focus && !touches_match;
                    if is_default_edge {
                        let show_arrow = focus_node.is_none()
                            && !has_search_query
                            && (local_mode || camera.zoom >= 1.15);
                        if e.kind == GraphEdgeKind::CanvasAnchor {
                            batch_canvas.move_to(curve.p0);
                            batch_canvas.curve_to(curve.p1, curve.ctrl);
                            batch_canvas_count += 1;
                            if show_arrow {
                                push_arrow(&mut batch_canvas_arrows, &curve, node_radius_w(e.target) * camera.zoom);
                                batch_canvas_arrow_count += 1;
                            }
                        } else {
                            batch_md.move_to(curve.p0);
                            batch_md.curve_to(curve.p1, curve.ctrl);
                            batch_md_count += 1;
                            if show_arrow {
                                push_arrow(&mut batch_md_arrows, &curve, node_radius_w(e.target) * camera.zoom);
                                batch_md_arrow_count += 1;
                            }
                        }
                        if active_badge_edge == Some(ei) {
                            let badge = if e.kind == GraphEdgeKind::CanvasAnchor {
                                Some(i18n_graph::EDGE_CANVAS_ANCHOR.get().to_owned())
                            } else {
                                e.first_line.map(i18n_graph::edge_line_badge)
                            };
                            if let Some(badge) = badge {
                                let col = if e.kind == GraphEdgeKind::CanvasAnchor {
                                    batch_canvas_color
                                } else {
                                    batch_md_color
                                };
                                hovered_edge_badge = Some((curve.mid, badge, col));
                            }
                        }
                        continue;
                    }

                    let (mut color, stroke_w, show_arrow) = if is_hovered_edge {
                        let base = if e.kind == GraphEdgeKind::CanvasAnchor {
                            canvas_edge_color
                        } else if focus_node == Some(e.target) {
                            inbound_color
                        } else {
                            outbound_color
                        };
                        (with_alpha(base, 0.98), 2.4 * camera.zoom.clamp(0.8, 1.35), true)
                    } else if let Some(fn_idx) = focus_node {
                        let base = if e.kind == GraphEdgeKind::CanvasAnchor {
                            canvas_edge_color
                        } else if e.target == fn_idx {
                            inbound_color
                        } else {
                            outbound_color
                        };
                        (with_alpha(base, 0.88), 1.75 * camera.zoom.clamp(0.75, 1.3), true)
                    } else {
                        (with_alpha(gpui_kit::rgb(palette.accent), 0.55), 1.4, camera.zoom > 0.9)
                    };
                    if matched_empty && !is_hovered_edge {
                        color.a *= 0.4;
                    }
                    if active_badge_edge == Some(ei) {
                        let badge = if e.kind == GraphEdgeKind::CanvasAnchor {
                            Some(i18n_graph::EDGE_CANVAS_ANCHOR.get().to_owned())
                        } else {
                            e.first_line.map(i18n_graph::edge_line_badge)
                        };
                        if let Some(badge) = badge {
                            hovered_edge_badge = Some((curve.mid, badge, color));
                        }
                    }
                    special_edges.push((e.target, curve, color, stroke_w, show_arrow, e.kind));
                }

                if batch_md_count > 0 && let Ok(path) = batch_md.build() {
                    window.paint_path(path, batch_md_color);
                }
                if batch_md_arrow_count > 0 && let Ok(path) = batch_md_arrows.build() {
                    window.paint_path(path, batch_md_color);
                }
                if batch_canvas_count > 0 && let Ok(path) = batch_canvas.build() {
                    window.paint_path(path, batch_canvas_color);
                }
                if batch_canvas_arrow_count > 0 && let Ok(path) = batch_canvas_arrows.build() {
                    window.paint_path(path, batch_canvas_color);
                }
                for (dst_idx, curve, color, stroke_w, show_arrow, kind) in special_edges {
                    let mut builder = PathBuilder::stroke(px(stroke_w));
                    if kind == GraphEdgeKind::CanvasAnchor {
                        builder = builder.dash_array(&[dash_px, gap_px]);
                    }
                    builder.move_to(curve.p0);
                    builder.curve_to(curve.p1, curve.ctrl);
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, color);
                    }
                    if show_arrow {
                        let mut arrow = PathBuilder::fill();
                        push_arrow(&mut arrow, &curve, node_radius_w(dst_idx) * camera.zoom);
                        if let Ok(path) = arrow.build() {
                            window.paint_path(path, color);
                        }
                    }
                }

                // 2b. Interactive dashed linking line while connecting two nodes.
                if let Some((src_w, snap_w, cursor_pt)) = linking_line_world {
                    let p0 = to_screen(src_w.0, src_w.1);
                    let p1 = snap_w.map(|(x, y)| to_screen(x, y)).unwrap_or(cursor_pt);
                    let link_col = with_alpha(gpui_kit::rgb(palette.accent), 0.92);
                    let mut builder = PathBuilder::stroke(px(2.0)).dash_array(&[px(5.0), px(4.0)]);
                    builder.move_to(p0);
                    builder.line_to(p1);
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, link_col);
                    }
                }

                // 3. Draw viewport-culled nodes (only onscreen nodes are sorted and painted).
                let mut onscreen_nodes: Vec<usize> = Vec::new();
                let mut label_candidates: Vec<usize> = Vec::new();
                for &ni in &visible.visible_nodes {
                    let Some(&(wx, wy)) = positions.get(ni) else {
                        continue;
                    };
                    if wx >= world_min_x - node_margin_w
                        && wx <= world_max_x + node_margin_w
                        && wy >= world_min_y - node_margin_w
                        && wy <= world_max_y + node_margin_w
                    {
                        onscreen_nodes.push(ni);
                    }
                    if wx >= world_min_x - label_margin_x_w
                        && wx <= world_max_x + label_margin_x_w
                        && wy >= world_min_y - label_margin_y_w
                        && wy <= world_max_y + label_margin_y_w
                    {
                        label_candidates.push(ni);
                    }
                }

                onscreen_nodes.sort_by_key(|&ni| {
                    let is_active_doc = active_node == Some(ni);
                    let is_matched = has_search_query && visible.matched_nodes.contains(&ni);
                    let priority = if Some(ni) == hovered_node || Some(ni) == linking_from {
                        4
                    } else if Some(ni) == selected_node {
                        3
                    } else if focus_neighbors.contains(&ni) || is_matched || is_active_doc {
                        2
                    } else {
                        1
                    };
                    let deg = visible.visible_in_degree[ni] + visible.visible_out_degree[ni];
                    (priority, deg)
                });

                for &ni in &onscreen_nodes {
                    let node = &snapshot.nodes[ni];
                    let (wx, wy) = positions[ni];
                    let center = to_screen(wx, wy);
                    let r_px = (node_radius_w(ni) * camera.zoom).clamp(3.0, 34.0);
                    let color = node_color(node);
                    let is_active_doc = active_node == Some(ni);
                    let is_matched = has_search_query && visible.matched_nodes.contains(&ni);

                    let is_hovered = Some(ni) == hovered_node;
                    let is_selected = Some(ni) == selected_node;
                    let is_linking_src = Some(ni) == linking_from;
                    let is_neighbor = focus_neighbors.contains(&ni);

                    let alpha = if let Some(fn_idx) = focus_node {
                        if ni == fn_idx || is_neighbor || is_linking_src {
                            1.0
                        } else {
                            0.14
                        }
                    } else if has_search_query {
                        if is_matched { 1.0 } else { 0.16 }
                    } else {
                        1.0
                    };

                    let fill_color = with_alpha(
                        color,
                        if node.kind == GraphNodeKind::Unresolved {
                            alpha * 0.16
                        } else {
                            alpha * 0.92
                        },
                    );
                    let stroke_color = if is_hovered || is_selected || is_linking_src || is_active_doc {
                        with_alpha(gpui_kit::rgb(palette.text), alpha)
                    } else if node.kind == GraphNodeKind::Unresolved {
                        with_alpha(gpui_kit::rgb(palette.muted), alpha * 0.85)
                    } else {
                        with_alpha(gpui_kit::rgb(palette.surface), alpha * 0.95)
                    };

                    if is_hovered
                        || is_selected
                        || is_linking_src
                        || is_active_doc
                        || (has_search_query && is_matched)
                    {
                        let halo_r = r_px + 5.5;
                        let halo_col = with_alpha(
                            if (is_active_doc && !is_hovered && !is_selected) || is_linking_src {
                                gpui_kit::rgb(palette.accent)
                            } else {
                                color
                            },
                            0.24 * alpha,
                        );
                        window.paint_quad(gpui::quad(
                            Bounds::new(
                                center - point(px(halo_r), px(halo_r)),
                                gpui_kit::size(px(halo_r * 2.0), px(halo_r * 2.0)),
                            ),
                            px(halo_r),
                            halo_col,
                            px(0.0),
                            gpui::transparent_black(),
                            gpui::BorderStyle::Solid,
                        ));
                    }

                    match node.kind {
                        GraphNodeKind::Markdown => {
                            let border_w = if is_hovered || is_selected || is_linking_src { 2.0 } else { 1.3 };
                            window.paint_quad(gpui::quad(
                                Bounds::new(
                                    center - point(px(r_px), px(r_px)),
                                    gpui_kit::size(px(r_px * 2.0), px(r_px * 2.0)),
                                ),
                                px(r_px),
                                fill_color,
                                px(border_w),
                                stroke_color,
                                gpui::BorderStyle::Solid,
                            ));
                        }
                        GraphNodeKind::Canvas => {
                            let dr = r_px * 1.15;
                            let top = point(center.x, center.y - px(dr));
                            let right = point(center.x + px(dr), center.y);
                            let bottom = point(center.x, center.y + px(dr));
                            let left = point(center.x - px(dr), center.y);

                            let mut fill_path = PathBuilder::fill();
                            fill_path.move_to(top);
                            fill_path.line_to(right);
                            fill_path.line_to(bottom);
                            fill_path.line_to(left);
                            fill_path.close();
                            if let Ok(path) = fill_path.build() {
                                window.paint_path(path, fill_color);
                            }

                            let mut ring = PathBuilder::stroke(px(if is_hovered || is_selected { 2.0 } else { 1.3 }));
                            ring.move_to(top);
                            ring.line_to(right);
                            ring.line_to(bottom);
                            ring.line_to(left);
                            ring.close();
                            if let Ok(path) = ring.build() {
                                window.paint_path(path, stroke_color);
                            }
                        }
                        GraphNodeKind::Unresolved => {
                            window.paint_quad(gpui::quad(
                                Bounds::new(
                                    center - point(px(r_px), px(r_px)),
                                    gpui_kit::size(px(r_px * 2.0), px(r_px * 2.0)),
                                ),
                                px(r_px),
                                fill_color,
                                px(0.0),
                                gpui::transparent_black(),
                                gpui::BorderStyle::Solid,
                            ));
                            let segments = 18usize;
                            let mut dashed = PathBuilder::stroke(px(1.3));
                            dashed = dashed.dash_array(&[px(3.0), px(2.5)]);
                            for i in 0..=segments {
                                let angle = (i as f32 / segments as f32) * std::f32::consts::TAU;
                                let pt = point(
                                    center.x + px(r_px * angle.cos()),
                                    center.y + px(r_px * angle.sin()),
                                );
                                if i == 0 {
                                    dashed.move_to(pt);
                                } else {
                                    dashed.line_to(pt);
                                }
                            }
                            if let Ok(path) = dashed.build() {
                                window.paint_path(path, stroke_color);
                            }
                        }
                        GraphNodeKind::Attachment => {
                            let sr = r_px * 0.92;
                            window.paint_quad(gpui::quad(
                                Bounds::new(
                                    center - point(px(sr), px(sr)),
                                    gpui_kit::size(px(sr * 2.0), px(sr * 2.0)),
                                ),
                                px(sr * 0.35),
                                fill_color,
                                px(1.2),
                                stroke_color,
                                gpui::BorderStyle::Solid,
                            ));
                        }
                    }
                }

                // 4. Smart LOD + viewport-culled 2D grid label collision avoidance.
                label_candidates.sort_by(|&a, &b| {
                    let prio = |ni: usize| -> u8 {
                        if Some(ni) == hovered_node || Some(ni) == linking_from {
                            5
                        } else if Some(ni) == selected_node {
                            4
                        } else if active_node == Some(ni) {
                            3
                        } else if focus_neighbors.contains(&ni)
                            || (has_search_query && visible.matched_nodes.contains(&ni))
                        {
                            2
                        } else {
                            1
                        }
                    };
                    let deg_a = visible.visible_in_degree[a] + visible.visible_out_degree[a];
                    let deg_b = visible.visible_in_degree[b] + visible.visible_out_degree[b];
                    prio(b).cmp(&prio(a)).then_with(|| deg_b.cmp(&deg_a))
                });

                const LABEL_CELL_W: f32 = 84.0;
                const LABEL_CELL_H: f32 = 24.0;
                let grid_cols = ((vw / LABEL_CELL_W).ceil() as usize).max(1) + 2;
                let grid_rows = ((vh / LABEL_CELL_H).ceil() as usize).max(1) + 2;
                let mut label_grid: Vec<Vec<usize>> = vec![Vec::new(); grid_cols * grid_rows];
                let mut placed_labels: Vec<Bounds<Pixels>> = Vec::new();
                let ox = f32::from(bounds.origin.x);
                let oy = f32::from(bounds.origin.y);
                let cell_span = |b: Bounds<Pixels>| -> (usize, usize, usize, usize) {
                    let x0 = ((f32::from(b.left()) - ox) / LABEL_CELL_W).floor().clamp(0.0, (grid_cols - 1) as f32) as usize;
                    let x1 = ((f32::from(b.right()) - ox) / LABEL_CELL_W).floor().clamp(0.0, (grid_cols - 1) as f32) as usize;
                    let y0 = ((f32::from(b.top()) - oy) / LABEL_CELL_H).floor().clamp(0.0, (grid_rows - 1) as f32) as usize;
                    let y1 = ((f32::from(b.bottom()) - oy) / LABEL_CELL_H).floor().clamp(0.0, (grid_rows - 1) as f32) as usize;
                    (x0, x1, y0, y1)
                };
                let grid_collides = |grid: &[Vec<usize>], placed: &[Bounds<Pixels>], rect: Bounds<Pixels>| -> bool {
                    let (x0, x1, y0, y1) = cell_span(rect);
                    for cy in y0..=y1 {
                        let row_base = cy * grid_cols;
                        for cx in x0..=x1 {
                            for &idx in &grid[row_base + cx] {
                                if placed[idx].intersects(&rect) {
                                    return true;
                                }
                            }
                        }
                    }
                    false
                };

                let base_font = window.text_style().font();
                let font_size_f = (11.5 * camera.zoom.clamp(0.85, 1.12)).clamp(10.0, 13.0);
                let font_size = px(font_size_f);
                let lh = px(font_size_f + 3.0);
                let mut label_cache_guard = label_cache.borrow_mut();
                label_cache_guard.prepare(Arc::as_ptr(&snapshot) as usize, font_size_f);
                for &ni in &label_candidates {
                    let node = &snapshot.nodes[ni];
                    let degree = visible.visible_in_degree[ni] + visible.visible_out_degree[ni];
                    let is_active_doc = active_node == Some(ni);
                    let is_matched = has_search_query && visible.matched_nodes.contains(&ni);
                    let is_hovered = Some(ni) == hovered_node;
                    let is_selected = Some(ni) == selected_node;
                    let is_neighbor = focus_neighbors.contains(&ni);
                    let is_focus_member = focus_node.is_some_and(|fn_idx| ni == fn_idx || is_neighbor);

                    if focus_node.is_some() {
                        if !is_focus_member && Some(ni) != linking_from {
                            continue;
                        }
                    } else if has_search_query {
                        if !is_matched {
                            continue;
                        }
                    } else if !local_mode && camera.zoom < 0.38 && degree < 3 && !is_active_doc {
                        continue;
                    } else if !local_mode && camera.zoom < 0.56 && degree == 0 && !is_active_doc {
                        continue;
                    }

                    let (wx, wy) = positions[ni];
                    let center = to_screen(wx, wy);
                    let r_px = (node_radius_w(ni) * camera.zoom).clamp(3.0, 34.0);

                    // Pre-shape occlusion probe: reject labels whose anchor core is already covered
                    // by a higher-priority label before invoking OS text shaping.
                    if !is_hovered && !is_selected {
                        let probe = Bounds::new(
                            point(center.x - px(14.0), center.y + px(r_px + 2.5)),
                            gpui_kit::size(px(28.0), lh + px(2.0)),
                        );
                        if !probe.intersects(&bounds) || grid_collides(&label_grid, &placed_labels, probe) {
                            continue;
                        }
                    }

                    let text_alpha = if is_hovered || is_selected || is_focus_member || is_matched || local_mode {
                        1.0
                    } else {
                        (0.55 + (camera.zoom - 0.45).clamp(0.0, 0.55)).clamp(0.55, 0.92)
                    };
                    let text_col = with_alpha(
                        gpui_kit::rgb(if node.kind == GraphNodeKind::Unresolved && !is_hovered && !is_selected {
                            palette.muted
                        } else {
                            palette.text
                        }),
                        text_alpha,
                    );
                    let shaped = label_cache_guard.get_or_shape(
                        ni,
                        text_col,
                        is_hovered || is_selected,
                        &node.label,
                        &base_font,
                        font_size,
                        window,
                    );
                    let lw = shaped.width();
                    let origin = point(center.x - lw * 0.5, center.y + px(r_px + 4.0));
                    let label_bounds = Bounds::new(
                        origin - point(px(4.0), px(1.5)),
                        gpui_kit::size(lw + px(8.0), lh + px(2.0)),
                    );

                    if !label_bounds.intersects(&bounds) {
                        continue;
                    }
                    if !is_hovered
                        && !is_selected
                        && grid_collides(&label_grid, &placed_labels, label_bounds)
                    {
                        continue;
                    }
                    let placed_idx = placed_labels.len();
                    placed_labels.push(label_bounds);
                    let (x0, x1, y0, y1) = cell_span(label_bounds);
                    for cy in y0..=y1 {
                        let row_base = cy * grid_cols;
                        for cx in x0..=x1 {
                            label_grid[row_base + cx].push(placed_idx);
                        }
                    }

                    let halo_bg = with_alpha(
                        gpui_kit::rgb(palette.background),
                        if is_hovered || is_selected { 0.88 } else { 0.72 },
                    );
                    window.paint_quad(fill(label_bounds, halo_bg).corner_radii(px(4.0)));
                    let _ = shaped.paint(origin, font_size, TextAlign::Left, None, window, cx);
                }

                // 5. Hovered edge reference line/anchor pill (500ms label intent + 140ms/60ms fade).
                if badge_alpha > 0.001
                    && let Some((mid, badge_text, edge_col)) = hovered_edge_badge
                {
                    let badge_str: SharedString = badge_text.into();
                    let font_size = px(10.5);
                    let run = TextRun {
                        len: badge_str.len(),
                        font: base_font,
                        color: with_alpha(gpui_kit::rgb(palette.text), badge_alpha).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped = window
                        .text_system()
                        .shape_line(badge_str, font_size, &[run], None);
                    let lw = shaped.width();
                    let lh = px(14.0);
                    let origin = point(mid.x - lw * 0.5, mid.y - lh * 0.5);
                    let pill_bounds = Bounds::new(
                        origin - point(px(6.0), px(2.5)),
                        gpui_kit::size(lw + px(12.0), lh + px(4.0)),
                    );
                    let pill_bg = with_alpha(gpui_kit::rgb(palette.surface), 0.94 * badge_alpha);
                    window.paint_quad(gpui::quad(
                        pill_bounds,
                        px(6.0),
                        pill_bg,
                        px(1.0),
                        with_alpha(edge_col, 0.7 * badge_alpha),
                        gpui::BorderStyle::Solid,
                    ));
                    let _ = shaped.paint(origin, font_size, TextAlign::Left, None, window, cx);
                }
            },
        )
        .size_full();

        let cursor_style = if self.linking_from.is_some() {
            CursorStyle::Crosshair
        } else {
            match self.drag_mode {
                DragMode::Panning { .. } | DragMode::DraggingNode { .. } => CursorStyle::ClosedHand,
                DragMode::None if self.space_pressed => CursorStyle::OpenHand,
                DragMode::None if self.hovered_node.is_some() || self.hovered_edge.is_some() => {
                    CursorStyle::PointingHand
                }
                DragMode::None => CursorStyle::Arrow,
            }
        };

        let ctx_pane = cx.entity();
        let mut viewport = div()
            .id(if self.local_mode {
                "folio-local-graph-viewport"
            } else {
                "folio-graph-viewport"
            })
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(gpui_kit::rgb(palette.background))
            .cursor(cursor_style)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|pane, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "space" {
                    pane.space_pressed = true;
                    cx.notify();
                } else if event.keystroke.key == "escape" {
                    if pane.view_settings_open {
                        pane.view_settings_open = false;
                        cx.notify();
                    } else if pane.linking_from.is_some() {
                        pane.linking_from = None;
                        cx.notify();
                    } else if pane.selected_node.is_some() {
                        pane.selected_node = None;
                        cx.notify();
                    } else if !pane.local_mode && pane.filter.focus_center.is_some() {
                        pane.clear_local_focus(cx);
                    }
                } else if event.keystroke.key == "enter"
                    && let Some(sel) = pane.selected_node
                {
                    pane.open_node(sel, event.keystroke.modifiers.alt, cx);
                }
            }))
            .on_key_up(cx.listener(|pane, event: &KeyUpEvent, _, cx| {
                if event.keystroke.key == "space" && pane.space_pressed {
                    pane.space_pressed = false;
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|pane, event: &ScrollEvent, _, cx| {
                pane.handle_scroll(event, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|pane, event: &MouseDownEvent, window, cx| {
                    pane.handle_mouse_down(MouseButton::Left, event, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|pane, event: &MouseDownEvent, window, cx| {
                    pane.handle_mouse_down(MouseButton::Middle, event, window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|pane, event: &MouseMoveEvent, _, cx| {
                pane.handle_mouse_move(event, cx);
            }))
            .child({
                let pane_weak = cx.entity().downgrade();
                crate::ui::on_instant_hover_press(move |_, cx| {
                    if let Some(pane) = pane_weak.upgrade() {
                        pane.update(cx, |pane, cx| pane.flush_pending_edge_badge(cx));
                    }
                })
            })
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|pane, event: &MouseUpEvent, _, cx| {
                    pane.handle_mouse_up(event, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|pane, event: &MouseUpEvent, _, cx| {
                    pane.handle_mouse_up(event, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|pane, event: &MouseUpEvent, _, cx| {
                    pane.handle_mouse_up(event, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Middle,
                cx.listener(|pane, event: &MouseUpEvent, _, cx| {
                    pane.handle_mouse_up(event, cx);
                }),
            )
            .folio_context_menu(move |mut menu, window, cx| {
                let pos = window.mouse_position();
                let (hit_node, hit_edge, has_local_focus, is_local_mode) =
                    ctx_pane.update(cx, |pane, cx| {
                        if pane.linking_from.is_some() {
                            pane.linking_from = None;
                        }
                        let hn = pane.hit_test_node(pos);
                        let he = if hn.is_none() {
                            pane.hit_test_edge(pos)
                        } else {
                            None
                        };
                        if let Some(ni) = hn {
                            pane.selected_node = Some(ni);
                            cx.notify();
                        }
                        (
                            hn,
                            he,
                            !pane.local_mode && pane.filter.focus_center.is_some(),
                            pane.local_mode,
                        )
                    });

                menu = menu.min_w(px(196.));
                let snapshot = ctx_pane.read(cx).snapshot.clone();
                // Menu callbacks outlive this render and their indices belong to this snapshot.
                let indexed_action = |index, action: fn(&mut Self, usize, &mut Window, &mut Context<Self>)| {
                    let entity = ctx_pane.clone();
                    let snapshot = snapshot.clone();
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        entity.update(cx, |pane, cx| {
                            if Arc::ptr_eq(&snapshot, &pane.snapshot) {
                                action(pane, index, window, cx);
                            }
                        });
                    }
                };
                if let Some(ni) = hit_node {
                    let node = &snapshot.nodes[ni];
                    let is_unresolved = node.kind == GraphNodeKind::Unresolved;
                    let can_split = !is_unresolved && files::is_relevant(Path::new(&node.rel_path));
                    menu = menu.item(
                        FolioMenuItem::new(if is_unresolved {
                            i18n_graph::BTN_CREATE_NOTE.get()
                        } else {
                            i18n_graph::BTN_OPEN.get()
                        })
                        .icon(if is_unresolved { IconName::Plus } else { IconName::FileText })
                        .on_click(indexed_action(ni, |pane, ni, _, cx| pane.open_node(ni, false, cx))),
                    );
                    if can_split {
                        menu = menu.item(
                            FolioMenuItem::new(i18n_graph::BTN_OPEN_SPLIT.get())
                                .icon(IconName::Columns2)
                                .on_click(indexed_action(ni, |pane, ni, _, cx| pane.open_node(ni, true, cx))),
                        );
                    }
                    if !is_local_mode {
                        menu = menu
                            .separator()
                            .item(
                                FolioMenuItem::new(i18n_graph::MENU_FOCUS_1HOP.get())
                                    .icon(IconName::ChartNetwork)
                                    .on_click(indexed_action(ni, |pane, ni, _, cx| pane.focus_local_neighborhood(ni, 1, cx))),
                            )
                            .item(
                                FolioMenuItem::new(i18n_graph::MENU_FOCUS_2HOP.get())
                                    .icon(IconName::ChartNetwork)
                                    .on_click(indexed_action(ni, |pane, ni, _, cx| pane.focus_local_neighborhood(ni, 2, cx))),
                            );
                    }
                    if node.kind == GraphNodeKind::Markdown {
                        menu = menu.separator().item(
                            FolioMenuItem::new(i18n_graph::MENU_CONNECT_TO.get())
                                .icon(IconName::Plus)
                                .on_click(indexed_action(ni, |pane, ni, window, cx| {
                                    pane.linking_from = Some(ni);
                                    pane.linking_cursor = window.mouse_position();
                                    cx.notify();
                                })),
                        );
                    } else {
                        menu = menu.separator();
                    }
                    menu = menu.item(
                        FolioMenuItem::new(i18n_graph::MENU_COPY_LINK.get())
                            .icon(IconName::Link)
                            .on_click(indexed_action(ni, |pane, ni, _, cx| pane.emit_copy_link(ni, cx))),
                    );
                    if !is_unresolved {
                        menu = menu.item(
                            FolioMenuItem::new(i18n_graph::MENU_REVEAL_IN_TREE.get())
                                .icon(IconName::FolderOpen)
                                .on_click(indexed_action(ni, |pane, ni, _, cx| {
                                    cx.emit(GraphPaneEvent::RevealInTree {
                                        rel_path: pane.snapshot.nodes[ni].rel_path.clone(),
                                    });
                                })),
                        );
                    }
                } else if let Some(ei) = hit_edge {
                    menu = menu.item(
                        FolioMenuItem::new(i18n_graph::MENU_EDGE_JUMP.get())
                            .icon(IconName::ExternalLink)
                            .on_click(indexed_action(ei, |pane, ei, _, cx| pane.open_edge_source(ei, false, cx))),
                    );
                } else {
                    let p_fit = ctx_pane.clone();
                    let p_refresh = ctx_pane.clone();
                    menu = menu.item(
                        FolioMenuItem::new(i18n_graph::TOOLTIP_FIT_VIEW.get())
                            .icon(IconName::Maximize2)
                            .on_click(move |_, _, cx| {
                                p_fit.update(cx, |pane, cx| pane.fit_view(cx));
                            }),
                    );
                    if !is_local_mode {
                        let p_reheat = ctx_pane.clone();
                        menu = menu.item(
                            FolioMenuItem::new(i18n_graph::TOOLTIP_REHEAT.get())
                                .icon(IconName::RotateCcw)
                                .on_click(move |_, _, cx| {
                                    p_reheat.update(cx, |pane, cx| {
                                        pane.reset_layout(cx);
                                    });
                                }),
                        );
                    }
                    menu = menu.item(
                        FolioMenuItem::new(i18n_graph::TOOLTIP_REFRESH.get())
                            .icon(IconName::RefreshCw)
                            .on_click(move |_, _, cx| {
                                p_refresh.update(cx, |_, cx| {
                                    cx.emit(GraphPaneEvent::RefreshRequested);
                                });
                            }),
                    );
                    if has_local_focus {
                        let p_exit = ctx_pane.clone();
                        menu = menu.separator().item(
                            FolioMenuItem::new(i18n_graph::BTN_EXIT_LOCAL.get())
                                .icon(IconName::Close)
                                .on_click(move |_, _, cx| {
                                    p_exit.update(cx, |pane, cx| pane.clear_local_focus(cx));
                                }),
                        );
                    }
                }
                menu
            })
            .child(graph_canvas);

        if self.visible.visible_nodes.is_empty()
            && !self.filter.only_orphans
            && !self.filter.only_connected
            && !has_search_query
        {
            viewport = viewport.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(SPACING.inline)
                    .px(SPACING.group)
                    .child(
                        crate::ui::icon(IconName::ChartNetwork)
                            .size(px(28.))
                            .text_color(with_alpha(gpui_kit::rgb(palette.muted), 0.5)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .text_color(gpui_kit::rgb(palette.text))
                            .child(if self.local_mode {
                                i18n_graph::LOCAL_PANEL_TITLE.get()
                            } else {
                                i18n_graph::EMPTY_TITLE.get()
                            }),
                    ),
            );
        }

        self.attach_hud_overlays(viewport, palette, percent, has_search_query, cx)
    }
}