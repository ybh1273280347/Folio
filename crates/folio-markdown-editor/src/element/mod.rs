//! BlockEditor view (design §7).

mod render;
mod root;
mod shift;
mod surfaces;

pub(crate) use surfaces::{content_fold_button, content_fold_button_sized};
use root::{EditorRoot, LeafBackgrounds};
use shift::{DRAG_SETTLE_GLOW_MS, DragSettleShift, RippleOffsetShift, WindowPositioned};
use surfaces::*;

use crate::{
    ImagePolicy, code_ui, command, cull, document, frame, html_table, inline, kind, projection,
    state, style, table, table_ui,
};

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
pub(super) type SurfaceHighlights =
    Arc<Mutex<HashMap<BlockId, Vec<(BlockId, Bounds<Pixels>, Hsla)>>>>;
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
            matches!(
                node.name(),
                code_preview::NAME | code_preview::IMAGE_EMBED_NAME | super::html_table::NAME
            )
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
            None,
            &theme,
            context.style().paragraph_gap(),
            editor_state.model.doc.blocks.keys().copied(),
        );
        register_style_surfaces(
            &mut extensions,
            editor_state,
            None,
            &theme,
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
                let caption_meta = (!placeholder_mode && !editor_state.is_standalone_image_embed(id))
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
                                    (!placeholder_mode
                                        && !editor_state.is_standalone_image_embed(child_id))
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