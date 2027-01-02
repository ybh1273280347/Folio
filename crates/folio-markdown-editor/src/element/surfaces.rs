//! Live surface registration for collapsible folds, code previews, tables, and standalone image captions.

use super::*;

pub(super) fn find_list_item_preview_node(
    state: &mut BlockEditorState,
    editor: &Entity<BlockEditorState>,
    item: BlockId,
) -> Option<BlockNode> {
    let path = state.model.doc.path(item);
    let top_id = *path.get(1)?;
    let top_block = state.project_block(top_id)?;
    let doc = &state.model.doc;
    let mut node = top_block.nodes.first()?;
    let mut parent = top_id;
    let mut final_ordered = false;
    let mut final_start = None;
    for &child_id in path.iter().skip(2) {
        let (_, ix) = doc.index_in_parent(child_id)?;
        match node {
            BlockNode::List { children, ordered, start, .. } => {
                final_ordered = *ordered;
                final_start = if *ordered { Some(start.unwrap_or(1) + ix as u32) } else { None };
                node = children.get(ix)?;
                parent = child_id;
            }
            BlockNode::ListItem { children, .. } => {
                // Nested sublist inside a list item.
                let list_ix = doc
                    .children(parent)
                    .iter()
                    .take(ix)
                    .filter(|id| !matches!(doc.kind(**id), Some(BlockKindData::FrontMatter { .. })))
                    .count();
                node = children.get(list_ix)?;
                parent = child_id;
            }
            _ => return None,
        }
    }
    if matches!(node, BlockNode::ListItem { .. }) {
        let live_item = with_live_surfaces(node, item, state, editor, None).into_owned();
        Some(BlockNode::List {
            children: vec![live_item],
            ordered: final_ordered,
            start: final_start,
            span: None,
        })
    } else {
        None
    }
}

pub(super) struct LiveSurfaces<'a> {
    pub(super) code_previews: &'a BoundsMap,
    pub(super) folds: &'a FoldProgress,
}

pub(super) fn noop_surface() -> BlockNode {
    BlockNode::Surface {
        name: "".into(),
        children: Vec::new(),
        span: None,
    }
}

pub(crate) fn fold_chevron_icon(
    id: ElementId,
    open: bool,
    size: Pixels,
    color: Option<Hsla>,
    interactive: bool,
    window: &mut Window,
    cx: &mut App,
) -> Icon {
    let progress = if interactive {
        gpui_kit::base::transition_with_status(
            id,
            if open { 1.0_f32 } else { 0.0_f32 },
            gpui_kit::base::Transition::new(FoldMotion::DURATION)
                .ease(gpui_kit::base::animation::ease_out_cubic),
            window,
            cx,
        )
        .value
        .clamp(0.0, 1.0)
    } else if open {
        1.0
    } else {
        0.0
    };
    let icon = Icon::new(IconName::ChevronRight)
        .size(size)
        .rotate(gpui::radians(progress * std::f32::consts::FRAC_PI_2));
    if let Some(color) = color {
        icon.text_color(color)
    } else {
        icon
    }
}

pub(super) fn fold_body_container(
    id: BlockId,
    progress: Option<f32>,
    collapsed_height: Pixels,
    fade: bool,
    heights: Arc<std::sync::Mutex<HashMap<BlockId, Pixels>>>,
    body_bounds: AtomBounds,
) -> gpui::Div {
    let height = progress.map(|progress| {
        let natural = heights
            .lock()
            .expect("fold body heights")
            .get(&id)
            .copied()
            .unwrap_or(collapsed_height);
        let floor = collapsed_height.min(natural);
        floor + (natural - floor) * progress
    });
    // The inner surface keeps its natural layout even at a zero-height clip.
    // Measuring it also picks up rewraps and changes to nested folds.
    div()
        .w_full()
        .flex()
        .flex_col()
        .when_some(height, |body, height| {
            let body = body.h(height).overflow_hidden();
            if fade {
                let fraction = progress.unwrap_or(1.0);
                body.opacity(0.25 + 0.75 * fraction)
            } else {
                body
            }
        })
        .on_children_prepainted(move |children, window, _| {
            let natural = children[0];
            heights
                .lock()
                .expect("fold body heights")
                .insert(id, natural.size.height);
            if let Some(height) = height {
                let mut bounds = natural;
                bounds.size.height = height;
                let bounds = bounds.intersect(&window.content_mask().bounds);
                body_bounds
                    .lock()
                    .expect("moving fold bounds")
                    .insert(id, bounds);
                // Insert after the children so their native handlers cannot
                // receive clicks through the viewport. Keep document scrolling.
                if bounds.size.height > Pixels::ZERO {
                    window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll);
                }
            }
        })
}

pub(super) fn wrap_table_fold_body(
    table: AnyElement,
    table_id: BlockId,
    state: &BlockEditorState,
    folds: &FoldProgress,
    fold_body_bounds: &AtomBounds,
) -> AnyElement {
    if !state.content_folding || state.model.doc.children(table_id).len() <= 1 {
        return table;
    }
    let progress = folds.get(&table_id).copied().flatten();
    if fold_body_visible(state, table_id, folds) {
        let collapsed_h = state
            .fold_collapsed_heights
            .lock()
            .expect("fold collapsed heights")
            .get(&table_id)
            .copied()
            .unwrap_or(px(38.));
        fold_body_container(
            table_id,
            progress,
            collapsed_h,
            false,
            state.fold_body_heights.clone(),
            fold_body_bounds.clone(),
        )
        .child(div().w_full().flex_shrink_0().child(table))
        .into_any_element()
    } else {
        let collapsed_heights = state.fold_collapsed_heights.clone();
        div()
            .w_full()
            .child(table)
            .on_children_prepainted(move |children, _, _| {
                if let Some(first) = children.first() {
                    collapsed_heights
                        .lock()
                        .expect("fold collapsed heights")
                        .insert(table_id, first.size.height);
                }
            })
            .into_any_element()
    }
}

pub(crate) fn content_fold_button(
    state: &Entity<BlockEditorState>,
    block: BlockId,
    label: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    content_fold_button_sized(state, block, label, window, cx, px(28.), px(14.))
}

pub(crate) fn content_fold_button_sized(
    state: &Entity<BlockEditorState>,
    block: BlockId,
    label: &'static str,
    window: &mut Window,
    cx: &mut App,
    size: Pixels,
    icon_size: Pixels,
) -> AnyElement {
    let open = state.read(cx).is_fold_open(block);
    let fold_tip = format!("{}{label}", if open { "折叠" } else { "展开" });
    let state = state.clone();
    div()
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            cx.stop_propagation();
            state.update(cx, |state, cx| state.toggle_content_fold(block, cx));
        })
        .child(folio_ui::with_folio_tooltip(
            ("content-fold-tip", block.as_u64() as usize),
            "md-code-tools",
            fold_tip.clone(),
            Button::new(("content-fold", block.as_u64() as usize))
                .ghost()
                .compact()
                .w(size)
                .h(size)
                .icon(fold_chevron_icon(
                    ElementId::from(("editor-content-fold-chevron", block.as_u64() as usize)),
                    open,
                    icon_size,
                    None,
                    true,
                    window,
                    cx,
                ))
                .accessibility_label(fold_tip),
        ))
        .into_any_element()
}

pub(super) fn capitalize_alert_name(name: &str) -> SharedString {
    name.split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut out = String::with_capacity(part.len());
                    out.extend(first.to_uppercase());
                    out.push_str(&chars.as_str().to_ascii_lowercase());
                    out
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
        .into()
}

/// Add measuring / fold / code-preview surfaces to the view without mutating
/// Fast allocation-free predicate checking whether `id` or any descendant
/// needs `with_live_surfaces` rewriting. Plain paragraphs, headings, rules, and
/// simple containers return `false` so scrolling borrows their cached
/// `BlockNode`s without cloning.
pub(super) fn block_needs_live_surface(
    doc: &super::document::EditorDocument,
    id: BlockId,
    state: &BlockEditorState,
    force_preview: bool,
) -> bool {
    let Some(entry) = doc.get(id) else {
        return false;
    };
    if !doc.block_style(id).is_empty() {
        return true;
    }
    if !force_preview && matches!(entry.content, super::document::BlockContent::Atom(_)) {
        return true;
    }
    match &entry.kind {
        BlockKindData::CodeBlock { .. }
        | BlockKindData::FrontMatter { .. }
        | BlockKindData::Fold { .. } => true,
        BlockKindData::Paragraph if state.is_standalone_image_embed(id) => true,
        BlockKindData::Alert { .. } if !force_preview => true,
        BlockKindData::Table { .. } if !force_preview && state.content_folding => {
            doc.children(id).len() > 1
        }
        _ => match &entry.content {
            super::document::BlockContent::Children(children) => children
                .iter()
                .any(|&child| block_needs_live_surface(doc, child, state, force_preview)),
            _ => false,
        },
    }
}

/// Wrap live / styled surfaces onto the projected node without mutating the document model.
pub(super) fn with_live_surfaces<'a>(
    node: &'a BlockNode,
    id: BlockId,
    state: &BlockEditorState,
    editor: &Entity<BlockEditorState>,
    live: Option<&LiveSurfaces<'_>>,
) -> Cow<'a, BlockNode> {
    let doc = &state.model.doc;
    let force_preview = live.is_none();
    if !block_needs_live_surface(doc, id, state, force_preview) {
        return Cow::Borrowed(node);
    }
    let inner = with_live_surfaces_inner(node, id, state, editor, live);
    if doc.block_style(id).is_empty() {
        return inner;
    }
    let surface_name: SharedString = format!("editor-style-{}", id.as_u64()).into();
    Cow::Owned(match inner.into_owned() {
        BlockNode::ListItem {
            children,
            spread,
            checked,
            task_marker,
            span,
        } => BlockNode::ListItem {
            children: vec![BlockNode::Surface {
                name: surface_name,
                children,
                span: None,
            }],
            spread,
            checked,
            task_marker,
            span,
        },
        other => BlockNode::Surface {
            name: surface_name,
            children: vec![other],
            span: None,
        },
    })
}

fn with_live_surfaces_inner<'a>(
    node: &'a BlockNode,
    id: BlockId,
    state: &BlockEditorState,
    editor: &Entity<BlockEditorState>,
    live: Option<&LiveSurfaces<'_>>,
) -> Cow<'a, BlockNode> {
    let doc = &state.model.doc;
    let force_preview = live.is_none();
    if live.is_some()
        && matches!(
            doc.get(id).map(|entry| &entry.content),
            Some(super::document::BlockContent::Atom(_))
        )
    {
        return Cow::Owned(BlockNode::Surface {
            name: format!("editor-atom-{}", id.as_u64()).into(),
            children: vec![node.clone()],
            span: None,
        });
    }
    if matches!(node, BlockNode::Paragraph(_))
        && let Some((image, renderer)) = state.standalone_image_embed_for(id)
    {
        return Cow::Owned(BlockNode::Custom {
            node: code_preview::image_embed_node(
                editor.clone(),
                id,
                image,
                renderer,
                live.map(|live| live.code_previews.clone()),
                !force_preview,
            ),
            state: BlockState::default(),
        });
    }
    if let BlockNode::CodeBlock(code) = node {
        let is_frontmatter = matches!(
            doc.kind(id),
            Some(super::kind::BlockKindData::FrontMatter { .. })
        );
        if is_frontmatter {
            if force_preview {
                return Cow::Owned(noop_surface());
            }
            if state.code_preview_source() != Some(id)
                && state.frontmatter_preview_registration().is_some()
            {
                return Cow::Owned(BlockNode::Surface {
                    name: format!("editor-frontmatter-preview-{}", id.as_u64()).into(),
                    children: vec![noop_surface()],
                    span: None,
                });
            }
            return Cow::Owned(BlockNode::Surface {
                name: format!("editor-frontmatter-source-{}", id.as_u64()).into(),
                children: vec![node.clone()],
                span: None,
            });
        }
        let preview = code
            .lang()
            .as_deref()
            .and_then(|language| state.code_preview_registration(language));
        let open = force_preview || state.is_fold_open(id);
        let body_visible = force_preview || live.is_none_or(|live| fold_body_visible(state, id, live.folds));
        let mut inline_chart = None;
        if let Some(registration) = preview {
            let display = if force_preview {
                Some(code_preview::Display::Document)
            } else if !registration.hide_source && state.code_preview_source() == Some(id) {
                body_visible.then_some(code_preview::Display::Inline)
            } else {
                open.then_some(code_preview::Display::Block)
            };
            if let Some(display) = display {
                let chart = BlockNode::Custom {
                    node: code_preview::node(
                        editor.clone(),
                        id,
                        doc.block_revision(id),
                        code.clone(),
                        registration.label,
                        registration.show_toolbar,
                        registration.hide_source,
                        registration.renderer,
                        live.filter(|_| display == code_preview::Display::Block)
                            .map(|live| live.code_previews.clone()),
                        display,
                    ),
                    state: BlockState::default(),
                };
                if display != code_preview::Display::Inline {
                    return Cow::Owned(chart);
                }
                inline_chart = Some(chart);
            }
        }
        if !force_preview {
            let child = if body_visible {
                let body_children: Vec<_> = std::iter::once(node.clone()).chain(inline_chart).collect();
                BlockNode::Surface {
                    name: format!("editor-code-body-{}", id.as_u64()).into(),
                    children: vec![BlockNode::Surface {
                        name: "editor-fold-natural-body".into(),
                        children: body_children,
                        span: None,
                    }],
                    span: None,
                }
            } else {
                noop_surface()
            };
            return Cow::Owned(BlockNode::Surface {
                name: format!("editor-code-source-{}", id.as_u64()).into(),
                // An empty surface would skip its header in the shared renderer.
                children: vec![child],
                span: None,
            });
        }
    }
    if !force_preview && state.content_folding && let BlockNode::Table(table) = node
        && doc.children(id).len() > 1
    {
        // Retain the real first row and its cell keys, so the header stays editable.
        let body_visible = live.is_none_or(|live| fold_body_visible(state, id, live.folds));
        let visible = if body_visible {
            node.clone()
        } else {
            BlockNode::Table(Table::new(
                table.rows().take(1).map(|row| row.cloned().collect()).collect(),
                table.column_aligns().to_vec(),
            ))
        };
        let direct_editor_table = doc.parent(id).is_some_and(|parent| {
            parent == doc.root || matches!(doc.kind(parent), Some(BlockKindData::Column { .. }))
        });
        if direct_editor_table {
            return Cow::Owned(visible);
        }
        let body = if body_visible {
            BlockNode::Surface {
                name: format!("editor-table-body-{}", id.as_u64()).into(),
                children: vec![BlockNode::Surface {
                    name: "editor-fold-natural-body".into(),
                    children: vec![visible],
                    span: None,
                }],
                span: None,
            }
        } else {
            BlockNode::Surface {
                name: format!("editor-table-collapsed-{}", id.as_u64()).into(),
                children: vec![visible],
                span: None,
            }
        };
        return Cow::Owned(BlockNode::Surface {
            name: format!("editor-table-{}", id.as_u64()).into(),
            children: vec![body],
            span: None,
        });
    }
    if matches!(doc.kind(id), Some(super::kind::BlockKindData::Fold { .. })) {
        if let BlockNode::Root { children, .. } = node {
            let doc_children = doc.children(id);
            if let (Some(title_node), Some(&title_id)) = (children.first(), doc_children.first()) {
                let title_is_empty = doc.inline(title_id).is_some_and(|text| text.is_empty());
                let mut title_children = Vec::with_capacity(2);
                if title_is_empty {
                    title_children.push(noop_surface());
                }
                title_children.push(
                    with_live_surfaces(title_node, title_id, state, editor, live).into_owned(),
                );
                let title_surface = BlockNode::Surface {
                    name: format!("editor-fold-title-{}", id.as_u64()).into(),
                    children: title_children,
                    span: None,
                };
                let header_surface = BlockNode::Surface {
                    name: format!("editor-fold-header-{}", id.as_u64()).into(),
                    children: vec![title_surface],
                    span: None,
                };
                let mut fold_children = vec![header_surface];
                if live.is_none_or(|live| fold_body_visible(state, id, live.folds)) {
                    let body_children: Vec<_> = children[1..]
                        .iter()
                        .zip(&doc_children[1..])
                        .map(|(child, child_id)| {
                            with_live_surfaces(child, *child_id, state, editor, live).into_owned()
                        })
                        .collect();
                    if !force_preview && !body_children.is_empty() {
                        fold_children.push(BlockNode::Surface {
                            name: format!("editor-fold-body-{}", id.as_u64()).into(),
                            children: vec![BlockNode::Surface {
                                name: "editor-fold-natural-body".into(),
                                children: body_children,
                                span: None,
                            }],
                            span: None,
                        });
                    } else {
                        fold_children.extend(body_children);
                    }
                }
                return Cow::Owned(BlockNode::Surface {
                    name: format!("editor-fold-{}", id.as_u64()).into(),
                    children: fold_children,
                    span: None,
                });
            }
        }
    }
    let mut node = node.clone();
    if live.is_some()
        && matches!(doc.kind(id), Some(BlockKindData::Alert { .. }))
        && let BlockNode::Surface { name, .. } = &mut node
    {
        *name = format!("editor-alert-{}", id.as_u64()).into();
    }
    match &mut node {
        BlockNode::Root { children, .. }
        | BlockNode::Blockquote { children, .. }
        | BlockNode::Surface { children, .. }
        | BlockNode::List { children, .. }
        | BlockNode::ListItem { children, .. } => {
            for (child, id) in children.iter_mut().zip(doc.children(id)) {
                if let Cow::Owned(replaced) =
                    with_live_surfaces(child, *id, state, editor, live)
                {
                    *child = replaced;
                }
            }
        }
        _ => {}
    }
    Cow::Owned(node)
}

pub(super) fn surface_highlight_canvas(
    owner: BlockId,
    highlights: SurfaceHighlights,
    editor: Entity<BlockEditorState>,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, cx| {
            let rects = highlights
                .lock()
                .expect("surface highlights")
                .get(&owner)
                .cloned();
            let Some(rects) = rects else {
                return;
            };
            let frame = editor.read(cx).frame.clone();
            let frame = frame.borrow();
            for (block, rect, color) in rects {
                let mask = frame
                    .table_viewport_for_block(block)
                    .map(|bounds| ContentMask { bounds });
                window.with_content_mask(mask, |window| {
                    window.paint_quad(fill(rect, color));
                });
            }
        },
    )
    .absolute()
    .inset_0()
}

pub(super) fn register_style_surfaces(
    extensions: &mut MarkdownExtensions,
    state: &BlockEditorState,
    surface_highlights: Option<(&SurfaceHighlights, &Entity<BlockEditorState>)>,
    theme: &gpui_kit::base::Theme,
    block_ids: impl IntoIterator<Item = BlockId>,
) {
    let is_dark = theme.tokens.colors.background.l < 0.5;
    for id in block_ids {
        let style = state.model.doc.block_style(id);
        if style.is_empty() {
            continue;
        }
        let text_color = style.resolve_text_color(is_dark);
        let bg_color = style.resolve_bg_color(is_dark);
        let hl = bg_color
            .is_some()
            .then_some(surface_highlights)
            .flatten()
            .map(|(h, e)| (h.clone(), e.clone()));
        *extensions = std::mem::take(extensions).block_surface(
            format!("editor-style-{}", id.as_u64()),
            move |_, _| {
                let mut container = div().relative().w_full().min_w_0();
                if let Some(bg) = bg_color {
                    container = container.rounded(px(6.)).bg(bg).px(px(10.)).py(px(4.));
                }
                if let Some(fg) = text_color {
                    container = container.text_color(fg);
                }
                if let Some((highlights, editor)) = hl.clone() {
                    container = container.child(surface_highlight_canvas(id, highlights, editor));
                }
                container
            },
        );
    }
}

pub(super) fn register_alert_surfaces(
    extensions: &mut MarkdownExtensions,
    state: &BlockEditorState,
    surface_highlights: (&SurfaceHighlights, &Entity<BlockEditorState>),
    theme: &gpui_kit::base::Theme,
    block_ids: impl IntoIterator<Item = BlockId>,
) {
    let accent = theme.tokens.colors.primary;
    let (highlights, editor) = surface_highlights;
    for id in block_ids {
        let Some(entry) = state.model.doc.get(id) else {
            continue;
        };
        let super::kind::BlockKindData::Alert { name } = &entry.kind else {
            continue;
        };
        let key = name.to_ascii_lowercase();
        let (badge_title, color) = state
            .callout_styles
            .get(key.as_str())
            .map(|style| (style.title.clone(), style.color))
            .unwrap_or_else(|| (capitalize_alert_name(name), accent));
        let highlights = highlights.clone();
        let editor = editor.clone();
        *extensions = std::mem::take(extensions).block_surface(
            format!("editor-alert-{}", id.as_u64()),
            move |_, _| {
                super::style::callout_container(color)
                    .child(surface_highlight_canvas(id, highlights.clone(), editor.clone()))
                    .child(super::style::callout_header(badge_title.clone(), color).pb(px(6.)))
            },
        );
    }
}

pub(super) fn register_fold_surfaces(
    extensions: &mut MarkdownExtensions,
    state: &BlockEditorState,
    live: Option<(&AtomBounds, &AtomBounds, &FoldProgress)>,
    surface_highlights: Option<(&SurfaceHighlights, &Entity<BlockEditorState>)>,
    theme: &gpui_kit::base::Theme,
    paragraph_gap: Rems,
    block_ids: impl IntoIterator<Item = BlockId>,
) {
    let accent = theme.tokens.colors.primary;
    let border = theme.tokens.colors.border;
    let divider = theme.tokens.colors.divider;
    let muted = theme.tokens.colors.muted;
    let is_dark = theme.tokens.colors.background.l < 0.5;

    let interactive = live.is_some();
    if interactive {
        *extensions = std::mem::take(extensions)
            .block_surface("editor-fold-natural-body", |_, _| div().w_full().flex_shrink_0());
    }

    for id in block_ids {
        let Some(entry) = state.model.doc.get(id) else {
            continue;
        };
        let super::kind::BlockKindData::Fold { syntax, .. } = &entry.kind else {
            continue;
        };
        let open = state.is_fold_open(id);
        let has_body = state.model.doc.children(id).len() > 1;
        let fold_bounds = live.map(|(buttons, _, _)| buttons.clone());
        let progress = live.and_then(|(_, _, folds)| folds.get(&id).copied().flatten());
        let body_fraction = progress.unwrap_or(if open { 1.0 } else { 0.0 });
        // The renderer adds a paragraph gap after a header with a body, except
        // in list items. Account for it before removing the body on the last frame.
        let gap_adjustment = progress.filter(|_| {
            !state.model.doc.path(id).into_iter().any(|ancestor| {
                matches!(state.model.doc.kind(ancestor), Some(BlockKindData::ListItem { .. }))
            })
        }).map(|progress| paragraph_gap * (progress - 1.0));

        let fold_chevron = move |color: Hsla, window: &mut Window, cx: &mut App| {
            fold_chevron_icon(
                ElementId::from(("editor-fold-chevron", id.as_u64() as usize)),
                open,
                px(13.),
                Some(color),
                interactive,
                window,
                cx,
            )
        };

        if let Some((_, body_bounds, _)) = live
            && (open || progress.is_some()) && has_body
        {
            let heights = state.fold_body_heights.clone();
            let body_bounds = body_bounds.clone();
            *extensions = std::mem::take(extensions).block_surface(
                format!("editor-fold-body-{}", id.as_u64()),
                move |_, _| {
                    fold_body_container(
                        id,
                        progress,
                        Pixels::ZERO,
                        true,
                        heights.clone(),
                        body_bounds.clone(),
                    )
                },
            );
        }

        match syntax {
            super::kind::FoldSyntax::Details { .. } => {
                let card_bg = muted.opacity(if is_dark { 0.45 } else { 0.55 });
                let hl = surface_highlights.map(|(h, e)| (h.clone(), e.clone()));
                *extensions = std::mem::take(extensions)
                    .block_surface(format!("editor-fold-{}", id.as_u64()), move |_, _| {
                        div()
                            .relative()
                            .overflow_hidden()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(border)
                            .bg(card_bg)
                            .pl(px(16.))
                            .pr(px(14.))
                            .py(px(10.))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(5.))
                                    .top(px(8.))
                                    .bottom(px(8.))
                                    .w(px(3.))
                                    .rounded_full()
                                    .bg(accent),
                            )
                            .when_some(hl.clone(), |el, (highlights, editor)| {
                                el.child(surface_highlight_canvas(id, highlights, editor))
                            })
                    })
                    .block_surface(format!("editor-fold-header-{}", id.as_u64()), move |window, cx| {
                        let toggle = div()
                            .relative()
                            .w(px(20.))
                            .h(px(22.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .bg(accent.opacity(0.10))
                            .hover(|s| s.bg(accent.opacity(0.20)))
                            .cursor_pointer()
                            .child(fold_chevron(accent, window, cx))
                            .when_some(fold_bounds.clone(), |this, bounds| {
                                this.child(
                                    canvas(
                                        move |area, _, _| {
                                            bounds.lock().expect("fold bounds").insert(id, area);
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                            });
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(8.))
                            .when_some(gap_adjustment, |header, margin| header.mb(margin))
                            .when(body_fraction > 0.0 && has_body, |this| {
                                this.pb(px(8. * body_fraction))
                                    .map(|mut header| {
                                        header.style().border_widths.bottom = Some(px(body_fraction).into());
                                        header
                                    })
                                    .border_color(divider.opacity(0.55 * body_fraction))
                            })
                            .child(toggle)
                    })
                    .block_surface(format!("editor-fold-title-{}", id.as_u64()), move |_, _| {
                        div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM)
                    });
            }
            super::kind::FoldSyntax::Alert { name } => {
                let key = name.to_ascii_lowercase();
                let (badge_title, color) = state
                    .callout_styles
                    .get(key.as_str())
                    .map(|style| (style.title.clone(), style.color))
                    .unwrap_or_else(|| (capitalize_alert_name(name), accent));
                let hl = surface_highlights.map(|(h, e)| (h.clone(), e.clone()));
                *extensions = std::mem::take(extensions)
                    .block_surface(format!("editor-fold-{}", id.as_u64()), move |_, _| {
                        super::style::callout_container(color).when_some(
                            hl.clone(),
                            |el, (highlights, editor)| {
                                el.child(surface_highlight_canvas(id, highlights, editor))
                            },
                        )
                    })
                    .block_surface(format!("editor-fold-header-{}", id.as_u64()), move |window, cx| {
                        let trigger = div()
                            .relative()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .rounded(px(4.))
                            .px(px(4.))
                            .ml(px(-4.))
                            .py(px(1.))
                            .hover(|s| s.bg(color.opacity(0.10)))
                            .cursor_pointer()
                            .child(fold_chevron(color, window, cx))
                            .child(super::style::callout_header(badge_title.clone(), color))
                            .when_some(fold_bounds.clone(), |this, bounds| {
                                this.child(
                                    canvas(
                                        move |area, _, _| {
                                            bounds.lock().expect("fold bounds").insert(id, area);
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                            });
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            // Apply the gap correction below the row so it cannot shift the centered trigger.
                            .when_some(gap_adjustment, |header, margin| header.mb(margin))
                            .when(has_body, |this| this.pb(px(6. * body_fraction)))
                            .child(trigger)
                    })
                    .block_surface(format!("editor-fold-title-{}", id.as_u64()), move |_, _| {
                        div().flex_1().min_w_0()
                    });
            }
        }
    }
}
pub(super) fn register_code_surfaces(
    extensions: &mut MarkdownExtensions,
    editor: &Entity<BlockEditorState>,
    context: &RenderContext,
    live_bounds: Option<code_preview::BoundsMap>,
    fold_live: Option<(&AtomBounds, &FoldProgress)>,
    block_ids: &[BlockId],
    cx: &App,
) {
    let ids: Vec<(BlockId, bool)> = {
        let doc = &editor.read(cx).model.doc;
        block_ids
            .iter()
            .filter_map(|&id| match &doc.get(id)?.kind {
                super::kind::BlockKindData::CodeBlock { .. } => Some((id, false)),
                super::kind::BlockKindData::FrontMatter { .. } => Some((id, true)),
                _ => None,
            })
            .collect()
    };
    let frontmatter_renderer = editor.read(cx).frontmatter_preview_registration();
    let preview_bounds = live_bounds.clone();
    for (id, is_frontmatter) in ids {
        let editor = editor.clone();
        let context = context.clone();
        if is_frontmatter {
            if let Some(renderer) = frontmatter_renderer.clone() {
                let preview_editor = editor.clone();
                let bounds = preview_bounds.clone();
                let (revision, yaml): (_, SharedString) = {
                    let st = editor.read(cx);
                    (
                        st.model.doc.block_revision(id),
                        st.model.doc.plain(id).unwrap_or_default().into(),
                    )
                };
                *extensions = std::mem::take(extensions).block_surface(
                    format!("editor-frontmatter-preview-{}", id.as_u64()),
                    move |window, cx| {
                        let code = gpui_kit::base::text::editor_host::CodeBlock::new(
                            yaml.clone(),
                            Some("yaml".into()),
                            None::<gpui_kit::base::text::editor_host::Span>,
                        )
                        .with_leaf_key(id.as_u64());
                        code_preview::render_frontmatter_surface(
                            preview_editor.clone(),
                            id,
                            revision,
                            code,
                            renderer.clone(),
                            bounds.clone(),
                            window,
                            cx,
                        )
                    },
                );
            }
            *extensions = std::mem::take(extensions).block_surface(
                format!("editor-frontmatter-source-{}", id.as_u64()),
                move |_, cx| {
                    super::code_ui::container(&context)
                        .child(super::code_ui::frontmatter_header(&editor, id, cx))
                },
            );
        } else {
            let progress = fold_live.and_then(|(_, folds)| folds.get(&id).copied().flatten());
            let body_visible = {
                let st = editor.read(cx);
                fold_live.is_none_or(|(_, folds)| fold_body_visible(st, id, folds))
            };
            if let Some((body_bounds, _)) = fold_live && body_visible {
                let heights = editor.read(cx).fold_body_heights.clone();
                let body_bounds = body_bounds.clone();
                *extensions = std::mem::take(extensions).block_surface(
                    format!("editor-code-body-{}", id.as_u64()),
                    move |_, _| {
                        fold_body_container(
                            id,
                            progress,
                            Pixels::ZERO,
                            true,
                            heights.clone(),
                            body_bounds.clone(),
                        )
                    },
                );
            }
            *extensions = std::mem::take(extensions).block_surface(
                format!("editor-code-source-{}", id.as_u64()),
                move |window, cx| {
                    super::code_ui::source_container(&context, &editor, id, progress, window, cx)
                },
            );
        }
    }
}

pub(super) fn register_table_surfaces(
    extensions: &mut MarkdownExtensions,
    state: &Entity<BlockEditorState>,
    fold_live: Option<(&AtomBounds, &FoldProgress)>,
    block_ids: &[BlockId],
    cx: &App,
) {
    let editor = state.read(cx);
    if !editor.content_folding {
        return;
    }
    let doc = &editor.model.doc;
    for &id in block_ids {
        let Some(entry) = doc.get(id) else {
            continue;
        };
        let direct_editor_table = doc.parent(id).is_some_and(|parent| {
            parent == doc.root || matches!(doc.kind(parent), Some(BlockKindData::Column { .. }))
        });
        if !direct_editor_table
            && matches!(entry.kind, super::kind::BlockKindData::Table { .. })
            && doc.children(id).len() > 1
        {
            if let Some((body_bounds, folds)) = fold_live {
                let progress = folds.get(&id).copied().flatten();
                if fold_body_visible(editor, id, folds) {
                    let heights = editor.fold_body_heights.clone();
                    let collapsed_h = editor
                        .fold_collapsed_heights
                        .lock()
                        .expect("fold collapsed heights")
                        .get(&id)
                        .copied()
                        .unwrap_or(px(38.));
                    let body_bounds = body_bounds.clone();
                    *extensions = std::mem::take(extensions).block_surface(
                        format!("editor-table-body-{}", id.as_u64()),
                        move |_, _| {
                            fold_body_container(
                                id,
                                progress,
                                collapsed_h,
                                false,
                                heights.clone(),
                                body_bounds.clone(),
                            )
                        },
                    );
                } else {
                    let collapsed_heights = editor.fold_collapsed_heights.clone();
                    *extensions = std::mem::take(extensions).block_surface(
                        format!("editor-table-collapsed-{}", id.as_u64()),
                        move |_, _| {
                            let collapsed_heights = collapsed_heights.clone();
                            div()
                                .w_full()
                                .on_children_prepainted(move |children, _, _| {
                                    if let Some(first) = children.first() {
                                        collapsed_heights
                                            .lock()
                                            .expect("fold collapsed heights")
                                            .insert(id, first.size.height);
                                    }
                                })
                        },
                    );
                }
            }
            let state = state.clone();
            *extensions = std::mem::take(extensions).block_surface(
                format!("editor-table-{}", id.as_u64()),
                move |window, cx| {
                    if let Some(sticky) = folio_ui::current_sticky_viewport() {
                        register_table_scroll(&sticky, id, 0, window, cx);
                    }
                    div()
                        .relative()
                        .children(super::table_ui::controls(&state, id, window, cx))
                },
            );
        }
    }
}

pub(super) fn fold_body_visible(state: &BlockEditorState, id: BlockId, folds: &FoldProgress) -> bool {
    state.is_fold_open(id) || folds.get(&id).is_some_and(Option::is_some)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_standalone_image_caption(
    caption: Option<SharedString>,
    edit_input: Option<Entity<gpui_kit::component::input::InputState>>,
    image_width: Pixels,
    content_width: Pixels,
    body_font_size: Pixels,
    muted_color: gpui::Hsla,
    accent_color: gpui::Hsla,
    interactive: Option<(Entity<BlockEditorState>, BlockId)>,
) -> Option<AnyElement> {
    let font_size = super::state::image_caption_font_size(image_width, content_width, body_font_size);
    let box_width = image_width.max(px(140.)).min(content_width);

    if let Some(input) = edit_input {
        let cancel_state = interactive.as_ref().map(|(editor, _)| editor.clone());
        return Some(
            div()
                .w_full()
                .flex()
                .justify_center()
                .mt(px(4.))
                .child(
                    div()
                        .w(box_width)
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .border_b_1()
                        .border_color(accent_color.opacity(0.65))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .when_some(cancel_state, |el, editor| {
                            el.on_key_down(move |ev: &gpui::KeyDownEvent, window, cx| {
                                if ev.keystroke.key == "escape" {
                                    editor.update(cx, |state, cx| {
                                        state.cancel_image_caption_edit(true, window, cx);
                                    });
                                    cx.stop_propagation();
                                }
                            })
                        })
                        .child(
                            gpui_kit::component::input::Input::new(&input)
                                .appearance(false)
                                .bordered(false)
                                .px_0()
                                .py_0()
                                .w_full()
                                .text_size(font_size)
                                .text_color(muted_color)
                                .text_center(),
                        ),
                )
                .into_any_element(),
        );
    }

    let text = caption?;
    Some(
        div()
            .w_full()
            .flex()
            .justify_center()
            .mt(px(4.))
            .child(
                div()
                    .w(box_width)
                    .text_size(font_size)
                    .line_height(gpui::relative(1.4))
                    .text_color(muted_color)
                    .text_center()
                    .when_some(interactive, |el, (editor, block)| {
                        el.cursor_text().on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            editor.update(cx, |state, cx| {
                                state.start_image_caption_edit(
                                    crate::BlockPosition::new(block, 0),
                                    window,
                                    cx,
                                );
                            });
                            cx.stop_propagation();
                        })
                    })
                    .child(text),
            )
            .into_any_element(),
    )
}