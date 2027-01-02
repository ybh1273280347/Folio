use std::{collections::HashMap, sync::{Arc, Mutex}};

use gpui::{
    AnyElement, App, ClipboardItem, Entity, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, Styled, Window, canvas, div, px,
};
use gpui_kit::{
    assets::IconName,
    base::text::{
        editor_host::{CodeBlock, ImageNode},
        MarkdownExtensions, MarkdownNode,
    },
    component::{button::{Button, ButtonVariants}, ActiveTheme as _, Icon},
};

use crate::{BlockEditorState, BlockId};

pub(crate) const NAME: &str = "editor-code-preview";
pub(crate) const IMAGE_EMBED_NAME: &str = "editor-image-embed";
pub(crate) type BoundsMap = Arc<Mutex<HashMap<BlockId, gpui::Bounds<gpui::Pixels>>>>;
pub(crate) type Renderer = Arc<dyn Fn(BlockId, u64, &CodeBlock, bool, &mut Window, &mut App) -> AnyElement + Send + Sync>;
pub(crate) type ImageEmbedMatcher = Arc<dyn Fn(&ImageNode) -> bool + Send + Sync>;
pub(crate) type ImageEmbedRenderer = Arc<dyn Fn(BlockId, &ImageNode, bool, &mut Window, &mut App) -> AnyElement + Send + Sync>;

#[derive(Clone)]
pub(crate) struct Registration {
    pub(crate) language: SharedString,
    pub(crate) label: SharedString,
    pub(crate) show_toolbar: bool,
    pub(crate) hide_source: bool,
    pub(crate) renderer: Renderer,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Display {
    Block,
    Inline,
    Document,
}

pub(crate) struct Data {
    pub(crate) state: Entity<BlockEditorState>,
    pub(crate) block: BlockId,
    pub(crate) revision: u64,
    pub(crate) code: CodeBlock,
    pub(crate) label: SharedString,
    pub(crate) show_toolbar: bool,
    pub(crate) hide_source: bool,
    pub(crate) renderer: Renderer,
    pub(crate) bounds: Option<BoundsMap>,
    pub(crate) display: Display,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn node(
    state: Entity<BlockEditorState>,
    block: BlockId,
    revision: u64,
    code: CodeBlock,
    label: SharedString,
    show_toolbar: bool,
    hide_source: bool,
    renderer: Renderer,
    bounds: Option<BoundsMap>,
    display: Display,
) -> MarkdownNode {
    let text = if display == Display::Inline { SharedString::default() } else { code.code() };
    let a11y_label = label.clone();
    MarkdownNode::new(
        NAME,
        Data {
            state,
            block,
            revision,
            code,
            label,
            show_toolbar,
            hide_source,
            renderer,
            bounds,
            display,
        },
    )
    .text(text)
    .accessibility_label(a11y_label)
}

pub(crate) fn render_frontmatter_surface(
    state: Entity<BlockEditorState>,
    block: BlockId,
    revision: u64,
    code: CodeBlock,
    renderer: Renderer,
    bounds: Option<BoundsMap>,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Div {
    let chart = (renderer)(block, revision, &code, false, window, cx);
    let click_state = state.clone();
    div()
        .w_full()
        .child(
            div()
                .id(("editor-code-preview", block.as_u64() as usize))
                .relative()
                .w_full()
                .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    cx.stop_propagation();
                    click_state.update(cx, |state, cx| {
                        state.focus(window, cx);
                        state.select_code_preview(block, event.modifiers.shift, cx);
                    });
                })
                .child(chart)
                .child(
                    canvas(
                        move |area, _, _| {
                            if let Some(bounds) = &bounds {
                                bounds.lock().expect("code preview bounds").insert(block, area);
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                ),
        )
}

pub(crate) struct ImageEmbedData {
    pub(crate) state: Entity<BlockEditorState>,
    pub(crate) block: BlockId,
    pub(crate) image: ImageNode,
    pub(crate) renderer: ImageEmbedRenderer,
    pub(crate) bounds: Option<BoundsMap>,
    pub(crate) interactive: bool,
}

pub(crate) fn image_embed_node(
    state: Entity<BlockEditorState>,
    block: BlockId,
    image: ImageNode,
    renderer: ImageEmbedRenderer,
    bounds: Option<BoundsMap>,
    interactive: bool,
) -> MarkdownNode {
    let label = image
        .alt
        .clone()
        .filter(|a| !a.trim().is_empty())
        .unwrap_or_else(|| image.url.to_string().into());
    MarkdownNode::new(
        IMAGE_EMBED_NAME,
        ImageEmbedData {
            state,
            block,
            image,
            renderer,
            bounds,
            interactive,
        },
    )
    .text(SharedString::default())
    .accessibility_label(label)
}

pub(crate) fn register_renderer(extensions: &mut MarkdownExtensions) {
    *extensions = std::mem::take(extensions)
        .block_renderer(NAME, |node, window, cx| {
            let data = node.data::<Data>().expect("editor code preview data");
            render(data, window, cx)
        })
        .block_renderer(IMAGE_EMBED_NAME, |node, window, cx| {
            let data = node.data::<ImageEmbedData>().expect("editor image embed data");
            render_image_embed(data, window, cx)
        });
}

fn render_image_embed(data: &ImageEmbedData, window: &mut Window, cx: &mut App) -> AnyElement {
    let content = (data.renderer)(data.block, &data.image, data.interactive, window, cx);
    if !data.interactive {
        return div().w_full().child(content).into_any_element();
    }
    let state = data.state.clone();
    let block = data.block;
    let bounds = data.bounds.clone();
    div()
        .id(("editor-image-embed", block.as_u64() as usize))
        .relative()
        .w_full()
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            cx.stop_propagation();
            state.update(cx, |state, cx| {
                state.focus(window, cx);
                state.select_code_preview(block, event.modifiers.shift, cx);
            });
        })
        .child(content)
        .child(
            canvas(
                move |area, _, _| {
                    if let Some(bounds) = &bounds {
                        bounds.lock().expect("image embed bounds").insert(block, area);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .into_any_element()
}

fn render(data: &Data, window: &mut Window, cx: &mut App) -> AnyElement {
    let chart = (data.renderer)(
        data.block, data.revision, &data.code, data.display != Display::Document, window, cx,
    );
    if data.display == Display::Inline {
        // The source already reports this block's caret geometry. The diagram
        // only consumes its own clicks so the editor doesn't hit-test them as text.
        return div()
            .id(("editor-code-preview-inline", data.block.as_u64() as usize))
            .w_full()
            .border_t_1()
            .border_color(cx.theme().divider.opacity(0.5))
            .p_2()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(chart)
            .into_any_element();
    }
    let show_toolbar = data.display == Display::Block && data.show_toolbar;
    let block = data.block;
    let chart = div().relative().w_full().child(chart);
    let bounds = data.bounds.clone();

    let state = data.state.clone();
    let readonly = state.read(cx).is_readonly();
    let toolbar = if show_toolbar {
        let edit_state = state.clone();
        let copy_state = state.clone();
        let mut actions = div().flex().items_center().gap(px(4.));
        if !readonly {
            actions = actions.child(folio_ui::with_folio_tooltip(
                ("editor-code-preview-edit-tip", block.as_u64() as usize),
                "md-code-tools",
                "编辑源码",
                Button::new(("editor-code-preview-edit", block.as_u64() as usize))
                    .ghost()
                    .compact()
                    .w(px(28.))
                    .h(px(28.))
                    .icon(Icon::new(IconName::PencilLine).w(px(14.)).h(px(14.)))
                    .accessibility_label("编辑源码")
                    .on_click(move |_, window, cx| {
                        edit_state.update(cx, |state, cx| {
                            state.focus(window, cx);
                            state.enter_code_preview_source(block, cx);
                        });
                    }),
            ));
        }
        actions = actions.child(folio_ui::with_folio_tooltip(
            ("editor-code-preview-copy-tip", block.as_u64() as usize),
            "md-code-tools",
            "复制源码",
            Button::new(("editor-code-preview-copy", block.as_u64() as usize))
                .ghost()
                .compact()
                .w(px(28.))
                .h(px(28.))
                .icon(Icon::new(IconName::Copy).w(px(14.)).h(px(14.)))
                .accessibility_label("复制源码")
                .on_click(move |_, _, cx| {
                    let code = copy_state.read(cx).model().document().block(block)
                        .and_then(|block| block.text())
                        .map(str::to_owned)
                        .expect("rendered preview retains its code text");
                    cx.write_to_clipboard(ClipboardItem::new_string(code));
                }),
        ));
        if state.read(cx).content_folding {
            actions = actions.child(super::element::content_fold_button(&state, block, "代码块", window, cx));
        }
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(8.))
            .h(px(32.))
            .bg(cx.theme().popover.opacity(0.35))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().text_size(px(12.)).child(data.label.clone()))
            .child(actions)
            .into_any_element()
    } else {
        div().into_any_element()
    };

    let state = data.state.clone();
    let double_click_edits = !show_toolbar && !data.hide_source;
    div()
        .id(("editor-code-preview", block.as_u64() as usize))
        .relative()
        .w_full()
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            cx.stop_propagation();
            state.update(cx, |state, cx| {
                state.focus(window, cx);
                if double_click_edits && event.click_count >= 2 && !state.is_readonly() {
                    state.enter_code_preview_source(block, cx);
                } else {
                    state.select_code_preview(block, event.modifiers.shift, cx);
                }
            });
        })
        .child(toolbar)
        .child(chart)
        .child(
            canvas(
                move |area, _, _| {
                    if let Some(bounds) = &bounds {
                        bounds.lock().expect("code preview bounds").insert(block, area);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .into_any_element()
}
