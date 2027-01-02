//! Editor and tab views of the document state.

use super::{OpenDocument, PaneKey, TabDragState, TabDropSettle, Workspace};
use crate::{
    files, markdown::MarkdownPane, model::AppSettings, pdf::PdfPane, theme::color as rgb,
    ui::{
        FolioContextMenuExt, FolioDropdownMenuExt, FolioMenuItem, FolioTooltipExt, RADIUS, SPACING,
        with_folio_tooltip,
    },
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
use std::{cell::RefCell, collections::HashMap, path::Path, rc::Rc, time::Instant};

const TAB_FONT_SIZE: f32 = 12.5;
const TAB_DRAG_SLOP_PX: f32 = 5.0;
const TAB_LIFT_TOP_OFFSET_PX: f32 = 6.0;

fn tab_title(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_owned())
}

fn populate_tab_context_menu(
    menu: crate::ui::FolioMenu,
    app: Entity<Workspace>,
    path: String,
    close_more_popover: bool,
    cx: &App,
) -> crate::ui::FolioMenu {
    let (has_other_tabs, can_save, is_project_file, build_running, full_path) = {
        let ws = app.read(cx);
        (
            ws.documents.tabs().len() > 1,
            ws.can_save_tab(&path),
            ws.projects.directory().is_some(),
            ws.build.is_running(),
            ws.document_path(&path),
        )
    };
    let reveal_path: std::path::PathBuf = full_path.components().collect();
    let full_path_str = full_path.to_string_lossy().into_owned();
    let file_name = tab_title(&path);
    let can_split = files::is_relevant(&full_path);
    let split_file = files::ProjectFile {
        kind: files::FileKind::for_open_path(&full_path),
        path: path.clone(),
    };

    let close_app = app.clone();
    let close_path = path.clone();
    let close_other_app = app.clone();
    let close_other_path = path.clone();
    let close_all_app = app.clone();
    let save_app = app.clone();
    let save_path = path.clone();
    let rename_app = app.clone();
    let rename_path = path.clone();
    let rename_name = file_name.clone();
    let split_app = app.clone();
    let copy_rel_app = app.clone();
    let copy_rel_path = path.clone();
    let copy_full_app = app.clone();
    let copy_name_app = app.clone();
    let copy_name = file_name.clone();
    let reveal_fm_app = app.clone();
    let reveal_tree_app = app.clone();
    let reveal_tree_path = path.clone();
    let delete_app = app.clone();
    let delete_path = path.clone();

    let history_app = app.clone();
    let history_file = split_file.clone();
    menu.min_w(px(196.))
        .when(matches!(history_file.kind, files::FileKind::Markdown | files::FileKind::Text), |menu| {
            menu.item(FolioMenuItem::new("历史版本").icon(IconName::Clock)
                .on_click(move |_, window, cx| history_app.update(cx, |app, cx| {
                    app.close_tab_more(cx);
                    app.open_history(&history_file, window, cx);
                })))
        })
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_CLOSE_TAB.get())
                .icon(IconName::Close)
                .on_click(move |_, window, cx| {
                    close_app.update(cx, |app, cx| {
                        if close_more_popover {
                            app.close_tab_more(cx);
                        }
                        app.close_tab(&close_path, window, cx);
                    });
                }),
        )
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_CLOSE_OTHER_TABS.get())
                .disabled(!has_other_tabs)
                .on_click(move |_, window, cx| {
                    close_other_app.update(cx, |app, cx| {
                        if close_more_popover {
                            app.close_tab_more(cx);
                        }
                        app.close_other_tabs(&close_other_path, window, cx);
                    });
                }),
        )
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_CLOSE_ALL_TABS.get())
                .on_click(move |_, window, cx| {
                    close_all_app.update(cx, |app, cx| {
                        if close_more_popover {
                            app.close_tab_more(cx);
                        }
                        app.close_all_tabs(window, cx);
                    });
                }),
        )
        .separator()
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_SAVE.get())
                .shortcut("Ctrl+S")
                .disabled(!can_save)
                .on_click(move |_, _, cx| {
                    save_app.update(cx, |app, cx| {
                        if close_more_popover {
                            app.close_tab_more(cx);
                        }
                        app.save_tab(&save_path, cx);
                    });
                }),
        )
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_RENAME.get())
                .icon(IconName::PencilLine)
                .on_click(move |_, window, cx| {
                    rename_app.update(cx, |app, cx| {
                        if close_more_popover {
                            app.close_tab_more(cx);
                        }
                        app.start_rename_file(rename_path.clone(), &rename_name, window, cx);
                    });
                }),
        )
        .separator()
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_OPEN_IN_SPLIT.get())
                .icon(IconName::Columns2)
                .disabled(!can_split)
                .on_click(move |_, window, cx| {
                    split_app.update(cx, |app, cx| {
                        if close_more_popover {
                            app.close_tab_more(cx);
                        }
                        app.open_reading_pane(&split_file, window, cx);
                    });
                }),
        )
        .separator()
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_COPY_FULL_PATH.get())
                .icon(IconName::Copy)
                .on_click(move |_, _, cx| {
                    if close_more_popover {
                        copy_full_app.update(cx, |app, cx| app.close_tab_more(cx));
                    }
                    cx.write_to_clipboard(ClipboardItem::new_string(full_path_str.clone()));
                }),
        )
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_COPY_RELATIVE_PATH.get())
                .disabled(!is_project_file)
                .on_click(move |_, _, cx| {
                    if close_more_popover {
                        copy_rel_app.update(cx, |app, cx| app.close_tab_more(cx));
                    }
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_rel_path.clone()));
                }),
        )
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_COPY_FILE_NAME.get())
                .on_click(move |_, _, cx| {
                    if close_more_popover {
                        copy_name_app.update(cx, |app, cx| app.close_tab_more(cx));
                    }
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_name.clone()));
                }),
        )
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_REVEAL_IN_FILE_MANAGER.get())
                .icon(IconName::FolderOpen)
                .on_click(move |_, _, cx| {
                    if close_more_popover {
                        reveal_fm_app.update(cx, |app, cx| app.close_tab_more(cx));
                    }
                    cx.reveal_path(&reveal_path);
                }),
        )
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_REVEAL_IN_FILE_TREE.get())
                .icon(IconName::ListTree)
                .disabled(!is_project_file)
                .on_click(move |_, _, cx| {
                    reveal_tree_app.update(cx, |app, cx| {
                        if close_more_popover {
                            app.close_tab_more(cx);
                        }
                        app.reveal_file_in_tree(&reveal_tree_path, cx);
                    });
                }),
        )
        .separator()
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_DELETE.get())
                .icon(IconName::Trash)
                .danger()
                .disabled(!is_project_file || build_running)
                .on_click(move |_, window, cx| {
                    delete_app.update(cx, |app, cx| {
                        if close_more_popover {
                            app.close_tab_more(cx);
                        }
                        app.delete_file(&delete_path, window, cx);
                    });
                }),
        )
}

fn tab_anchor_marker(
    anchors: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    path: String,
) -> AnyElement {
    canvas(
        move |bounds, _, _| {
            anchors.borrow_mut().insert(path.clone(), bounds);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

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
                .px(SPACING.inset_compact)
                .h(px(24.))
                .rounded_full()
                .bg(rgb(0xfef9c3))
                .border_1()
                .border_color(rgb(0xfde047))
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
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
    let source_tip = if is_source {
        crate::i18n::workspace::TOOLTIP_SWITCH_WYSIWYG.get()
    } else {
        crate::i18n::workspace::TOOLTIP_SWITCH_SOURCE.get()
    };
    let source_id: ElementId = source_id.into();
    bar.child(crate::ui::copy_document_button(copy_id, move |cx| copy_pane.read(cx).source_text()))
        .child(with_folio_tooltip(
            SharedString::from(format!("tip-{source_id}")),
            "tab-bar",
            source_tip,
            Button::new(source_id)
                .ghost()
                .compact()
                .with_size(px(16.))
                .w(px(26.))
                .h(px(26.))
                .rounded(RADIUS.chip)
                .when(is_source, |b| b.bg(gpui_kit::rgb(palette.selection)))
                .icon(crate::ui::icon(IconName::CodeXml).size(px(15.)))
                .accessibility_label(source_tip)
                .on_click(move |_, window, cx| {
                    source_pane.update(cx, |pane, cx| pane.toggle_source(window, cx));
                }),
        ))
}

pub(super) fn canvas_toolbar_actions(
    bar: Div,
    pane: &Entity<crate::canvas::CanvasPane>,
    grid_id: impl Into<ElementId>,
    export_id: impl Into<ElementId>,
    copy_id: SharedString,
    palette: crate::theme::Palette,
    cx: &mut Context<Workspace>,
) -> Div {
    let show_grid = pane.read(cx).show_grid();
    let grid_pane = pane.clone();
    let export_pane_svg = pane.clone();
    let export_pane_png = pane.clone();
    let export_pane_pdf = pane.clone();
    let copy_pane = pane.clone();

    let grid_id: ElementId = grid_id.into();
    let export_id: ElementId = export_id.into();
    bar.child(with_folio_tooltip(
        SharedString::from(format!("tip-{grid_id}")),
        "tab-bar",
        "显示/隐藏网格",
        Button::new(grid_id)
            .ghost()
            .compact()
            .with_size(px(16.))
            .w(px(26.))
            .h(px(26.))
            .rounded(RADIUS.chip)
            .icon(
                crate::ui::icon(IconName::LayoutGrid)
                    .size(px(15.))
                    .text_color(rgb(if show_grid { palette.accent } else { palette.muted })),
            )
            .accessibility_label("显示/隐藏网格")
            .on_click(cx.listener(move |_, _, _, cx| {
                grid_pane.update(cx, |pane, cx| pane.toggle_grid(cx));
                cx.notify();
            })),
    ))
    .child(with_folio_tooltip(
        SharedString::from(format!("tip-{export_id}")),
        "tab-bar",
        crate::i18n::canvas::TOOLTIP_EXPORT.get(),
        Button::new(export_id)
            .ghost()
            .compact()
            .with_size(px(16.))
            .w(px(26.))
            .h(px(26.))
            .rounded(RADIUS.chip)
            .icon(
                crate::ui::icon(IconName::Download)
                    .size(px(15.))
                    .text_color(rgb(palette.muted)),
            )
            .accessibility_label(crate::i18n::canvas::TOOLTIP_EXPORT.get())
            .folio_dropdown_menu(move |menu, _, _| {
                let p_png = export_pane_png.clone();
                let p_svg = export_pane_svg.clone();
                let p_pdf = export_pane_pdf.clone();
                menu.item(FolioMenuItem::new("导出 PNG 图片").on_click(move |_, window, cx| {
                    p_png.update(cx, |pane, cx| {
                        pane.export_to(folio_canvas::export::ExportFormat::Png, window, cx)
                    });
                }))
                .item(FolioMenuItem::new("导出 SVG 矢量图").on_click(move |_, window, cx| {
                    p_svg.update(cx, |pane, cx| {
                        pane.export_to(folio_canvas::export::ExportFormat::Svg, window, cx)
                    });
                }))
                .item(FolioMenuItem::new("导出 PDF 文档").on_click(move |_, window, cx| {
                    p_pdf.update(cx, |pane, cx| {
                        pane.export_to(folio_canvas::export::ExportFormat::Pdf, window, cx)
                    });
                }))
            }),
    ))
    .child(crate::ui::copy_document_button(copy_id, move |cx| {
        copy_pane.read(cx).to_json_pretty()
    }))
}

pub(super) fn pdf_toolbar_actions(
    bar: Div,
    pane: &Entity<PdfPane>,
    search_id: impl Into<ElementId>,
    palette: crate::theme::Palette,
    cx: &mut Context<Workspace>,
) -> Div {
    let search_open = pane.read(cx).is_search_open(cx);
    let search_pane = pane.clone();
    let search_id: ElementId = search_id.into();
    let edit_pane = pane.clone();
    let editing = pane.read(cx).is_editing_text(cx);
    let edit_tip = if editing {
        crate::i18n::media::PDF_FINISH_EDIT.get()
    } else {
        crate::i18n::media::PDF_EDIT_TEXT.get()
    };
    let tools_id = SharedString::from(format!("tools-{search_id}"));
    let pdf_path = pane.read(cx).path().to_path_buf();
    let tools_app = cx.entity();

    bar.child(with_folio_tooltip(
        SharedString::from(format!("tip-edit-{search_id}")),
        "tab-bar",
        edit_tip,
        Button::new(SharedString::from(format!("edit-{search_id}")))
            .ghost()
            .compact()
            .with_size(px(16.))
            .w(px(26.))
            .h(px(26.))
            .rounded(RADIUS.chip)
            .when(editing, |b| b.bg(gpui_kit::rgb(palette.selection)))
            .icon(crate::ui::icon(IconName::PencilLine).size(px(15.)))
            .accessibility_label(edit_tip)
            .on_click(cx.listener(move |_, _, window, cx| {
                edit_pane.update(cx, |pane, cx| pane.toggle_text_edit(window, cx));
            })),
    ))
    .child(with_folio_tooltip(
        SharedString::from(format!("tip-{search_id}")),
        "tab-bar",
        "查找 (Ctrl+F)",
        Button::new(search_id)
            .ghost()
            .compact()
            .with_size(px(16.))
            .w(px(26.))
            .h(px(26.))
            .rounded(RADIUS.chip)
            .when(search_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
            .icon(crate::ui::icon(IconName::Search).size(px(15.)))
            .accessibility_label("查找 (Ctrl+F)")
            .on_click(cx.listener(move |_, _, window, cx| {
                search_pane.update(cx, |pane, cx| pane.toggle_search(window, cx));
                cx.notify();
            })),
    ))
    .child(with_folio_tooltip(
        SharedString::from(format!("tip-{tools_id}")),
        "tab-bar",
        crate::i18n::media::PDF_TOOLS_MENU.get(),
        Button::new(tools_id)
            .ghost()
            .compact()
            .with_size(px(16.))
            .w(px(26.))
            .h(px(26.))
            .rounded(RADIUS.chip)
            .icon(
                crate::ui::icon(IconName::Ellipsis)
                    .size(px(15.))
                    .text_color(rgb(palette.muted)),
            )
            .accessibility_label(crate::i18n::media::PDF_TOOLS_MENU.get())
            .folio_dropdown_menu(move |menu, _, _| {
                crate::workspace::pdf_tools::populate_pdf_tools_menu(
                    menu,
                    tools_app.clone(),
                    pdf_path.clone(),
                )
            }),
    ))
}

impl Workspace {
    fn start_tab_drag(
        &mut self,
        path: String,
        from_visible_idx: usize,
        visible_tabs: Vec<String>,
        ev: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        if visible_tabs.len() <= 1 {
            return;
        }
        self.close_tab_more(cx);
        let mx = f32::from(ev.position.x);
        let (grab_offset_x, tab_top, tab_width) = self
            .documents
            .tab_reorder
            .anchors
            .borrow()
            .get(&path)
            .map(|b| {
                let left = f32::from(b.left());
                let w = f32::from(b.size.width).max(72.0);
                ((mx - left).clamp(0.0, w), f32::from(b.top()), w)
            })
            .unwrap_or((82.0, f32::from(ev.position.y) - 13.5, 164.0));
        self.documents.tab_reorder.drag = Some(TabDragState {
            path,
            from_visible_idx,
            visible_tabs,
            start_x: mx,
            current_x: mx,
            follower: folio_ui::PointerFollower::new(ev.position, Instant::now()),
            grab_offset_x,
            tab_width,
            tab_top,
            started_at: None,
            active: false,
            outside: false,
            target_slot: from_visible_idx,
        });
        cx.notify();
    }

    fn update_tab_drag(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let mouse_x = f32::from(pos.x);
        let Some(drag) = self.documents.tab_reorder.drag.as_mut() else {
            return;
        };
        let now = Instant::now();
        if !drag.active {
            if (mouse_x - drag.start_x).abs() < TAB_DRAG_SLOP_PX {
                return;
            }
            drag.active = true;
            drag.started_at = Some(now);
            drag.follower = folio_ui::PointerFollower::new(pos, now);
            self.documents.tab_reorder.drop_settle = None;
            self.documents.tab_reorder.drop_indicator.borrow_mut().reset();
        }
        let outside = folio_ui::is_outside_cancel_bounds(
            pos,
            self.documents.tab_reorder.strip_bounds.get(),
            px(folio_ui::CANCEL_OUTSIDE_MARGIN_PX),
        );
        let drag = self.documents.tab_reorder.drag.as_mut().expect("tab drag active");
        drag.current_x = mouse_x;
        drag.follower.set_target(pos);
        drag.outside = outside;
        if !outside {
            let anchors = self.documents.tab_reorder.anchors.borrow();
            let slot = drag
                .visible_tabs
                .iter()
                .filter(|tab| {
                    anchors
                        .get(*tab)
                        .is_some_and(|b| f32::from(b.left() + b.size.width / 2.0) < mouse_x)
                })
                .count();
            drag.target_slot = slot.clamp(0, drag.visible_tabs.len());
        }
        cx.notify();
    }

    pub(in crate::workspace) fn cancel_tab_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.documents.tab_reorder.drag.take() else {
            return false;
        };
        let now = Instant::now();
        self.documents.tab_reorder.ripple.borrow_mut().clear_gap(now);
        if !drag.active {
            return false;
        }
        self.documents.tab_reorder.suppress_click = Some((drag.path.clone(), now));
        let release_x = f32::from(drag.follower.current().x) - drag.grab_offset_x;
        let source_x = self
            .documents
            .tab_reorder
            .anchors
            .borrow()
            .get(&drag.path)
            .map(|b| f32::from(b.left()))
            .unwrap_or(release_x);
        self.documents.tab_reorder.drop_settle = Some(TabDropSettle {
            path: drag.path,
            release_x,
            fallback_target_x: source_x,
            previous_source_x: source_x,
            tab_top: drag.tab_top,
            tab_width: drag.tab_width,
            started_at: now,
        });
        cx.notify();
        true
    }

    fn finish_tab_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.documents.tab_reorder.drag.take() else {
            return;
        };
        let now = Instant::now();
        self.documents.tab_reorder.ripple.borrow_mut().clear_gap(now);
        if !drag.active {
            return;
        }
        self.documents.tab_reorder.suppress_click = Some((drag.path.clone(), now));
        let release_x = f32::from(drag.follower.current().x) - drag.grab_offset_x;
        let unchanged = drag.outside
            || drag.target_slot == drag.from_visible_idx
            || drag.target_slot == drag.from_visible_idx + 1;
        let (source_x, fallback_target_x) = {
            let anchors = self.documents.tab_reorder.anchors.borrow();
            let src = anchors
                .get(&drag.path)
                .map(|b| f32::from(b.left()))
                .unwrap_or(release_x);
            let landed_idx = if unchanged {
                drag.from_visible_idx
            } else if drag.target_slot > drag.from_visible_idx {
                drag.target_slot.saturating_sub(1)
            } else {
                drag.target_slot
            };
            let fallback = drag
                .visible_tabs
                .get(landed_idx)
                .and_then(|tab| anchors.get(tab))
                .map(|b| f32::from(b.left()))
                .unwrap_or(src);
            (src, fallback)
        };
        if !unchanged
            && self
                .documents
                .reorder_visible_tab(&drag.path, &drag.visible_tabs, drag.target_slot)
        {
            self.tab_selection.reset();
            if let Err(error) = self.remember_session() {
                self.report(error, cx);
            }
        }
        self.documents.tab_reorder.drop_settle = Some(TabDropSettle {
            path: drag.path,
            release_x,
            fallback_target_x,
            previous_source_x: source_x,
            tab_top: drag.tab_top,
            tab_width: drag.tab_width,
            started_at: now,
        });
        cx.notify();
    }

    fn render_editor_tab_bar(
        &mut self,
        show_background: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Vec<AnyElement>) {
        let fg_alpha = |hex: u32, alpha: f32| -> Rgba {
            let r = ((hex >> 16) & 0xff) as f32 / 255.0;
            let g = ((hex >> 8) & 0xff) as f32 / 255.0;
            let b = (hex & 0xff) as f32 / 255.0;
            Rgba { r, g, b, a: alpha }
        };
        let palette = crate::theme::palette();
        let cards_open = self.cards.is_open();
        let graph_open = self.graph.is_open();
        let database_open = self.database.is_open();
        let scholar_open = self.scholar.is_open();
        let special_open = cards_open || graph_open || database_open || scholar_open;
        let active_tab_bg = gpui_kit::rgb(palette.selection);
        let mut bar = div()
            .h(px(crate::ui::PANE_HEADER_HEIGHT))
            .px(SPACING.inset_compact)
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(SPACING.inline_tight)
            .when(!show_background && !self.zen_mode, |bar| {
                bar.rounded_tl(px(crate::ui::PANEL_RADIUS))
                    .rounded_tr(px(crate::ui::PANEL_RADIUS))
            })
            .border_b_1()
            .border_color(gpui_kit::rgb(palette.divider));

        if !special_open
            && let Some(md_pane) = self.documents.markdown_panes.get(&PaneKey::tab(&self.documents.active))
        {
            let outline_open = md_pane.read(cx).is_outline_open();
            let outline_peeking = md_pane.read(cx).is_outline_peek_open();
            let outline_pane = md_pane.clone();
            let hover_pane = md_pane.clone();
            let outline_tip = if outline_open {
                crate::i18n::workspace::TOOLTIP_COLLAPSE_OUTLINE.get()
            } else {
                crate::i18n::workspace::TOOLTIP_EXPAND_OUTLINE.get()
            };
            bar = bar.child(
                div()
                    .id("md-tab-outline-hover")
                    .on_hover(move |hovered, window, cx| {
                        hover_pane.update(cx, |pane, cx| {
                            pane.on_outline_peek_trigger_hover(*hovered, window, cx);
                        });
                    })
                    .when(!outline_peeking, |el| {
                        el.folio_tooltip("tab-bar", outline_tip)
                    })
                    .child(
                        Button::new("md-tab-outline")
                            .ghost()
                            .compact()
                            .with_size(px(16.))
                            .w(px(26.))
                            .h(px(26.))
                            .rounded(RADIUS.chip)
                            .when(outline_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
                            .icon(crate::ui::icon(IconName::ListTree).size(px(15.)))
                            .accessibility_label(outline_tip)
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
            let pdf_outline_tip = if outline_open {
                crate::i18n::workspace::TOOLTIP_COLLAPSE_OUTLINE.get()
            } else {
                crate::i18n::workspace::TOOLTIP_EXPAND_OUTLINE.get()
            };
            bar = bar.child(with_folio_tooltip(
                "pdf-tab-outline-tip",
                "tab-bar",
                pdf_outline_tip,
                Button::new("pdf-tab-outline")
                    .ghost()
                    .compact()
                    .with_size(px(16.))
                    .w(px(26.))
                    .h(px(26.))
                    .rounded(RADIUS.chip)
                    .when(outline_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
                    .icon(crate::ui::icon(IconName::ListTree).size(px(15.)))
                    .accessibility_label(pdf_outline_tip)
                    .on_click(cx.listener(move |_, _, window, cx| {
                        outline_pane.update(cx, |pane, cx| pane.toggle_outline(window, cx));
                        cx.notify();
                    })),
            ));
        } else if !special_open
            && !self.documents.active.is_empty()
            && files::is_tex(Path::new(&self.documents.active))
        {
            let outline_open = self.latex.nav_open;
            let outline_tip = if outline_open {
                crate::i18n::workspace::TOOLTIP_COLLAPSE_OUTLINE.get()
            } else {
                crate::i18n::workspace::TOOLTIP_EXPAND_OUTLINE.get()
            };
            bar = bar.child(with_folio_tooltip(
                "latex-tab-outline-tip",
                "tab-bar",
                outline_tip,
                Button::new("latex-tab-outline")
                    .ghost()
                    .compact()
                    .with_size(px(16.))
                    .w(px(26.))
                    .h(px(26.))
                    .rounded(RADIUS.chip)
                    .when(outline_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
                    .icon(crate::ui::icon(IconName::ListTree).size(px(15.)))
                    .accessibility_label(outline_tip)
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.latex.toggle_nav();
                        if app.latex.nav_open {
                            app.refresh_latex_index(cx);
                        }
                        cx.notify();
                    })),
            ));
        }

        if !special_open && !self.documents.tabs.is_empty() {
            bar = bar.child(with_folio_tooltip(
                "editor-tabs-more-tip",
                "tab-bar",
                "更多标签",
                Button::new("editor-tabs-more")
                    .ghost()
                    .compact()
                    .with_size(px(16.))
                    .w(px(26.))
                    .h(px(26.))
                    .rounded(RADIUS.chip)
                    .when(self.tab_more_open, |button| {
                        button.bg(gpui_kit::rgb(palette.selection))
                    })
                    .icon(crate::ui::icon(IconName::Ellipsis).size(px(15.)))
                    .accessibility_label("更多标签")
                    .on_click(cx.listener(|app, _, _, cx| app.toggle_tab_more(cx))),
            ));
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
        let now = Instant::now();
        let reduce_motion = cx.reduce_motion();
        let tab_drag_present = self.documents.tab_reorder.drag.is_some();
        let tab_drag_active = self
            .documents
            .tab_reorder
            .drag
            .as_ref()
            .is_some_and(|drag| drag.active);
        let tab_drag_follow_x = if let Some(drag) = self
            .documents
            .tab_reorder
            .drag
            .as_mut()
            .filter(|drag| drag.active)
        {
            let (pt, moving) = drag.follower.step(now, reduce_motion);
            if moving {
                window.request_animation_frame();
            }
            Some(f32::from(pt.x))
        } else {
            None
        };
        let tab_drag_lift = self
            .documents
            .tab_reorder
            .drag
            .as_ref()
            .filter(|drag| drag.active)
            .map(|drag| {
                if reduce_motion {
                    return 1.0_f32;
                }
                let Some(started) = drag.started_at else {
                    return 1.0;
                };
                let (lift, animating) = folio_ui::lift_pop_curve(started.elapsed().as_secs_f32());
                if animating {
                    window.request_animation_frame();
                }
                lift
            })
            .unwrap_or(1.0);
        let tab_settle_state: Option<(TabDropSettle, f32, f32)> =
            if let Some(settle) = self.documents.tab_reorder.drop_settle.clone() {
                if reduce_motion {
                    self.documents.tab_reorder.drop_settle = None;
                    None
                } else {
                    let (spring_p, active) = folio_ui::spring_settle_progress(
                        settle.started_at.elapsed().as_secs_f32(),
                    );
                    if !active {
                        self.documents.tab_reorder.drop_settle = None;
                        None
                    } else {
                        window.request_animation_frame();
                        Some((settle, spring_p, (1.0 - spring_p).clamp(0.0, 1.0)))
                    }
                }
            } else {
                None
            };
        {
            let mut ripple = self.documents.tab_reorder.ripple.borrow_mut();
            if let Some(drag) = self
                .documents
                .tab_reorder
                .drag
                .as_ref()
                .filter(|drag| drag.active)
            {
                let unchanged = drag.outside
                    || drag.target_slot == drag.from_visible_idx
                    || drag.target_slot == drag.from_visible_idx + 1;
                if unchanged {
                    ripple.clear_gap(now);
                } else {
                    let mut before = Vec::new();
                    let mut after = Vec::new();
                    for (ix, tab) in visible_tabs.iter().enumerate() {
                        if ix == drag.from_visible_idx {
                            continue;
                        }
                        if ix < drag.target_slot {
                            before.push(tab.clone());
                        } else {
                            after.push(tab.clone());
                        }
                    }
                    let neighbors = before
                        .into_iter()
                        .rev()
                        .enumerate()
                        .map(|(n, tab)| (tab, -1.0_f32, n))
                        .chain(after.into_iter().enumerate().map(|(n, tab)| (tab, 1.0_f32, n)));
                    ripple.set_gap(drag.target_slot as u64 + 1, neighbors, now);
                }
            } else {
                ripple.clear_gap(now);
            }
            if ripple.advance(now, reduce_motion) {
                window.request_animation_frame();
            }
        }
        let lift_clamped = tab_drag_lift.clamp(0.0, 1.0);
        let drag_source_path = self
            .documents
            .tab_reorder
            .drag
            .as_ref()
            .filter(|drag| drag.active)
            .map(|drag| drag.path.clone());
        let settling_path_and_rem = tab_settle_state
            .as_ref()
            .map(|(settle, _, rem)| (settle.path.clone(), *rem));
        let indicator_path = visible_tabs
            .iter()
            .any(|path| path == &self.documents.active)
            .then(|| self.documents.active.clone());
        let tab_selection = self.tab_selection.clone();
        let selection_alpha = if let Some(selected) = indicator_path.as_deref() {
            if drag_source_path.as_deref() == Some(selected) {
                1.0 - (1.0 - 0.35) * lift_clamped
            } else if let Some((settle_path, rem)) = settling_path_and_rem.as_ref()
                && settle_path == selected
            {
                1.0 - (1.0 - 0.35) * *rem
            } else {
                1.0
            }
        } else {
            1.0
        };
        let selection_layer = indicator_path.clone().map(|selected| {
            let mut color: Rgba = gpui_kit::rgb(palette.selection).into();
            color.a *= selection_alpha;
            tab_selection
                .layer(selected, color)
                .radius(RADIUS.chip)
                .animated(false)
                .scope(visible_tabs.clone())
        });
        let tab_shell = |
            id: SharedString,
            title: String,
            current: bool,
            animated: bool,
            indicator_target: bool,
            in_slot: bool,
            truncation: Option<crate::ui::TruncationProbe>,
        | {
            let tab_selection = tab_selection.clone();
            div()
                .id(id)
                .relative()
                .when(in_slot, |tab| tab.w_full())
                .when(!in_slot, |tab| {
                    tab.w(px(164.))
                        .min_w_0()
                        .flex_shrink(1.)
                        .when(current, |tab| tab.flex_shrink_0().max_w(relative(0.65)))
                })
                .h(px(crate::ui::TAB_HEIGHT))
                .px(SPACING.inset)
                .rounded(RADIUS.chip)
                .flex()
                .overflow_hidden()
                .items_center()
                .gap(SPACING.inline_tight)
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
                    tab.child(tab_selection.marker())
                })
                .when(show_background, |tab| {
                    tab.focusable().tab_stop(true).focus_visible(move |s| s.bg(tab_hover_bg))
                })
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(TAB_FONT_SIZE))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(title.clone())
                        .when_some(truncation, |el, probe| {
                            el.child(crate::ui::measure_text_truncation(title, probe))
                        }),
                )
        };

        let anchors = self.documents.tab_reorder.anchors.clone();
        let strip_bounds_cell = self.documents.tab_reorder.strip_bounds.clone();
        let can_reorder_tabs = visible_tabs.len() > 1;
        bar = bar.child(
            div()
                .id("editor-tabs")
                .relative()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .overflow_hidden()
                .child(
                    canvas(
                        move |bounds, _, _| {
                            strip_bounds_cell.set(bounds);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .children(selection_layer)
                .children(visible_tabs.iter().enumerate().map(|(idx, path)| {
                    let current = !special_open && self.documents.active == *path;
                    let title = tab_title(path);
                    let switch_path = path.clone();
                    let close_path = path.clone();
                    let tooltip_path = path.clone();
                    let drag_path = path.clone();
                    let menu_path = path.clone();
                    let menu_app = cx.entity();
                    let drag_visible_tabs = visible_tabs.clone();
                    let is_drag_source = drag_source_path.as_deref() == Some(path.as_str());
                    let settle_remaining = settling_path_and_rem
                        .as_ref()
                        .filter(|(settle_path, _)| settle_path == path)
                        .map(|(_, rem)| *rem)
                        .unwrap_or(0.0);
                    let drag_source_opacity = 1.0 - (1.0 - 0.35) * lift_clamped;
                    let ripple_x = if is_drag_source {
                        0.0
                    } else {
                        self.documents.tab_reorder.ripple.borrow().offset(path)
                    };
                    let tab_probe =
                        crate::ui::TruncationProbe::with_fallback(tooltip_path != title);
                    let tab = tab_shell(
                        SharedString::from(format!("editor-tab-{path}")),
                        title,
                        current,
                        true,
                        indicator_path.as_deref() == Some(path.as_str()),
                        true,
                        Some(tab_probe.clone()),
                    )
                    .cursor(if tab_drag_active {
                        folio_ui::REORDER_DRAG_CURSOR
                    } else {
                        folio_ui::REORDER_HOVER_CURSOR
                    })
                    .when(ripple_x.abs() > 0.05, |tab| tab.left(px(ripple_x)))
                    .when(is_drag_source, |tab| {
                        tab.opacity(drag_source_opacity)
                            .bg(fg_alpha(palette.accent, 0.06 * lift_clamped))
                    })
                    .when(!is_drag_source && settle_remaining > 0.004, |tab| {
                        tab.opacity(1.0 - (1.0 - 0.35) * settle_remaining)
                    })
                    .when(can_reorder_tabs, |tab| {
                        tab.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |app, ev: &MouseDownEvent, _, cx| {
                                app.start_tab_drag(
                                    drag_path.clone(),
                                    idx,
                                    drag_visible_tabs.clone(),
                                    ev,
                                    cx,
                                );
                            }),
                        )
                    })
                    .when(!tab_drag_active, |tab| {
                        tab.folio_tooltip_when("tab-bar", tooltip_path.clone(), tab_probe)
                    })
                    .on_click(cx.listener(move |app, _, window, cx| {
                        if app.documents.tab_reorder.take_suppressed_click(&switch_path) {
                            return;
                        }
                        app.activate_tab(&switch_path, window, cx);
                    }))
                    .folio_context_menu(move |menu, _, cx| {
                        populate_tab_context_menu(menu, menu_app.clone(), menu_path.clone(), false, cx)
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(with_folio_tooltip(
                                SharedString::from(format!("close-editor-tab-tip-{path}")),
                                "tab-bar",
                                crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get(),
                                Button::new(SharedString::from(format!("close-editor-tab-{path}")))
                                    .ghost()
                                    .compact()
                                    .with_size(px(16.))
                                    .w(px(18.))
                                    .h(px(18.))
                                    .flex_shrink_0()
                                    .icon(crate::ui::icon(IconName::Close).size(px(12.)))
                                    .accessibility_label(
                                        crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get(),
                                    )
                                    .on_click(cx.listener(move |app, _, window, cx| {
                                        cx.stop_propagation();
                                        app.close_tab(&close_path, window, cx);
                                    })),
                            )),
                    );
                    div()
                        .relative()
                        .w(px(164.))
                        .min_w_0()
                        .flex_shrink(1.)
                        .when(current, |slot| slot.flex_shrink_0().max_w(relative(0.65)))
                        .h(px(crate::ui::TAB_HEIGHT))
                        .child(tab_anchor_marker(anchors.clone(), path.clone()))
                        .child(tab)
                        .into_any_element()
                }))
                .when(cards_open, |strip| {
                    let cards_probe = crate::ui::TruncationProbe::new();
                    strip.child(
                        tab_shell(
                            SharedString::from("editor-tab-cards"),
                            crate::i18n::cards::WALL_TITLE.get().to_owned(),
                            true,
                            false,
                            false,
                            false,
                            Some(cards_probe.clone()),
                        )
                        .folio_tooltip_when(
                            "tab-bar",
                            crate::i18n::cards::WALL_TITLE.get(),
                            cards_probe,
                        )
                        .child(with_folio_tooltip(
                            "close-editor-tab-cards-tip",
                            "tab-bar",
                            crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get(),
                            Button::new("close-editor-tab-cards")
                                .ghost()
                                .compact()
                                .with_size(px(16.))
                                .w(px(18.))
                                .h(px(18.))
                                .flex_shrink_0()
                                .icon(crate::ui::icon(IconName::Close).size(px(12.)))
                                .accessibility_label(
                                    crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get(),
                                )
                                .on_click(cx.listener(|app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.close_cards(window, cx);
                                })),
                        )),
                    )
                })
                .when(graph_open, |strip| {
                    let graph_probe = crate::ui::TruncationProbe::new();
                    strip.child(
                        tab_shell(
                            SharedString::from("editor-tab-graph"),
                            crate::i18n::graph::TAB_TITLE.get().to_owned(),
                            true,
                            false,
                            false,
                            false,
                            Some(graph_probe.clone()),
                        )
                        .folio_tooltip_when(
                            "tab-bar",
                            crate::i18n::graph::TAB_TITLE.get(),
                            graph_probe,
                        )
                        .child(with_folio_tooltip(
                            "close-editor-tab-graph-tip",
                            "tab-bar",
                            crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get(),
                            Button::new("close-editor-tab-graph")
                                .ghost()
                                .compact()
                                .with_size(px(16.))
                                .w(px(18.))
                                .h(px(18.))
                                .flex_shrink_0()
                                .icon(crate::ui::icon(IconName::Close).size(px(12.)))
                                .accessibility_label(
                                    crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get(),
                                )
                                .on_click(cx.listener(|app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.close_graph(window, cx);
                                })),
                        )),
                    )
                })
                .when(database_open, |strip| {
                    let db_probe = crate::ui::TruncationProbe::new();
                    strip.child(
                        tab_shell(
                            SharedString::from("editor-tab-database"),
                            crate::i18n::database::TAB_TITLE.get().to_owned(),
                            true,
                            false,
                            false,
                            false,
                            Some(db_probe.clone()),
                        )
                        .folio_tooltip_when(
                            "tab-bar",
                            crate::i18n::database::TAB_TITLE.get(),
                            db_probe,
                        )
                        .child(with_folio_tooltip(
                            "close-editor-tab-database-tip",
                            "tab-bar",
                            crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get(),
                            Button::new("close-editor-tab-database")
                                .ghost()
                                .compact()
                                .with_size(px(16.))
                                .w(px(18.))
                                .h(px(18.))
                                .flex_shrink_0()
                                .icon(crate::ui::icon(IconName::Close).size(px(12.)))
                                .accessibility_label(
                                    crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get(),
                                )
                                .on_click(cx.listener(|app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.close_database(window, cx);
                                })),
                        )),
                    )
                })
                .when(scholar_open, |strip| {
                    let scholar_probe = crate::ui::TruncationProbe::new();
                    strip.child(
                        tab_shell(
                            SharedString::from("editor-tab-scholar"),
                            crate::i18n::scholar::TAB_TITLE.get().to_owned(),
                            true,
                            false,
                            false,
                            false,
                            Some(scholar_probe.clone()),
                        )
                        .folio_tooltip_when(
                            "tab-bar",
                            crate::i18n::scholar::TAB_TITLE.get(),
                            scholar_probe,
                        )
                        .child(with_folio_tooltip(
                            "close-editor-tab-scholar-tip",
                            "tab-bar",
                            crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get(),
                            Button::new("close-editor-tab-scholar")
                                .ghost()
                                .compact()
                                .with_size(px(16.))
                                .w(px(18.))
                                .h(px(18.))
                                .flex_shrink_0()
                                .icon(crate::ui::icon(IconName::Close).size(px(12.)))
                                .accessibility_label(
                                    crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get(),
                                )
                                .on_click(cx.listener(|app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.close_scholar(window, cx);
                                })),
                        )),
                    )
                })
                .child({
                    let menu_app = cx.entity();
                    with_folio_tooltip(
                        "editor-tabs-new-tip",
                        "tab-bar",
                        crate::i18n::workspace::TOOLTIP_NEW_FILE_MENU.get(),
                        Button::new("editor-tabs-new")
                            .ghost()
                            .compact()
                            .with_size(px(16.))
                            .w(px(26.))
                            .h(px(26.))
                            .flex_shrink_0()
                            .rounded(RADIUS.chip)
                            .icon(crate::ui::icon(IconName::Plus).size(px(14.)))
                            .accessibility_label(
                                crate::i18n::workspace::TOOLTIP_NEW_FILE_MENU.get(),
                            )
                            .folio_dropdown_menu(move |menu, _, _| {
                                Self::populate_new_menu(menu, menu_app.clone(), None, false)
                            }),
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
            let backlinks_badge = if total_backlinks > 99 {
                "99+".to_owned()
            } else {
                total_backlinks.to_string()
            };
            bar = bar.child(with_folio_tooltip(
                "canvas-backlinks-pill-tip",
                "tab-bar",
                tooltip,
                div()
                    .relative()
                    .flex_shrink_0()
                    .child(
                        Button::new("canvas-backlinks-pill")
                            .ghost()
                            .compact()
                            .with_size(px(15.))
                            .w(px(26.))
                            .h(px(24.))
                            .rounded(RADIUS.chip)
                            .icon(crate::ui::icon(pill_icon).size(px(14.)))
                            .accessibility_label(tooltip)
                            .folio_dropdown_menu(move |mut menu, _, cx| {
                                let md_backlinks =
                                    &app.read(cx).documents.active_markdown_backlinks;
                                menu = menu.min_w(px(236.));
                                if !md_backlinks.is_empty() {
                                    menu = menu.label(
                                        crate::i18n::workspace::MARKDOWN_BACKLINKS_MENU_HEADER
                                            .get(),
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
                                                        app.open_markdown_backlink(
                                                            &item, window, cx,
                                                        );
                                                    });
                                                }),
                                        );
                                    }
                                }
                                if !md_backlinks.is_empty() && !canvas_backlinks.is_empty() {
                                    menu = menu.separator();
                                }
                                if !canvas_backlinks.is_empty() {
                                    menu = menu
                                        .label(crate::i18n::canvas::BACKLINKS_MENU_HEADER.get());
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
                                                        app.open_canvas_backlink(
                                                            &item, window, cx,
                                                        );
                                                    });
                                                }),
                                        );
                                    }
                                }
                                menu
                            }),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(-2.))
                            .right(px(-2.))
                            .min_w(px(13.))
                            .h(px(13.))
                            .px(px(3.))
                            .rounded_full()
                            .bg(gpui_kit::rgb(palette.border))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(9.))
                            .line_height(relative(1.))
                            .text_color(gpui_kit::rgb(palette.text))
                            .child(backlinks_badge),
                    ),
            ));
        }

        if !special_open && !self.documents.active.is_empty() {
            let local_open = self.right_panel.is_showing(RightPanelView::Graph);
            if files::is_tex(Path::new(&self.documents.active)) && !self.build.is_busy() {
                let tip = crate::i18n::workspace::TEX_DIFF_FILE.get();
                bar = bar.child(with_folio_tooltip(
                    "tex-diff-tip",
                    "tab-bar",
                    tip,
                    Button::new("tex-diff")
                        .ghost()
                        .compact()
                        .w(px(26.))
                        .h(px(24.))
                        .rounded(RADIUS.chip)
                        .icon(crate::ui::icon(IconName::FileDiff).size(px(14.)))
                        .accessibility_label(tip)
                        .on_click(cx.listener(|app, _, window, cx| app.toggle_revision_menu(window, cx))),
                ));
            }
            if self.documents.open.contains_key(&self.documents.active)
                && matches!(files::FileKind::for_open_path(Path::new(&self.documents.active)), files::FileKind::Markdown | files::FileKind::Text)
            {
                bar = bar.child(self.history_toggle(PaneKey::tab(&self.documents.active), cx));
            }
            bar = bar.child(with_folio_tooltip(
                "tab-local-graph-toggle-tip",
                "tab-bar",
                crate::i18n::graph::TOOLTIP_OPEN_LOCAL_GRAPH.get(),
                Button::new("tab-local-graph-toggle")
                    .ghost()
                    .compact()
                    .with_size(px(15.))
                    .w(px(26.))
                    .h(px(24.))
                    .rounded(RADIUS.chip)
                    .when(local_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
                    .icon(crate::ui::icon(IconName::ChartNetwork).size(px(14.)))
                    .accessibility_label(crate::i18n::graph::TOOLTIP_OPEN_LOCAL_GRAPH.get())
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.toggle_local_graph_panel(window, cx);
                    })),
            ));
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
                palette,
                cx,
            );
        } else if !special_open
            && files::is_canvas(&self.documents.active)
            && let Some(canvas_pane) = self.documents.canvas_panes.get(&PaneKey::tab(&self.documents.active))
        {
            bar = canvas_toolbar_actions(
                bar,
                canvas_pane,
                SharedString::from(format!("canvas-tab-grid:{}", self.documents.active)),
                SharedString::from(format!("canvas-tab-export:{}", self.documents.active)),
                SharedString::from(format!("canvas-copy-document:{}", self.documents.active)),
                palette,
                cx,
            );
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

        let mut overlays: Vec<AnyElement> = Vec::new();
        let tab_drag_card_spec: Option<(String, f32, f32, f32, f32)> =
            if let Some(drag) = self
                .documents
                .tab_reorder
                .drag
                .as_ref()
                .filter(|drag| drag.active)
            {
                let fx = tab_drag_follow_x.unwrap_or(drag.current_x);
                Some((
                    drag.path.clone(),
                    fx - drag.grab_offset_x,
                    drag.tab_top - TAB_LIFT_TOP_OFFSET_PX * tab_drag_lift,
                    drag.tab_width,
                    tab_drag_lift,
                ))
            } else if let Some((settle, spring_p, remaining)) = &tab_settle_state {
                let measured_x = self
                    .documents
                    .tab_reorder
                    .anchors
                    .borrow()
                    .get(&settle.path)
                    .map(|b| f32::from(b.left()));
                let target_x = match measured_x {
                    Some(x)
                        if (x - settle.previous_source_x).abs() > 0.5
                            || (settle.fallback_target_x - settle.previous_source_x).abs() <= 0.5 =>
                    {
                        x
                    }
                    _ => settle.fallback_target_x,
                };
                let x = settle.release_x + (target_x - settle.release_x) * *spring_p;
                let y = settle.tab_top - TAB_LIFT_TOP_OFFSET_PX * (1.0 - *spring_p);
                Some((settle.path.clone(), x, y, settle.tab_width, *remaining))
            } else {
                None
            };
        if let Some((path, card_x, card_y, card_w, lift)) = tab_drag_card_spec {
            let lift = lift.clamp(0.0, 1.0);
            let is_active = !special_open && self.documents.active == path;
            let font_family = crate::ui::sans_font(&self.settings.interface_font);
            let card_bg = if is_active {
                mix_color(
                    palette.surface,
                    palette.selection,
                    if palette.is_dark() { 0.85 } else { 0.92 },
                )
            } else {
                gpui_kit::rgb(palette.surface)
            };
            let card_border = fg_alpha(palette.border, 0.35 + 0.55 * lift);
            let shadows = vec![
                BoxShadow::new(px(0.), px(6. * lift), hsla(0., 0., 0., 0.14 * lift))
                    .blur_radius(px(16. * lift)),
                BoxShadow::new(px(0.), px(2. * lift), hsla(0., 0., 0., 0.07 * lift))
                    .blur_radius(px(5. * lift)),
            ];
            overlays.push(
                deferred(
                    anchored()
                        .position(point(px(card_x), px(card_y)))
                        .position_mode(AnchoredPositionMode::Window)
                        .snap_to_window_with_margin(px(2.))
                        .child(
                            div()
                                .w(px(card_w.clamp(72.0, 240.0)))
                                .h(px(crate::ui::TAB_HEIGHT))
                                .px(SPACING.inset)
                                .rounded(RADIUS.chip)
                                .bg(Rgba { a: 0.92, ..card_bg })
                                .border_1()
                                .border_color(card_border)
                                .shadow(shadows)
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .overflow_hidden()
                                .font_family(font_family)
                                .text_color(gpui_kit::rgb(if is_active {
                                    palette.text
                                } else {
                                    palette.muted
                                }))
                                .when(is_active, |el| el.font_medium())
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(TAB_FONT_SIZE))
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(tab_title(&path)),
                                )
                                .child(
                                    crate::ui::icon(IconName::Close)
                                        .size(px(12.))
                                        .text_color(gpui_kit::rgb(palette.muted)),
                                ),
                        ),
                )
                .with_priority(3)
                .into_any_element(),
            );
        }

        let tab_drop_target: Option<Bounds<Pixels>> = self
            .documents
            .tab_reorder
            .drag
            .as_ref()
            .filter(|drag| drag.active)
            .and_then(|drag| {
                let unchanged = drag.outside
                    || drag.target_slot == drag.from_visible_idx
                    || drag.target_slot == drag.from_visible_idx + 1;
                if unchanged || visible_tabs.is_empty() {
                    return None;
                }
                let anchors = self.documents.tab_reorder.anchors.borrow();
                let line_x = if drag.target_slot == 0 {
                    anchors.get(&visible_tabs[0]).map(|b| f32::from(b.left()))
                } else if drag.target_slot >= visible_tabs.len() {
                    visible_tabs
                        .last()
                        .and_then(|tab| anchors.get(tab))
                        .map(|b| f32::from(b.right()))
                } else {
                    let prev_right = anchors
                        .get(&visible_tabs[drag.target_slot - 1])
                        .map(|b| f32::from(b.right()));
                    let next_left = anchors
                        .get(&visible_tabs[drag.target_slot])
                        .map(|b| f32::from(b.left()));
                    match (prev_right, next_left) {
                        (Some(r), Some(l)) => Some((r + l) * 0.5),
                        (Some(r), None) => Some(r),
                        (None, Some(l)) => Some(l),
                        (None, None) => None,
                    }
                }?;
                let thick = folio_ui::DROP_INDICATOR_THICKNESS_PX;
                let line_h = (crate::ui::TAB_HEIGHT - 4.0).max(16.0);
                let line_top = drag.tab_top + (crate::ui::TAB_HEIGHT - line_h) * 0.5;
                Some(Bounds::new(
                    point(px(line_x - thick * 0.5), px(line_top)),
                    size(px(thick), px(line_h)),
                ))
            });
        let (sampled_indicator, indicator_anim) = self
            .documents
            .tab_reorder
            .drop_indicator
            .borrow_mut()
            .sample(tab_drop_target, now, reduce_motion);
        if indicator_anim {
            window.request_animation_frame();
        }
        if let Some(sampled) = sampled_indicator {
            let line_color: gpui::Hsla = gpui_kit::rgb(palette.accent).into();
            overlays.push(
                deferred(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            folio_ui::paint_drop_indicator(sampled, line_color, window);
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .with_priority(4)
                .into_any_element(),
            );
        }

        if tab_drag_present {
            let move_entity = cx.weak_entity();
            let up_entity = cx.weak_entity();
            let key_entity = cx.weak_entity();
            let mut capture = canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = move_entity.update(cx, |app, cx| {
                                app.update_tab_drag(ev.position, cx);
                            });
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = up_entity.update(cx, |app, cx| {
                                app.finish_tab_drag(cx);
                            });
                        }
                    });
                    window.on_key_event(move |ev: &KeyDownEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && ev.keystroke.key.as_str() == "escape" {
                            let _ = key_entity.update(cx, |app, cx| {
                                if app.cancel_tab_drag(cx) {
                                    cx.stop_propagation();
                                }
                            });
                        }
                    });
                },
            )
            .absolute();
            capture = if tab_drag_active {
                capture
                    .size_full()
                    .cursor(folio_ui::REORDER_DRAG_CURSOR)
            } else {
                capture.w_0().h_0()
            };
            overlays.push(capture.into_any_element());
        }

        (bar.into_any_element(), overlays)
    }

    fn render_editor_tab_more(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.tab_more_presence.borrow().should_render(self.tab_more_open) {
            return None;
        }
        let palette = crate::theme::palette();
        let active = self.documents.active.clone();
        let font_family = crate::ui::sans_font(&self.settings.interface_font);
        let font_size = px(TAB_FONT_SIZE);
        let row_height = crate::ui::TAB_HEIGHT;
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
            let menu_path = path.clone();
            let menu_app = cx.entity();
            let current = active == *path;
            div()
                .id(SharedString::from(format!("editor-tabs-more-{path}")))
                .w_full()
                .h(px(row_height))
                .px(SPACING.inline)
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .cursor_pointer()
                .text_color(if current { text } else { muted })
                .when(current, |row| row.bg(selection).font_medium())
                .when(!current, |row| row.hover(|hovered| hovered.bg(hover)))
                .on_click(cx.listener(move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.close_tab_more(cx);
                    app.activate_tab(&switch_path, window, cx);
                }))
                .folio_context_menu(move |menu, _, cx| {
                    populate_tab_context_menu(menu, menu_app.clone(), menu_path.clone(), true, cx)
                })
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
            .top(px(
                crate::ui::PANE_HEADER_HEIGHT + f32::from(SPACING.inline_tight),
            ))
            .left(SPACING.inline)
            .min_w(px(188.))
            .max_w(px(256.))
            .font_family(font_family)
            .text_size(font_size)
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("editor-tabs-more-list")
                    .relative()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("editor-tabs-more-scroll")
                            .max_h(px(320.))
                            .p(px(6.))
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
                            .top(SPACING.inline_tight)
                            .bottom(SPACING.inline_tight)
                            .child(crate::ui::scrollbar_vertical_popover(&self.tab_more_scroll)),
                    ),
            );
        crate::ui::popover_panel(
            "editor-tabs-more-panel",
            self.tab_more_open,
            &mut self.tab_more_presence,
            popover,
            crate::ui::RevealAnchor::TopLeft,
            px(crate::ui::PANE_HEADER_HEIGHT),
            cx.listener(|app, _, _, cx| app.close_tab_more(cx)),
            cx.reduce_motion(),
            window,
        )
    }

    pub(in crate::workspace) fn render_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let cards_open = self.cards.is_open();
        let graph_open = self.graph.is_open();
        let database_open = self.database.is_open();
        let scholar_open = self.scholar.is_open();
        let tab_more_panel = if !self.zen_mode {
            self.render_editor_tab_more(window, cx)
        } else {
            None
        };
        let has_open_document = self.documents.open.contains_key(&self.documents.active);
        let show_background = !cards_open
            && !graph_open
            && !database_open
            && !scholar_open
            && self.has_visible_background()
            && (self.documents.active.is_empty() || has_open_document);
        let mut area = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .when(!show_background && !self.zen_mode, |area| {
                area.rounded(px(crate::ui::PANEL_RADIUS))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, _, _, _| app.documents.clear_reading_focus()),
            );
        let mut tab_overlays = Vec::new();
        if !self.zen_mode
            && (!self.documents.tabs.is_empty() || cards_open || graph_open || database_open || scholar_open)
        {
            let (tab_bar, overlays) = self.render_editor_tab_bar(show_background, window, cx);
            area = area.child(tab_bar);
            tab_overlays = overlays;
        }
        if let Some(popover) = tab_more_panel {
            area = area.child(popover);
        }
        if let Some(menu) = self.render_revision_menu(window, cx) {
            area = area.child(menu);
        }
        let document = self.documents.open.get(&self.documents.active);
        let content_active = self.documents.active.clone();
        let content_generation = self.documents.tab_anim_gen;
        let mut content = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden();
        if cards_open {
            content = content.child(div().flex_1().min_h_0().min_w_0().overflow_hidden().child(self.cards.render_wall()));
        } else if graph_open {
            content = content.child(div().flex_1().min_h_0().min_w_0().overflow_hidden().child(self.graph.render_global()));
        } else if database_open {
            if let Some(instant) = self.database.render_instant() {
                content = content.child(div().flex_1().min_h_0().min_w_0().overflow_hidden().child(instant));
            }
        } else if scholar_open {
            content = content.child(div().flex_1().min_h_0().min_w_0().overflow_hidden().child(self.scholar.render()));
        } else if let Some(document) = document {
            if let Some(banner) = self.render_document_status_banner(&self.documents.active, document, cx) {
                content = content.child(banner);
            }
            if let Some(markdown) = self.documents.markdown_panes.get(&PaneKey::tab(&self.documents.active)) {
                content = content.child(div().flex_1().min_h_0().child(markdown.clone()));
            } else if let Some(canvas) = self.documents.canvas_panes.get(&PaneKey::tab(&self.documents.active)) {
                content = content.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .child(canvas.clone()),
                );
            } else if let Some(base) = self.documents.base_panes.get(&PaneKey::tab(&self.documents.active)) {
                let mut slot = div().flex_1().min_w_0().min_h_0().overflow_hidden();
                if !self.database.is_fullscreen_pane(base) {
                    slot = slot.child(base.clone());
                }
                content = content.child(slot);
            } else if files::is_tex(Path::new(&self.documents.active)) {
                let active_path = self.documents.active.clone();
                let hover_path = active_path.clone();
                let hover_editor = document.editor.clone();
                let dbl_path = active_path.clone();
                let dbl_editor = document.editor.clone();
                let editor_surface = div()
                    .id("latex-editor-surface-host")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .on_mouse_move(cx.listener(move |app, ev: &MouseMoveEvent, _, cx| {
                        app.latex_handle_editor_mouse_move(
                            &hover_path,
                            &hover_editor,
                            ev.position,
                            ev.modifiers,
                            cx,
                        );
                    }))
                    .on_hover(cx.listener(|app, hovered: &bool, _, cx| {
                        if !*hovered {
                            app.latex.last_editor_mouse = None;
                            if app.latex.dismiss_hover_preview() {
                                cx.notify();
                            }
                        }
                    }))
                    .capture_any_mouse_down(cx.listener(
                        move |app, ev: &MouseDownEvent, window, cx| {
                            if ev.button == MouseButton::Left && ev.click_count == 2
                                && app.latex_try_open_formula_modal_at(
                                    &dbl_path,
                                    &dbl_editor,
                                    ev.position,
                                    window,
                                    cx,
                                )
                            {
                                cx.stop_propagation();
                            }
                        },
                    ))
                    .child(self.render_code_editor_surface(
                        SharedString::from("code-editor-surface"),
                        PaneKey::tab(&self.documents.active),
                        &document.editor,
                        document,
                        Some("editor-zoom-hud"),
                        cx,
                    ));
                let rename_bar = self.render_latex_rename_bar(cx);
                let refs_drawer = self.render_latex_references_drawer(window, cx);
                let (nav_drawer, nav_resize) = self.render_latex_nav_drawer(window, cx);
                let main_col = div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .child(editor_surface)
                            .when_some(rename_bar, |el, bar| el.child(bar)),
                    )
                    .when_some(refs_drawer, |col, drawer| col.child(drawer));
                content = content.child(
                    div()
                        .id("latex-editor-split-host")
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .flex_row()
                        .overflow_hidden()
                        .on_drag_move(cx.listener(
                            |app, ev: &DragMoveEvent<crate::latex::nav_panel::LatexNavResizeDrag>, _, cx| {
                                if let Some((start_x, start_w)) = app.latex.nav_drag {
                                    let delta = f32::from(ev.event.position.x) - start_x;
                                    let next = (start_w + delta).clamp(
                                        crate::latex::nav_panel::NAV_PANEL_MIN_WIDTH,
                                        crate::latex::nav_panel::NAV_PANEL_MAX_WIDTH,
                                    );
                                    if (app.latex.nav_width - next).abs() >= 1.0 {
                                        app.latex.nav_width = next;
                                        app.latex.nav_tab_selection.reset();
                                        cx.notify();
                                    }
                                }
                            },
                        ))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|app, _, _, _| {
                                app.latex.nav_drag = None;
                            }),
                        )
                        .when_some(nav_drawer, |row, drawer| row.child(drawer))
                        .when_some(nav_resize, |row, handle| row.child(handle))
                        .child(main_col),
                );
            } else {
                content = content.child(self.render_code_editor_surface(
                    SharedString::from("code-editor-surface"),
                    PaneKey::tab(&self.documents.active),
                    &document.editor,
                    document,
                    Some("editor-zoom-hud"),
                    cx,
                ));
            }
        } else if let Some(viewer) = self.documents.viewer(&PaneKey::tab(&self.documents.active)) {
            content = content.child(div().flex_1().min_h_0().child(viewer));
        } else if self.documents.active.is_empty() {
            content = content.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(SPACING.stack)
                    .text_color(rgb(MUTED))
                    .child(div().text_xl().child("Folio"))
                    .when(self.projects.directory().is_none(), |area| {
                        area.child(button("welcome-open-file", crate::i18n::workspace::OPEN_FILE.get()).on_click(
                            cx.listener(|app, _, window, cx| app.open_file_dialog(window, cx)),
                        ))
                    }),
            );
        }
        let history = (!graph_open && !database_open && has_open_document)
            .then(|| self.history_surface(&PaneKey::tab(&content_active), window, cx)).flatten();
        let content_wrapper = div()
            .relative()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(history.unwrap_or_else(|| content.into_any_element()))
            .children(self.documents.review.as_ref().map(|review| review.render(window, cx)));
        area = if content_active.is_empty() || cx.reduce_motion() {
            area.child(content_wrapper)
        } else {
            area.child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(content_wrapper)
                    .with_animation(
                        SharedString::from(format!(
                            "doc-tab-content-{content_active}-{content_generation}"
                        )),
                        Animation::new(std::time::Duration::from_millis(240)),
                        move |el, t| {
                            let opacity = crate::ui::motion::standard_curve(
                                (t * 240.0 / 160.0).min(1.0),
                            );
                            el.opacity(opacity)
                        },
                    ),
            )
        };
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
            let outline_peeking = md_pane.read(cx).is_outline_peek_open();
            let outline_tip = if outline_open {
                crate::i18n::workspace::TOOLTIP_COLLAPSE_OUTLINE.get()
            } else {
                crate::i18n::workspace::TOOLTIP_EXPAND_OUTLINE.get()
            };
            let hover_pane = md_pane.clone();
            let palette = crate::theme::palette();
            area = area.child(
                div()
                    .id("zen-outline-zone")
                    .absolute()
                    .top(SPACING.stack)
                    .left(px(docked_w + f32::from(SPACING.inset)))
                    .opacity(if outline_open { 0.36 } else { 0.28 })
                    .hover(|s| s.opacity(1.0))
                    .on_hover(move |hovered, window, cx| {
                        hover_pane.update(cx, |pane, cx| {
                            pane.on_outline_peek_trigger_hover(*hovered, window, cx);
                        });
                    })
                    .when(!outline_peeking, |el| {
                        el.folio_tooltip("zen-controls", outline_tip)
                    })
                    .child(
                        Button::new("zen-outline-toggle")
                            .ghost()
                            .compact()
                            .with_size(px(16.))
                            .w(px(26.))
                            .h(px(26.))
                            .rounded(RADIUS.chip)
                            .bg(gpui_kit::rgb(palette.surface))
                            .border_1()
                            .border_color(gpui_kit::rgb(palette.border))
                            .shadow_sm()
                            .icon(crate::ui::icon(IconName::ListTree))
                            .accessibility_label(outline_tip)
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
        if !tab_overlays.is_empty() {
            area = area.children(tab_overlays);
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
                    .px(SPACING.inset_surface)
                    .py(SPACING.stack_tight)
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
                    .gap(SPACING.stack)
                    .px(SPACING.inset_surface)
                    .py(SPACING.stack_tight)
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

    pub(super) fn open_code_find_bar(
        &mut self,
        key: PaneKey,
        editor: Entity<EditorState>,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bar = self
            .documents
            .code_find_bars
            .entry(key)
            .or_insert_with(|| super::find_bar::CodeEditorFindBar::new(editor, window, cx))
            .clone();
        bar.update(cx, |bar, cx| bar.open(replace, window, cx));
        cx.notify();
    }

    pub(super) fn render_code_editor_surface(
        &self,
        id: SharedString,
        pane_key: PaneKey,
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
        let is_tex_source = files::is_tex(&document.path)
            || document
                .path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("bib"));
        let synctex_shortcut: SharedString =
            AppSettings::format_key_badge(&self.settings.key_for("synctex_forward")).into();
        let workspace = cx.entity().downgrade();
        let question_badges: Vec<AnyElement> = {
            let questions = self.active_questions(cx);
            if questions.is_empty() {
                Vec::new()
            } else {
                let ed = editor.read(cx);
                let input_bounds = ed.input_bounds();
                let doc_text = document.buffer.text();
                questions
                    .iter()
                    .enumerate()
                    .filter_map(|(index, q)| {
                        let crate::ai::QuestionSource::Source {
                            path, occurrence, ..
                        } = &q.source
                        else {
                            return None;
                        };
                        if path != &document.path {
                            return None;
                        }
                        let range = crate::ai::find_source_question_range(
                            doc_text,
                            &q.text,
                            *occurrence,
                        )?;
                        let end_bounds = ed.range_to_bounds(&(range.end..range.end))?;
                        if end_bounds.origin.y >= input_bounds.bottom()
                            || end_bounds.bottom() <= input_bounds.top()
                        {
                            return None;
                        }
                        let max_x = (input_bounds.size.width - px(22.)).max(px(0.));
                        let pos = point(
                            (end_bounds.origin.x - input_bounds.origin.x).clamp(px(0.), max_x),
                            (end_bounds.origin.y - input_bounds.origin.y - px(18.)).max(px(0.)),
                        );
                        let clicked = q.clone();
                        Some(
                            folio_ui::question_badge(index + 1, pos)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    app.ask_question(clicked.clone(), window.mouse_position(), window, cx);
                                }))
                                .into_any_element(),
                        )
                    })
                    .collect()
            }
        };
        let find_key_search = pane_key.clone();
        let find_editor_search = editor.clone();
        let find_key_replace = pane_key.clone();
        let find_editor_replace = editor.clone();
        let find_bar = self
            .documents
            .code_find_bars
            .get(&pane_key)
            .filter(|bar| bar.read(cx).is_open())
            .cloned();
        div()
            .id(id)
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p(SPACING.inset_compact)
            .flex()
            .justify_center()
            .on_action(cx.listener(
                move |app, _: &gpui_kit::component::input::Search, window, cx| {
                    app.open_code_find_bar(
                        find_key_search.clone(),
                        find_editor_search.clone(),
                        false,
                        window,
                        cx,
                    );
                },
            ))
            .on_action(cx.listener(
                move |app, _: &gpui_kit::component::input::Replace, window, cx| {
                    app.open_code_find_bar(
                        find_key_replace.clone(),
                        find_editor_replace.clone(),
                        true,
                        window,
                        cx,
                    );
                },
            ))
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
                    .relative()
                    .overflow_hidden()
                    .size_full()
                    .min_w_0()
                    .child(
                        Editor::new(editor)
                            .appearance(false)
                            .bordered(false)
                            .size_full()
                            .text_size(px(self.settings.editor_font_size as f32))
                            .font_family(crate::model::monospace_family(&self.settings.editor_font).to_owned()),
                    )
                    .children(question_badges),
            )
            .when_some(find_bar, |area, bar| area.child(bar))
            .when(document.buffer.char_count() > 0, |area| {
                area.child(crate::ui::char_count_badge(document.buffer.char_count(), None))
            })
            .when_some(
                zoom_hud_id.and_then(|hud_id| self.editor_zoom_hud.render(hud_id)),
                |area, hud| area.child(hud),
            )
            .folio_context_menu(move |menu, window, cx| {
                let ask_editor = menu_editor.clone();
                let ask_path = ask_path.clone();
                let ask_source = ask_source.clone();
                let workspace = workspace.clone();
                let mut extra_top_items = Vec::new();
                let has_synctex = is_tex_source
                    && workspace
                        .read_with(cx, |app, _| app.build.synctex().is_some())
                        .unwrap_or(false);
                if is_tex_source
                    && let Ok(Some(cited_pdf_rel)) = workspace.read_with(cx, |app, cx| {
                        app.cited_pdf_at_editor_position(
                            &menu_editor,
                            Some(window.mouse_position()),
                            cx,
                        )
                    })
                {
                    let pdf_workspace = workspace.clone();
                    extra_top_items.push(
                        FolioMenuItem::new(crate::i18n::media::LATEX_MENU_OPEN_CITED_PDF.get())
                            .icon(IconName::BookOpenText)
                            .on_click(move |_, window, cx| {
                                let _ = pdf_workspace.update(cx, |app, cx| {
                                    app.open_cited_pdf_in_split(&cited_pdf_rel, window, cx);
                                });
                            }),
                    );
                }
                let is_bib_source = ask_path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("bib"));
                let in_project = workspace
                    .read_with(cx, |app, _| app.projects.directory().is_some())
                    .unwrap_or(false);
                if in_project && (is_tex_source || is_bib_source) {
                    let bib_workspace = workspace.clone();
                    let bib_path = ask_path.clone();
                    let bib_editor = menu_editor.clone();
                    extra_top_items.push(
                        FolioMenuItem::new(crate::i18n::media::LATEX_MENU_ADD_BIB_BY_ID.get())
                            .icon(IconName::Library)
                            .on_click(move |_, window, cx| {
                                let cursor_offset = bib_editor.read(cx).selected_range().end;
                                let _ = bib_workspace.update(cx, |app, cx| {
                                    let rel = app.project_relative_path(&bib_path);
                                    let preferred = is_bib_source
                                        .then(|| rel.clone())
                                        .flatten();
                                    let insert_at = is_tex_source
                                        .then(|| rel.map(|r| (r, cursor_offset)))
                                        .flatten();
                                    app.open_latex_bib_add_dialog(
                                        preferred,
                                        insert_at,
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    );
                }
                if has_synctex {
                    let sync_workspace = workspace.clone();
                    let sync_path = ask_path.clone();
                    let sync_editor = menu_editor.clone();
                    let mut show_in_pdf =
                        FolioMenuItem::new(crate::i18n::workspace::MENU_SHOW_IN_PDF.get())
                            .icon(IconName::CircleDot)
                            .on_click(move |_, _, cx| {
                                let _ = sync_workspace.update(cx, |app, cx| {
                                    app.synctex_forward_for_editor(&sync_path, &sync_editor, cx);
                                });
                            });
                    if !synctex_shortcut.is_empty() {
                        show_in_pdf = show_in_pdf.shortcut(synctex_shortcut.clone());
                    }
                    extra_top_items.push(show_in_pdf);
                }
                crate::ui::populate_editor_context_menu(
                    menu,
                    &menu_editor,
                    Some(ask_shortcut.clone()),
                    move |window, cx| {
                        let _ = workspace.update(cx, |app, cx| {
                            if !app.ask_ai_from_source_editor(
                                &ask_editor,
                                ask_path.clone(),
                                window,
                                cx,
                            ) {
                                app.open_ai_with_selection(
                                    ask_source.clone(),
                                    Some(ask_path.clone()),
                                    String::new(),
                                    window,
                                    cx,
                                );
                            }
                        });
                    },
                    extra_top_items,
                    cx,
                )
            })
            .into_any_element()
    }
}
