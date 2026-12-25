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

        #[derive(Clone)]
        struct RenderNode {
            idx: usize,
            wx: f32,
            wy: f32,
            radius_w: f32,
            label: String,
            kind: GraphNodeKind,
            color: Rgba,
            degree: usize,
            is_active_doc: bool,
            is_matched: bool,
        }

        #[derive(Clone)]
        struct RenderEdge {
            edge_idx: usize,
            src_idx: usize,
            dst_idx: usize,
            p0: (f32, f32),
            p1: (f32, f32),
            target_radius_w: f32,
            kind: GraphEdgeKind,
            bidirectional: bool,
            touches_match: bool,
            badge_text: Option<String>,
        }

        let active_node = self.snapshot.node_index(&self.active_doc_path);
        let render_nodes: Vec<RenderNode> = self
            .visible
            .visible_nodes
            .iter()
            .filter_map(|&ni| {
                let node = self.snapshot.nodes.get(ni)?;
                let &(wx, wy) = self.sim.positions.get(ni)?;
                Some(RenderNode {
                    idx: ni,
                    wx,
                    wy,
                    radius_w: self.node_radius_world(ni),
                    label: node.label.clone(),
                    kind: node.kind,
                    color: self.node_color(node, palette),
                    degree: self.visible.visible_in_degree[ni] + self.visible.visible_out_degree[ni],
                    is_active_doc: active_node == Some(ni),
                    is_matched: self.visible.matched_nodes.contains(&ni),
                })
            })
            .collect();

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

        let render_edges: Vec<RenderEdge> = self
            .visible
            .visible_edges
            .iter()
            .filter_map(|&ei| {
                // Visible edges have visible endpoints and share their snapshot indices.
                let e = self.snapshot.edges.get(ei)?;
                let &p0 = self.sim.positions.get(e.source)?;
                let &p1 = self.sim.positions.get(e.target)?;
                let badge_text = if active_badge_edge == Some(ei) {
                    if e.kind == GraphEdgeKind::CanvasAnchor {
                        Some(i18n_graph::EDGE_CANVAS_ANCHOR.get().to_owned())
                    } else {
                        e.first_line.map(i18n_graph::edge_line_badge)
                    }
                } else {
                    None
                };
                Some(RenderEdge {
                    edge_idx: ei,
                    src_idx: e.source,
                    dst_idx: e.target,
                    p0,
                    p1,
                    target_radius_w: self.node_radius_world(e.target),
                    kind: e.kind,
                    bidirectional: self.visible.directed_pairs.contains(&(e.target, e.source)),
                    touches_match: has_search_query
                        && (self.visible.matched_nodes.contains(&e.source)
                            || self.visible.matched_nodes.contains(&e.target)),
                    badge_text,
                })
            })
            .collect();

        let linking_line_world = self.linking_from.and_then(|src_idx| {
            let src_pos = *self.sim.positions.get(src_idx)?;
            let snap_target = self
                .hovered_node
                .filter(|&hi| {
                    hi != src_idx
                        && self
                            .snapshot
                            .nodes
                            .get(hi)
                            .is_some_and(|n| n.kind != GraphNodeKind::Attachment)
                })
                .and_then(|hi| self.sim.positions.get(hi).copied());
            Some((src_pos, snap_target, self.linking_cursor))
        });

        let pane_entity = cx.entity();
        let needs_fit = self.needs_initial_fit;
        let local_mode = self.local_mode;
        let matched_empty = has_search_query && self.visible.matched_nodes.is_empty();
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
                if f32::from(bounds.size.width) <= 4.0 || f32::from(bounds.size.height) <= 4.0 {
                    return;
                }

                // 1. Subtle dot grid at medium/high zoom.
                if camera.zoom >= 0.48 {
                    let step = 36.0 * camera.zoom;
                    if step >= 14.0 {
                        let dot_col = with_alpha(gpui_kit::rgb(palette.border), if palette.is_dark() { 0.42 } else { 0.55 });
                        let ox = camera.pan_x.rem_euclid(step);
                        let oy = camera.pan_y.rem_euclid(step);
                        let w = f32::from(bounds.size.width);
                        let h = f32::from(bounds.size.height);
                        let mut y = oy;
                        while y < h {
                            let mut x = ox;
                            while x < w {
                                let pt = bounds.origin + point(px(x), px(y));
                                window.paint_quad(fill(Bounds::new(pt, gpui_kit::size(px(1.2), px(1.2))), dot_col));
                                x += step;
                            }
                            y += step;
                        }
                    }
                }

                let to_screen = |wx: f32, wy: f32| bounds.origin + camera.world_to_local(wx, wy);
                let mut hovered_edge_badge: Option<(Point<Pixels>, String, Rgba)> = None;

                // 2. Curved Bezier edges with spotlight dimming + hovered-edge jump indicator.
                for edge in &render_edges {
                    let Some(curve) = compute_edge_screen_curve(
                        edge.p0,
                        edge.p1,
                        edge.bidirectional,
                        &camera,
                        bounds,
                    ) else {
                        continue;
                    };
                    let is_hovered_edge = hovered_edge == Some(edge.edge_idx);
                    let touches_focus = focus_node.is_some_and(|fn_idx| {
                        edge.src_idx == fn_idx || edge.dst_idx == fn_idx
                    });
                    let (mut color, stroke_w, show_arrow) = if is_hovered_edge {
                        let base = if edge.kind == GraphEdgeKind::CanvasAnchor {
                            canvas_edge_color
                        } else if focus_node == Some(edge.dst_idx) {
                            inbound_color
                        } else {
                            outbound_color
                        };
                        (with_alpha(base, 0.98), (2.4 * camera.zoom.clamp(0.8, 1.35)), true)
                    } else if let Some(fn_idx) = focus_node {
                        if touches_focus {
                            let base = if edge.kind == GraphEdgeKind::CanvasAnchor {
                                canvas_edge_color
                            } else if edge.dst_idx == fn_idx {
                                inbound_color
                            } else {
                                outbound_color
                            };
                            (with_alpha(base, 0.88), (1.75 * camera.zoom.clamp(0.75, 1.3)), true)
                        } else {
                            (
                                with_alpha(gpui_kit::rgb(palette.muted), 0.09),
                                1.0 * camera.zoom.clamp(0.6, 1.0),
                                false,
                            )
                        }
                    } else if has_search_query {
                        if edge.touches_match {
                            (with_alpha(gpui_kit::rgb(palette.accent), 0.55), 1.4, camera.zoom > 0.9)
                        } else {
                            (with_alpha(gpui_kit::rgb(palette.muted), 0.10), 1.0, false)
                        }
                    } else {
                        let base = if edge.kind == GraphEdgeKind::CanvasAnchor {
                            mix_color(gpui_kit::rgb(palette.muted), canvas_edge_color, 0.45)
                        } else {
                            gpui_kit::rgb(palette.muted)
                        };
                        let alpha = if local_mode {
                            0.36
                        } else {
                            (0.18 + (camera.zoom - 0.5).clamp(0.0, 0.5) * 0.24).clamp(0.14, 0.34)
                        };
                        (
                            with_alpha(base, alpha),
                            (1.15 * camera.zoom.clamp(0.65, 1.15)),
                            local_mode || camera.zoom >= 1.15,
                        )
                    };

                    if matched_empty && !is_hovered_edge {
                        color.a *= 0.4;
                    }

                    let mut builder = PathBuilder::stroke(px(stroke_w));
                    if edge.kind == GraphEdgeKind::CanvasAnchor {
                        let dash = px((5.0 * camera.zoom).clamp(2.5, 8.0));
                        let gap = px((3.5 * camera.zoom).clamp(2.0, 6.0));
                        builder = builder.dash_array(&[dash, gap]);
                    }
                    builder.move_to(curve.p0);
                    builder.cubic_bezier_to(curve.p1, curve.c1, curve.c2);
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, color);
                    }

                    if show_arrow {
                        let target_r = edge.target_radius_w * camera.zoom;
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
                        let mut arrow = PathBuilder::fill();
                        arrow.move_to(tip);
                        arrow.line_to(point(px(bx - uy * wing), px(by + ux * wing)));
                        arrow.line_to(point(px(bx + uy * wing), px(by - ux * wing)));
                        arrow.close();
                        if let Ok(path) = arrow.build() {
                            window.paint_path(path, color);
                        }
                    }

                    if let Some(badge) = &edge.badge_text {
                        hovered_edge_badge = Some((curve.mid, badge.clone(), color));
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

                // 3. Draw nodes.
                let mut draw_order: Vec<usize> = (0..render_nodes.len()).collect();
                draw_order.sort_by_key(|&ri| {
                    let n = &render_nodes[ri];
                    let priority = if Some(n.idx) == hovered_node || Some(n.idx) == linking_from {
                        4
                    } else if Some(n.idx) == selected_node {
                        3
                    } else if focus_neighbors.contains(&n.idx) || n.is_matched || n.is_active_doc {
                        2
                    } else {
                        1
                    };
                    (priority, n.degree)
                });

                for &ri in &draw_order {
                    let node = &render_nodes[ri];
                    let center = to_screen(node.wx, node.wy);
                    let r_px = (node.radius_w * camera.zoom).clamp(3.0, 34.0);

                    let is_hovered = Some(node.idx) == hovered_node;
                    let is_selected = Some(node.idx) == selected_node;
                    let is_linking_src = Some(node.idx) == linking_from;
                    let is_neighbor = focus_neighbors.contains(&node.idx);

                    let alpha = if let Some(fn_idx) = focus_node {
                        if node.idx == fn_idx || is_neighbor || is_linking_src {
                            1.0
                        } else {
                            0.14
                        }
                    } else if has_search_query {
                        if node.is_matched { 1.0 } else { 0.16 }
                    } else {
                        1.0
                    };

                    let fill_color = with_alpha(
                        node.color,
                        if node.kind == GraphNodeKind::Unresolved {
                            alpha * 0.16
                        } else {
                            alpha * 0.92
                        },
                    );
                    let stroke_color = if is_hovered || is_selected || is_linking_src || node.is_active_doc {
                        with_alpha(gpui_kit::rgb(palette.text), alpha)
                    } else if node.kind == GraphNodeKind::Unresolved {
                        with_alpha(gpui_kit::rgb(palette.muted), alpha * 0.85)
                    } else {
                        with_alpha(gpui_kit::rgb(palette.surface), alpha * 0.95)
                    };

                    if is_hovered
                        || is_selected
                        || is_linking_src
                        || node.is_active_doc
                        || (has_search_query && node.is_matched)
                    {
                        let halo_r = r_px + 5.5;
                        let halo_col = with_alpha(
                            if (node.is_active_doc && !is_hovered && !is_selected) || is_linking_src {
                                gpui_kit::rgb(palette.accent)
                            } else {
                                node.color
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

                // 4. Smart LOD + screen-space collision-avoiding labels.
                let mut placed_labels: Vec<Bounds<Pixels>> = Vec::new();
                let mut label_order: Vec<usize> = (0..render_nodes.len()).collect();
                label_order.sort_by(|&a, &b| {
                    let na = &render_nodes[a];
                    let nb = &render_nodes[b];
                    let prio = |n: &RenderNode| -> u8 {
                        if Some(n.idx) == hovered_node || Some(n.idx) == linking_from {
                            5
                        } else if Some(n.idx) == selected_node {
                            4
                        } else if n.is_active_doc {
                            3
                        } else if focus_neighbors.contains(&n.idx) || (has_search_query && n.is_matched) {
                            2
                        } else {
                            1
                        }
                    };
                    prio(nb).cmp(&prio(na)).then_with(|| nb.degree.cmp(&na.degree))
                });

                let base_font = window.text_style().font();
                for &ri in &label_order {
                    let node = &render_nodes[ri];
                    let is_hovered = Some(node.idx) == hovered_node;
                    let is_selected = Some(node.idx) == selected_node;
                    let is_neighbor = focus_neighbors.contains(&node.idx);
                    let is_focus_member = focus_node.is_some_and(|fn_idx| node.idx == fn_idx || is_neighbor);

                    if focus_node.is_some() {
                        if !is_focus_member && Some(node.idx) != linking_from {
                            continue;
                        }
                    } else if has_search_query {
                        if !node.is_matched {
                            continue;
                        }
                    } else if !local_mode && camera.zoom < 0.38 && node.degree < 3 && !node.is_active_doc {
                        continue;
                    } else if !local_mode && camera.zoom < 0.56 && node.degree == 0 && !node.is_active_doc {
                        continue;
                    }

                    let center = to_screen(node.wx, node.wy);
                    let r_px = (node.radius_w * camera.zoom).clamp(3.0, 34.0);
                    let font_size_f = (11.5 * camera.zoom.clamp(0.85, 1.12)).clamp(10.0, 13.0);
                    let font_size = px(font_size_f);
                    let text_alpha = if is_hovered || is_selected || is_focus_member || node.is_matched || local_mode {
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
                    let label_text: SharedString = if node.label.chars().count() > 26 && !is_hovered && !is_selected {
                        let truncated: String = node.label.chars().take(25).collect();
                        format!("{truncated}…").into()
                    } else {
                        node.label.clone().into()
                    };
                    let run = TextRun {
                        len: label_text.len(),
                        font: base_font.clone(),
                        color: text_col.into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped = window
                        .text_system()
                        .shape_line(label_text, font_size, &[run], None);
                    let lw = shaped.width();
                    let lh = px(font_size_f + 3.0);
                    let origin = point(center.x - lw * 0.5, center.y + px(r_px + 4.0));
                    let label_bounds = Bounds::new(
                        origin - point(px(4.0), px(1.5)),
                        gpui_kit::size(lw + px(8.0), lh + px(2.0)),
                    );

                    if !is_hovered
                        && !is_selected
                        && placed_labels.iter().any(|b| b.intersects(&label_bounds))
                    {
                        continue;
                    }
                    placed_labels.push(label_bounds);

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
                            if Rc::ptr_eq(&snapshot, &pane.snapshot) {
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
                                        pane.sim.reset_positions(
                                            &pane.snapshot,
                                            &pane.visible,
                                            pane.filter.color_mode,
                                        );
                                        pane.needs_initial_fit = true;
                                        pane.ensure_animating(cx);
                                        cx.notify();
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