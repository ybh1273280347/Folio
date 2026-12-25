//! `BlockEditor` view (design §7).
//!
//! `render` takes the cached projection and renders it with gpui-kit's own
//! `BlockNode` renderer, so the editor looks exactly like `TextView`. The
//! [`EditorRoot`] element installs a frame-local [`FrameSink`] while its
//! children prepaint: keyed text leaves report their layouts into it and take
//! their selection backgrounds from it (`text::editor_seam`, D3). The root
//! then paints the caret and the composition underline from that geometry.
//! Paint never updates the editor entity.

use std::{borrow::Cow, cell::Cell, collections::HashMap, ops::Range, rc::Rc};
use std::sync::{Arc, Mutex};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, ContentMask, CursorStyle, DefiniteLength, DispatchPhase, Edges,
    Element, ElementId, ElementInputHandler, Entity, FontWeight, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, InteractiveElement, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Refineable, Rems, RenderOnce, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Style, StyleRefinement,
    Styled, TextStyle, Window, anchored, canvas, deferred, div, fill, point, px, size,
};

use super::{
    code_preview::{self, BoundsMap},
    cull::{ContentTracked, Measured, estimate_unit_height},
    id::BlockId,
    kind::BlockKindData,
    state::*,
    style::BlockEditorStyle,
};
use crate::support::secondary_modifier;
use folio_ui::{Scrollbar as FolioScrollbar, StickyId, StickyViewport};
use gpui_kit::{
    base::{
        StyledExt as _,
        text::{
            MarkdownExtensions,
            editor_host::{BlockNode, BlockState, FlowPosition, Table, collect_leaf_geometry, RenderContext},
        },
    },
    component::{Icon, IconName, button::{Button, ButtonVariants}},
};

type AtomBounds = Arc<Mutex<HashMap<BlockId, Bounds<Pixels>>>>;
type FoldProgress = HashMap<BlockId, Option<f32>>;
const DRAG_SOURCE_OPACITY: f32 = 0.35;
const DRAG_CARD_MAX_HEIGHT: f32 = 360.;
const DRAG_CARD_MAX_BLOCKS: usize = 8;

fn register_table_scroll(
    sticky: &StickyViewport,
    table_id: BlockId,
    ix: usize,
    window: &mut Window,
    cx: &mut App,
) {
    let handle = window
        .use_keyed_state(("table-scroll", ix), cx, |_, _| ScrollHandle::default())
        .read(cx)
        .clone();
    sticky.register_handle(StickyId(table_id.as_u64()), handle);
}

/// Positions a floating element at exact window coordinates and clips it only
/// against the window viewport rather than clamping it back inside screen edges.
struct WindowPositioned {
    origin: gpui::Point<Pixels>,
    child: AnyElement,
}

impl Element for WindowPositioned {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            position: gpui::Position::Absolute,
            ..Style::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let window_bounds = Bounds {
            origin: gpui::Point::default(),
            size: window.viewport_size(),
        };
        window.with_content_mask(Some(ContentMask { bounds: window_bounds }), |window| {
            self.child.prepaint_as_root(
                self.origin,
                gpui::AvailableSpace::min_size(),
                window,
                cx,
            );
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let window_bounds = Bounds {
            origin: gpui::Point::default(),
            size: window.viewport_size(),
        };
        window.with_content_mask(Some(ContentMask { bounds: window_bounds }), |window| {
            self.child.paint(window, cx);
        });
    }
}
const DRAG_SETTLE_GLOW_MS: f32 = 265.;

/// Draws a block offset from its laid-out bounds during post-drop spring-in,
/// with an optional soft landing glow, without re-running layout on the document.
struct DragSettleShift {
    child: AnyElement,
    card_origin: gpui::Point<Pixels>,
    group_origin: Rc<Cell<Option<gpui::Point<Pixels>>>>,
    remaining: f32,
    landing_glow: Option<Hsla>,
}

/// Zero-relayout vertical offset wrapper for staggered ripple avoidance around a drop gap.
struct RippleOffsetShift {
    child: AnyElement,
    dy: Pixels,
}

impl Element for RippleOffsetShift {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_element_offset(point(px(0.), self.dy), |window| {
            self.child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

impl Element for DragSettleShift {
    type RequestLayoutState = ();
    type PrepaintState = gpui::Point<Pixels>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> gpui::Point<Pixels> {
        let origin = self.group_origin.get().unwrap_or_else(|| {
            self.group_origin.set(Some(bounds.origin));
            bounds.origin
        });
        let delta = (self.card_origin - origin) * self.remaining;
        window.with_element_offset(delta, |window| {
            self.child.prepaint(window, cx);
        });
        delta
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        delta: &mut gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(glow) = self.landing_glow {
            let glow_bounds = Bounds::from_corners(
                point(bounds.left() + delta.x - px(6.), bounds.top() + delta.y - px(4.)),
                point(bounds.right() + delta.x + px(6.), bounds.bottom() + delta.y + px(4.)),
            );
            window.paint_quad(fill(glow_bounds, glow).corner_radii(px(6.)));
        }
        self.child.paint(window, cx);
    }
}

fn find_list_item_preview_node(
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

struct LiveSurfaces<'a> {
    code_previews: &'a BoundsMap,
    folds: &'a FoldProgress,
}

fn noop_surface() -> BlockNode {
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

fn fold_body_container(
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

fn wrap_table_fold_body(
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
    let state = state.clone();
    div()
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            cx.stop_propagation();
            state.update(cx, |state, cx| state.toggle_content_fold(block, cx));
        })
        .child(
            Button::new(("content-fold", block.as_u64() as usize))
                .ghost().compact().w(size).h(size)
                .icon(fold_chevron_icon(
                    ElementId::from(("editor-content-fold-chevron", block.as_u64() as usize)),
                    open,
                    icon_size,
                    None,
                    true,
                    window,
                    cx,
                ))
                .tooltip(format!("{}{label}", if open { "折叠" } else { "展开" })),
        )
        .into_any_element()
}

fn capitalize_alert_name(name: &str) -> SharedString {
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
fn block_needs_live_surface(
    doc: &super::document::EditorDocument,
    id: BlockId,
    state: &BlockEditorState,
    force_preview: bool,
) -> bool {
    let Some(entry) = doc.get(id) else {
        return false;
    };
    if !force_preview && matches!(entry.content, super::document::BlockContent::Atom(_)) {
        return true;
    }
    match &entry.kind {
        BlockKindData::CodeBlock { .. }
        | BlockKindData::FrontMatter { .. }
        | BlockKindData::Fold { .. } => true,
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

/// the document model.
fn with_live_surfaces<'a>(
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

fn register_fold_surfaces(
    extensions: &mut MarkdownExtensions,
    state: &BlockEditorState,
    live: Option<(&AtomBounds, &AtomBounds, &FoldProgress)>,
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
                *extensions = std::mem::take(extensions)
                    .block_surface(format!("editor-fold-{}", id.as_u64()), move |_, _| {
                        super::style::callout_container(color)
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
fn register_code_surfaces(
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

fn register_table_surfaces(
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

fn fold_body_visible(state: &BlockEditorState, id: BlockId, folds: &FoldProgress) -> bool {
    state.is_fold_open(id) || folds.get(&id).is_some_and(Option::is_some)
}

/// Items per cull unit of a long top-level list.
const LIST_CHUNK: usize = 32;

const CONTAINER_EXTRA_GAP: Pixels = px(6.);
const ADJACENT_CONTAINERS_EXTRA_GAP: Pixels = px(11.);

fn is_container_node(node: &BlockNode) -> bool {
    match node {
        BlockNode::Surface { .. }
        | BlockNode::Table(_)
        | BlockNode::CodeBlock(_)
        | BlockNode::Blockquote { .. } => true,
        BlockNode::Custom { node, .. } => {
            matches!(node.name(), code_preview::NAME | super::html_table::NAME)
        }
        _ => false,
    }
}

fn is_invisible_node(node: &BlockNode) -> bool {
    matches!(node, BlockNode::Break { .. } | BlockNode::Definition { .. })
}

fn is_invisible_kind(kind: Option<&BlockKindData>) -> bool {
    matches!(
        kind,
        Some(BlockKindData::Break { .. } | BlockKindData::Definition { .. })
    )
}

fn is_flow_skipped_kind(kind: Option<&BlockKindData>) -> bool {
    matches!(
        kind,
        Some(
            BlockKindData::Break { .. }
                | BlockKindData::Definition { .. }
                | BlockKindData::Unknown
        )
    )
}

fn is_container_kind(kind: Option<&BlockKindData>) -> bool {
    matches!(
        kind,
        Some(
            BlockKindData::Alert { .. }
                | BlockKindData::Fold { .. }
                | BlockKindData::Table { .. }
                | BlockKindData::HtmlTable(_)
                | BlockKindData::CodeBlock { .. }
                | BlockKindData::FrontMatter { .. }
                | BlockKindData::Blockquote
                | BlockKindData::Columns
        )
    )
}

fn is_heading_kind(kind: Option<&BlockKindData>) -> bool {
    matches!(kind, Some(BlockKindData::Heading { .. }))
}

fn container_extra_gap(
    curr_is_container: bool,
    curr_is_heading: bool,
    next_is_container: bool,
    next_is_heading: bool,
) -> Pixels {
    // Consecutive panels need separation between their surfaces, while headings
    // keep the spacing supplied by their own renderer.
    if curr_is_container && next_is_container {
        ADJACENT_CONTAINERS_EXTRA_GAP
    } else if (curr_is_container && !next_is_heading) || (!curr_is_heading && next_is_container) {
        CONTAINER_EXTRA_GAP
    } else {
        px(0.)
    }
}

/// A block-based WYSIWYG Markdown editor (spike). Hold an
/// `Entity<BlockEditorState>` and pass it here in `render`. Instance styling
/// applies to the native input root; it installs no padding or height defaults.
#[derive(IntoElement)]
pub struct BlockEditor {
    state: Entity<BlockEditorState>,
    style: StyleRefinement,
    content_background_opacity: f32,
    caret_bottom_margin: Pixels,
}

impl BlockEditor {
    /// Use the editor's snapshot and node renderer without selection, caret or viewport culling.
    pub fn document(
        state: &Entity<BlockEditorState>,
        content_width: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let (_snapshot, extensions) = state.update(cx, |state, _| {
            (state.snapshot(), state.model.doc.extensions.clone())
        });
        let mut extensions = (*extensions).clone();
        code_preview::register_renderer(&mut extensions);
        extensions = extensions.block_renderer(super::html_table::NAME, move |node, window, cx| {
            super::html_table::render_document(node, content_width, window, cx)
        });
        let theme = gpui_kit::base::Theme::global(cx);
        let editor_state = state.read(cx);
        let context = editor_state.render_context(cx);
        register_fold_surfaces(
            &mut extensions,
            editor_state,
            None,
            &theme,
            context.style().paragraph_gap(),
            editor_state.model.doc.blocks.keys().copied(),
        );
        let body_font_size = window.text_style().font_size.to_pixels(window.rem_size());
        let context = context
            .with_markdown_extensions(Arc::new(extensions))
            .with_body_font_size(body_font_size);
        let mut export_cache = super::direct::NodeCache::default();
        let placeholder_mode = editor_state.image_policy() == super::ImagePolicy::Placeholder;
        export_cache.placeholders = placeholder_mode;
        let rem_size = window.rem_size();
        struct ExportColumnsMeta {
            columns: Vec<(Pixels, Vec<Option<(SharedString, Pixels)>>)>,
        }
        let nodes: Vec<(BlockId, BlockNode, Option<(SharedString, Pixels)>, Option<ExportColumnsMeta>)> = editor_state
            .model
            .doc
            .children(editor_state.model.doc.root)
            .iter()
            .copied()
            .filter(|&id| {
                !matches!(
                    editor_state.model.doc.kind(id),
                    Some(super::kind::BlockKindData::FrontMatter { .. })
                )
            })
            .filter_map(|id| {
                let node = export_cache.top_node(&editor_state.model.doc, id)?;
                let caption_meta = (!placeholder_mode)
                    .then(|| editor_state.standalone_image_node(id))
                    .flatten()
                    .and_then(|image| {
                        let title = image.title.filter(|t| !t.trim().is_empty())?;
                        let live_frame = editor_state.frame.borrow();
                        let atom_width = live_frame
                            .leaf(id)
                            .and_then(|leaf| leaf.atom_bounds(0))
                            .map(|atom| atom.size.width.min(content_width))
                            .filter(|&w| w > px(0.));
                        let image_width = image
                            .width
                            .map(|w| w.to_pixels(content_width.into(), rem_size).min(content_width))
                            .or(atom_width)
                            .unwrap_or(content_width);
                        Some((title, image_width))
                    });
                let columns_meta = matches!(
                    editor_state.model.doc.kind(id),
                    Some(super::kind::BlockKindData::Columns)
                )
                .then(|| {
                    let col_ids = editor_state.model.doc.children(id);
                    let gutter = px(super::state::COLUMN_GUTTER_PX);
                    let usable_w = (content_width - gutter * (col_ids.len().saturating_sub(1) as f32))
                        .max(px(0.));
                    let columns = col_ids
                        .iter()
                        .map(|&col_id| {
                            let width_units = match editor_state.model.doc.kind(col_id) {
                                Some(super::kind::BlockKindData::Column { width }) => *width,
                                _ => 500,
                            };
                            let col_w = usable_w
                                * (width_units as f32 / super::kind::COLUMN_WIDTH_TOTAL as f32);
                            let caps = editor_state
                                .model
                                .doc
                                .children(col_id)
                                .iter()
                                .map(|&child_id| {
                                    (!placeholder_mode)
                                        .then(|| editor_state.standalone_image_node(child_id))
                                        .flatten()
                                        .and_then(|image| {
                                            let title = image.title.filter(|t| !t.trim().is_empty())?;
                                            let img_w = image
                                                .width
                                                .map(|w| w.to_pixels(col_w.into(), rem_size).min(col_w))
                                                .unwrap_or(col_w);
                                            Some((title, img_w))
                                        })
                                })
                                .collect();
                            (col_w, caps)
                        })
                        .collect();
                    ExportColumnsMeta { columns }
                });
                Some((
                    id,
                    with_live_surfaces(&node, id, editor_state, state, None).into_owned(),
                    caption_meta,
                    columns_meta,
                ))
            })
            .collect();
        let node_refs: Vec<&BlockNode> = nodes.iter().map(|(_, node, _, _)| node).collect();
        let mut children = Vec::with_capacity(node_refs.len());
        for (ix, (block_id, node, caption_meta, columns_meta)) in nodes.iter().enumerate() {
            let extra_gap = if is_invisible_node(node) {
                px(0.)
            } else if let Some(next) = node_refs[ix + 1..].iter().find(|n| !is_invisible_node(n)) {
                container_extra_gap(
                    is_container_node(node),
                    matches!(node, BlockNode::Heading { .. }),
                    is_container_node(next),
                    matches!(next, BlockNode::Heading { .. }),
                )
            } else {
                px(0.)
            };
            // Source spans are local to editor blocks. Give each exported node
            // its own scope so deferred layouts cannot share span-keyed state.
            let id = ("document-block", ix);
            let flow = FlowPosition::at(&node_refs, ix, false).last(ix + 1 == node_refs.len());
            let rendered = if let (
                Some(cols_meta),
                BlockNode::Surface { children: col_nodes, .. },
            ) = (columns_meta.as_ref(), node)
            {
                let gutter = px(super::state::COLUMN_GUTTER_PX);
                let mut col_els = Vec::with_capacity(cols_meta.columns.len());
                for (col_ix, (col_node, (col_w, child_caps))) in
                    col_nodes.iter().zip(cols_meta.columns.iter()).enumerate()
                {
                    let BlockNode::Surface { children: inner_nodes, .. } = col_node else {
                        continue;
                    };
                    let inner_refs: Vec<&BlockNode> = inner_nodes.iter().collect();
                    let mut col_children = Vec::with_capacity(inner_nodes.len());
                    for (c_ix, (inner_node, cap_meta)) in
                        inner_nodes.iter().zip(child_caps.iter()).enumerate()
                    {
                        let c_flow = FlowPosition::at(&inner_refs, c_ix, false)
                            .last(c_ix + 1 == inner_refs.len());
                        let el = window.with_id(
                            ("document-col-block", block_id.as_u64() as usize ^ (col_ix << 16) ^ c_ix),
                            |window| inner_node.render(c_ix, c_flow, &context, window, cx),
                        );
                        let cap = cap_meta.as_ref().and_then(|(title, img_w)| {
                            render_standalone_image_caption(
                                Some(title.clone()),
                                None,
                                *img_w,
                                *col_w,
                                body_font_size,
                                theme.tokens.colors.muted_foreground,
                                theme.tokens.colors.primary,
                                None,
                            )
                        });
                        col_children.push(
                            div()
                                .w_full()
                                .min_w_0()
                                .child(el)
                                .children(cap)
                                .into_any_element(),
                        );
                    }
                    col_els.push(
                        div()
                            .w(*col_w)
                            .min_w_0()
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .children(col_children)
                            .into_any_element(),
                    );
                }
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(gutter)
                    .children(col_els)
                    .into_any_element()
            } else {
                window.with_id(id, |window| {
                    node.render(ix, flow, &context, window, cx)
                })
            };
            let caption = caption_meta.as_ref().and_then(|(title, image_width)| {
                render_standalone_image_caption(
                    Some(title.clone()),
                    None,
                    *image_width,
                    content_width,
                    body_font_size,
                    theme.tokens.colors.muted_foreground,
                    theme.tokens.colors.primary,
                    None,
                )
            });
            let block_el = div()
                .id(id)
                .relative()
                .child(rendered)
                .children(caption)
                .child(
                    canvas(|_, _, _| (), |_, _, _, _| {})
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                )
                .into_any_element();
            children.push(if extra_gap > px(0.) {
                div().w_full().pb(extra_gap).child(block_el).into_any_element()
            } else {
                block_el
            });
        }
        div().w_full().children(children).into_any_element()
    }

    pub fn new(state: &Entity<BlockEditorState>) -> Self {
        Self {
            state: state.clone(),
            style: StyleRefinement::default(),
            content_background_opacity: 1.,
            caret_bottom_margin: px(0.),
        }
    }

    /// Modulates the table and code block fills of this view. Document export uses its own style.
    pub fn with_content_background_opacity(mut self, opacity: f32) -> Self {
        self.content_background_opacity = opacity;
        self
    }

    /// Reserve space below the caret during automatic scrolling. The host
    /// supplies the scrollable space past the final line.
    pub fn with_caret_bottom_margin(mut self, margin: Pixels) -> Self {
        self.caret_bottom_margin = margin;
        self
    }
}

// Presentation is applied inside EditorRoot so padding is part of its
// native hitbox and input bounds, not an unfocusable outer wrapper.
impl Styled for BlockEditor {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

#[allow(clippy::too_many_arguments)]
fn render_standalone_image_caption(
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

/// The accessible role (and heading level) of a top-level block (Phase 5,
/// per-block accessibility). `None` for blocks that are not exposed on
/// their own (definitions, breaks).
pub(crate) fn block_role(node: &BlockNode) -> Option<(Role, Option<usize>)> {
    Some(match node {
        BlockNode::Paragraph(_) => (Role::Paragraph, None),
        BlockNode::Heading { level, .. } => (Role::Heading, Some(*level as usize)),
        BlockNode::Blockquote { .. } => (Role::Blockquote, None),
        BlockNode::Surface { .. } => (Role::Blockquote, None),
        BlockNode::List { .. } => (Role::List, None),
        BlockNode::CodeBlock(_) => (Role::Code, None),
        BlockNode::Table(_) => (Role::Table, None),
        BlockNode::HorizontalRule { .. } => (Role::Splitter, None),
        BlockNode::Custom { node, .. } if node.name() == super::html_table::NAME => {
            (Role::Table, None)
        }
        BlockNode::Custom { .. } => (Role::Group, None),
        BlockNode::ListItem { .. } => (Role::ListItem, None),
        BlockNode::Root { .. }
        | BlockNode::Break { .. }
        | BlockNode::Definition { .. }
        | BlockNode::Unknown => return None,
        _ => return None,
    })
}

impl RenderOnce for BlockEditor {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = gpui_kit::base::Theme::global(cx);
        let scrollbar_theme = self.state.read(cx).scrollbar_theme();
        let sticky = self.state.read(cx).scroll_handle().map(|scroll| {
            let sticky = window
                .use_keyed_state(
                    ("editor-sticky-viewport", self.state.entity_id()),
                    cx,
                    |_, _| StickyViewport::new(scroll.clone()),
                )
                .read(cx)
                .clone();
            sticky.clear_handles();
            sticky
        });
        let _sticky_guard = sticky.as_ref().map(|sticky| sticky.enter());
        // Links are followed by the editor itself (Cmd/Ctrl-click); the shared
        // renderer must never open a URL on its own.
        let mut render_cx = self.state.read(cx).render_context(cx);
        let opacity = self.content_background_opacity;
        if opacity != 1. {
            let style = render_cx.style();
            let code_fill = style.code_background();
            let fade_fill = |gpui::Fill::Color(color)| gpui::Fill::from(color.opacity(opacity));
            let mut block = style.code_block().clone();
            block.background = block.background.map(fade_fill);
            let mut table = style.table().clone();
            let table_fill = table.background.take()
                .unwrap_or_else(|| theme.tokens.colors.surface.into());
            let mut head = style.table_head().clone();
            let head_fill = head.background.take().unwrap_or_else(|| code_fill.into());
            // Inline code has its own pill fill and can also carry a highlight
            // background. Fade both after the editor resolves their defaults.
            let mut inline_box = style.inline_code_style().clone();
            inline_box.background = inline_box.background.map(fade_fill);
            let mut inline_mark = style.inline_code();
            inline_mark.background_color = inline_mark.background_color.map(|color| color.opacity(opacity));
            let style = style.clone()
                .with_code_background(code_fill.opacity(opacity))
                .with_inline_code(inline_mark)
                .with_inline_code_style(inline_box)
                .with_code_block(block)
                .with_table(table.bg(fade_fill(table_fill)))
                .with_table_head(head.bg(fade_fill(head_fill)));
            render_cx = render_cx.with_style(style);
        }
        let text_style = render_cx.style().clone();
        let mut style = self.state.read(cx).style.resolved(&theme.tokens);
        if style.selection_is_default() {
            style = style.with_selection(text_style.selection());
        }
        // Read the prior frame before request_layout can reset shared text
        // layouts. Manual scrolling must not become a reflow reveal request.
        let caret_was_visible = {
            let state = self.state.read(cx);
            state
                .scroll_handle
                .as_ref()
                .zip(state.model.caret())
                .is_some_and(|(handle, pos)| {
                    state
                        .frame
                        .borrow()
                        .caret_bounds(pos, style.caret_width())
                        .is_some_and(|caret| handle.bounds().contains(&caret.center()))
                })
        };
        let now = cx.background_executor().now();
        let reduce_motion = cx.reduce_motion();
        let (focus, _snapshot, backgrounds, extensions, keep, cull_needs_update, folds) =
            self.state.update(cx, |state, _| {
                let snapshot = state.snapshot();
                let mut scroll_target: Option<Pixels> = None;
                let folds: FoldProgress = state.fold_motion.iter().map(|(&id, motion)| {
                    let open = state.is_fold_open(id);
                    let progress = if reduce_motion {
                        None
                    } else {
                        motion.progress(open, now)
                    };
                    if let Some(anchor) = motion.scroll_anchor {
                        let p = progress.unwrap_or(if open { 1.0 } else { 0.0 });
                        let k = if anchor.start_progress > 0.001 {
                            ((anchor.start_progress - p) / anchor.start_progress).clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        scroll_target = Some(anchor.start_y + (anchor.target_y - anchor.start_y) * k);
                    }
                    (id, progress)
                }).collect();
                state.fold_motion.retain(|id, _| folds[id].is_some());
                state.fold_scroll_anchor_active.set(scroll_target.is_some());
                if let Some(target_y) = scroll_target
                    && let Some(scroll) = state.scroll_handle()
                {
                    let mut offset = scroll.offset();
                    let max_y = scroll.max_offset().y.max(px(0.));
                    offset.y = target_y.clamp(-max_y, px(0.));
                    scroll.set_offset(offset);
                }
                let mut backgrounds = LeafBackgrounds::new();
                if let Some((block, _)) = &state.heading_highlight
                    && let Some(len) = state.model.doc.leaf_len(*block)
                {
                    backgrounds.entry(block.as_u64()).or_default().push((0..len, style.selection()));
                }
                if !state.model.is_block_selection() {
                    for (block, range) in state.selection_ranges() {
                        // Atoms paint whole (O(1) lookup, not a scan of the leaves).
                        let range = match state.model.doc.get(block).map(|e| &e.content) {
                            Some(super::document::BlockContent::Atom(_)) => {
                                0..state.model.doc.leaf_len(block).unwrap_or(range.end)
                            }
                            _ => range,
                        };
                        backgrounds
                            .entry(block.as_u64())
                            .or_default()
                            .push((range, style.selection()));
                    }
                }
                let cull_needs_update = !state.cull.borrow().index.is_current(state.model.frame_revision());
                (
                    state.focus_handle.clone(),
                    snapshot,
                    backgrounds,
                    state.model.doc.extensions.clone(),
                    state.pinned_blocks(),
                    cull_needs_update,
                    folds,
                )
            });
        if folds.values().any(Option::is_some) {
            window.request_animation_frame();
        }

        // Match the native root's effective inherited/instance typography
        // before deriving body-relative node metrics and culling geometry.
        let mut typography = window.text_style();
        typography.refine(&self.style.text);
        let (cull, frame_revision) = {
            let state = self.state.read(cx);
            (state.cull.clone(), state.model.frame_revision())
        };
        let now = std::time::Instant::now();
        let reduce_motion = cx.reduce_motion();
        let block_drag_pointer = self.state.update(cx, |st, _| {
            let block_follow = st.step_block_drag_follower(now, reduce_motion);
            let table_follow = st.step_table_line_drag_follower(now, reduce_motion);
            if block_follow.is_some_and(|(_, moving)| moving)
                || table_follow.is_some_and(|(_, moving)| moving)
            {
                window.request_animation_frame();
            }
            block_follow.map(|(pt, _)| pt)
        });
        if self.state.read(cx).step_block_ripple(now, reduce_motion) {
            window.request_animation_frame();
        }
        let active_drag = self
            .state
            .read(cx)
            .block_drag
            .as_ref()
            .filter(|drag| drag.active)
            .cloned();
        let dragged_blocks: Vec<BlockId> = active_drag
            .as_ref()
            .map(|drag| drag.blocks.clone())
            .unwrap_or_default();
        let (drag_lift, drag_lift_animating) = if active_drag.is_some() {
            self.state.read(cx).block_drag_lift(reduce_motion)
        } else {
            (1., false)
        };
        if drag_lift_animating {
            window.request_animation_frame();
        }
        let drag_source_opacity = 1. - (1. - DRAG_SOURCE_OPACITY) * drag_lift.clamp(0., 1.);

        // Drive smooth column-width equalize animation when active.
        {
            let reduce = cx.reduce_motion();
            let anim_info = self.state.read(cx).column_width_anim_progress(reduce);
            if let Some((cols_id, _)) = anim_info {
                window.request_animation_frame();
                let path = self.state.read(cx).model.doc.path(cols_id);
                self.state.update(cx, |st, _| st.invalidate_fold_height(&path));
            } else if self.state.read(cx).column_width_anim.is_some() {
                let entity = self.state.clone();
                window.defer(cx, move |_, cx| {
                    entity.update(cx, |st, _| {
                        if let Some(anim) = st.column_width_anim.take() {
                            let path = st.model.doc.path(anim.columns_id);
                            st.invalidate_fold_height(&path);
                        }
                    });
                });
            }
        }

        // Post-drop spring-in + landing glow (or spring-back on cancel).
        let settle_state = {
            let reduce = cx.reduce_motion();
            let settle = self.state.read(cx).block_drop_settle.clone();
            match settle {
                Some(s) => {
                    let elapsed_secs = s.started_at.elapsed().as_secs_f32();
                    let elapsed_ms = elapsed_secs * 1000.;
                    let (spring_p, spring_active) = folio_ui::spring_settle_progress(elapsed_secs);
                    let glow_active = s.moved && elapsed_ms < DRAG_SETTLE_GLOW_MS;
                    if reduce || (!spring_active && !glow_active) {
                        let entity = self.state.clone();
                        window.defer(cx, move |_, cx| {
                            entity.update(cx, |st, _| st.block_drop_settle = None);
                        });
                        None
                    } else {
                        window.request_animation_frame();
                        let remaining = if spring_active { 1. - spring_p } else { 0. };
                        let restore_opacity = if !s.moved && remaining.abs() > 0.001 {
                            Some(1. - (1. - DRAG_SOURCE_OPACITY) * remaining.clamp(0., 1.))
                        } else {
                            None
                        };
                        let glow_alpha = if glow_active {
                            let t_glow = (elapsed_ms / DRAG_SETTLE_GLOW_MS).clamp(0., 1.);
                            0.11 * (1. - t_glow).powi(2)
                        } else {
                            0.
                        };
                        Some((s, remaining, restore_opacity, glow_alpha))
                    }
                }
                None => None,
            }
        };
        let settle_group_origin = Rc::new(Cell::new(None));

        // Phase 1: Update cull units (only on frame_revision change) and
        // determine the exact visible/pinned `wanted` units BEFORE registering
        // per-block surfaces, keeping per-frame work O(visible) instead of O(doc).
        const MAX_UNMEASURED_OVERSCAN_PER_SIDE: usize = 12;
        let (wanted, visible_blocks) = {
            let mut cull_state = cull.borrow_mut();
            cull_state.measured.clear();
            cull_state.laid_out.clear();
            cull_state.content_layout_id = None;
            let scroll_metrics = self
                .state
                .read(cx)
                .scroll_handle
                .as_ref()
                .map(|h| (h.offset().y, h.bounds().size.height));
            let visible_now = cull_state.visible.map(|(prev_top, prev_bottom)| {
                match (scroll_metrics, cull_state.last_scroll_y) {
                    (Some((cur_scroll_y, handle_h)), Some(prev_scroll_y)) => {
                        let delta = cur_scroll_y - prev_scroll_y;
                        if delta.abs() > px(0.25) {
                            cull_state.last_scroll_delta_y = delta;
                        }
                        let vh = if handle_h > px(0.) {
                            handle_h
                        } else {
                            prev_bottom - prev_top
                        };
                        let top = (prev_top - delta).max(px(0.));
                        (top, top + vh)
                    }
                    _ => (prev_top, prev_bottom),
                }
            });
            let cull_state = &mut *cull_state;
            if cull_needs_update {
                let st = self.state.read(cx);
                let doc = &st.model.doc;
                let rem_size = window.rem_size();
                let font_size_px = f32::from(typography.font_size.to_pixels(rem_size));
                let line_height_px = f32::from(typography.line_height_in_pixels(rem_size));
                let paragraph_gap_px = f32::from(text_style.paragraph_gap().to_pixels(rem_size));
                let content_width_px = st
                    .frame
                    .borrow()
                    .content
                    .map(|b| f32::from(b.size.width))
                    .filter(|&w| w > 120.0)
                    .unwrap_or_else(|| {
                        f32::from(window.viewport_size().width).clamp(360.0, 768.0)
                    });
                let fold_open = |id| st.is_fold_open(id);

                // Fast O(1) incremental path for single-unit root insert/remove
                // (Enter split, Backspace merge, etc.).
                let mut applied_incremental = false;
                if let Some(prev_rev) = cull_state.index.revision()
                    && let Some(deltas) = doc.frame_deltas_since(prev_rev)
                {
                    let deltas: Vec<_> = deltas.collect();
                    let flow_for_index = |index: &super::cull::HeightIndex, ix: usize| {
                        let mut seen_visible = false;
                        let mut prev_heading: Option<u8> = None;
                        let mut prev_rule = false;
                        for prev_ix in (0..ix).rev() {
                            let kind = doc.kind(index.unit(prev_ix).block_id);
                            if !is_flow_skipped_kind(kind) {
                                seen_visible = true;
                                match kind {
                                    Some(BlockKindData::Heading { level }) => {
                                        prev_heading = Some(*level);
                                    }
                                    Some(BlockKindData::HorizontalRule) => {
                                        prev_rule = true;
                                    }
                                    _ => {}
                                }
                                break;
                            }
                        }
                        FlowPosition::from_prev(!seen_visible, false, prev_heading, prev_rule)
                    };
                    let mut ok = !deltas.is_empty();
                    for delta in deltas {
                        match delta {
                            super::document::FrameDelta::InsertRoot { id, after } => {
                                let insert_at = match after {
                                    None => Some(0),
                                    Some(prev_key) => {
                                        cull_state.index.unit_index(prev_key).map(|ix| ix + 1)
                                    }
                                };
                                let Some(insert_at) = insert_at else {
                                    ok = false;
                                    break;
                                };
                                let flow = flow_for_index(&cull_state.index, insert_at);
                                let est = cull_state.heights.get(&id).copied().unwrap_or_else(|| {
                                    estimate_unit_height(
                                        doc,
                                        id,
                                        None,
                                        &fold_open,
                                        font_size_px,
                                        line_height_px,
                                        content_width_px,
                                        paragraph_gap_px,
                                    )
                                });
                                cull_state.index.insert_unit(
                                    insert_at,
                                    super::cull::UnitDesc {
                                        id,
                                        block_id: id,
                                        node_ix: id.as_u64() as usize,
                                        items: None,
                                        flow,
                                    },
                                    est,
                                );
                                // Refresh flow on the next visible unit after `insert_at`.
                                let total = cull_state.index.len();
                                for next_ix in (insert_at + 1)..total {
                                    let next_kind = doc.kind(cull_state.index.unit(next_ix).block_id);
                                    let next_flow = flow_for_index(&cull_state.index, next_ix);
                                    cull_state.index.set_flow(next_ix, next_flow);
                                    if !is_flow_skipped_kind(next_kind) {
                                        break;
                                    }
                                }
                            }
                            super::document::FrameDelta::RemoveRoot { id } => {
                                let Some(rem_ix) = cull_state.index.unit_index(id) else {
                                    ok = false;
                                    break;
                                };
                                cull_state.index.remove_unit(rem_ix);
                                let total = cull_state.index.len();
                                for next_ix in rem_ix..total {
                                    let next_kind = doc.kind(cull_state.index.unit(next_ix).block_id);
                                    let next_flow = flow_for_index(&cull_state.index, next_ix);
                                    cull_state.index.set_flow(next_ix, next_flow);
                                    if !is_flow_skipped_kind(next_kind) {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    if ok {
                        cull_state.index.mark_revision(frame_revision);
                        cull_state.node_count = cull_state.index.len();
                        applied_incremental = true;
                    }
                }

                if !applied_incremental {
                    // Build cull units and flow positions directly from `EditorDocument`
                    // block kinds without projecting off-screen blocks into `BlockNode`s.
                    let root_children = doc.children(doc.root);
                    let mut units = Vec::with_capacity(root_children.len());
                    let mut seen_visible = false;
                    let mut prev_heading: Option<u8> = None;
                    let mut prev_rule = false;
                    for &block_id in root_children {
                        let kind = doc.kind(block_id);
                        if matches!(
                            kind,
                            None
                                | Some(
                                    BlockKindData::TableRow
                                        | BlockKindData::TableCell
                                        | BlockKindData::HtmlTableRow(_)
                                        | BlockKindData::HtmlTableCell(_)
                                )
                        ) {
                            continue;
                        }
                        let flow = FlowPosition::from_prev(!seen_visible, false, prev_heading, prev_rule);
                        let unit = |id: BlockId, items| super::cull::UnitDesc {
                            id,
                            block_id,
                            node_ix: id.as_u64() as usize,
                            items,
                            flow,
                        };
                        match kind {
                            Some(BlockKindData::List { .. }) if doc.children(block_id).len() > LIST_CHUNK => {
                                let ids = Rc::<[BlockId]>::from(doc.children(block_id));
                                for start in (0..ids.len()).step_by(LIST_CHUNK) {
                                    let range = start..(start + LIST_CHUNK).min(ids.len());
                                    units.push(unit(ids[start], Some((range, ids.clone()))));
                                }
                            }
                            _ => units.push(unit(block_id, None)),
                        }
                        if !is_flow_skipped_kind(kind) {
                            seen_visible = true;
                            match kind {
                                Some(BlockKindData::Heading { level }) => {
                                    prev_heading = Some(*level);
                                    prev_rule = false;
                                }
                                Some(BlockKindData::HorizontalRule) => {
                                    prev_heading = None;
                                    prev_rule = true;
                                }
                                _ => {
                                    prev_heading = None;
                                    prev_rule = false;
                                }
                            }
                        }
                    }
                    let measured_heights = &cull_state.heights;
                    cull_state.index.rebuild_units(
                        frame_revision,
                        units.into_iter().map(|u| {
                            // Skip expensive heuristic estimation for units that already have a measured height.
                            let est = measured_heights.get(&u.id).copied().unwrap_or_else(|| {
                                let items_slice = u
                                    .items
                                    .as_ref()
                                    .map(|(range, ids)| &ids[range.clone()]);
                                estimate_unit_height(
                                    doc,
                                    u.block_id,
                                    items_slice,
                                    &fold_open,
                                    font_size_px,
                                    line_height_px,
                                    content_width_px,
                                    paragraph_gap_px,
                                )
                            });
                            (u, est)
                        }),
                    );
                    cull_state.node_count = cull_state.index.len();
                }
            }
            let index = &cull_state.index;
            let heights = &cull_state.heights;
            let n = index.len();
            // Units to lay out: always cover the core visible viewport, then
            // expand directionally into overscan while capping newly unmeasured
            // blocks per frame to avoid cold-layout frame spikes.
            let (first, last) = match visible_now {
                // Before prepaint provides the real viewport, measure ~1.5 screens
                // using heuristic heights so the first uncached frame stays fast.
                None => (
                    0,
                    (index.find(window.viewport_size().height * 1.5) + 1).min(n),
                ),
                Some((vis_top, vis_bottom)) => {
                    let vh = (vis_bottom - vis_top).max(px(300.));
                    let (top_margin, bottom_margin) = if cull_state.last_scroll_delta_y < px(-0.5) {
                        ((vh * 0.5).max(px(280.)), (vh * 1.0).max(px(440.)))
                    } else if cull_state.last_scroll_delta_y > px(0.5) {
                        ((vh * 1.0).max(px(440.)), (vh * 0.5).max(px(280.)))
                    } else {
                        let m = (vh * 0.75).max(px(360.));
                        (m, m)
                    };
                    let core_first = index.find((vis_top - px(120.)).max(px(0.))).min(n);
                    let core_last = (index.find(vis_bottom + px(120.)) + 1).min(n).max(core_first);
                    let ov_first = index.find((vis_top - top_margin).max(px(0.))).min(core_first);
                    let ov_last = (index.find(vis_bottom + bottom_margin) + 1).min(n).max(core_last);

                    let mut first = core_first;
                    let mut unmeasured_up = 0usize;
                    while first > ov_first {
                        let prev = first - 1;
                        if !heights.contains_key(&index.unit(prev).id) {
                            if unmeasured_up >= MAX_UNMEASURED_OVERSCAN_PER_SIDE {
                                break;
                            }
                            unmeasured_up += 1;
                        }
                        first = prev;
                    }

                    let mut last = core_last;
                    let mut unmeasured_down = 0usize;
                    while last < ov_last {
                        if !heights.contains_key(&index.unit(last).id) {
                            if unmeasured_down >= MAX_UNMEASURED_OVERSCAN_PER_SIDE {
                                break;
                            }
                            unmeasured_down += 1;
                        }
                        last += 1;
                    }
                    (first, last)
                }
            };
            cull_state.first_viewport_unit = first;
            cull_state.last_viewport_unit = last;
            let mut wanted: Vec<usize> = keep
                .iter()
                .filter_map(|id| index.unit_index(*id))
                .filter(|ix| *ix < first || *ix >= last)
                .collect();
            wanted.extend(first..last);
            let state = self.state.read(cx);
            // Keep moving units and their final layout measurable even after scrolling
            // away. The last measured unit otherwise keeps the larger cached height.
            for &fold in folds.keys() {
                if let Some(ix) = state.model.doc.path(fold).iter().find_map(|id| index.unit_index(*id)) {
                    cull_state.heights.remove(&index.unit(ix).id);
                    wanted.push(ix);
                }
            }
            if let Some(target) = state.navigation_jump.get()
                && let Some(ix) = state.model.doc.path(target).iter().find_map(|id| index.unit_index(*id))
            {
                // Measure near the destination in the jump frame so the
                // caret's position includes the actual nearby block heights.
                let height = state.scroll_handle.as_ref().map_or(window.viewport_size().height, |handle| {
                    handle.bounds().size.height
                });
                let margin = (height * 2.).max(px(600.));
                let start = index.find((index.prefix(ix) - margin).max(px(0.)));
                let end = (index.find(index.prefix(ix + 1) + margin) + 1).min(n);
                wanted.extend(start..end);
            }
            wanted.sort_unstable();
            wanted.dedup();
            let doc = &state.model.doc;
            let mut visible_blocks = Vec::with_capacity(wanted.len() * 2);
            for &unit_ix in &wanted {
                let unit = index.unit(unit_ix);
                match &unit.items {
                    Some((range, ids)) => visible_blocks.extend_from_slice(&ids[range.clone()]),
                    None => visible_blocks.push(unit.id),
                }
            }
            // The list wrapper has no keyed surface. Its rendered items and the
            // other wanted units supply the exact roots for surface registration.
            let mut ix = 0;
            while let Some(&id) = visible_blocks.get(ix) {
                let children = doc.children(id);
                if matches!(doc.kind(id), Some(super::kind::BlockKindData::Fold { .. }))
                    && !fold_body_visible(state, id, &folds)
                {
                    visible_blocks.extend(children.first().copied());
                } else {
                    visible_blocks.extend_from_slice(children);
                }
                ix += 1;
            }
            (wanted, visible_blocks)
        };

        // Phase 2: Register interactive surfaces ONLY for visible/pinned blocks,
        // and skip cloning `MarkdownExtensions` completely when the current
        // viewport contains only plain prose/headings/lists.
        let atom_bounds: AtomBounds = Arc::default();
        let fold_bounds: AtomBounds = Arc::default();
        let fold_body_bounds: AtomBounds = Arc::default();
        let table_viewports: AtomBounds = Arc::default();
        let columns_bounds: AtomBounds = Arc::default();
        let column_bounds: AtomBounds = Arc::default();
        let html_tables: super::html_table::Layouts = Arc::default();
        let code_preview_bounds: BoundsMap = Arc::default();
        let (has_html_table, has_code, has_table, has_atom, has_fold) = {
            let state = self.state.read(cx);
            let doc = &state.model.doc;
            let mut html = false;
            let mut code = false;
            let mut table = false;
            let mut atom = false;
            let mut fold = false;
            for &id in &visible_blocks {
                let Some(entry) = doc.get(id) else {
                    continue;
                };
                if matches!(entry.content, super::document::BlockContent::Atom(_)) {
                    atom = true;
                }
                match &entry.kind {
                    BlockKindData::HtmlTable(_) => html = true,
                    BlockKindData::CodeBlock { .. } | BlockKindData::FrontMatter { .. } => code = true,
                    BlockKindData::Table { .. } if state.content_folding && doc.children(id).len() > 1 => {
                        table = true;
                    }
                    BlockKindData::Fold { .. } => fold = true,
                    _ => {}
                }
            }
            (html, code, table, atom, fold)
        };
        let effective_extensions = if has_html_table || has_code || has_table || has_atom || has_fold {
            let mut extensions = (*extensions).clone();
            if has_html_table {
                let measured_html = html_tables.clone();
                let state = self.state.read(cx);
                let reveal = state
                    .reveal
                    .get()
                    .then(|| state.model.caret().map(|position| position.block))
                    .flatten();
                extensions = extensions.block_renderer(super::html_table::NAME, move |node, window, cx| {
                    super::html_table::render_live(node, Some(&measured_html), reveal, window, cx)
                });
            }
            if has_code || has_table || has_fold {
                extensions = extensions.block_surface("editor-fold-natural-body", |_, _| {
                    div().w_full().flex_shrink_0()
                });
            }
            if has_code {
                code_preview::register_renderer(&mut extensions);
                register_code_surfaces(
                    &mut extensions,
                    &self.state,
                    &render_cx,
                    Some(code_preview_bounds.clone()),
                    Some((&fold_body_bounds, &folds)),
                    &visible_blocks,
                    cx,
                );
            }
            if has_table {
                register_table_surfaces(
                    &mut extensions,
                    &self.state,
                    Some((&fold_body_bounds, &folds)),
                    &visible_blocks,
                    cx,
                );
            }
            if has_atom {
                let doc = &self.state.read(cx).model.doc;
                for &id in &visible_blocks {
                    if matches!(doc.get(id).map(|e| &e.content), Some(super::document::BlockContent::Atom(_))) {
                        let bounds = atom_bounds.clone();
                        extensions = extensions.block_surface(format!("editor-atom-{}", id.as_u64()), move |_, _| {
                            let bounds = bounds.clone();
                            div().relative().min_h(px(20.)).child(
                                canvas(move |area, _, _| { bounds.lock().expect("atom bounds").insert(id, area); }, |_, _, _, _| {})
                                    .absolute().top_0().left_0().size_full(),
                            )
                        });
                    }
                }
            }
            if has_fold {
                register_fold_surfaces(
                    &mut extensions,
                    self.state.read(cx),
                    Some((&fold_bounds, &fold_body_bounds, &folds)),
                    &theme,
                    text_style.paragraph_gap(),
                    visible_blocks.iter().copied(),
                );
            }
            Arc::new(extensions)
        } else {
            extensions
        };
        let live = LiveSurfaces { code_previews: &code_preview_bounds, folds: &folds };
        // The outer surface paints the shared header and code background.
        let code_body_style = text_style.code_block().clone()
            .bg(gpui::transparent_black())
            .border_0();
        let node_cx = render_cx.clone()
            .with_style(text_style.clone().with_code_block(code_body_style))
            .with_markdown_extensions(effective_extensions)
            .with_body_font_size(typography.font_size.to_pixels(window.rem_size()));

        // Phase 3: Render only the `wanted` units with spacers between gaps.
        let mut children: Vec<AnyElement> = Vec::new();
        {
            let mut cull_state = cull.borrow_mut();
            let cull_state = &mut *cull_state;
            let index = &cull_state.index;
            let n = index.len();
            let mut cursor = px(0.);
            let mut rendered = 0;
            let projection_keys: Vec<_> = wanted
                .iter()
                .map(|&unit_ix| {
                    let unit = index.unit(unit_ix);
                    (unit.block_id, unit.items.as_ref().map(|(range, _)| range.clone()))
                })
                .collect();
            let projected_wanted: Vec<Option<Rc<super::projection::ProjectedBlock>>> =
                self.state.update(cx, |state, _| {
                    let blocks: Vec<_> = projection_keys
                        .into_iter()
                        .map(|(id, range)| match range {
                            Some(range) => state.project_list_chunk(id, range),
                            None => state.project_block(id),
                        })
                        .collect();
                    state.trim_projection_cache();
                    blocks
                });
            for (unit_ix, projected) in wanted.into_iter().zip(projected_wanted) {
                let unit = index.unit(unit_ix);
                let Some(projected) = projected else {
                    continue;
                };
                let Some(node) = projected.nodes.first() else {
                    continue;
                };
                let node_ix = unit.node_ix;
                let top = index.prefix(unit_ix);
                if top > cursor {
                    children.push(div().h(top - cursor).into_any_element());
                }
                cursor = top + index.height(unit_ix);
                rendered += 1;
                let flow = unit.flow;
                let is_last_node = unit_ix + 1 == n;
                let block_id = unit.block_id;
                let is_footnote_section = self
                    .state
                    .read(cx)
                    .model
                    .doc
                    .kind(block_id)
                    == Some(&BlockKindData::FootnoteSection);
                let is_columns = self
                    .state
                    .read(cx)
                    .model
                    .doc
                    .kind(block_id)
                    == Some(&BlockKindData::Columns);
                let footnote_colors = theme.tokens.colors.clone();
                let live_node = if unit.items.is_none() {
                    with_live_surfaces(
                        node,
                        unit.id,
                        self.state.read(cx),
                        &self.state,
                        Some(&live),
                    )
                } else {
                    Cow::Borrowed(node)
                };
                let element = match (&unit.items, live_node.as_ref()) {
                    (None, BlockNode::Surface { children: col_nodes, .. }) if is_columns => {
                        let (col_ids, widths, content_w, readonly, resizing_pair, body_font) = {
                            let st = self.state.read(cx);
                            let ids = st.model.doc.children(block_id).to_vec();
                            let ws: Vec<u16> = ids
                                .iter()
                                .map(|&cid| st.effective_column_width(cid))
                                .collect();
                            let cw = st
                                .frame
                                .borrow()
                                .content
                                .map(|b| b.size.width)
                                .filter(|&w| w > px(0.))
                                .unwrap_or_else(|| window.viewport_size().width.min(px(720.)));
                            let pair = st
                                .column_resize
                                .as_ref()
                                .filter(|r| r.columns_id == block_id)
                                .map(|r| (r.left_col, r.right_col));
                            (
                                ids,
                                ws,
                                cw,
                                st.is_readonly(),
                                pair,
                                typography.font_size.to_pixels(window.rem_size()),
                            )
                        };
                        let gutter = px(super::state::COLUMN_GUTTER_PX);
                        let usable_w =
                            (content_w - gutter * (col_ids.len().saturating_sub(1) as f32))
                                .max(px(0.));
                        let col_px: Vec<Pixels> = widths
                            .iter()
                            .map(|&w| usable_w * (w as f32 / super::kind::COLUMN_WIDTH_TOTAL as f32))
                            .collect();
                        let stacked = f32::from(content_w) < super::state::NARROW_STACK_WIDTH_PX
                            || col_px
                                .iter()
                                .any(|&w| f32::from(w) < super::state::MIN_COLUMN_PX);
                        let mut row_items: Vec<AnyElement> = Vec::with_capacity(col_ids.len() * 2);
                        for (col_ix, (col_node, &col_id)) in
                            col_nodes.iter().zip(col_ids.iter()).enumerate()
                        {
                            let BlockNode::Surface { children: inner_nodes, .. } = col_node else {
                                continue;
                            };
                            let child_ids = self.state.read(cx).model.doc.children(col_id).to_vec();
                            let col_w = if stacked { content_w } else { col_px[col_ix] };
                            let inner_refs: Vec<&BlockNode> = inner_nodes.iter().collect();
                            let mut col_children = Vec::with_capacity(inner_nodes.len());
                            for (c_ix, (inner_node, &child_id)) in
                                inner_nodes.iter().zip(child_ids.iter()).enumerate()
                            {
                                let c_flow = FlowPosition::at(&inner_refs, c_ix, false)
                                    .last(c_ix + 1 == inner_refs.len());
                                let rendered_child = window.with_id(
                                    ("editor-col-child", child_id.as_u64() as usize),
                                    |window| match inner_node {
                                        BlockNode::CodeBlock(_) => {
                                            let code = inner_node.render(c_ix, c_flow, &node_cx, window, cx);
                                            super::code_ui::source_container(
                                                &render_cx, &self.state, child_id, None, window, cx,
                                            )
                                                .child(code)
                                                .into_any_element()
                                        }
                                        BlockNode::Table(_) => {
                                            let foldable = {
                                                let st = self.state.read(cx);
                                                st.content_folding && st.model.doc.children(child_id).len() > 1
                                            };
                                            let c_is_last = c_ix + 1 == inner_refs.len();
                                            // Keep paragraph_gap outside the fold clip so collapsing
                                            // never eats the trailing gap or lets row 1 peek into it.
                                            let table_flow = if foldable { c_flow.last(true) } else { c_flow };
                                            let table = inner_node.render(c_ix, table_flow, &node_cx, window, cx);
                                            let table = wrap_table_fold_body(
                                                table,
                                                child_id,
                                                self.state.read(cx),
                                                &folds,
                                                &fold_body_bounds,
                                            );
                                            if let Some(sticky) = sticky.as_ref() {
                                                register_table_scroll(sticky, child_id, c_ix, window, cx);
                                            }
                                            let viewports = table_viewports.clone();
                                            let controls = super::table_ui::controls(
                                                &self.state,
                                                child_id,
                                                window,
                                                cx,
                                            );
                                            let (controls_above, controls_overlay) = if foldable {
                                                (controls, None)
                                            } else {
                                                (None, controls)
                                            };
                                            div()
                                                .relative()
                                                .w_full()
                                                .when(foldable && !c_is_last, |d| d.mb(text_style.paragraph_gap()))
                                                .children(controls_above)
                                                .child(table)
                                                .child(
                                                    canvas(
                                                        move |bounds, _, _| {
                                                            viewports
                                                                .lock()
                                                                .expect("table viewports")
                                                                .insert(child_id, bounds);
                                                        },
                                                        |_, _, _, _| {},
                                                    )
                                                    .absolute()
                                                    .inset_0(),
                                                )
                                                .children(controls_overlay)
                                                .into_any_element()
                                        }
                                        _ => {
                                            let rendered =
                                                inner_node.render(c_ix, c_flow, &node_cx, window, cx);
                                            let caption = {
                                                let st = self.state.read(cx);
                                                if st.image_policy() != super::ImagePolicy::Placeholder
                                                    && let Some(image) = st.standalone_image_node(child_id)
                                                {
                                                    let title = image
                                                        .title
                                                        .filter(|t| !t.trim().is_empty());
                                                    let edit_input =
                                                        st.active_image_caption_edit(child_id);
                                                    if title.is_some() || edit_input.is_some() {
                                                        let frame = st.frame.borrow();
                                                        let atom_width = frame
                                                            .leaf(child_id)
                                                            .and_then(|leaf| leaf.atom_bounds(0))
                                                            .map(|atom| atom.size.width.min(col_w))
                                                            .filter(|&w| w > px(0.));
                                                        let override_width = st
                                                            .active_image_override()
                                                            .filter(|ov| {
                                                                ov.block == child_id && ov.offset == 0
                                                            })
                                                            .map(|ov| ov.width.min(col_w));
                                                        let image_width = override_width
                                                            .or(atom_width)
                                                            .or_else(|| {
                                                                image.width.map(|w| {
                                                                    w.to_pixels(
                                                                        col_w.into(),
                                                                        window.rem_size(),
                                                                    )
                                                                    .min(col_w)
                                                                })
                                                            })
                                                            .unwrap_or(col_w);
                                                        let interactive = (!st.is_readonly())
                                                            .then(|| (self.state.clone(), child_id));
                                                        render_standalone_image_caption(
                                                            title,
                                                            edit_input,
                                                            image_width,
                                                            col_w,
                                                            body_font,
                                                            theme.tokens.colors.muted_foreground,
                                                            theme.tokens.colors.primary,
                                                            interactive,
                                                        )
                                                    } else {
                                                        None
                                                    }
                                                } else {
                                                    None
                                                }
                                            };
                                            if let Some(caption) = caption {
                                                div()
                                                    .w_full()
                                                    .child(rendered)
                                                    .child(caption)
                                                    .into_any_element()
                                            } else {
                                                rendered
                                            }
                                        }
                                    },
                                );
                                let child_dragged = dragged_blocks.contains(&child_id);
                                let child_settle = settle_state
                                    .as_ref()
                                    .filter(|(s, _, _, _)| s.blocks.contains(&child_id));
                                let child_restore_opacity =
                                    child_settle.and_then(|(_, _, op, _)| *op);
                                let c_extra_gap = if is_invisible_node(inner_node) {
                                    px(0.)
                                } else if let Some(next_node) = inner_nodes[c_ix + 1..]
                                    .iter()
                                    .find(|n| !is_invisible_node(n))
                                {
                                    container_extra_gap(
                                        is_container_node(inner_node),
                                        matches!(inner_node, BlockNode::Heading { .. }),
                                        is_container_node(next_node),
                                        matches!(next_node, BlockNode::Heading { .. }),
                                    )
                                } else {
                                    px(0.)
                                };
                                let child_el = div()
                                    .w_full()
                                    .min_w_0()
                                    .when(child_dragged, |d| d.opacity(drag_source_opacity))
                                    .when_some(child_restore_opacity, |d, op| d.opacity(op))
                                    .child(rendered_child)
                                    .into_any_element();
                                let child_el = if let Some((settle, remaining, _, glow_alpha)) = child_settle
                                    && (remaining.abs() > 0.002 || *glow_alpha > 0.002)
                                {
                                    DragSettleShift {
                                        child: child_el,
                                        card_origin: settle.card_origin,
                                        group_origin: settle_group_origin.clone(),
                                        remaining: *remaining,
                                        landing_glow: (*glow_alpha > 0.002)
                                            .then(|| theme.tokens.colors.primary.opacity(*glow_alpha)),
                                    }
                                    .into_any_element()
                                } else {
                                    let ripple_dy = if child_dragged {
                                        0.0
                                    } else {
                                        self.state.read(cx).block_ripple.borrow().offset(&child_id)
                                    };
                                    if ripple_dy.abs() > 0.05 {
                                        RippleOffsetShift {
                                            child: child_el,
                                            dy: px(ripple_dy),
                                        }
                                        .into_any_element()
                                    } else {
                                        child_el
                                    }
                                };
                                col_children.push(if c_extra_gap > px(0.) {
                                    div().w_full().min_w_0().pb(c_extra_gap).child(child_el).into_any_element()
                                } else {
                                    child_el
                                });
                            }
                            let col_bounds_map = column_bounds.clone();
                            let col_el = div()
                                .id(("editor-col", col_id.as_u64() as usize))
                                .relative()
                                .min_w_0()
                                .when(stacked, |d| d.w_full())
                                .when(!stacked, |d| d.w(col_w).flex_shrink_0())
                                .flex()
                                .flex_col()
                                .children(col_children)
                                .child(
                                    canvas(
                                        move |area, _, _| {
                                            col_bounds_map
                                                .lock()
                                                .expect("column bounds")
                                                .insert(col_id, area);
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                                .into_any_element();
                            row_items.push(col_el);
                            if !stacked && col_ix + 1 < col_ids.len() {
                                let left_col = col_id;
                                let right_col = col_ids[col_ix + 1];
                                let active_divider = resizing_pair == Some((left_col, right_col));
                                let resize_state = self.state.clone();
                                let divider_color = if active_divider {
                                    theme.tokens.colors.primary
                                } else {
                                    theme.tokens.colors.border.opacity(0.0)
                                };
                                let hover_color = theme.tokens.colors.primary.opacity(0.55);
                                let divider = div()
                                    .id(("editor-col-divider", left_col.as_u64() as usize))
                                    .w(gutter)
                                    .self_stretch()
                                    .flex_shrink_0()
                                    .flex()
                                    .justify_center()
                                    .py(px(2.))
                                    .when(!readonly, |d| {
                                        d.cursor(CursorStyle::ResizeLeftRight)
                                            .group("col-divider")
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                move |event, _, cx| {
                                                    cx.stop_propagation();
                                                    resize_state.update(cx, |state, cx| {
                                                        if event.click_count >= 2 {
                                                            state.equalize_columns(block_id, cx);
                                                        } else {
                                                            state.start_column_resize(
                                                                block_id,
                                                                left_col,
                                                                right_col,
                                                                event.position.x,
                                                                usable_w,
                                                                cx,
                                                            );
                                                        }
                                                    });
                                                },
                                            )
                                    })
                                    .child(
                                        div()
                                            .w(px(2.5))
                                            .h_full()
                                            .min_h(px(24.))
                                            .rounded(px(2.))
                                            .bg(divider_color)
                                            .when(!readonly && !active_divider, |bar| {
                                                bar.group_hover("col-divider", |s| {
                                                    s.bg(hover_color)
                                                })
                                            }),
                                    )
                                    .into_any_element();
                                row_items.push(divider);
                            }
                        }
                        let cols_bounds_map = columns_bounds.clone();
                        div()
                            .id(("editor-columns", block_id.as_u64() as usize))
                            .relative()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .when(stacked, |d| d.flex_col().gap(px(12.)))
                            .when(!stacked, |d| d.flex_row().items_stretch())
                            .children(row_items)
                            .child(
                                canvas(
                                    move |area, _, _| {
                                        cols_bounds_map
                                            .lock()
                                            .expect("columns bounds")
                                            .insert(block_id, area);
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .into_any_element()
                    }
                    (
                        items_slice,
                        BlockNode::List {
                            children: items,
                            ..
                        },
                    ) if is_footnote_section => {
                        let body_font = typography.font_size.to_pixels(window.rem_size());
                        let footnote_font = body_font * 0.9;
                        let footnote_node_cx = node_cx.clone().with_body_font_size(footnote_font);
                        let indent = footnote_font * 1.4;
                        let (range_start, last_chunk, item_ids, needs_live) = match items_slice {
                            Some((range, ids)) => (
                                range.start,
                                range.end == ids.len(),
                                ids[range.clone()].to_vec(),
                                true,
                            ),
                            None => (
                                0,
                                true,
                                self.state.read(cx).model.doc.children(block_id).to_vec(),
                                false,
                            ),
                        };
                        let rows: Vec<AnyElement> = items
                            .iter()
                            .zip(item_ids.iter())
                            .enumerate()
                            .map(|(item_ix, (node, id))| {
                                let item = if needs_live {
                                    with_live_surfaces(
                                        node,
                                        *id,
                                        self.state.read(cx),
                                        &self.state,
                                        Some(&live),
                                    )
                                    .into_owned()
                                } else {
                                    node.clone()
                                };
                                let BlockNode::ListItem { children, .. } = item else {
                                    return div().into_any_element();
                                };
                                let (number, unused) = match self
                                    .state
                                    .read(cx)
                                    .model
                                    .doc
                                    .kind(*id)
                                {
                                    Some(BlockKindData::Footnote { identifier }) => {
                                        let number = self
                                            .state
                                            .read(cx)
                                            .model
                                            .footnote_number(identifier);
                                        (number, number.is_none())
                                    }
                                    _ => (None, true),
                                };
                                let body = BlockNode::Root {
                                    children,
                                    align: None,
                                    indent: false,
                                    span: None,
                                }
                                .render(
                                    node_ix,
                                    if range_start == 0 && item_ix == 0 {
                                        flow
                                    } else {
                                        flow.first(false)
                                    }
                                    .last(!(last_chunk && item_ix + 1 == items.len()) || is_last_node),
                                    &footnote_node_cx,
                                    window,
                                    cx,
                                );
                                let prefix = number.map_or_else(
                                    || div().w(indent).into_any_element(),
                                    |number| {
                                        div()
                                            .flex_none()
                                            .min_w(indent)
                                            .pr(indent * 0.3)
                                            .text_right()
                                            .text_color(footnote_colors.primary)
                                            .child(format!("{number}."))
                                            .into_any_element()
                                    },
                                );
                                div()
                                    .w_full()
                                    .flex()
                                    .items_start()
                                    .when(item_ix > 0, |row| row.pt(footnote_font * 0.45))
                                    .when(unused, |row| {
                                        row.text_color(footnote_colors.muted_foreground)
                                    })
                                    .child(prefix)
                                    .child(div().flex_1().min_w_0().child(body))
                                    .into_any_element()
                            })
                            .collect();
                        div()
                            .w_full()
                            .text_size(footnote_font)
                            .children(rows)
                            .into_any_element()
                    }
                    (
                        Some((range, ids)),
                        BlockNode::List {
                            children: items,
                            ordered,
                            start,
                            ..
                        },
                    ) => {
                        let last_chunk = range.end == ids.len();
                        let chunk_ids = &ids[range.clone()];
                        let has_item_motion = {
                            let ripple = self.state.read(cx).block_ripple.borrow();
                            chunk_ids.iter().any(|id| {
                                dragged_blocks.contains(id)
                                    || settle_state
                                        .as_ref()
                                        .is_some_and(|(s, _, _, _)| s.blocks.contains(id))
                                    || ripple.offset(id).abs() > 0.05
                            })
                        };
                        if !has_item_motion {
                            let flow = if range.start == 0 {
                                flow
                            } else {
                                flow.first(false)
                            };
                            let needs_live = {
                                let st = self.state.read(cx);
                                chunk_ids
                                    .iter()
                                    .any(|&id| block_needs_live_surface(&st.model.doc, id, st, false))
                            };
                            if !needs_live {
                                // Fast zero-clone path: `list_chunk` already baked `start`,
                                // so render the cached `BlockNode::List` directly by ref.
                                live_node.render(
                                    node_ix,
                                    flow.last(!last_chunk || is_last_node),
                                    &node_cx,
                                    window,
                                    cx,
                                )
                            } else {
                                let chunk = BlockNode::List {
                                    children: items
                                        .iter()
                                        .zip(chunk_ids)
                                        .map(|(node, id)| {
                                            with_live_surfaces(
                                                node,
                                                *id,
                                                self.state.read(cx),
                                                &self.state,
                                                Some(&live),
                                            )
                                            .into_owned()
                                        })
                                        .collect(),
                                    ordered: *ordered,
                                    start: *start,
                                    span: None,
                                };
                                chunk.render(
                                    node_ix,
                                    // Inner chunks drop the list's bottom gap.
                                    flow.last(!last_chunk || is_last_node),
                                    &node_cx,
                                    window,
                                    cx,
                                )
                            }
                        } else {
                            let body_font = typography.font_size.to_pixels(window.rem_size());
                            let mut rows = Vec::with_capacity(items.len());
                            for (item_ix, (item_node, &item_id)) in
                                items.iter().zip(chunk_ids).enumerate()
                            {
                                let live_item = with_live_surfaces(
                                    item_node,
                                    item_id,
                                    self.state.read(cx),
                                    &self.state,
                                    Some(&live),
                                )
                                .into_owned();
                                let single = BlockNode::List {
                                    children: vec![live_item],
                                    ordered: *ordered,
                                    start: if *ordered {
                                        Some(start.unwrap_or(1) + (range.start + item_ix) as u32)
                                    } else {
                                        *start
                                    },
                                    span: None,
                                };
                                let item_flow = if range.start + item_ix == 0 {
                                    flow
                                } else {
                                    flow.first(false)
                                };
                                let is_last_item = last_chunk && item_ix + 1 == items.len();
                                let rendered_item = single.render(
                                    node_ix,
                                    item_flow.last(!is_last_item || is_last_node),
                                    &node_cx,
                                    window,
                                    cx,
                                );
                                let item_dragged = dragged_blocks.contains(&item_id);
                                let item_settle = settle_state
                                    .as_ref()
                                    .filter(|(s, _, _, _)| s.blocks.contains(&item_id));
                                let item_restore_opacity =
                                    item_settle.and_then(|(_, _, op, _)| *op);
                                let item_el = div()
                                    .w_full()
                                    .min_w_0()
                                    .when(item_dragged, |d| d.opacity(drag_source_opacity))
                                    .when_some(item_restore_opacity, |d, op| d.opacity(op))
                                    .child(rendered_item)
                                    .into_any_element();
                                let item_el = if let Some((settle, remaining, _, glow_alpha)) =
                                    item_settle
                                    && (remaining.abs() > 0.002 || *glow_alpha > 0.002)
                                {
                                    DragSettleShift {
                                        child: item_el,
                                        card_origin: settle.card_origin,
                                        group_origin: settle_group_origin.clone(),
                                        remaining: *remaining,
                                        landing_glow: (*glow_alpha > 0.002)
                                            .then(|| theme.tokens.colors.primary.opacity(*glow_alpha)),
                                    }
                                    .into_any_element()
                                } else {
                                    let ripple_dy = if item_dragged {
                                        0.0
                                    } else {
                                        self.state.read(cx).block_ripple.borrow().offset(&item_id)
                                    };
                                    if ripple_dy.abs() > 0.05 {
                                        RippleOffsetShift {
                                            child: item_el,
                                            dy: px(ripple_dy),
                                        }
                                        .into_any_element()
                                    } else {
                                        item_el
                                    }
                                };
                                rows.push(if item_ix > 0 {
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .pt(body_font * 0.25)
                                        .child(item_el)
                                        .into_any_element()
                                } else {
                                    item_el
                                });
                            }
                            div().w_full().min_w_0().children(rows).into_any_element()
                        }
                    }
                    (_, BlockNode::CodeBlock(_)) => {
                        let code = node.render(node_ix, flow.last(is_last_node), &node_cx, window, cx);
                        super::code_ui::source_container(&render_cx, &self.state, unit.id, None, window, cx)
                            .child(code)
                            .into_any_element()
                    }
                    (_, BlockNode::Table(_)) => {
                        let table_id = unit.id;
                        let foldable = {
                            let st = self.state.read(cx);
                            st.content_folding && st.model.doc.children(table_id).len() > 1
                        };
                        // Keep paragraph_gap outside the fold clip so collapsing
                        // never eats the trailing gap or lets row 1 peek into it.
                        let table_flow = flow.last(is_last_node || foldable);
                        let table = live_node.render(node_ix, table_flow, &node_cx, window, cx);
                        let table = wrap_table_fold_body(
                            table,
                            table_id,
                            self.state.read(cx),
                            &folds,
                            &fold_body_bounds,
                        );
                        if let Some(sticky) = sticky.as_ref() {
                            register_table_scroll(sticky, table_id, node_ix, window, cx);
                        }
                        let viewports = table_viewports.clone();
                        let controls = super::table_ui::controls(
                            &self.state,
                            unit.id,
                            window,
                            cx,
                        );
                        let (controls_above, controls_overlay) = if foldable {
                            (controls, None)
                        } else {
                            (None, controls)
                        };
                        div()
                            .relative()
                            .w_full()
                            .when(foldable && !is_last_node, |d| d.mb(text_style.paragraph_gap()))
                            .children(controls_above)
                            .child(table)
                            .child(
                                canvas(
                                    move |bounds, _, _| {
                                        viewports
                                            .lock()
                                            .expect("table viewports")
                                            .insert(table_id, bounds);
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .children(controls_overlay)
                            .into_any_element()
                    }
                    _ => {
                        let standalone_image = self
                            .state
                            .read(cx)
                            .standalone_image_node(unit.id)
                            .is_some();
                        let rendered = live_node.render(node_ix, flow.last(is_last_node), &node_cx, window, cx);
                        let rendered = if standalone_image {
                            div()
                                .w_full()
                                .flex()
                                .justify_center()
                                // Let the flow shrink below the image's intrinsic width.
                                .child(div().min_w_0().max_w_full().child(rendered))
                                .into_any_element()
                        } else {
                            rendered
                        };
                        let caption = {
                            let state = self.state.read(cx);
                            if state.image_policy() != super::ImagePolicy::Placeholder
                                && let Some(image) = state.standalone_image_node(unit.id)
                            {
                                let title = image.title.filter(|t| !t.trim().is_empty());
                                let edit_input = state.active_image_caption_edit(unit.id);
                                if title.is_some() || edit_input.is_some() {
                                    let body_font = typography.font_size.to_pixels(window.rem_size());
                                    let frame = state.frame.borrow();
                                    let content_width = frame
                                        .content
                                        .map(|b| b.size.width)
                                        .filter(|&w| w > px(0.))
                                        .unwrap_or(px(680.));
                                    let atom_width = frame
                                        .leaf(unit.id)
                                        .and_then(|leaf| leaf.atom_bounds(0))
                                        .map(|atom| atom.size.width.min(content_width))
                                        .filter(|&w| w > px(0.));
                                    let override_width = state
                                        .active_image_override()
                                        .filter(|ov| ov.block == unit.id && ov.offset == 0)
                                        .map(|ov| ov.width.min(content_width));
                                    let image_width = override_width
                                        .or(atom_width)
                                        .or_else(|| {
                                            image.width.map(|w| {
                                                w.to_pixels(content_width.into(), window.rem_size())
                                                    .min(content_width)
                                            })
                                        })
                                        .unwrap_or(content_width);
                                    let interactive = (!state.is_readonly())
                                        .then(|| (self.state.clone(), unit.id));
                                    render_standalone_image_caption(
                                        title,
                                        edit_input,
                                        image_width,
                                        content_width,
                                        body_font,
                                        theme.tokens.colors.muted_foreground,
                                        theme.tokens.colors.primary,
                                        interactive,
                                    )
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        };
                        if let Some(caption) = caption {
                            div()
                                .w_full()
                                .child(rendered)
                                .child(caption)
                                .into_any_element()
                        } else {
                            rendered
                        }
                    }
                };
                let is_first_footnote_chunk = unit
                    .items
                    .as_ref()
                    .is_none_or(|(range, _)| range.start == 0);
                let element = if is_footnote_section && is_first_footnote_chunk {
                    div()
                        .w_full()
                        .mt(px(22.))
                        .pt(px(14.))
                        .border_t_1()
                        .border_color(footnote_colors.divider.opacity(0.32))
                        .child(element)
                        .into_any_element()
                } else {
                    element
                };
                let is_dragged_block = dragged_blocks.contains(&block_id);
                let is_settle_block = settle_state
                    .as_ref()
                    .is_some_and(|(s, _, _, _)| s.blocks.contains(&block_id));
                let settle_restore_opacity = settle_state
                    .as_ref()
                    .filter(|(s, _, _, _)| s.blocks.contains(&block_id))
                    .and_then(|(_, _, op, _)| *op);
                // Per-block accessibility node around the rendered block.
                let element = match block_role(node) {
                    Some((role, level)) => div()
                        .id(("block", unit.id.as_u64() as usize))
                        .relative()
                        .role(role)
                        .when_some(level, |this, level| this.aria_level(level))
                        // The projection ID is shared by every rendered chunk of a long list.
                        .when(is_dragged_block, |this| this.opacity(drag_source_opacity))
                        .when_some(settle_restore_opacity, |this, op| this.opacity(op))
                        .child(element)
                        .into_any_element(),
                    None => element,
                };
                let element = if is_settle_block
                    && let Some((settle, remaining, _, glow_alpha)) = &settle_state
                    && (remaining.abs() > 0.002 || *glow_alpha > 0.002)
                {
                    DragSettleShift {
                        child: element,
                        card_origin: settle.card_origin,
                        group_origin: settle_group_origin.clone(),
                        remaining: *remaining,
                        landing_glow: (*glow_alpha > 0.002)
                            .then(|| theme.tokens.colors.primary.opacity(*glow_alpha)),
                    }
                    .into_any_element()
                } else {
                    let ripple_dy = if is_dragged_block {
                        0.0
                    } else {
                        self.state.read(cx).block_ripple.borrow().offset(&block_id)
                    };
                    if ripple_dy.abs() > 0.05 {
                        RippleOffsetShift {
                            child: element,
                            dy: px(ripple_dy),
                        }
                        .into_any_element()
                    } else {
                        element
                    }
                };
                let is_inner_list_chunk = unit
                    .items
                    .as_ref()
                    .is_some_and(|(range, ids)| range.end < ids.len());
                let extra_gap = if is_inner_list_chunk || is_invisible_node(live_node.as_ref()) {
                    px(0.)
                } else {
                    let doc = &self.state.read(cx).model.doc;
                    if let Some(next_unit) = ((unit_ix + 1)..n)
                        .map(|ix| index.unit(ix))
                        .find(|u| !is_invisible_kind(doc.kind(u.block_id)))
                    {
                        let next_kind = doc.kind(next_unit.block_id);
                        container_extra_gap(
                            is_container_node(live_node.as_ref()),
                            matches!(live_node.as_ref(), BlockNode::Heading { .. }),
                            is_container_kind(next_kind),
                            is_heading_kind(next_kind),
                        )
                    } else {
                        px(0.)
                    }
                };
                let element = if extra_gap > px(0.) {
                    div().w_full().pb(extra_gap).child(element).into_any_element()
                } else {
                    element
                };
                children.push(
                    Measured {
                        id: unit.id,
                        index: unit_ix,
                        state: cull.clone(),
                        child: Some(element),
                    }
                    .into_any_element(),
                );
            }
            let total = index.prefix(n);
            if total > cursor {
                children.push(div().h(total - cursor).into_any_element());
            }
            cull_state.rendered = rendered;
        }

        let content_bounds = Rc::new(Cell::new(Bounds::default()));
        let measured_content = content_bounds.clone();
        let mut root_style = Style::default();
        root_style.refine(&self.style);
        let s = &self.state;
        let drag_preview = active_drag.as_ref().map(|drag| {
            let colors = &theme.tokens.colors;
            let preview_nodes: Vec<BlockNode> = s.update(cx, |state, _| {
                if drag.blocks.len() == 1
                    && matches!(
                        state.model.doc.kind(drag.blocks[0]),
                        Some(BlockKindData::ListItem { .. })
                    )
                {
                    find_list_item_preview_node(state, s, drag.blocks[0])
                        .into_iter()
                        .collect()
                } else {
                    let mut out = Vec::new();
                    for &bid in drag.blocks.iter().take(DRAG_CARD_MAX_BLOCKS) {
                        if let Some(block) = state.project_block(bid) {
                            for node in &block.nodes {
                                out.push(with_live_surfaces(node, bid, state, s, None).into_owned());
                            }
                        }
                    }
                    out
                }
            });
            let hidden_count = drag.blocks.len().saturating_sub(DRAG_CARD_MAX_BLOCKS);
            let lift_clamped = drag_lift.clamp(0., 1.);
            let preview_scale = 1.0 - (1.0 - folio_ui::VERTICAL_LIFT_SCALE) * lift_clamped;
            let card_content_w = drag.width.clamp(px(180.), px(820.)) * preview_scale;
            let pad_x = px(10. * preview_scale);
            let pad_y = px(8. * preview_scale);
            let follow_pointer = block_drag_pointer.unwrap_or(drag.current);
            let card_pos = block_drag_card_origin(follow_pointer, drag.grab_offset, drag_lift)
                - point(pad_x, pad_y);
            let mut body = div().flex().flex_col().w(card_content_w);
            let preview_len = preview_nodes.len();
            for (ix, pnode) in preview_nodes.iter().enumerate() {
                let is_last = ix + 1 == preview_len;
                let flow = FlowPosition::at(
                    &preview_nodes.iter().collect::<Vec<_>>(),
                    ix,
                    false,
                );
                let rendered = match pnode {
                    BlockNode::CodeBlock(_) => super::code_ui::container(&render_cx)
                        .child(pnode.render(ix, flow.last(is_last), &node_cx, window, cx))
                        .into_any_element(),
                    _ => pnode.render(ix, flow.last(is_last), &node_cx, window, cx),
                };
                body = body.child(rendered);
            }
            let shadows = vec![
                gpui::BoxShadow {
                    color: gpui::hsla(0., 0., 0., 0.10 * lift_clamped),
                    offset: point(px(0.), px(8. * lift_clamped)),
                    blur_radius: px(24. * lift_clamped),
                    spread_radius: px(-2.),
                    inset: false,
                },
                gpui::BoxShadow {
                    color: gpui::hsla(0., 0., 0., 0.06 * lift_clamped),
                    offset: point(px(0.), px(2. * lift_clamped)),
                    blur_radius: px(6. * lift_clamped),
                    spread_radius: px(0.),
                    inset: false,
                },
            ];
            deferred(WindowPositioned {
                origin: card_pos,
                child: div()
                    .relative()
                    .w(card_content_w + pad_x * 2.)
                    .max_h(px(DRAG_CARD_MAX_HEIGHT * preview_scale))
                    .overflow_hidden()
                    .px(pad_x)
                    .py(pad_y)
                    .rounded(px(8.))
                    .bg(colors.surface.opacity(0.68))
                    .border_1()
                    .border_color(colors.border.opacity(0.45 * lift_clamped))
                    .shadow(shadows)
                    .text_color(colors.surface_foreground)
                    .text_size(typography.font_size.to_pixels(window.rem_size()) * preview_scale)
                    .child(body)
                    .when(hidden_count > 0, |this| {
                        this.child(
                            div()
                                .absolute()
                                .right_2()
                                .bottom_2()
                                .px_2()
                                .py_0p5()
                                .rounded(px(4.))
                                .bg(colors.surface.opacity(0.95))
                                .border_1()
                                .border_color(colors.border.opacity(0.75))
                                .text_color(colors.muted_foreground)
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .child(format!("+{hidden_count} 块")),
                        )
                    })
                    .into_any_element(),
            })
            .with_priority(2)
        });
        let table_drag_preview = {
            let reduce = cx.reduce_motion();
            let (card, animating, clear_settle) = {
                let st = s.read(cx);
                if let Some(active_card) = st.table_line_drag_card(reduce) {
                    let (_, anim) = st.table_line_drag_lift(reduce);
                    (Some(active_card), anim, false)
                } else if let Some(settle) = st.table_line_settle_card(reduce) {
                    match settle {
                        Some((settle_card, _, _)) => (Some(settle_card), true, false),
                        None => (None, false, true),
                    }
                } else {
                    (None, false, false)
                }
            };
            if animating {
                window.request_animation_frame();
            }
            if clear_settle {
                let entity = self.state.clone();
                window.defer(cx, move |_, cx| {
                    entity.update(cx, |st, _| st.table_line_drop_settle = None);
                });
            }
            card.map(|card| {
                let colors = &theme.tokens.colors;
                let lift = card.lift.clamp(0., 1.);
                let shadows = vec![
                    gpui::BoxShadow {
                        color: gpui::hsla(0., 0., 0., 0.10 * lift),
                        offset: point(px(0.), px(8. * lift)),
                        blur_radius: px(22. * lift),
                        spread_radius: px(-2.),
                        inset: false,
                    },
                    gpui::BoxShadow {
                        color: gpui::hsla(0., 0., 0., 0.06 * lift),
                        offset: point(px(0.), px(2. * lift)),
                        blur_radius: px(6. * lift),
                        spread_radius: px(0.),
                        inset: false,
                    },
                ];
                let font_scale = if card.is_row {
                    1.0 - (1.0 - folio_ui::VERTICAL_LIFT_SCALE) * lift
                } else {
                    0.94
                };
                let font_px = typography.font_size.to_pixels(window.rem_size()) * font_scale;
                let table_block = s.update(cx, |state, _| state.project_block(card.table));
                let table_node = table_block.as_ref().and_then(|b| {
                    b.nodes.iter().find_map(|n| match n {
                        BlockNode::Table(tbl) => Some(tbl),
                        _ => None,
                    })
                });
                let render_cell = |ix: usize, r_ix: usize, c_ix: usize, window: &mut Window, cx: &mut App| -> AnyElement {
                    if let Some(tbl) = table_node
                        && let Some(cell) = tbl.rows().nth(r_ix).and_then(|mut row| row.nth(c_ix))
                    {
                        let pnode = BlockNode::Paragraph(cell.clone());
                        pnode.render(
                            ix,
                            FlowPosition::at(&[&pnode], 0, true),
                            &node_cx,
                            window,
                            cx,
                        )
                    } else {
                        div().into_any_element()
                    }
                };
                let inner = if card.is_row {
                    let mut row = div().flex().flex_row().items_center().size_full();
                    for (ix, (cw, r_ix, c_ix)) in card.cells.into_iter().enumerate() {
                        let cell_el = render_cell(ix, r_ix, c_ix, window, cx);
                        row = row.child(
                            div()
                                .w(cw)
                                .h_full()
                                .px_2()
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .when(ix > 0, |d| d.border_l_1().border_color(colors.divider.opacity(0.45)))
                                .when(card.is_header, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .child(div().min_w_0().w_full().child(cell_el)),
                        );
                    }
                    row
                } else {
                    let mut col = div().flex().flex_col().size_full();
                    for (ix, (ch, r_ix, c_ix)) in card.cells.into_iter().enumerate() {
                        let cell_el = render_cell(ix, r_ix, c_ix, window, cx);
                        col = col.child(
                            div()
                                .w_full()
                                .h(ch)
                                .px_2()
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .when(ix == 0, |d| {
                                    d.bg(colors.surface_foreground.opacity(0.04))
                                        .font_weight(FontWeight::SEMIBOLD)
                                })
                                .when(ix > 0, |d| d.border_t_1().border_color(colors.divider.opacity(0.45)))
                                .child(div().min_w_0().w_full().child(cell_el)),
                        );
                    }
                    col
                };
                deferred(
                    anchored()
                        .position(card.origin)
                        .position_mode(gpui::AnchoredPositionMode::Window)
                        .snap_to_window_with_margin(px(8.))
                        .child(
                            div()
                                .w(card.size.width)
                                .h(card.size.height)
                                .overflow_hidden()
                                .rounded(px(6.))
                                .bg(colors.surface.opacity(0.72))
                                .border_1()
                                .border_color(colors.border.opacity(0.58 * lift))
                                .shadow(shadows)
                                .text_color(colors.surface_foreground)
                                .text_size(font_px)
                                .child(inner),
                        ),
                )
                .with_priority(2)
            })
        };
        let external_text_gap = if cx.has_active_drag() {
            match s.read(cx).external_text_drop_target {
                Some(super::state::ExternalTextDropTarget::BlockGap(gap)) => Some(gap),
                _ => None,
            }
        } else {
            None
        };
        let external_drag = cx.has_active_drag() && s.read(cx).external_block_drag_over;
        let drop_indicator_overlay = {
            let state = self.state.clone();
            let show_overlay = active_drag.is_some()
                || external_drag
                || external_text_gap.is_some()
                || self.state.read(cx).block_drop_settle.is_some();
            show_overlay.then(|| {
                deferred(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, cx| {
                            let state = state.read(cx);
                            let line = if let Some(gap) = external_text_gap {
                                state.block_insertion_line(gap)
                            } else if external_drag {
                                state
                                    .block_insertion_gap_at(window.mouse_position())
                                    .and_then(|gap| state.block_insertion_line(gap))
                            } else {
                                state.drop_indicator()
                            };
                            let (sampled, animating) = state
                                .block_drop_indicator
                                .borrow_mut()
                                .sample(line, std::time::Instant::now(), cx.reduce_motion());
                            if animating {
                                window.request_animation_frame();
                            }
                            let preview_zone = if external_text_gap.is_none() && !external_drag {
                                state.drop_preview_zone()
                            } else {
                                None
                            };
                            if sampled.is_none() && preview_zone.is_none() {
                                return;
                            }
                            let theme = gpui_kit::base::Theme::global(cx);
                            let colors = &theme.tokens.colors;
                            let viewport = state
                                .scroll_handle
                                .as_ref()
                                .map(|handle| handle.bounds())
                                .filter(|bounds| !bounds.is_empty())
                                .map(|bounds| {
                                    Bounds::from_corners(
                                        point(bounds.left() - px(12.), bounds.top()),
                                        point(bounds.right() + px(12.), bounds.bottom()),
                                    )
                                });
                            window.with_content_mask(
                                viewport.map(|bounds| ContentMask { bounds }),
                                |window| {
                                    if let Some((zone, alpha, is_new_column)) = preview_zone {
                                        if is_new_column {
                                            window.paint_quad(gpui::quad(
                                                zone,
                                                px(6.),
                                                colors.primary.opacity(alpha),
                                                px(1.),
                                                colors.primary.opacity(0.38),
                                                gpui::BorderStyle::Dashed,
                                            ));
                                        } else {
                                            window.paint_quad(
                                                fill(zone, colors.primary.opacity(alpha))
                                                    .corner_radii(px(6.)),
                                            );
                                        }
                                    }
                                    if let Some(sampled) = sampled {
                                        folio_ui::paint_drop_indicator(
                                            sampled,
                                            colors.primary,
                                            window,
                                        );
                                    }
                                },
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .with_priority(3)
            })
        };
        let table_drop_indicator_overlay = {
            let show_table_overlay = self
                .state
                .read(cx)
                .table_line_drag
                .as_ref()
                .is_some_and(|d| d.active)
                || self.state.read(cx).table_line_drop_settle.is_some();
            show_table_overlay.then(|| {
                let state = self.state.clone();
                deferred(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, cx| {
                            let state = state.read(cx);
                            let target = state
                                .table_line_drag_visuals()
                                .and_then(|(_, line)| line);
                            let (sampled, animating) = state
                                .table_drop_indicator
                                .borrow_mut()
                                .sample(target, std::time::Instant::now(), cx.reduce_motion());
                            if animating {
                                window.request_animation_frame();
                            }
                            let Some(sampled) = sampled else {
                                return;
                            };
                            let theme = gpui_kit::base::Theme::global(cx);
                            folio_ui::paint_drop_indicator(
                                sampled,
                                theme.tokens.colors.primary,
                                window,
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .with_priority(3)
            })
        };
        let image_caption_chip = s.read(cx).active_image_for_caption_button().map(|(pos, bounds, has_caption)| {
            let editor = self.state.clone();
            let label = if has_caption { "编辑标题" } else { "标题" };
            deferred(
                anchored()
                    .position(point(bounds.left(), bounds.top() + px(8.)))
                    .position_mode(gpui::AnchoredPositionMode::Window)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .w(bounds.size.width.max(px(64.)))
                            .pr(px(8.))
                            .flex()
                            .justify_end()
                            .child(
                                div()
                                    .id(("image-caption-btn", pos.block.as_u64() as usize))
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(6.))
                                    .bg(gpui::rgba(0x18181bc8))
                                    .hover(|s| s.bg(gpui::rgba(0x18181be8)))
                                    .text_color(gpui::rgb(0xffffff))
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        editor.update(cx, |state, cx| {
                                            state.start_image_caption_edit(pos, window, cx);
                                        });
                                        cx.stop_propagation();
                                    })
                                    .child(label),
                            ),
                    ),
            )
            .with_priority(2)
        });
        let image_resize_chip = s.read(cx).active_image_resize_label().map(|(bounds, label)| {
            deferred(
                anchored()
                    .position(point(bounds.left(), bounds.top() + px(10.)))
                    .position_mode(gpui::AnchoredPositionMode::Window)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .w(bounds.size.width.max(px(64.)))
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(gpui::rgba(0x18181bb8))
                                    .text_color(gpui::rgb(0xffffff))
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(label),
                            ),
                    ),
            )
            .with_priority(2)
        });
        let column_resize_chip = s.read(cx).active_column_resize_label().map(|(anchor, label)| {
            deferred(
                anchored()
                    .position(point(anchor.x - px(52.), anchor.y + px(8.)))
                    .position_mode(gpui::AnchoredPositionMode::Window)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .w(px(104.))
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(gpui::rgba(0x18181bb8))
                                    .text_color(gpui::rgb(0xffffff))
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(label),
                            ),
                    ),
            )
            .with_priority(3)
        });
        let marquee_active = self.state.read(cx).is_marquee_active();
        let column_resizing = self.state.read(cx).is_column_resizing();
        let editor_entity_id = self.state.entity_id();
        div()
            .id("block-editor")
            .relative()
            // D8: one multi-line text input over the document; the value is
            // built only while accessibility is active (cached per revision).
            .role(Role::MultilineTextInput)
            .when(window.is_a11y_active() || cfg!(test), |this| {
                this.aria_value(self.state.read(cx).accessible_value())
            })
            .key_context(self.state.read(cx).key_context())
            .track_focus(&focus)
            .cursor(if column_resizing {
                CursorStyle::ResizeLeftRight
            } else if !dragged_blocks.is_empty()
                || self.state.read(cx).table_line_drag.as_ref().is_some_and(|d| d.active)
            {
                folio_ui::REORDER_DRAG_CURSOR
            } else if marquee_active {
                CursorStyle::Arrow
            } else if self.state.read(cx).grip_hover {
                folio_ui::REORDER_HOVER_CURSOR
            } else if self.state.read(cx).pointer_hand {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .w_full()
            .on_action(window.listener_for(s, BlockEditorState::on_backspace))
            .on_action(window.listener_for(s, BlockEditorState::on_delete))
            .on_action(window.listener_for(s, BlockEditorState::on_delete_word_left))
            .on_action(window.listener_for(s, BlockEditorState::on_delete_word_right))
            .on_action(window.listener_for(s, BlockEditorState::on_delete_to_line_start))
            .on_action(window.listener_for(s, BlockEditorState::on_delete_to_line_end))
            .on_action(window.listener_for(s, BlockEditorState::on_move_paragraph_start))
            .on_action(window.listener_for(s, BlockEditorState::on_move_paragraph_end))
            .on_action(window.listener_for(s, BlockEditorState::on_select_paragraph_start))
            .on_action(window.listener_for(s, BlockEditorState::on_select_paragraph_end))
            .on_action(window.listener_for(s, BlockEditorState::on_enter))
            .on_action(window.listener_for(s, BlockEditorState::on_structural_enter))
            .on_action(window.listener_for(s, BlockEditorState::on_soft_break))
            .on_action(window.listener_for(s, BlockEditorState::on_exit_block))
            .on_action(window.listener_for(s, BlockEditorState::on_exit_code_block_source))
            .on_action(window.listener_for(s, BlockEditorState::on_move_left))
            .on_action(window.listener_for(s, BlockEditorState::on_move_right))
            .on_action(window.listener_for(s, BlockEditorState::on_move_up))
            .on_action(window.listener_for(s, BlockEditorState::on_move_down))
            .on_action(window.listener_for(s, BlockEditorState::on_move_home))
            .on_action(window.listener_for(s, BlockEditorState::on_move_end))
            .on_action(window.listener_for(s, BlockEditorState::on_select_left))
            .on_action(window.listener_for(s, BlockEditorState::on_move_word_left))
            .on_action(window.listener_for(s, BlockEditorState::on_move_word_right))
            .on_action(window.listener_for(s, BlockEditorState::on_select_word_left))
            .on_action(window.listener_for(s, BlockEditorState::on_select_word_right))
            .on_action(window.listener_for(s, BlockEditorState::on_select_right))
            .on_action(window.listener_for(s, BlockEditorState::on_select_up))
            .on_action(window.listener_for(s, BlockEditorState::on_select_down))
            .on_action(window.listener_for(s, BlockEditorState::on_select_home))
            .on_action(window.listener_for(s, BlockEditorState::on_select_end))
            .on_action(window.listener_for(s, BlockEditorState::on_move_doc_start))
            .on_action(window.listener_for(s, BlockEditorState::on_move_doc_end))
            .on_action(window.listener_for(s, BlockEditorState::on_select_doc_start))
            .on_action(window.listener_for(s, BlockEditorState::on_select_doc_end))
            .on_action(window.listener_for(s, BlockEditorState::on_select_all))
            .on_action(window.listener_for(s, BlockEditorState::on_expand_selection))
            .on_action(window.listener_for(s, BlockEditorState::on_shrink_selection))
            .on_action(window.listener_for(s, BlockEditorState::on_undo))
            .on_action(window.listener_for(s, BlockEditorState::on_redo))
            .on_action(window.listener_for(s, BlockEditorState::on_normal_text))
            .on_action(window.listener_for(s, BlockEditorState::on_table_insert_column_left))
            .on_action(window.listener_for(s, BlockEditorState::on_table_insert_column_right))
            .on_action(window.listener_for(s, BlockEditorState::on_table_insert_row_above))
            .on_action(window.listener_for(s, BlockEditorState::on_table_insert_row_below))
            .on_action(window.listener_for(s, BlockEditorState::on_table_delete_line))
            .on_action(window.listener_for(s, BlockEditorState::on_close_table_menu))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_bold))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_toolbar))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_italic))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_underline))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_strikethrough))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_highlight))
            .on_action(window.listener_for(s, BlockEditorState::on_edit_link))
            .on_action(window.listener_for(s, BlockEditorState::on_edit_image_caption))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_code))
            .on_action(window.listener_for(s, BlockEditorState::on_indent))
            .on_action(window.listener_for(s, BlockEditorState::on_outdent))
            .on_action(window.listener_for(s, BlockEditorState::on_copy))
            .on_action(window.listener_for(s, BlockEditorState::on_cut))
            .on_action(window.listener_for(s, BlockEditorState::on_paste))
            .on_action(window.listener_for(s, BlockEditorState::on_native_paste))
            .on_action(window.listener_for(s, BlockEditorState::on_paste_plain))
            .children(super::table_ui::render_menu(&self.state, cx))
            .children(super::table_ui::render_overlays(&self.state, window, cx))
            .children(drag_preview)
            .children(drop_indicator_overlay)
            .children(table_drag_preview)
            .children(table_drop_indicator_overlay)
            .children(image_caption_chip)
            .children(image_resize_chip)
            .children(column_resize_chip)
            .child(EditorRoot {
                state: self.state.clone(),
                child: Some(
                    div()
                        .w_full()
                        .refine_style(&self.style)
                        .child(ContentTracked {
                            state: cull.clone(),
                            bounds_out: measured_content,
                            child: Some(div().relative().w_full().children(children).into_any_element()),
                        })
                        .into_any_element(),
                ),
                content_bounds,
                atom_bounds,
                fold_bounds,
                fold_body_bounds,
                table_viewports,
                columns_bounds,
                column_bounds,
                html_tables,
                code_preview_bounds,
                padding: root_style.padding,
                caret_bottom_margin: self.caret_bottom_margin,
                typography,
                caret_was_visible,
                backgrounds: Some(backgrounds),
                style,
                sticky: sticky.clone(),
            })
            .when_some(sticky, |root, sticky| {
                root.child(
                    FolioScrollbar::sticky_horizontal(&sticky)
                        .id(("editor-sticky-hscroll", editor_entity_id))
                        .when_some(scrollbar_theme, |bar, theme| bar.theme(theme)),
                )
            })
    }
}

type LeafBackgrounds = HashMap<u64, Vec<(Range<usize>, Hsla)>>;

struct EditorRoot {
    state: Entity<BlockEditorState>,
    child: Option<AnyElement>,
    backgrounds: Option<LeafBackgrounds>,
    sticky: Option<StickyViewport>,
    atom_bounds: AtomBounds,
    fold_bounds: AtomBounds,
    fold_body_bounds: AtomBounds,
    table_viewports: AtomBounds,
    columns_bounds: AtomBounds,
    column_bounds: AtomBounds,
    html_tables: super::html_table::Layouts,
    code_preview_bounds: BoundsMap,
    style: BlockEditorStyle,
    content_bounds: Rc<Cell<Bounds<Pixels>>>,
    padding: Edges<DefiniteLength>,
    caret_bottom_margin: Pixels,
    typography: TextStyle,
    caret_was_visible: bool,
}

pub(crate) struct Prepaint {
    hitbox: Hitbox,
    grip_hitbox: Hitbox,
    image_handles: Vec<Hitbox>,
    table_add_handles: Vec<Hitbox>,
}

impl EditorRoot {
    /// Scroll the caret into view in the owner's scroll container, or advance
    /// any active smooth scroll glide (wheel notch / lens-focus jump).
    fn reveal_caret(&self, bounds: Bounds<Pixels>, window: &Window, cx: &App) -> (Pixels, bool) {
        let state = self.state.read(cx);
        let Some(handle) = state.scroll_handle.clone() else {
            state.reveal.set(false);
            state.navigation_jump.set(None);
            state.scroll_glide.borrow_mut().cancel();
            return (px(0.), false);
        };
        let animate = !cx.reduce_motion();
        let now = std::time::Instant::now();
        let offset = handle.offset();
        let current_y = f32::from(offset.y);
        let max_y = f32::from(handle.max_offset().y).max(0.0);

        let already_stepped = state.glide_stepped_this_frame.replace(false);
        let mut started_reveal = false;

        if state.scroll_glide.borrow_mut().sync_external(current_y) {
            state.reveal.set(false);
            state.navigation_jump.set(None);
        }

        if state.reveal.get() {
            if let Some(pos) = state.model.caret() {
                if let Some(caret) = state
                    .frame
                    .borrow()
                    .caret_bounds(pos, self.style.caret_width())
                {
                    // The scroll owner stays at the region edge; text and the revealed
                    // caret stay inside the root's presentation inset at either scroll end.
                    let padding = self
                        .padding
                        .to_pixels(bounds.size.map(Into::into), window.rem_size());
                    let mut view = handle.bounds();
                    view.origin.y += padding.top;
                    view.size.height =
                        (view.size.height - padding.top - padding.bottom).max(Pixels::ZERO);
                    // Keep the entire caret visible even in a shallow split. Explicit jumps
                    // still position the target relative to the full visible viewport.
                    let caret_bottom_limit = view.bottom()
                        - self
                            .caret_bottom_margin
                            .min((view.size.height - caret.size.height).max(Pixels::ZERO));
                    let is_jump = state.navigation_jump.get() == Some(pos.block);
                    let correction = if is_jump {
                        view.top() + view.size.height * 0.25 - caret.top()
                    } else if caret.top() < view.top() {
                        view.top() - caret.top()
                    } else if caret.bottom() > caret_bottom_limit {
                        caret_bottom_limit - caret.bottom()
                    } else {
                        px(0.)
                    };
                    let target_y = (current_y + f32::from(correction)).clamp(-max_y, 0.0);
                    if (target_y - current_y).abs() <= 0.5 {
                        state.reveal.set(false);
                        state.navigation_jump.set(None);
                    } else if animate {
                        let already_gliding = state.scroll_glide.borrow().is_moving();
                        let duration = if is_jump {
                            crate::support::ViewportGlide::JUMP_DURATION
                        } else {
                            crate::support::ViewportGlide::FOLLOW_DURATION
                        };
                        if !is_jump || !already_gliding {
                            state
                                .scroll_glide
                                .borrow_mut()
                                .to(current_y, target_y, now, duration);
                            started_reveal = true;
                        } else if (state.scroll_glide.borrow().target() - target_y).abs() > 2.0 {
                            state
                                .scroll_glide
                                .borrow_mut()
                                .retarget_target_only(target_y);
                        }
                        if !is_jump {
                            state.reveal.set(false);
                        }
                    } else {
                        state.scroll_glide.borrow_mut().cancel();
                        handle.set_offset(point(offset.x, px(target_y)));
                        return (px(target_y - current_y), true);
                    }
                }
            } else {
                state.reveal.set(false);
                state.navigation_jump.set(None);
            }
        }

        if already_stepped && !started_reveal {
            let moving = state.scroll_glide.borrow().is_moving();
            if !moving && state.navigation_jump.get().is_some() {
                state.reveal.set(false);
                state.navigation_jump.set(None);
            }
            return (px(0.), moving);
        }

        let (next_y, moving) = state
            .scroll_glide
            .borrow_mut()
            .step(current_y, -max_y, 0.0, now, animate);
        if !moving && state.navigation_jump.get().is_some() {
            state.reveal.set(false);
            state.navigation_jump.set(None);
        }
        let delta = px(next_y - current_y);
        if delta.abs() > px(0.05) {
            handle.set_offset(point(offset.x, px(next_y)));
        }
        (delta, moving)
    }
}

impl Element for EditorRoot {
    type RequestLayoutState = AnyElement;
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let mut child = self
            .child
            .take()
            .unwrap_or_else(|| div().into_any_element());
        let layout_id = child.request_layout(window, cx);
        (layout_id, child)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        mut bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        if let Some(backgrounds) = self.backgrounds.take() {
            let (doc_revision, cull) = {
                let state = self.state.read(cx);
                (state.model.revision(), state.cull.clone())
            };
            let pre_width = cull
                .borrow()
                .content_layout_id
                .map(|id| window.layout_bounds(id).size.width)
                .filter(|&w| w > px(0.))
                .unwrap_or(bounds.size.width);
            let geometry_changed = cull.borrow_mut().set_geometry(
                pre_width,
                window.rem_size(),
                &self.typography,
            );
            // Zero-frame-flash scroll anchoring: when an unmeasured block or
            // async content (math/Mermaid/image) above the current viewport
            // anchor changes height in Taffy layout, compensate the scroll
            // offset AND element offset BEFORE prepainting children so the
            // visible line stays pinned on this exact frame.
            let anchor_shift = if !geometry_changed {
                let state = self.state.read(cx);
                if state.navigation_jump.get().is_none()
                    && !state.reveal.get()
                    && !state.fold_scroll_anchor_active.get()
                    && let Some(handle) = state.scroll_handle.as_ref()
                {
                    let offset = handle.offset();
                    if offset.y < px(-0.5) {
                        let delta_above = cull.borrow().compute_anchor_delta(window, doc_revision);
                        if delta_above.abs() > px(0.5) {
                            let max_y = handle.max_offset().y.max(px(0.));
                            let target_y = (offset.y - delta_above).clamp(-max_y, px(0.));
                            let shift = target_y - offset.y;
                            if shift.abs() > px(0.5) {
                                handle.set_offset(point(offset.x, target_y));
                                state.scroll_glide.borrow_mut().shift(f32::from(shift));
                                shift
                            } else {
                                px(0.)
                            }
                        } else {
                            px(0.)
                        }
                    } else {
                        px(0.)
                    }
                } else {
                    px(0.)
                }
            } else {
                px(0.)
            };
            bounds.origin.y += anchor_shift;
            // Insert the editor hitboxes before prepainting children so child controls
            // that block mouse events sit in front of the editor surface.
            let grip_bounds = Bounds::from_corners(
                point(bounds.left() - px(32.), bounds.top() - px(30.)),
                point(bounds.right() + px(32.), bounds.bottom() + px(32.)),
            );
            let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
            let grip_hitbox = window.insert_hitbox(grip_bounds, HitboxBehavior::Normal);
            if let Some(sticky) = self.sticky.as_ref() {
                sticky.begin_frame();
            }
            let (_, mut geometries) = collect_leaf_geometry(backgrounds, || {
                window.with_element_offset(point(px(0.), anchor_shift), |window| {
                    child.prepaint(window, cx)
                })
            });
            if let Some(sticky) = self.sticky.as_ref() {
                {
                    let editor_state = self.state.read(cx);
                    let mouse = window.mouse_position();
                    for area in editor_state.table_add_areas_at(mouse) {
                        sticky.exclude(area.bounds.dilate(px(super::table_ui::TABLE_ADD_HIT_DILATE)));
                    }
                    for (_, _, grip) in editor_state.table_grips_at(mouse) {
                        sticky.exclude(grip.dilate(px(4.)));
                    }
                    if let Some((_, bounds, both, _)) = editor_state.active_image_for_grips() {
                        for (_, grip) in BlockEditorState::image_resize_grips(bounds, both) {
                            sticky.exclude(grip.dilate(px(6.)));
                        }
                    }
                }
                let table_viewports = self.table_viewports.clone();
                let html_tables = self.html_tables.clone();
                sticky.finish_frame(|id| {
                    let raw = id.0;
                    if let Some(bounds) = table_viewports
                        .lock()
                        .expect("table viewports")
                        .iter()
                        .find(|(bid, _)| bid.as_u64() == raw)
                        .map(|(_, bounds)| *bounds)
                    {
                        return Some(bounds);
                    }
                    html_tables
                        .lock()
                        .expect("HTML table geometry")
                        .iter()
                        .find(|(bid, _)| bid.as_u64() == raw)
                        .map(|(_, geometry)| geometry.viewport)
                });
            }
            {
                let moving_bodies = self.fold_body_bounds.lock().expect("moving fold bounds");
                if !moving_bodies.is_empty() {
                    let doc = &self.state.read(cx).model.doc;
                    let in_moving_body = |mut child| {
                        if moving_bodies.contains_key(&child)
                            && matches!(doc.kind(child), Some(BlockKindData::CodeBlock { .. }))
                        {
                            return true;
                        }
                        while let Some(parent) = doc.parent(child) {
                            if moving_bodies.contains_key(&parent) && doc.children(parent)[0] != child {
                                return true;
                            }
                            child = parent;
                        }
                        false
                    };
                    // Editor geometry bypasses GPUI hitboxes. A moving body is paint-only
                    // until it settles, including nested controls and out-of-clip leaves.
                    geometries.retain(|key, _| {
                        BlockId::from_raw(*key).is_some_and(|id| !in_moving_body(id))
                    });
                    self.atom_bounds.lock().expect("atom bounds").retain(|id, _| !in_moving_body(*id));
                    self.fold_bounds.lock().expect("fold bounds").retain(|id, _| !in_moving_body(*id));
                    self.code_preview_bounds.lock().expect("code preview bounds").retain(|id, _| !in_moving_body(*id));
                    self.table_viewports.lock().expect("table viewports").retain(|id, _| !in_moving_body(*id));
                    self.html_tables.lock().expect("HTML table geometry").retain(|id, _| !in_moving_body(*id));
                }
            }
            // Swap in the complete frame; handlers read it until the next one.
            let mut frame = super::frame::into_frame(
                geometries,
                &self.atom_bounds.lock().expect("atom bounds"),
                &self.code_preview_bounds.lock().expect("code preview bounds"),
                &self.state.read(cx).model.doc,
            );
            // The measured content spans the editor column, even when the selected image is narrow.
            let content = self.content_bounds.get();
            frame.content = Some(content);
            {
                if !frame.tables.is_empty() {
                    let state = self.state.read(cx);
                    let doc = &state.model.doc;
                    let moving_bodies = self.fold_body_bounds.lock().expect("moving fold bounds");
                    let shapes: Vec<super::frame::TableShape> = frame
                        .tables
                        .iter()
                        .map(|(table, _)| super::frame::TableShape {
                            table: *table,
                            // Hidden rows have no hitboxes and must not suppress the header grid.
                            grid: {
                                let mut grid = super::table::grid(doc, *table);
                                if !state.is_fold_open(*table) || moving_bodies.contains_key(table) {
                                    grid.truncate(1);
                                }
                                grid
                            },
                            aligns: match doc.kind(*table) {
                                Some(super::kind::BlockKindData::Table { aligns }) => aligns.clone(),
                                _ => Vec::new(),
                            },
                        })
                        .collect();
                    // gpui-kit's cell padding is `px_3`: 0.75rem.
                    let pad = window.rem_size() * 0.75;
                    let right = frame.content.map(|c| c.right());
                    let viewports = self.table_viewports.lock().expect("table viewports");
                    frame.layout_tables(&shapes, pad, right, &viewports);
                }
                let html_tables = self.html_tables.lock().expect("HTML table geometry");
                if !html_tables.is_empty() {
                    frame.layout_html_tables(&html_tables);
                }
                let cols_bounds = self.columns_bounds.lock().expect("columns bounds");
                let col_bounds = self.column_bounds.lock().expect("column bounds");
                if !cols_bounds.is_empty() || !col_bounds.is_empty() {
                    let state = self.state.read(cx);
                    frame.layout_columns(&state.model.doc, &cols_bounds, &col_bounds);
                }
            }
            let state = self.state.read(cx);
            *state.frame.borrow_mut() = frame;
            let mut mask = window.content_mask().bounds;
            // Retain a visible caret or an existing reveal request, but do not
            // interrupt manual scrolling. Wait for fresh spacer positions.
            let (scroll_delta, scroll_moving) = if geometry_changed {
                self.state.read(cx).scroll_glide.borrow_mut().cancel();
                if self.caret_was_visible {
                    self.state.read(cx).reveal.set(true);
                }
                (px(0.), false)
            } else {
                self.reveal_caret(bounds, window, cx)
            };
            // Translate the viewport into this frame's coordinates. The
            // measured blocks still use the pre-scroll content origin.
            mask.origin.y -= scroll_delta;
            let current_scroll_y = self
                .state
                .read(cx)
                .scroll_handle
                .as_ref()
                .map(|h| h.offset().y);
            let viewport_uncovered = cull.borrow_mut().finish_frame(
                content,
                mask,
                geometry_changed,
                current_scroll_y,
                doc_revision,
            );
            if geometry_changed || viewport_uncovered || scroll_delta != px(0.) || scroll_moving {
                // ScrollHandle changes made during prepaint take effect in the next layout.
                let state = self.state.clone();
                window.on_next_frame(move |_, cx| state.update(cx, |_, cx| cx.notify()));
            }
            let mouse = window.mouse_position();
            let (image_handles, table_add_handles) = {
                let state = self.state.read(cx);
                let image_handles: Vec<Hitbox> = state
                    .active_image_for_grips()
                    .map(|(_, bounds, both, _)| {
                        BlockEditorState::image_resize_grips(bounds, both)
                            .into_iter()
                            .map(|(_, grip)| {
                                window.insert_hitbox(grip.dilate(px(6.)), HitboxBehavior::Normal)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let table_add_handles: Vec<Hitbox> = state
                    .table_add_areas_at(mouse)
                    .into_iter()
                    .map(|area| {
                        window.insert_hitbox(
                            area.bounds.dilate(px(super::table_ui::TABLE_ADD_HIT_DILATE)),
                            HitboxBehavior::Normal,
                        )
                    })
                    .collect();
                (image_handles, table_add_handles)
            };
            return Prepaint {
                hitbox,
                grip_hitbox,
                image_handles,
                table_add_handles,
            };
        }
        // Fallback path when backgrounds were already taken.
        let grip_bounds = Bounds::from_corners(
            point(bounds.left() - px(32.), bounds.top() - px(30.)),
            point(bounds.right() + px(32.), bounds.bottom() + px(32.)),
        );
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let grip_hitbox = window.insert_hitbox(grip_bounds, HitboxBehavior::Normal);
        if let Some(sticky) = self.sticky.as_ref() {
            sticky.begin_frame();
        }
        child.prepaint(window, cx);
        if let Some(sticky) = self.sticky.as_ref() {
            {
                let editor_state = self.state.read(cx);
                let mouse = window.mouse_position();
                for area in editor_state.table_add_areas_at(mouse) {
                    sticky.exclude(area.bounds.dilate(px(super::table_ui::TABLE_ADD_HIT_DILATE)));
                }
                for (_, _, grip) in editor_state.table_grips_at(mouse) {
                    sticky.exclude(grip.dilate(px(4.)));
                }
                if let Some((_, bounds, both, _)) = editor_state.active_image_for_grips() {
                    for (_, grip) in BlockEditorState::image_resize_grips(bounds, both) {
                        sticky.exclude(grip.dilate(px(6.)));
                    }
                }
            }
            let table_viewports = self.table_viewports.clone();
            let html_tables = self.html_tables.clone();
            sticky.finish_frame(|id| {
                let raw = id.0;
                if let Some(bounds) = table_viewports
                    .lock()
                    .expect("table viewports")
                    .iter()
                    .find(|(bid, _)| bid.as_u64() == raw)
                    .map(|(_, bounds)| *bounds)
                {
                    return Some(bounds);
                }
                html_tables
                    .lock()
                    .expect("HTML table geometry")
                    .iter()
                    .find(|(bid, _)| bid.as_u64() == raw)
                    .map(|(_, geometry)| geometry.viewport)
            });
        }
        let mouse = window.mouse_position();
        let (image_handles, table_add_handles) = {
            let state = self.state.read(cx);
            let image_handles: Vec<Hitbox> = state
                .active_image_for_grips()
                .map(|(_, bounds, both, _)| {
                    BlockEditorState::image_resize_grips(bounds, both)
                        .into_iter()
                        .map(|(_, grip)| {
                            window.insert_hitbox(grip.dilate(px(6.)), HitboxBehavior::Normal)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let table_add_handles: Vec<Hitbox> = state
                .table_add_areas_at(mouse)
                .into_iter()
                .map(|area| {
                    window.insert_hitbox(
                        area.bounds.dilate(px(super::table_ui::TABLE_ADD_HIT_DILATE)),
                        HitboxBehavior::Normal,
                    )
                })
                .collect();
            (image_handles, table_add_handles)
        };
        Prepaint {
            hitbox,
            grip_hitbox,
            image_handles,
            table_add_handles,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let state = self.state.read(cx);
        let dragging_block = state.is_block_dragging();
        let focus = state.focus_handle.clone();
        let collapsed = state.selection_ranges().is_empty();
        let marked = state.marked_range();
        let caret = state.model.caret();
        let selected_atoms: Vec<_> = state.selection_ranges().into_iter()
            .filter(|(_, range)| !range.is_empty())
            .filter_map(|(id, _)| {
                let frame = state.frame.borrow();
                let leaf = frame.leaf(id)?;
                leaf.info.atomic.then(|| leaf.bounds())
            }).collect();
        let show_caret = state.show_caret(window, cx) && collapsed && !state.is_marquee_active();
        let marquee_rect = state.marquee_rect();
        let drag_needs_autoscroll = state.drag_needs_autoscroll();
        let frame = state.frame.clone();
        let menu_line = state.table_menu.as_ref().map(|m| (m.table, m.line));
        let grips = state.table_grips_at(window.mouse_position());
        // Node selection (a table, code block, or marquee-selected blocks): the blocks' laid-out area.
        let selected_area = state.model.selected_block_targets().and_then(|ids| {
            let doc = &state.model.doc;
            let frame = frame.borrow();
            let area = frame
                .leaves
                .iter()
                .filter(|leaf| {
                    if let Some(unit) =
                        super::command::actionable_block_for_leaf_in_doc(doc, leaf.info.block)
                        && ids.contains(&unit)
                    {
                        return true;
                    }
                    let path = doc.path(leaf.info.block);
                    ids.iter().any(|id| {
                        !matches!(doc.kind(*id), Some(BlockKindData::ListItem { .. }))
                            && (*id == leaf.info.block || path.contains(id))
                    })
                })
                .map(|leaf| leaf.bounds())
                .reduce(|a, b| a.union(&b))?;
            if ids.len() == 1
                && let Some(vp) = frame.table_viewports.get(&ids[0])
            {
                let left = area.left().max(vp.left());
                let right = area.right().min(vp.right()).max(left);
                return Some(Bounds::from_corners(
                    point(left, area.top()),
                    point(right, area.bottom()),
                ));
            }
            if let Some(content) = frame.content {
                return Some(Bounds::from_corners(
                    point(content.left().min(area.left()), area.top()),
                    point(content.right().max(area.right()), area.bottom()),
                ));
            }
            Some(area)
        });
        let highlight_rects = state.highlight_rects();

        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.state.clone()),
            cx,
        );
        if focus.is_focused(window) {
            let state = self.state.clone();
            window.on_key_event(move |_: &gpui::KeyUpEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    state.update(cx, |state, cx| state.pause_blink(cx));
                }
            });
        }
        let fold_buttons: Vec<(BlockId, Bounds<Pixels>)> = self
            .fold_bounds
            .lock()
            .expect("fold bounds")
            .iter()
            .map(|(id, bounds)| (*id, *bounds))
            .collect();
        // Register bubble-phase mouse-down and mouse-move listeners before painting
        // children so child controls run first and can stop propagation.
        let hitbox = prepaint.hitbox.clone();
        let grip_hitbox = prepaint.grip_hitbox.clone();
        let image_handles = prepaint.image_handles.clone();
        let table_add_handles = prepaint.table_add_handles.clone();
        let preview_bounds = self.code_preview_bounds.clone();
        let moving_bodies = self.fold_body_bounds.clone();
        let entity = self.state.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            if event.button == MouseButton::Right {
                if grip_hitbox.is_hovered(window)
                    && entity.update(cx, |state, cx| state.right_click_table_grip(event.position, cx))
                {
                    let focus = entity.read(cx).focus_handle.clone();
                    window.focus(&focus, cx);
                    cx.stop_propagation();
                }
                return;
            }
            if event.button != MouseButton::Left {
                return;
            }
            if moving_bodies.lock().expect("moving fold bounds").values()
                .any(|bounds| bounds.contains(&event.position))
            {
                return;
            }
            if image_handles.iter().any(|handle| handle.is_hovered(window))
                && entity.update(cx, |state, cx| state.start_image_resize(event.position, cx))
            {
                let focus = entity.read(cx).focus_handle.clone();
                window.focus(&focus, cx);
                cx.stop_propagation();
                return;
            }
            if table_add_handles.iter().any(|handle| handle.is_hovered(window))
                && entity.update(cx, |state, cx| state.click_table_add_area(event.position, cx))
            {
                let focus = entity.read(cx).focus_handle.clone();
                window.focus(&focus, cx);
                cx.stop_propagation();
                return;
            }
            let in_editor = hitbox.is_hovered(window);
            let in_grip_gutter = grip_hitbox.is_hovered(window);
            if !in_editor && !in_grip_gutter {
                return;
            }
            // Preview controls and selection handle their own clicks; hit-testing
            // their synthetic text leaf would otherwise open the source editor.
            if preview_bounds.lock().expect("code preview bounds")
                .values().any(|bounds| bounds.contains(&event.position))
            {
                return;
            }
            if let Some((fold, _)) = fold_buttons.iter().find(|(_, bounds)| bounds.contains(&event.position)) {
                entity.update(cx, |state, cx| state.toggle_fold(*fold, cx));
                cx.stop_propagation();
                return;
            }
            // A table grip arms reorder drag (or opens the menu on click);
            // any other click closes an open menu.
            if !event.modifiers.shift
                && entity.update(cx, |state, cx| {
                    let hit = state.arm_table_line_drag(event.position, cx);
                    if !hit {
                        state.close_table_menu(cx);
                    }
                    hit
                })
            {
                let focus = entity.read(cx).focus_handle.clone();
                window.focus(&focus, cx);
                cx.stop_propagation();
                return;
            }
            if !in_editor && entity.read(cx).block_handle_at(event.position).is_none() {
                return;
            }
            // A task checkbox toggles without moving the caret or starting
            // a drag; nothing else handles this mouse-down.
            if !event.modifiers.shift
                && entity.update(cx, |state, cx| state.click_checkbox(event.position, cx))
            {
                cx.stop_propagation();
                return;
            }
            let mut activated_image = false;
            let mut moved_block_out = false;
            entity.update(cx, |state, cx| {
                let focus = state.focus_handle.clone();
                window.focus(&focus, cx);
                if (secondary_modifier().is_subset_of(&event.modifiers)
                    || state.footnote_link_at(event.position))
                    && state.follow_link_at(event.position, cx)
                {
                    return;
                }
                if !event.modifiers.shift
                    && event.click_count == 2
                    && state.activate_image_at(event.position, cx)
                {
                    activated_image = true;
                    return;
                }
                if !event.modifiers.shift
                    && event.click_count >= 2
                    && let Some(block) = state.block_handle_at(event.position)
                    && state.columns_of_block(block).is_some()
                {
                    state.move_block_out_of_column(block, cx);
                    moved_block_out = true;
                    return;
                }
                state.dragging = true;
                if !event.modifiers.shift {
                    state.arm_block_drag(event.position);
                    if event.click_count == 1
                        && state.block_drag.is_none()
                        && state.is_blank_at(event.position)
                    {
                        state.arm_inner_marquee(event.position);
                    }
                }
                state.mouse_at(event.position, event.modifiers.shift, cx);
                if !event.modifiers.shift && event.click_count >= 2 {
                    state.select_unit(event.click_count >= 3, cx);
                }
            });
            if activated_image || moved_block_out {
                cx.stop_propagation();
            }
        });
        let entity = self.state.clone();
        let moving_bodies = self.fold_body_bounds.clone();
        let hitbox = prepaint.hitbox.clone();
        let grip_hitbox = prepaint.grip_hitbox.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            // A host gutter or outer blank-space marquee sits outside the editor.
            // Continue tracking in capture phase so pointer movement anywhere works.
            if phase == DispatchPhase::Capture && event.pressed_button == Some(MouseButton::Left) {
                if entity.read(cx).is_column_resizing() {
                    if entity.update(cx, |state, cx| state.move_column_resize(event.position, cx)) {
                        window.refresh();
                    }
                    return;
                }
                if entity.read(cx).is_image_resizing() {
                    if entity.update(cx, |state, cx| state.move_image_resize(event.position, cx)) {
                        window.refresh();
                    }
                    return;
                }
                if entity.read(cx).table_line_drag.is_some() {
                    if entity.update(cx, |state, cx| state.move_table_line_drag(event.position, cx)) {
                        window.refresh();
                    }
                    return;
                }
                if entity.read(cx).block_drag.is_some() {
                    let handled = entity.update(cx, |state, cx| {
                        let was_dragging = state.is_block_dragging();
                        let moved = state.block_drag_to(event.position, cx);
                        if moved && !was_dragging {
                            window.focus(&state.focus_handle, cx);
                        }
                        moved
                    });
                    if handled {
                        window.refresh();
                    }
                } else if entity.read(cx).has_marquee() {
                    let handled = entity.update(cx, |state, cx| {
                        let was_active = state.is_marquee_active();
                        let moved = state.update_marquee(event.position, cx);
                        if moved && !was_active && state.is_marquee_active() {
                            window.focus(&state.focus_handle, cx);
                        }
                        moved
                    });
                    if handled {
                        window.refresh();
                    }
                }
            }
            if phase != DispatchPhase::Bubble {
                return;
            }
            if event.pressed_button.is_none() {
                let in_editor = hitbox.is_hovered(window);
                let in_grip = grip_hitbox.is_hovered(window);
                if in_editor {
                    entity.update(cx, |state, cx| {
                        state.hover_at(
                            event.position,
                            secondary_modifier().is_subset_of(&event.modifiers),
                            cx,
                        )
                    });
                } else if in_grip {
                    entity.update(cx, |state, cx| {
                        state.clear_inline_hover(cx);
                        state.hover_table(event.position, cx);
                    });
                } else {
                    entity.update(cx, |state, cx| state.clear_hover(cx));
                }
                return;
            }
            if event.pressed_button != Some(MouseButton::Left) {
                return;
            }
            entity.update(cx, |state, cx| {
                if state.move_column_resize(event.position, cx)
                    || state.move_image_resize(event.position, cx)
                    || state.is_block_dragging()
                    || state.has_marquee()
                {
                    return;
                }
                if state.dragging && !moving_bodies.lock().expect("moving fold bounds").values()
                    .any(|bounds| bounds.contains(&event.position))
                {
                    state.mouse_at(event.position, true, cx);
                }
            });
        });
        for (block, rect, color) in highlight_rects {
            let mask = frame
                .borrow()
                .table_viewport_for_block(block)
                .map(|bounds| ContentMask { bounds });
            window.with_content_mask(mask, |window| {
                window.paint_quad(fill(rect, color));
            });
        }
        child.paint(window, cx);

        let frame = frame.borrow();
        let style = &self.style;
        let state_ref = self.state.read(cx);
        // Two-step armed deletion outline ring (shows exact structure next Backspace/Delete removes).
        if let Some(armed) = &state_ref.armed_delete {
            let theme = gpui_kit::base::Theme::global(cx);
            let danger = theme.tokens.colors.destructive;
            match &armed.target {
                crate::support::ArmedTarget::InlineSpan { block, range }
                | crate::support::ArmedTarget::EmptyPair { block, range } => {
                    if let Some(leaf) = frame.leaf(*block) {
                        let mask = frame
                            .table_viewport_for_block(*block)
                            .map(|bounds| ContentMask { bounds });
                        let rects = if let Some(atom_rect) = leaf.atom_bounds(range.start)
                            && range.len() == super::inline::ATOM_CHAR.len_utf8()
                        {
                            vec![atom_rect]
                        } else {
                            leaf.range_rects(range.clone())
                        };
                        window.with_content_mask(mask, |window| {
                            for rect in rects {
                                let ring = Bounds::new(
                                    point(rect.origin.x - px(2.5), rect.origin.y - px(1.5)),
                                    size(rect.size.width + px(5.), rect.size.height + px(3.)),
                                );
                                window.paint_quad(gpui::quad(
                                    ring,
                                    px(4.),
                                    danger.opacity(0.09),
                                    px(1.5),
                                    danger.opacity(0.78),
                                    gpui::BorderStyle::Solid,
                                ));
                            }
                        });
                    }
                }
                crate::support::ArmedTarget::AdjacentBlock { block } => {
                    if let Some(leaf) = frame.leaf(*block) {
                        let b = leaf.bounds();
                        let ring = Bounds::new(
                            point(b.origin.x - px(4.), b.origin.y - px(3.)),
                            size(b.size.width + px(8.), b.size.height + px(6.)),
                        );
                        window.paint_quad(gpui::quad(
                            ring,
                            px(6.),
                            danger.opacity(0.08),
                            px(1.5),
                            danger.opacity(0.78),
                            gpui::BorderStyle::Solid,
                        ));
                    }
                }
            }
        }
        // Directional edit pulse sweep (Undo right-to-left, Redo/Paste left-to-right).
        if !cx.reduce_motion()
            && let Some(pulse) = &state_ref.edit_pulse
            && !pulse.is_finished()
        {
            let alpha = pulse.alpha();
            let sweep = pulse.sweep();
            if alpha > 0.004 {
                let theme = gpui_kit::base::Theme::global(cx);
                let accent = theme.tokens.colors.primary;
                let mut rows: Vec<(Bounds<Pixels>, Option<ContentMask<Pixels>>)> = Vec::new();
                for (block, range) in &pulse.spans {
                    let Some(leaf) = frame.leaf(*block) else {
                        continue;
                    };
                    let mask = frame
                        .table_viewport_for_block(*block)
                        .map(|bounds| ContentMask { bounds });
                    for rect in leaf.range_rects(range.clone()) {
                        rows.push((rect, mask.clone()));
                    }
                }
                let total_w: f32 = rows.iter().map(|(r, _)| f32::from(r.size.width)).sum();
                if total_w > 0.0 {
                    let mut remaining = total_w * sweep;
                    let backward = pulse.direction == crate::support::PulseDirection::Backward;
                    let indices: Vec<usize> = if backward {
                        (0..rows.len()).rev().collect()
                    } else {
                        (0..rows.len()).collect()
                    };
                    for ix in indices {
                        if remaining <= 0.0 {
                            break;
                        }
                        let (mut r, mask) = rows[ix].clone();
                        let rw = f32::from(r.size.width);
                        let w = rw.min(remaining);
                        if backward {
                            r.origin.x += px(rw - w);
                        }
                        r.size.width = px(w);
                        remaining -= w;
                        let bg_rect = Bounds::new(
                            point(r.origin.x - px(2.), r.origin.y - px(1.)),
                            size(r.size.width + px(4.), r.size.height + px(2.)),
                        );
                        let underline = Bounds::new(
                            point(r.origin.x, r.bottom() + px(0.5)),
                            size(r.size.width, px(1.5)),
                        );
                        window.with_content_mask(mask, |window| {
                            window.paint_quad(
                                fill(bg_rect, accent.opacity(0.18 * alpha)).corner_radii(px(3.)),
                            );
                            window.paint_quad(
                                fill(underline, accent.opacity(0.55 * alpha)).corner_radii(px(0.75)),
                            );
                        });
                    }
                }
                window.request_animation_frame();
            }
        }
        // Draw against the new layout so line wrapping and hit testing settle
        // immediately. A code-line Tab leaves the leaf's column unchanged.
        if !cx.reduce_motion()
            && let Some(motion) = &state_ref.list_indent_motion
            && let Some(leaf) = frame.leaf(motion.leaf)
            && let Some(content) = frame.content
        {
            let t = cx.background_executor().now().saturating_duration_since(motion.started_at)
                .as_secs_f32() / super::state::ListIndentMotion::DURATION.as_secs_f32();
            let target = leaf.bounds();
            let from = content.left() + motion.from;
            let travel = target.left() - from;
            if t < 1. && travel.abs() > px(1.) {
                let slide = gpui_kit::base::animation::ease_in_out_cubic((t / 0.75).min(1.));
                let x = from + travel * slide - px(6.);
                let opacity = 0.72 * (1. - t.powi(3));
                let height = leaf.line_height().min(px(18.));
                let guide = Bounds::new(point(x, target.top() + px(2.)), size(px(3.), height));
                let accent = gpui_kit::base::Theme::global(cx).tokens.colors.primary;
                window.paint_quad(fill(guide, accent.opacity(opacity)).corner_radii(px(1.5)));
                window.request_animation_frame();
            }
        }
        let resizing_image = state_ref.is_image_resizing();
        if let Some((_, image, both, active_ring)) = state_ref.active_image_for_grips() {
            let theme = gpui_kit::base::Theme::global(cx);
            let colors = &theme.tokens.colors;
            if active_ring {
                window.paint_quad(gpui::quad(
                    image,
                    px(4.),
                    colors.surface.opacity(0.),
                    px(1.5),
                    colors.primary.opacity(if resizing_image { 0.9 } else { 0.65 }),
                    gpui::BorderStyle::Solid,
                ));
            }
            for (side, grip) in BlockEditorState::image_resize_grips(image, both) {
                let lit = state_ref.image_resize_grip_active(side);
                let fill_color = if lit {
                    colors.primary
                } else {
                    colors.surface.opacity(0.92)
                };
                let border_color = if lit {
                    colors.primary
                } else {
                    colors.border
                };
                window.paint_quad(gpui::quad(
                    grip,
                    px(3.),
                    fill_color,
                    px(1.),
                    border_color,
                    gpui::BorderStyle::Solid,
                ));
            }
        }
        let _ = state_ref;
        if resizing_image {
            window.set_cursor_style(CursorStyle::ResizeLeftRight, &prepaint.hitbox);
        }
        for handle in &prepaint.image_handles {
            window.set_cursor_style(CursorStyle::ResizeLeftRight, handle);
        }
        // Atomic content is painted before this overlay. Keep it translucent,
        // and let whole-block selection paint once instead of stacking two fills.
        if !dragging_block && selected_area.is_none() {
            for bounds in selected_atoms {
                window.paint_quad(fill(bounds, style.selection().opacity(0.12)));
            }
        }
        // Block handle: a grip in the left edge of the hovered table or code
        // block; clicking the edge node-selects it (`block_handle_at`).
        let mouse = window.mouse_position();
        // Tables use the corner handle below instead.
        let hovered = frame
            .leaves
            .iter()
            .filter(|l| state_plain(&self.state, l.info.block, cx))
            .map(|l| l.bounds())
            .find(|b| {
                mouse.y >= b.top()
                    && mouse.y < b.bottom()
                    && mouse.x >= b.left() - px(24.)
                    && mouse.x < b.right()
            });
        if !dragging_block && let Some(b) = hovered {
            let grip = Bounds::new(
                point(b.left() - px(14.), b.top() + px(2.)),
                size(px(4.), px(16.).min(b.size.height)),
            );
            window.paint_quad(fill(grip, style.caret().opacity(0.35)).corner_radii(px(2.)));
        }
        // Table grips (D20): only for the hovered column / row, or the
        // line whose menu is open.
        for (table, line, grip) in grips.into_iter().filter(|_| !dragging_block) {
            let open = menu_line == Some((table, line));
            let alpha = if open { 0.8 } else { 0.35 };
            window.paint_quad(fill(grip, style.caret().opacity(alpha)).corner_radii(px(2.)));
        }
        // Dashed `+` insertion areas around & between table lines, subtle active
        // row/column highlight (no text selection), and quiet drag-reorder veil + drop line.
        if !dragging_block {
            let theme = gpui_kit::base::Theme::global(cx);
            let colors = &theme.tokens.colors;
            let state_ref = self.state.read(cx);
            if let Some(highlight) = state_ref.highlighted_table_line_bounds() {
                window.paint_quad(fill(highlight, colors.primary.opacity(0.08)));
            }
            for area in state_ref.table_add_areas_at(mouse) {
                let lit = state_ref.table_add_hover == Some((area.table, area.kind));
                if let Some(guide) = area.guide {
                    window.paint_quad(fill(
                        guide,
                        colors.primary.opacity(if lit { 0.85 } else { 0.45 }),
                    ));
                }
                let bg = if lit {
                    colors.primary.opacity(0.14)
                } else {
                    colors.surface.opacity(0.65)
                };
                let border = if lit {
                    colors.primary
                } else {
                    colors.border
                };
                let radius = if area.compact { px(4.) } else { px(9.) };
                if !area.compact {
                    // Opaque backing keeps the table bottom border and guide
                    // hairline from showing through the centered pill label.
                    window.paint_quad(fill(area.bounds, colors.surface).corner_radii(radius));
                }
                window.paint_quad(gpui::quad(
                    area.bounds,
                    radius,
                    bg,
                    px(1.),
                    border,
                    gpui::BorderStyle::Dashed,
                ));
            }
            if let Some((veil, _)) = state_ref.table_line_drag_visuals() {
                let (lift, lift_anim) = state_ref.table_line_drag_lift(cx.reduce_motion());
                if lift_anim {
                    window.request_animation_frame();
                }
                let lift = lift.clamp(0., 1.);
                window.paint_quad(fill(veil, colors.primary.opacity(0.06 * lift)));
                window.paint_quad(fill(veil, colors.surface.opacity(0.60 * lift)));
            }
            if let Some(Some((_, target_bounds, remaining))) =
                state_ref.table_line_settle_card(cx.reduce_motion())
            {
                window.paint_quad(fill(target_bounds, colors.surface.opacity(0.62 * remaining)));
            }
            let line_dragging = state_ref.table_line_drag.as_ref().is_some_and(|d| d.active);
            let grip_hover = state_ref.grip_hover;
            let _ = state_ref;
            for handle in &prepaint.table_add_handles {
                window.set_cursor_style(CursorStyle::PointingHand, handle);
            }
            if line_dragging {
                window.set_cursor_style(folio_ui::REORDER_DRAG_CURSOR, &prepaint.grip_hitbox);
            } else if grip_hover {
                window.set_cursor_style(folio_ui::REORDER_HOVER_CURSOR, &prepaint.grip_hitbox);
            }
        }
        if !dragging_block && let Some(area) = selected_area {
            let theme = gpui_kit::base::Theme::global(cx);
            let colors = &theme.tokens.colors;
            let area = Bounds::from_corners(
                point(area.left() - px(6.), area.top() - px(4.)),
                point(area.right() + px(6.), area.bottom() + px(4.)),
            );
            window.paint_quad(
                fill(area, colors.primary.opacity(0.16)).corner_radii(px(6.)),
            );
        }
        if let Some(rect) = marquee_rect {
            let theme = gpui_kit::base::Theme::global(cx);
            let colors = &theme.tokens.colors;
            window.paint_quad(
                fill(rect, colors.surface_foreground.opacity(0.10)).corner_radii(px(2.)),
            );
        }
        if drag_needs_autoscroll {
            let entity = self.state.clone();
            window.on_next_frame(move |window, cx| {
                entity.update(cx, |state, cx| state.step_drag_autoscroll(cx));
                window.refresh();
            });
        }
        // Dragged list items fade via per-item opacity inside the list chunk renderer.
        if let Some((block, range)) = marked
            && let Some(leaf) = frame.leaf(block)
        {
            let a = leaf.caret_point(range.start);
            let b = leaf.caret_point(range.end);
            let thickness = style.caret_width();
            let underline = Bounds::new(
                point(a.x, a.y + leaf.line_height() - thickness),
                size((b.x - a.x).max(thickness), thickness),
            );
            let mask = frame
                .table_viewport_for_block(block)
                .map(|bounds| ContentMask { bounds });
            window.with_content_mask(mask, |window| {
                window.paint_quad(fill(underline, style.composition_underline()));
            });
        }
        if show_caret
            && let Some(pos) = caret
            && let Some(b) = frame.caret_bounds(pos, style.caret_width())
        {
            let mask = frame
                .table_viewport_for_block(pos.block)
                .map(|bounds| ContentMask { bounds });
            // Whole device pixels, like the input caret: a 1px line at a
            // fractional x would blur over two pixels.
            let scale = window.scale_factor();
            let mut b = crate::support::snap_caret_to_device_pixels(b, scale);
            b.size.width += px(1.) / scale;
            window.with_content_mask(mask, |window| {
                window.paint_quad(fill(b, style.caret()));
            });
        }
        if !cx.has_active_drag() && self.state.read(cx).external_text_drop_target.is_some() {
            self.state
                .update(cx, |state, _| state.external_text_drop_target = None);
        }
        let external_text_caret = cx.has_active_drag().then(|| {
            match self.state.read(cx).external_text_drop_target {
                Some(super::state::ExternalTextDropTarget::Inline(pos)) => Some(pos),
                _ => None,
            }
        }).flatten();
        if let Some(pos) = external_text_caret
            && let Some(b) = frame.caret_bounds(pos, px(2.))
        {
            let theme = gpui_kit::base::Theme::global(cx);
            let mask = frame
                .table_viewport_for_block(pos.block)
                .map(|bounds| ContentMask { bounds });
            let b = crate::support::snap_caret_to_device_pixels(b, window.scale_factor());
            window.with_content_mask(mask, |window| {
                window.paint_quad(fill(b, theme.tokens.colors.primary));
            });
        }
        drop(frame);

        // Keep MouseUpEvent after child.paint so drag state still clears even
        // when a child click handler calls stop_propagation().
        let entity = self.state.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if event.button != MouseButton::Left {
                return;
            }
            if phase == DispatchPhase::Capture && entity.read(cx).block_drag.is_some() {
                // Keep the active flag visible to the host's click handler until dispatch ends.
                let entity = entity.clone();
                let position = event.position;
                window.defer(cx, move |window, cx| {
                    entity.update(cx, |state, cx| state.finish_block_drag(position, cx));
                    window.refresh();
                });
            }
            if phase == DispatchPhase::Capture && entity.read(cx).has_marquee() {
                let entity = entity.clone();
                let position = event.position;
                window.defer(cx, move |window, cx| {
                    entity.update(cx, |state, cx| state.finish_marquee(position, cx));
                    window.refresh();
                });
            }
            if phase == DispatchPhase::Capture && entity.read(cx).is_column_resizing() {
                entity.update(cx, |state, cx| {
                    state.finish_column_resize(cx);
                });
            }
            if phase == DispatchPhase::Capture && entity.read(cx).is_image_resizing() {
                entity.update(cx, |state, cx| {
                    state.finish_image_resize(event.position, cx);
                });
            }
            if phase == DispatchPhase::Capture && entity.read(cx).table_line_drag.is_some() {
                entity.update(cx, |state, cx| {
                    state.finish_table_line_drag(cx);
                });
            }
            if phase == DispatchPhase::Bubble {
                entity.update(cx, |state, cx| {
                    state.finish_column_resize(cx);
                    state.finish_image_resize(event.position, cx);
                    state.finish_table_line_drag(cx);
                    let was_dragging = std::mem::take(&mut state.dragging);
                    if was_dragging && !state.selection_ranges().is_empty() {
                        state.selection_by_pointer = true;
                        cx.emit(BlockEditorEvent::SelectionChanged);
                        cx.notify();
                    }
                });
            }
        });
    }
}

fn state_plain(state: &Entity<BlockEditorState>, block: BlockId, cx: &App) -> bool {
    state.read(cx).model.doc.plain(block).is_some()
}
