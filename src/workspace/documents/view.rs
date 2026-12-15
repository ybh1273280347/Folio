//! Editor and tab views of the document state.

use super::{OpenDocument, PaneKey, Workspace};
use crate::{
    files, markdown::MarkdownPane, model::AppSettings, pdf::PdfPane, theme::color as rgb,
    ui::{FolioContextMenuExt, FolioDropdownMenuExt, FolioMenuItem},
};
use crate::workspace::{MUTED, button, panels::RightPanelView};
use gpui_kit::{
    assets::IconName, base::StyledExt,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::{Editor, EditorState},
    },
    prelude::FluentBuilder, *,
};
use std::{cell::Cell, path::Path, rc::Rc, time::Instant};

fn mix_color(base: u32, tint: u32, weight: f32) -> Rgba {
    let weight = weight.clamp(0.0, 1.0);
    let channel = |shift: u32| {
        let base = ((base >> shift) & 0xff) as f32;
        let tint = ((tint >> shift) & 0xff) as f32;
        (base + (tint - base) * weight) / 255.0
    };
    Rgba {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a: 1.0,
    }
}

pub(super) fn markdown_toolbar_actions(
    mut bar: Div,
    pane: &Entity<MarkdownPane>,
    annotations_id: impl Into<ElementId>,
    copy_id: impl Into<ElementId>,
    source_id: impl Into<ElementId>,
    palette: crate::theme::Palette,
    cx: &App,
) -> Div {
    let count = pane.read(cx).annotation_count();
    if count > 0 {
        let drawer_pane = pane.clone();
        bar = bar.child(
            div()
                .id(annotations_id)
                .px_2p5()
                .h(px(24.))
                .rounded_full()
                .bg(rgb(0xfef9c3))
                .border_1()
                .border_color(rgb(0xfde047))
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(0xfef08a)))
                .active(|s| s.bg(rgb(0xfde047)))
                .text_size(px(12.))
                .text_color(rgb(0x854d0e))
                .child(crate::ui::icon(IconName::MessageSquareText).size(px(14.)))
                .child(format!("{count}"))
                .on_click(move |_, _, cx| {
                    drawer_pane.update(cx, |pane, cx| pane.toggle_annotations_drawer(cx));
                }),
        );
    }
    let is_source = pane.read(cx).is_source();
    let copy_pane = pane.clone();
    let source_pane = pane.clone();
    bar.child(crate::ui::copy_document_button(copy_id, move |cx| copy_pane.read(cx).source_text(cx)))
        .child(
            Button::new(source_id)
                .ghost()
                .compact()
                .with_size(px(16.))
                .w(px(26.))
                .h(px(26.))
                .rounded(px(6.))
                .when(is_source, |b| b.bg(gpui_kit::rgb(palette.selection)))
                .icon(crate::ui::icon(IconName::CodeXml).size(px(15.)))
                .tooltip(if is_source {
                    crate::i18n::workspace::TOOLTIP_SWITCH_WYSIWYG.get()
                } else {
                    crate::i18n::workspace::TOOLTIP_SWITCH_SOURCE.get()
                })
                .on_click(move |_, window, cx| {
                    source_pane.update(cx, |pane, cx| pane.toggle_source(window, cx));
                }),
        )
}

pub(super) fn pdf_toolbar_actions(
    bar: Div,
    pane: &Entity<PdfPane>,
    search_id: impl Into<ElementId>,
    annotations_id: impl Into<ElementId>,
    palette: crate::theme::Palette,
    cx: &mut Context<Workspace>,
) -> Div {
    let search_open = pane.read(cx).is_search_open(cx);
    let ann_open = pane.read(cx).is_annotations_open();
    let count = pane.read(cx).annotation_note_count();
    let search_pane = pane.clone();
    let ann_pane = pane.clone();
    let ann_button = if count > 0 {
        div()
            .id(annotations_id)
            .px_2p5()
            .h(px(24.))
            .rounded_full()
            .bg(if ann_open {
                gpui_kit::rgb(palette.selection)
            } else {
                rgb(0xfef9c3)
            })
            .border_1()
            .border_color(if ann_open {
                gpui_kit::rgb(palette.accent)
            } else {
                rgb(0xfde047)
            })
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0xfef08a)))
            .active(|s| s.bg(rgb(0xfde047)))
            .text_size(px(12.))
            .text_color(rgb(0x854d0e))
            .child(crate::ui::icon(IconName::MessageSquareText).size(px(14.)))
            .child(format!("{count}"))
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new("PDF 批注").build(window, cx)
            })
            .on_click(cx.listener(move |_, _, _, cx| {
                ann_pane.update(cx, |pane, cx| pane.toggle_annotations_drawer(cx));
                cx.notify();
            }))
            .into_any_element()
    } else {
        Button::new(annotations_id)
            .ghost()
            .compact()
            .with_size(px(16.))
            .w(px(26.))
            .h(px(26.))
            .rounded(px(6.))
            .when(ann_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
            .icon(crate::ui::icon(IconName::MessageSquareText).size(px(15.)))
            .tooltip("PDF 批注")
            .on_click(cx.listener(move |_, _, _, cx| {
                ann_pane.update(cx, |pane, cx| pane.toggle_annotations_drawer(cx));
                cx.notify();
            }))
            .into_any_element()
    };

    bar.child(
        Button::new(search_id)
            .ghost()
            .compact()
            .with_size(px(16.))
            .w(px(26.))
            .h(px(26.))
            .rounded(px(6.))
            .when(search_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
            .icon(crate::ui::icon(IconName::Search).size(px(15.)))
            .tooltip("查找 (Ctrl+F)")
            .on_click(cx.listener(move |_, _, window, cx| {
                search_pane.update(cx, |pane, cx| pane.toggle_search(window, cx));
                cx.notify();
            })),
    )
    .child(ann_button)
}

impl Workspace {
    fn render_editor_tab_bar(
        &self,
        show_background: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg_alpha = |hex: u32, alpha: f32| -> Rgba {
            let r = ((hex >> 16) & 0xff) as f32 / 255.0;
            let g = ((hex >> 8) & 0xff) as f32 / 255.0;
            let b = (hex & 0xff) as f32 / 255.0;
            Rgba { r, g, b, a: alpha }
        };
        let palette = crate::theme::palette();
        let trash_open = self.trash.is_open();
        let graph_open = self.graph.is_open();
        let database_open = self.database.is_open();
        let special_open = trash_open || graph_open || database_open;
        let active_tab_bg = gpui_kit::rgb(palette.selection);
        let mut bar = div()
            .h(px(crate::ui::PANE_HEADER_HEIGHT))
            .px_2()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1()
            .when(!show_background, |bar| {
                bar.bg(gpui_kit::rgb(palette.surface)).when(!self.zen_mode, |bar| {
                    bar.rounded_tl(px(crate::workspace::CANVAS_RADIUS))
                        .rounded_tr(px(crate::workspace::CANVAS_RADIUS))
                })
            })
            .border_b_1()
            .border_color(gpui_kit::rgb(palette.border));

        if !special_open
            && let Some(md_pane) = self.documents.markdown_panes.get(&PaneKey::tab(&self.documents.active))
        {
            let outline_open = md_pane.read(cx).is_outline_open();
            let outline_pane = md_pane.clone();
            let hover_pane = md_pane.clone();
            bar = bar.child(
                div()
                    .id("md-tab-outline-hover")
                    .on_hover(move |hovered, _, cx| {
                        hover_pane.update(cx, |pane, cx| {
                            pane.on_outline_peek_trigger_hover(*hovered, cx);
                        });
                    })
                    .child(
                        Button::new("md-tab-outline")
                            .ghost()
                            .compact()
                            .with_size(px(16.))
                            .w(px(26.))
                            .h(px(26.))
                            .rounded(px(6.))
                            .when(outline_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
                            .icon(crate::ui::icon(IconName::ListTree).size(px(15.)))
                            .tooltip(if outline_open {
                                crate::i18n::workspace::TOOLTIP_COLLAPSE_OUTLINE.get()
                            } else {
                                crate::i18n::workspace::TOOLTIP_EXPAND_OUTLINE.get()
                            })
                            .on_click(move |_, window, cx| {
                                outline_pane.update(cx, |pane, cx| {
                                    pane.dismiss_outline_peek(cx);
                                    pane.toggle_outline(cx);
                                    if pane.is_outline_open() && !pane.is_focused(window, cx) {
                                        pane.focus(window, cx);
                                    }
                                });
                            }),
                    ),
            );
        } else if !special_open
            && let Some(pdf_pane) = self.documents.pdf_panes.get(&PaneKey::tab(&self.documents.active))
        {
            let outline_open = pdf_pane.read(cx).is_outline_open(cx);
            let outline_pane = pdf_pane.clone();
            bar = bar.child(
                Button::new("pdf-tab-outline")
                    .ghost()
                    .compact()
                    .with_size(px(16.))
                    .w(px(26.))
                    .h(px(26.))
                    .rounded(px(6.))
                    .when(outline_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
                    .icon(crate::ui::icon(IconName::ListTree).size(px(15.)))
                    .tooltip(if outline_open {
                        crate::i18n::workspace::TOOLTIP_COLLAPSE_OUTLINE.get()
                    } else {
                        crate::i18n::workspace::TOOLTIP_EXPAND_OUTLINE.get()
                    })
                    .on_click(cx.listener(move |_, _, window, cx| {
                        outline_pane.update(cx, |pane, cx| pane.toggle_outline(window, cx));
                        cx.notify();
                    })),
            );
        }

        if !special_open && !self.documents.tabs.is_empty() {
            bar = bar.child(
                Button::new("editor-tabs-more")
                    .ghost()
                    .compact()
                    .with_size(px(16.))
                    .w(px(26.))
                    .h(px(26.))
                    .rounded(px(6.))
                    .when(self.tab_more_open, |button| {
                        button.bg(gpui_kit::rgb(palette.selection))
                    })
                    .icon(crate::ui::icon(IconName::Ellipsis).size(px(15.)))
                    .tooltip("更多标签")
                    .on_click(cx.listener(|app, _, _, cx| app.toggle_tab_more(cx))),
            );
        }

        let tab_hover_bg = fg_alpha(palette.text, if palette.is_dark() { 0.08 } else { 0.06 });
        let max_tabs = if f32::from(window.viewport_size().width) >= 1150. {
            4
        } else if f32::from(window.viewport_size().width) >= 880. {
            3
        } else if f32::from(window.viewport_size().width) >= 660. {
            2
        } else {
            1
        };
        let visible_tabs = self.documents.recent_tabs(max_tabs);
        let indicator_path = visible_tabs
            .iter()
            .any(|path| path == &self.documents.active)
            .then(|| self.documents.active.clone());
        let selected_bounds = Rc::new(Cell::new(Bounds::default()));
        let selection_layer = indicator_path.clone().map(|selected| {
            let visible_tabs = visible_tabs.clone();
            let selected_bounds = selected_bounds.clone();
            let selection = self.tab_selection.clone();
            canvas(
                |_, _, _| (),
                move |row, _, window, cx| {
                    let mut target = selected_bounds.get();
                    target.origin -= row.origin;
                    let now = Instant::now();
                    let mut state = selection.borrow_mut();
                    let motion = state.as_ref().and_then(|previous| {
                        if cx.reduce_motion() || previous.visible_tabs != visible_tabs {
                            None
                        } else if previous.selected != selected {
                            Some((now, previous.bounds_at(now)))
                        } else if previous.target == target {
                            previous.motion.filter(|(started, _)| {
                                now.duration_since(*started)
                                    < crate::ui::SELECTION_ANIMATION_DURATION
                            })
                        } else {
                            None
                        }
                    });
                    let next = crate::workspace::DocumentTabSelection {
                        visible_tabs,
                        selected,
                        target,
                        motion,
                    };
                    let mut bounds = next.bounds_at(now);
                    bounds.origin += row.origin;
                    if next.motion.is_some() {
                        window.request_animation_frame();
                    }
                    *state = Some(next);
                    window.paint_quad(quad(
                        bounds,
                        Corners::all(px(6.)),
                        gpui_kit::rgb(palette.selection),
                        px(0.),
                        transparent_black(),
                        BorderStyle::Solid,
                    ));
                },
            )
            .absolute()
            .inset_0()
        });
        let tab_shell = |
            id: SharedString,
            title: String,
            current: bool,
            animated: bool,
            indicator_target: bool,
        | {
            let selected_bounds = selected_bounds.clone();
            div()
                .id(id)
                .relative()
                .w(px(164.))
                .min_w_0()
                .flex_shrink(1.)
                .when(current, |tab| tab.flex_shrink_0().max_w(relative(0.65)))
                .h(px(crate::ui::TAB_HEIGHT))
                .px_2p5()
                .rounded(px(6.))
                .flex()
                .overflow_hidden()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .text_color(gpui_kit::rgb(palette.muted))
                .when(current, |s| {
                    s.font_medium()
                        .text_color(gpui_kit::rgb(palette.text))
                        .when(!animated && !show_background, |s| s.bg(active_tab_bg))
                        .when(!animated && show_background, |s| s.bg(tab_hover_bg))
                })
                .when(!current, |s| {
                    s.when(!animated, |s| {
                        s.hover(move |h| {
                            h.bg(tab_hover_bg).text_color(gpui_kit::rgb(palette.text))
                        })
                    })
                })
                .when(indicator_target, |tab| {
                    tab.child(
                        canvas(
                            move |bounds, _, _| selected_bounds.set(bounds),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                })
                .when(show_background, |tab| {
                    tab.focusable().tab_stop(true).focus_visible(move |s| s.bg(tab_hover_bg))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(title),
                )
        };

        bar = bar.child(
            div()
                .id("editor-tabs")
                .relative()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1()
                .overflow_hidden()
                .children(selection_layer)
                .children(visible_tabs.iter().map(|path| {
                    let current = !special_open && self.documents.active == *path;
                    let title = Path::new(path)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.clone());
                    let switch_path = path.clone();
                    let close_path = path.clone();
                    let tooltip_path = path.clone();
                    tab_shell(
                        SharedString::from(format!("editor-tab-{path}")),
                        title,
                        current,
                        true,
                        indicator_path.as_deref() == Some(path.as_str()),
                    )
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tooltip_path.clone())
                                .build(window, cx)
                        })
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.activate_tab(&switch_path, window, cx);
                        }))
                        .child(
                            Button::new(SharedString::from(format!("close-editor-tab-{path}")))
                                .ghost()
                                .compact()
                                .with_size(px(16.))
                                .w(px(18.))
                                .h(px(18.))
                                .flex_shrink_0()
                                .icon(crate::ui::icon(IconName::Close).size(px(12.)))
                                .tooltip(crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get())
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.close_tab(&close_path, window, cx);
                                })),
                        )
                        .into_any_element()
                }))
                .when(trash_open, |strip| {
                    strip.child(
                        tab_shell(
                            SharedString::from("editor-tab-trash"),
                            crate::i18n::workspace::TRASH_LABEL.get().to_owned(),
                            true,
                            false,
                            false,
                        )
                        .tooltip(|window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(
                                crate::i18n::workspace::TRASH_LABEL.get(),
                            )
                            .build(window, cx)
                        })
                        .child(
                            Button::new("close-editor-tab-trash")
                                .ghost()
                                .compact()
                                .with_size(px(16.))
                                .w(px(18.))
                                .h(px(18.))
                                .flex_shrink_0()
                                .icon(crate::ui::icon(IconName::Close).size(px(12.)))
                                .tooltip(crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get())
                                .on_click(cx.listener(|app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.close_trash(window, cx);
                                })),
                        ),
                    )
                })
                .when(graph_open, |strip| {
                    strip.child(
                        tab_shell(
                            SharedString::from("editor-tab-graph"),
                            crate::i18n::graph::TAB_TITLE.get().to_owned(),
                            true,
                            false,
                            false,
                        )
                        .tooltip(|window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(
                                crate::i18n::graph::TAB_TITLE.get(),
                            )
                            .build(window, cx)
                        })
                        .child(
                            Button::new("close-editor-tab-graph")
                                .ghost()
                                .compact()
                                .with_size(px(16.))
                                .w(px(18.))
                                .h(px(18.))
                                .flex_shrink_0()
                                .icon(crate::ui::icon(IconName::Close).size(px(12.)))
                                .tooltip(crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get())
                                .on_click(cx.listener(|app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.close_graph(window, cx);
                                })),
                        ),
                    )
                })
                .when(database_open, |strip| {
                    strip.child(
                        tab_shell(
                            SharedString::from("editor-tab-database"),
                            crate::i18n::database::TAB_TITLE.get().to_owned(),
                            true,
                            false,
                            false,
                        )
                        .tooltip(|window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(
                                crate::i18n::database::TAB_TITLE.get(),
                            )
                            .build(window, cx)
                        })
                        .child(
                            Button::new("close-editor-tab-database")
                                .ghost()
                                .compact()
                                .with_size(px(16.))
                                .w(px(18.))
                                .h(px(18.))
                                .flex_shrink_0()
                                .icon(crate::ui::icon(IconName::Close).size(px(12.)))
                                .tooltip(crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get())
                                .on_click(cx.listener(|app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.close_database(window, cx);
                                })),
                        ),
                    )
                }),
        );

        let md_backlink_count = self.documents.active_markdown_backlinks.len();
        let canvas_backlink_count = self.documents.active_canvas_backlinks.len();
        let total_backlinks = md_backlink_count + canvas_backlink_count;
        if !special_open && total_backlinks > 0 {
            let canvas_backlinks = self.documents.active_canvas_backlinks.clone();
            let app = cx.entity();
            let pill_icon = if md_backlink_count > 0 {
                IconName::Link
            } else {
                IconName::ListTree
            };
            let tooltip = if md_backlink_count > 0 {
                crate::i18n::workspace::TOOLTIP_BACKLINKS_ALL.get()
            } else {
                crate::i18n::canvas::TOOLTIP_BACKLINKS.get()
            };
            bar = bar.child(
                Button::new("canvas-backlinks-pill")
                    .ghost()
                    .compact()
                    .with_size(px(14.))
                    .h(px(24.))
                    .px_2()
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .icon(crate::ui::icon(pill_icon).size(px(14.)))
                    .label(format!("{total_backlinks}"))
                    .tooltip(tooltip)
                    .folio_dropdown_menu(move |mut menu, _, cx| {
                        let md_backlinks = &app.read(cx).documents.active_markdown_backlinks;
                        menu = menu.min_w(px(236.));
                        if !md_backlinks.is_empty() {
                            menu = menu.label(
                                crate::i18n::workspace::MARKDOWN_BACKLINKS_MENU_HEADER.get(),
                            );
                            for link in md_backlinks {
                                let app = app.clone();
                                let item = link.clone();
                                let source_name = Path::new(&link.source_path)
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| link.source_path.clone());
                                let title = if link.label.is_empty() {
                                    format!("{source_name} : L{}", link.line)
                                } else {
                                    format!("{source_name} · {}", link.label)
                                };
                                let icon = match link.kind {
                                    crate::markdown::links::MarkdownLinkKind::Image => {
                                        IconName::Image
                                    }
                                    _ => IconName::FileText,
                                };
                                menu = menu.item(
                                    FolioMenuItem::new(title)
                                        .icon(icon)
                                        .on_click(move |_, window, cx| {
                                            app.update(cx, |app, cx| {
                                                app.open_markdown_backlink(&item, window, cx);
                                            });
                                        }),
                                );
                            }
                        }
                        if !md_backlinks.is_empty() && !canvas_backlinks.is_empty() {
                            menu = menu.separator();
                        }
                        if !canvas_backlinks.is_empty() {
                            menu = menu.label(crate::i18n::canvas::BACKLINKS_MENU_HEADER.get());
                            for link in &canvas_backlinks {
                                let app = app.clone();
                                let item = link.clone();
                                let canvas_name = Path::new(&link.canvas_path)
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| link.canvas_path.clone());
                                let title = if link.label.is_empty() {
                                    canvas_name
                                } else {
                                    format!("{canvas_name} · {}", link.label)
                                };
                                menu = menu.item(
                                    FolioMenuItem::new(title)
                                        .icon(IconName::ListTree)
                                        .on_click(move |_, window, cx| {
                                            app.update(cx, |app, cx| {
                                                app.open_canvas_backlink(&item, window, cx);
                                            });
                                        }),
                                );
                            }
                        }
                        menu
                    }),
            );
        }

        if !special_open && !self.documents.active.is_empty() {
            let local_open = self.right_panel.is_showing(RightPanelView::Graph);
            bar = bar.child(
                Button::new("tab-local-graph-toggle")
                    .ghost()
                    .compact()
                    .with_size(px(15.))
                    .w(px(26.))
                    .h(px(24.))
                    .rounded(px(6.))
                    .when(local_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
                    .icon(crate::ui::icon(IconName::ChartNetwork).size(px(14.)))
                    .tooltip(crate::i18n::graph::TOOLTIP_OPEN_LOCAL_GRAPH.get())
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.toggle_local_graph_panel(window, cx);
                    })),
            );
        }

        if !special_open
            && let Some(md_pane) = self.documents.markdown_panes.get(&PaneKey::tab(&self.documents.active))
        {
            bar = markdown_toolbar_actions(
                bar, md_pane, "md-annotations-pill",
                SharedString::from(format!("md-copy-document:{}", self.documents.active)),
                "md-tab-source", palette, cx,
            );
        } else if !special_open
            && let Some(pdf_pane) = self.documents.pdf_panes.get(&PaneKey::tab(&self.documents.active))
        {
            bar = pdf_toolbar_actions(
                bar,
                pdf_pane,
                "pdf-tab-search",
                "pdf-tab-annotations",
                palette,
                cx,
            );
        } else if !special_open
            && files::is_canvas(&self.documents.active)
            && let Some(canvas_pane) = self.documents.canvas_panes.get(&PaneKey::tab(&self.documents.active))
        {
            let copy_pane = canvas_pane.clone();
            bar = bar.child(crate::ui::copy_document_button(
                SharedString::from(format!("canvas-copy-document:{}", self.documents.active)),
                move |cx| copy_pane.read(cx).document().to_json_pretty().unwrap_or_default(),
            ));
        } else if !special_open
            && files::is_base(&self.documents.active)
            && let Some(base_pane) = self.documents.base_panes.get(&PaneKey::tab(&self.documents.active))
        {
            let copy_pane = base_pane.clone();
            bar = bar.child(crate::ui::copy_document_button(
                SharedString::from(format!("base-copy-document:{}", self.documents.active)),
                move |cx| copy_pane.read(cx).document().to_json().unwrap_or_default(),
            ));
        } else if !special_open
            && let Some(document) = self.documents.open.get(&self.documents.active)
        {
            let editor = document.editor.clone();
            bar = bar.child(crate::ui::copy_document_button(
                SharedString::from(format!("copy-document:{}", document.path.display())),
                move |cx| editor.read(cx).value().to_string(),
            ));
        }

        bar.into_any_element()
    }

    fn render_editor_tab_more(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = crate::theme::palette();
        let active = self.documents.active.clone();
        let font_family = crate::ui::sans_font(&self.settings.interface_font);
        let font_size = px((self.settings.interface_font_size as f32 - 2.0).clamp(11.5, 13.5));
        let text = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover = gpui_kit::rgb(palette.hover);
        let selection = mix_color(
            palette.surface,
            palette.accent,
            if palette.is_dark() { 0.24 } else { 0.14 },
        );
        let rows = self.documents.tabs.iter().map(|path| {
            let title = Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            let switch_path = path.clone();
            let current = active == *path;
            div()
                .id(SharedString::from(format!("editor-tabs-more-{path}")))
                .h(px(32.))
                .px_2p5()
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .text_color(if current { text } else { muted })
                .when(current, |row| row.bg(selection).font_medium())
                .when(!current, |row| row.hover(|hovered| hovered.bg(hover)))
                .on_click(cx.listener(move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.close_tab_more(cx);
                    app.activate_tab(&switch_path, window, cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(title),
                )
                .when(current, |row| {
                    row.child(crate::ui::icon(IconName::Check).size(px(13.)).text_color(text))
                })
        });
        let popover = crate::ui::popover_card("editor-tabs-more-popover")
            .absolute()
            .top(px(crate::ui::PANE_HEADER_HEIGHT + 4.))
            .left(px(8.))
            .w(px(280.))
            .max_h(px(340.))
            .font_family(font_family)
            .text_size(font_size)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("editor-tabs-more-list")
                    .relative()
                    .h(px(320.))
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("editor-tabs-more-scroll")
                            .size_full()
                            .p_1p5()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .overflow_y_scroll()
                            .track_scroll(&self.tab_more_scroll)
                            .children(rows),
                    )
                    .child(
                        div()
                            .absolute()
                            .right_0()
                            .top(px(4.))
                            .bottom(px(4.))
                            .child(crate::ui::scrollbar_vertical(&self.tab_more_scroll)),
                    ),
            )
            .with_animation(
                ("editor-tabs-more-popover", self.tab_more_open as usize),
                Animation::new(std::time::Duration::from_millis(160))
                    .with_easing(gpui_kit::base::animation::ease_out_cubic),
                |card, t| {
                    card.top(px(crate::ui::PANE_HEADER_HEIGHT + 4. - 8. * (1. - t)))
                        .opacity(0.25 + 0.75 * t)
                },
            );
        deferred(
            div()
                .id("editor-tabs-more-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|app, _, _, cx| {
                    app.close_tab_more(cx);
                }))
                .child(popover),
        )
        .with_priority(10)
        .into_any_element()
    }

    pub(in crate::workspace) fn render_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let trash_open = self.trash.is_open();
        let graph_open = self.graph.is_open();
        let database_open = self.database.is_open();
        let document = self.documents.open.get(&self.documents.active);
        let show_background = !trash_open
            && !graph_open
            && !database_open
            && self.has_visible_background()
            && (self.documents.active.is_empty() || document.is_some());
        let mut area = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .when(!show_background, |area| {
                area.bg(rgb(0xffffff))
                    .when(!self.zen_mode, |area| area.rounded(px(crate::workspace::CANVAS_RADIUS)))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, _, _, _| app.documents.clear_reading_focus()),
            );
        if !self.zen_mode && (!self.documents.tabs.is_empty() || trash_open || graph_open || database_open) {
            area = area.child(self.render_editor_tab_bar(show_background, window, cx));
        }
        if self.tab_more_open && !self.zen_mode {
            area = area.child(self.render_editor_tab_more(cx));
        }
        if trash_open {
            area = area.child(div().flex_1().min_h_0().child(self.render_trash(window, cx)));
        } else if graph_open {
            area = area.child(div().flex_1().min_h_0().min_w_0().overflow_hidden().child(self.graph.render_global()));
        } else if database_open {
            if let Some(instant) = self.database.render_instant() {
                area = area.child(div().flex_1().min_h_0().min_w_0().overflow_hidden().child(instant));
            }
        } else if let Some(document) = document {
            if let Some(banner) = self.render_document_status_banner(&self.documents.active, document, cx) {
                area = area.child(banner);
            }
            if let Some(markdown) = self.documents.markdown_panes.get(&PaneKey::tab(&self.documents.active)) {
                area = area.child(div().flex_1().min_h_0().child(markdown.clone()));
            } else if let Some(canvas) = self.documents.canvas_panes.get(&PaneKey::tab(&self.documents.active)) {
                area = area.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .child(canvas.clone()),
                );
            } else if let Some(base) = self.documents.base_panes.get(&PaneKey::tab(&self.documents.active)) {
                area = area.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .child(base.clone()),
                );
            } else {
                area = area.child(self.render_code_editor_surface(
                    SharedString::from("code-editor-surface"),
                    &document.editor,
                    document,
                    Some("editor-zoom-hud"),
                    cx,
                ));
            }
        } else if let Some(viewer) = self.documents.viewer(&PaneKey::tab(&self.documents.active)) {
            area = area.child(div().flex_1().min_h_0().child(viewer));
        } else if self.documents.active.is_empty() {
            area = area.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .text_color(rgb(MUTED))
                    .child(div().text_xl().child("Folio"))
                    .when(self.projects.directory().is_none(), |area| {
                        area.child(button("welcome-open-file", crate::i18n::workspace::OPEN_FILE.get()).on_click(
                            cx.listener(|app, _, window, cx| app.open_file_dialog(window, cx)),
                        ))
                    }),
            );
        }
        if self.zen_mode
            && let Some(md_pane) = self
                .documents
                .markdown_panes
                .get(&PaneKey::tab(&self.documents.active))
        {
            let md_read = md_pane.read(cx);
            let outline_open = md_read.is_outline_open();
            let docked_w = md_read.outline_docked_width();
            let outline_pane = md_pane.clone();
            let hover_pane = md_pane.clone();
            let palette = crate::theme::palette();
            area = area.child(
                div()
                    .id("zen-outline-zone")
                    .absolute()
                    .top_2p5()
                    .left(px(docked_w + 12.0))
                    .opacity(if outline_open { 0.36 } else { 0.28 })
                    .hover(|s| s.opacity(1.0))
                    .on_hover(move |hovered, _, cx| {
                        hover_pane.update(cx, |pane, cx| {
                            pane.on_outline_peek_trigger_hover(*hovered, cx);
                        });
                    })
                    .child(
                        Button::new("zen-outline-toggle")
                            .ghost()
                            .compact()
                            .with_size(px(16.))
                            .w(px(26.))
                            .h(px(26.))
                            .rounded(px(6.))
                            .bg(gpui_kit::rgb(palette.surface))
                            .border_1()
                            .border_color(gpui_kit::rgb(palette.border))
                            .shadow_sm()
                            .icon(crate::ui::icon(IconName::ListTree))
                            .tooltip(if outline_open {
                                crate::i18n::workspace::TOOLTIP_COLLAPSE_OUTLINE.get()
                            } else {
                                crate::i18n::workspace::TOOLTIP_EXPAND_OUTLINE.get()
                            })
                            .on_click(move |_, window, cx| {
                                outline_pane.update(cx, |pane, cx| {
                                    pane.dismiss_outline_peek(cx);
                                    pane.toggle_outline(cx);
                                    if pane.is_outline_open() && !pane.is_focused(window, cx) {
                                        pane.focus(window, cx);
                                    }
                                });
                            }),
                    ),
            );
        }
        area.into_any_element()
    }

    pub(super) fn render_document_status_banner(
        &self,
        path: &str,
        document: &OpenDocument,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if document.buffer.is_deleted() {
            return Some(
                div()
                    .px_4()
                    .py_2()
                    .bg(rgb(0xfff4e5))
                    .child(crate::i18n::workspace::BANNER_FILE_DELETED.get())
                    .into_any_element(),
            );
        }
        if document.buffer.conflict().is_some() {
            let reload = path.to_owned();
            let overwrite = path.to_owned();
            return Some(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_2()
                    .bg(rgb(0xfff4e5))
                    .child(crate::i18n::workspace::BANNER_DISK_MODIFIED.get())
                    .child(
                        button(
                            SharedString::from(format!("load-disk-{path}")),
                            crate::i18n::workspace::BTN_LOAD_DISK.get(),
                        )
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.reload_disk(&reload, window, cx)
                        })),
                    )
                    .child(
                        button(
                            SharedString::from(format!("overwrite-disk-{path}")),
                            crate::i18n::workspace::BTN_OVERWRITE_DISK.get(),
                        )
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Err(error) = app.save_file(&overwrite, true, cx) {
                                app.report(error, cx);
                            }
                        })),
                    )
                    .into_any_element(),
            );
        }
        None
    }

    pub(super) fn render_code_editor_surface(
        &self,
        id: SharedString,
        editor: &Entity<EditorState>,
        document: &OpenDocument,
        zoom_hud_id: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let menu_editor = editor.clone();
        let ask_path = document.path.clone();
        let ask_source = document
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| crate::i18n::workspace::SOURCE_LABEL.get().to_owned());
        let ask_shortcut: SharedString =
            AppSettings::format_key_badge(&self.settings.key_for("ask_ai")).into();
        let workspace = cx.entity().downgrade();
        div()
            .id(id)
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p_2()
            .flex()
            .justify_center()
            .child(crate::ui::ctrl_scroll_capture(cx.listener(
                |app, event: &ScrollEvent, window, cx| {
                    if event.modifiers.control {
                        let delta = if event.delta.pixel_delta(px(20.)).y > px(0.) {
                            1
                        } else {
                            -1
                        };
                        let mut settings = app.settings.clone();
                        settings.editor_font_size =
                            crate::model::adjust_body_font_size(settings.editor_font_size, delta);
                        app.apply_settings(settings, window, cx);
                        app.editor_zoom_hud.show(
                            app.settings.editor_font_size,
                            cx,
                            |app| &mut app.editor_zoom_hud,
                        );
                        cx.stop_propagation();
                        cx.notify();
                    }
                },
            )))
            .child(
                div()
                    .size_full()
                    .when(self.settings.line_width_limited, |editor| {
                        editor.max_w(px(
                            crate::markdown::LIMITED_LINE_WIDTH
                                + crate::markdown::SOURCE_EDITOR_INNER_PADDING_X * 2.,
                        ))
                    })
                    .child(
                        Editor::new(editor)
                            .appearance(false)
                            .bordered(false)
                            .size_full()
                            .text_size(px(self.settings.editor_font_size as f32))
                            .font_family(crate::model::monospace_family(&self.settings.editor_font).to_owned()),
                    ),
            )
            .when(document.buffer.char_count() > 0, |area| {
                area.child(crate::ui::char_count_badge(document.buffer.char_count()))
            })
            .when_some(
                zoom_hud_id.and_then(|hud_id| self.editor_zoom_hud.render(hud_id)),
                |area, hud| area.child(hud),
            )
            .folio_context_menu(move |menu, _, cx| {
                let ask_editor = menu_editor.clone();
                let ask_path = ask_path.clone();
                let ask_source = ask_source.clone();
                let workspace = workspace.clone();
                crate::ui::populate_editor_context_menu(
                    menu,
                    &menu_editor,
                    Some(ask_shortcut.clone()),
                    move |window, cx| {
                        let selected = ask_editor.read(cx).selected_text().to_string();
                        let _ = workspace.update(cx, |app, cx| {
                            app.open_ai_with_selection(
                                ask_source.clone(),
                                Some(ask_path.clone()),
                                selected,
                                window,
                                cx,
                            );
                        });
                    },
                    cx,
                )
            })
            .into_any_element()
    }
}
