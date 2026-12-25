//! Knowledge Base PDF library manager and OCR refinement view.

use std::collections::HashSet;

use gpui_kit::{
    assets::IconName,
    base::{Disableable, StyledExt},
    prelude::FluentBuilder,
    *,
};

use super::{
    KbType, PdfManagerFilter, PdfOcrPhase, fg_alpha, filter_chip, kb_desk_bg, kb_paper_shadow,
    mix_color, render_pdf_cover_thumb,
    search_view::middle_ellipsis_dir,
};
use crate::{
    i18n::right_panel as rp,
    rag::store::PdfLibraryItem,
    ui::{RADIUS, SPACING},
    workspace::Workspace,
};

impl Workspace {
    pub(super) fn render_pdf_manager_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.settings.theme.palette;
        let pdf_scroll = window
            .use_keyed_state(("kb-pdf-mgr-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let t = KbType::from_ui_font(self.settings.interface_font_size);
        let panel_w = self.kb_panel_width(window);
        let use_book_tiles = panel_w >= 340.0;
        let card_w = if panel_w >= 640.0 {
            144.0_f32
        } else if panel_w >= 380.0 {
            ((panel_w - 24.0 - 12.0) / 2.0).clamp(144.0, 176.0).floor()
        } else {
            132.0_f32
        };
        let thumb_h = (card_w * 1.28).round();
        let chrome_bg = gpui_kit::rgb(palette.surface);
        let canvas_bg = kb_desk_bg(palette);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let row_hover = mix_color(palette.surface, palette.hover, 0.55);
        let card_shadow = kb_paper_shadow(palette.is_dark());
        let seg_bg = fg_alpha(palette.text, 0.045);
        let kb = &self.right_panel.kb;
        let syncing = self.kb_syncing();
        let ocr_active = !kb.ocr_progress.is_empty();
        let show_ignored = kb.pdf_filter == PdfManagerFilter::Ignored;

        let is_blocked = |item: &PdfLibraryItem| kb.needs_ocr_reminder(item);
        let is_accurate = |item: &PdfLibraryItem| matches!(item.parse_tier.as_str(), "accurate" | "mineru");
        let is_complete_clean = |item: &PdfLibraryItem| item.is_complete && item.last_error.is_none();

        let active_pdfs = || kb.pdf_items.iter().filter(|item| !kb.is_pdf_ignored(item));
        let total_count = active_pdfs().count();
        let ignored_count = kb.pdf_items.len() - total_count;
        let red_count = kb.red_dot_count();
        let complete_count = active_pdfs().filter(|i| is_complete_clean(i)).count();
        let acc_count = active_pdfs().filter(|i| is_accurate(i)).count();
        let running_hashes: HashSet<&str> = kb
            .pdf_items
            .iter()
            .filter(|item| kb.ocr_progress.contains_key(&item.rel_path))
            .map(|item| item.content_hash.as_str())
            .collect();

        let filtered: Vec<&PdfLibraryItem> = kb
            .pdf_items
            .iter()
            .filter(|item| {
                kb.is_pdf_ignored(item) == show_ignored
                    && match kb.pdf_filter {
                        PdfManagerFilter::All | PdfManagerFilter::Ignored => true,
                        PdfManagerFilter::NeedsOcr => is_blocked(item),
                        PdfManagerFilter::Complete => is_complete_clean(item),
                        PdfManagerFilter::Accurate => is_accurate(item),
                    }
            })
            .collect();

        let filtered_paths: Vec<String> = filtered.iter().map(|i| i.rel_path.clone()).collect();
        let all_visible_selected = !filtered.is_empty()
            && filtered
                .iter()
                .all(|item| kb.selected_pdfs.contains(&item.rel_path));
        let selected_count = kb.selected_pdfs.len();
        let selected_exportable_count = kb
            .pdf_items
            .iter()
            .filter(|i| kb.selected_pdfs.contains(&i.rel_path) && i.is_complete)
            .count();

        let only_ocr_targets: Vec<String> = {
            let selected_blocked: Vec<String> = kb
                .pdf_items
                .iter()
                .filter(|i| kb.selected_pdfs.contains(&i.rel_path) && is_blocked(i))
                .map(|i| i.rel_path.clone())
                .collect();
            if !selected_blocked.is_empty() {
                selected_blocked
            } else {
                kb.pdf_items
                    .iter()
                    .filter(|i| is_blocked(i))
                    .map(|i| i.rel_path.clone())
                    .collect()
            }
        };

        let sync_icon = if syncing {
            crate::ui::icon(IconName::LoaderCircle)
                .size(px(15.))
                .text_color(gpui_kit::rgb(palette.accent))
                .with_timed_transformation(crate::ui::loading::spinner(900))
                .into_any_element()
        } else {
            crate::ui::icon(IconName::FolderSync).size(px(15.)).into_any_element()
        };

        let header = div()
            .h(px(crate::ui::PANE_HEADER_HEIGHT))
            .px(SPACING.inset_compact)
            .flex_shrink_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.inline_tight)
            .rounded_t(px(crate::ui::PANEL_RADIUS))
            .bg(chrome_bg)
            .border_b_1()
            .border_color(gpui_kit::rgb(palette.divider))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .min_w_0()
                    .child(
                        crate::ui::panel_toolbar_button("kb-pdf-mgr-back", palette, cx)
                            .icon(crate::ui::icon(IconName::ChevronLeft).size(px(15.)))
                            .tooltip(rp::KB_BACK_TO_SEARCH.get())
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.right_panel.kb.pdf_manager_open = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        crate::ui::icon(IconName::BookOpenText)
                            .w(px(15.))
                            .h(px(15.))
                            .flex_shrink_0()
                            .text_color(gpui_kit::rgb(palette.accent)),
                    )
                    .child(
                        div()
                            .text_size(px(t.title))
                            .font_medium()
                            .text_color(gpui_kit::rgb(palette.text))
                            .text_ellipsis()
                            .child(rp::KB_PDF_MANAGER_TITLE.get()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .flex_shrink_0()
                    .child(
                        crate::ui::panel_toolbar_button("kb-pdf-mgr-sync", palette, cx)
                            .disabled(syncing)
                            .tooltip(if syncing {
                                rp::BADGE_SYNCING.get()
                            } else {
                                rp::KB_SYNC_TOOLTIP.get()
                            })
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.run_kb_sync(false, None, Vec::new(), cx);
                            }))
                            .child(sync_icon),
                    )
                    .child(
                        crate::ui::panel_toolbar_button("kb-pdf-mgr-maximize", palette, cx)
                            .icon(crate::ui::icon(IconName::Maximize2).size(px(15.)))
                            .tooltip(crate::i18n::ai::MAXIMIZE_RESTORE.get())
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.right_panel.toggle_maximized();
                                cx.notify();
                            })),
                    ),
            );

        let pdf_filter_selection = kb.pdf_filter_selection.clone();
        let pdf_selection_layer = pdf_filter_selection
            .layer(kb.pdf_filter, fg_alpha(palette.accent, 0.13))
            .radius(RADIUS.chip);

        let pdf_filter_chip = |id: &'static str,
                           val: PdfManagerFilter,
                           prefix: Option<AnyElement>,
                           label: &'static str,
                           count: usize| {
            let active = kb.pdf_filter == val;
            let pdf_filter_selection = pdf_filter_selection.clone();
            filter_chip(id, active, false, palette, hover_bg, t.meta)
                .when(active, |el| {
                    el.child(pdf_filter_selection.marker())
                })
                .on_click(cx.listener(move |app, _, _, cx| {
                    if app.right_panel.kb.pdf_filter == val {
                        return;
                    }
                    app.right_panel.kb.pdf_filter = val;
                    cx.notify();
                }))
                .when_some(prefix, |el, p| el.child(p))
                .child(label)
                .child(
                    div()
                        .text_size(px(t.micro))
                        .text_color(if active {
                            fg_alpha(palette.accent, 0.85)
                        } else {
                            fg_alpha(palette.muted, 0.75)
                        })
                        .child(count.to_string()),
                )
        };

        let controls = div()
            .px(SPACING.inset)
            .pt(SPACING.stack)
            .pb(SPACING.stack_tight)
            .flex_shrink_0()
            .bg(gpui_kit::rgb(palette.surface))
            .border_b_1()
            .border_color(gpui_kit::rgb(palette.divider))
            .flex()
            .flex_col()
            .gap(SPACING.inline)
            .child(
                div()
                    .relative()
                    .p(SPACING.inline_tight)
                    .rounded(RADIUS.control)
                    .bg(seg_bg)
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(SPACING.inline_tight)
                    .child(pdf_selection_layer)
                    .child(pdf_filter_chip(
                        "pdf-f-all",
                        PdfManagerFilter::All,
                        None,
                        rp::KB_FILTER_ALL.get(),
                        total_count,
                    ))
                    .child(pdf_filter_chip(
                        "pdf-f-ocr",
                        PdfManagerFilter::NeedsOcr,
                        Some(
                            div()
                                .size(px(6.))
                                .rounded_full()
                                .bg(gpui_kit::rgb(if red_count > 0 { 0xd97706 } else { palette.muted }))
                                .into_any_element(),
                        ),
                        rp::KB_PDF_FILTER_NEEDS_OCR.get(),
                        red_count,
                    ))
                    .child(pdf_filter_chip(
                        "pdf-f-complete",
                        PdfManagerFilter::Complete,
                        Some(
                            crate::ui::icon(IconName::Check)
                                .w(px(10.))
                                .h(px(10.))
                                .into_any_element(),
                        ),
                        rp::KB_PDF_FILTER_COMPLETE.get(),
                        complete_count,
                    ))
                    .child(pdf_filter_chip(
                        "pdf-f-acc",
                        PdfManagerFilter::Accurate,
                        Some(
                            crate::ui::icon(IconName::Sparkles)
                                .w(px(10.))
                                .h(px(10.))
                                .into_any_element(),
                        ),
                        rp::KB_PDF_FILTER_ACCURATE.get(),
                        acc_count,
                    ))
                    .child(pdf_filter_chip(
                        "pdf-f-ignored",
                        PdfManagerFilter::Ignored,
                        Some(
                            crate::ui::icon(IconName::EyeOff)
                                .w(px(10.))
                                .h(px(10.))
                                .into_any_element(),
                        ),
                        rp::KB_PDF_FILTER_IGNORED.get(),
                        ignored_count,
                    )),
            )
            .child(
                div()
                    .when(show_ignored, |row| row.hidden())
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(SPACING.inline_tight)
                    .child(
                        div()
                            .id("pdf-select-all")
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .text_size(px(t.meta))
                            .text_color(gpui_kit::rgb(palette.muted))
                            .hover(move |s| s.text_color(gpui_kit::rgb(palette.text)))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let kb = &mut app.right_panel.kb;
                                if all_visible_selected {
                                    for p in &filtered_paths {
                                        kb.selected_pdfs.remove(p);
                                    }
                                } else {
                                    for p in &filtered_paths {
                                        kb.selected_pdfs.insert(p.clone());
                                    }
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .size(px(14.))
                                    .rounded(RADIUS.chip)
                                    .border_1()
                                    .border_color(gpui_kit::rgb(if all_visible_selected {
                                        palette.accent
                                    } else {
                                        palette.border
                                    }))
                                    .when(all_visible_selected, |b| b.bg(gpui_kit::rgb(palette.accent)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(all_visible_selected, |b| {
                                        b.child(
                                            crate::ui::icon(IconName::Check)
                                                .w(px(9.))
                                                .h(px(9.))
                                                .text_color(gpui_kit::rgb(palette.surface)),
                                        )
                                    }),
                            )
                            .child(rp::KB_SELECT_ALL.get()),
                    )
                    .child(
                        div()
                            .text_size(px(t.meta))
                            .text_color(gpui_kit::rgb(palette.muted))
                            .child(rp::kb_selected_count(selected_count)),
                    ),
            )
            .when_some(kb.ocr_error.clone(), |col, msg| {
                col.child(
                    div()
                        .px(SPACING.inset)
                        .py(SPACING.stack_tight)
                        .rounded(RADIUS.card)
                        .bg(mix_color(palette.surface, palette.danger, 0.1))
                        .border_1()
                        .border_color(mix_color(palette.border, palette.danger, 0.35))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .min_w_0()
                                .child(
                                    crate::ui::icon(IconName::ShieldAlert)
                                        .w(px(13.))
                                        .h(px(13.))
                                        .flex_shrink_0()
                                        .text_color(gpui_kit::rgb(palette.danger)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(t.meta))
                                        .text_color(gpui_kit::rgb(palette.danger))
                                        .child(msg),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .flex_shrink_0()
                                .when(!kb.accurate_configured, |banner| {
                                    banner.child(
                                        div()
                                            .id("pdf-mgr-open-settings")
                                            .px(SPACING.inset_compact)
                                            .py(SPACING.inline_tight)
                                            .rounded(RADIUS.chip)
                                            .text_size(px(t.meta))
                                            .font_medium()
                                            .text_color(gpui_kit::rgb(palette.accent))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(|app, _, window, cx| {
                                                app.open_kb_api_settings(window, cx);
                                            }))
                                            .child(rp::KB_OPEN_SETTINGS.get()),
                                    )
                                })
                                .child(
                                    crate::ui::control("pdf-mgr-dismiss-err", IconName::Close).on_click(
                                        cx.listener(|app, _, _, cx| {
                                            app.right_panel.kb.ocr_error = None;
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        ),
                )
            });

        let list_body: AnyElement = if filtered.is_empty() {
            self.render_kb_centered_state(
                IconName::BookOpenText,
                if show_ignored {
                    rp::KB_PDF_IGNORED_EMPTY.get()
                } else {
                    rp::KB_PDF_EMPTY.get()
                },
                None,
                false,
                1.0,
            )
        } else {
            let cards: Vec<AnyElement> = filtered
                .into_iter()
                .enumerate()
                .map(|(idx, item)| {
                    let rel_path = item.rel_path.clone();
                    let content_hash = item.content_hash.clone();
                    let cover_img = kb.pdf_covers.get(&content_hash).and_then(|opt| opt.as_ref());
                    let checked = kb.selected_pdfs.contains(&rel_path);
                    let accurate = is_accurate(item);
                    let hybrid = item.parse_tier == "hybrid";
                    let has_error = !show_ignored && item.last_error.is_some();
                    let stem = display_pdf_stem(&rel_path);
                    let dir_hint = middle_ellipsis_dir(&rel_path);
                    let tooltip_path = rel_path.clone();
                    let phase = kb.ocr_progress.get(&rel_path).cloned();
                    let err_tip = item
                        .last_error
                        .clone()
                        .unwrap_or_else(|| rp::KB_NEEDS_OCR_BADGE.get().to_owned());

                    let toggle_path = rel_path.clone();
                    let open_path = rel_path.clone();
                    let cancel_path = rel_path.clone();
                    let export_path = rel_path.clone();
                    let export_hash = content_hash.clone();
                    let retry_path = rel_path.clone();

                    let (progress_ratio, progress_label) = match &phase {
                        Some(PdfOcrPhase::Queued) => (0.08_f32, rp::KB_QUEUED_OCR.get().to_owned()),
                        Some(PdfOcrPhase::Running {
                            extracted_pages,
                            total_pages: Some(total),
                        }) if *total > 0 => {
                            let ratio = (*extracted_pages as f32 / *total as f32).clamp(0.06, 1.0);
                            (ratio, rp::kb_ocr_running_label(&format!("{extracted_pages}/{total}")))
                        }
                        Some(PdfOcrPhase::Running { extracted_pages, .. }) => {
                            (0.25_f32, rp::kb_ocr_running_label(&format!("{extracted_pages}/…")))
                        }
                        None => (0.0_f32, String::new()),
                    };

                    let mut meta_parts: Vec<String> = Vec::new();
                    if let Some(dir) = dir_hint
                        && !dir.eq_ignore_ascii_case("pdf")
                    {
                        meta_parts.push(dir);
                    }
                    if let Some(pages) = item.total_pages {
                        meta_parts.push(rp::kb_pages_count(pages));
                    }
                    let subtitle_text = if phase.is_some() {
                        progress_label
                    } else if has_error {
                        err_tip.clone()
                    } else {
                        meta_parts.join(" · ")
                    };

                    let row_bg = if checked {
                        mix_color(palette.surface, palette.accent, 0.08)
                    } else {
                        gpui_kit::rgb(palette.surface).into()
                    };
                    let row_border = if checked {
                        fg_alpha(palette.accent, 0.48)
                    } else {
                        gpui_kit::rgb(palette.border).into()
                    };

                    let checkbox_el = div()
                        .id(SharedString::from(format!("pdf-row-check-{idx}")))
                        .size(px(14.))
                        .rounded(RADIUS.chip)
                        .border_1()
                        .border_color(gpui_kit::rgb(if checked {
                            palette.accent
                        } else {
                            palette.border
                        }))
                        .bg(gpui_kit::rgb(if checked {
                            palette.accent
                        } else {
                            palette.surface
                        }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| {
                            cx.stop_propagation();
                            if !app.right_panel.kb.selected_pdfs.remove(&toggle_path) {
                                app.right_panel.kb.selected_pdfs.insert(toggle_path.clone());
                            }
                            cx.notify();
                        }))
                        .when(checked, |b| {
                            b.child(
                                crate::ui::icon(IconName::Check)
                                    .w(px(9.))
                                    .h(px(9.))
                                    .text_color(gpui_kit::rgb(palette.surface)),
                            )
                        });

                    let (tier_label, tier_color): (String, Rgba) = if show_ignored {
                        (
                            rp::KB_PDF_FILTER_IGNORED.get().to_owned(),
                            gpui_kit::rgb(palette.muted).into(),
                        )
                    } else if phase.is_some() {
                        ("OCR…".to_owned(), gpui_kit::rgb(palette.accent).into())
                    } else if has_error {
                        (
                            rp::KB_FAILED_BADGE.get().to_owned(),
                            gpui_kit::rgb(palette.danger).into(),
                        )
                    } else if !item.is_complete {
                        let lbl = if item.missing_pages > 0 {
                            rp::kb_missing_pages_badge(item.missing_pages)
                        } else {
                            rp::KB_NEEDS_OCR_BADGE.get().to_owned()
                        };
                        (lbl, gpui_kit::rgb(0xc26d18).into())
                    } else if accurate {
                        (
                            rp::KB_ACCURATE_BADGE.get().to_owned(),
                            gpui_kit::rgb(palette.accent).into(),
                        )
                    } else if hybrid {
                        (
                            rp::KB_HYBRID_BADGE.get().to_owned(),
                            gpui_kit::rgb(palette.accent).into(),
                        )
                    } else {
                        (
                            rp::KB_FAST_BADGE.get().to_owned(),
                            gpui_kit::rgb(palette.muted).into(),
                        )
                    };

                    let ignore_btn = (show_ignored
                        || (is_blocked(item) && !running_hashes.contains(content_hash.as_str())))
                        .then(|| {
                            let (icon, tip) = if show_ignored {
                                (IconName::Eye, rp::KB_RESTORE_OCR_BTN)
                            } else {
                                (IconName::EyeOff, rp::KB_IGNORE_OCR_BTN)
                            };
                            crate::ui::control_sized(
                                SharedString::from(format!("pdf-row-ignore-{idx}")),
                                icon,
                                22.,
                                12.,
                            )
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(tip.get()).build(window, cx)
                            })
                            .on_click(cx.listener(move |app, _, _, cx| {
                                cx.stop_propagation();
                                app.set_pdf_ocr_ignored(&content_hash, !show_ignored, cx);
                            }))
                        });

                    let action_btn: Option<AnyElement> = if show_ignored {
                        None
                    } else if phase.is_some() {
                        Some(
                            div()
                                .id(SharedString::from(format!("pdf-row-cancel-{idx}")))
                                .size(px(22.))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .cursor_pointer()
                                .text_color(gpui_kit::rgb(palette.muted))
                                .hover(move |s| {
                                    s.bg(mix_color(palette.surface, palette.danger, 0.12))
                                        .text_color(gpui_kit::rgb(palette.danger))
                                })
                                .tooltip(|window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(rp::KB_CANCEL_BTN.get())
                                        .build(window, cx)
                                })
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    cx.stop_propagation();
                                    app.cancel_pdf_ocr_item(&cancel_path, cx);
                                }))
                                .child(crate::ui::icon(IconName::Close).w(px(12.)).h(px(12.)))
                                .into_any_element(),
                        )
                    } else if has_error || !item.is_complete {
                        let icon_name = if has_error {
                            IconName::RotateCcw
                        } else {
                            IconName::Sparkles
                        };
                        let tip = if has_error {
                            rp::KB_RETRY_BTN.get()
                        } else {
                            rp::KB_ONLY_OCR_BTN.get()
                        };
                        Some(
                            div()
                                .id(SharedString::from(format!("pdf-row-act-{idx}")))
                                .size(px(22.))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .cursor_pointer()
                                .text_color(gpui_kit::rgb(palette.muted))
                                .hover(move |s| {
                                    s.bg(hover_bg).text_color(gpui_kit::rgb(palette.accent))
                                })
                                .tooltip(move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                                })
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    cx.stop_propagation();
                                    app.run_pdf_ocr_batch(vec![retry_path.clone()], true, cx);
                                }))
                                .child(crate::ui::icon(icon_name).w(px(12.)).h(px(12.)))
                                .into_any_element(),
                        )
                    } else if item.is_complete {
                        Some(
                            div()
                                .id(SharedString::from(format!("pdf-row-export-{idx}")))
                                .size(px(22.))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .cursor_pointer()
                                .text_color(gpui_kit::rgb(palette.muted))
                                .hover(move |s| {
                                    s.bg(hover_bg).text_color(gpui_kit::rgb(palette.text))
                                })
                                .tooltip(move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(
                                        rp::KB_EXPORT_MD_BTN.get(),
                                    )
                                    .build(window, cx)
                                })
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    cx.stop_propagation();
                                    app.export_pdf_markdown_item(&export_path, &export_hash, cx);
                                }))
                                .child(crate::ui::icon(IconName::FileDown).w(px(12.)).h(px(12.)))
                                .into_any_element(),
                        )
                    } else {
                        None
                    };

                    if !use_book_tiles {
                        div()
                            .id(SharedString::from(format!("pdf-mgr-row-{idx}")))
                            .rounded(RADIUS.card)
                            .border_1()
                            .border_color(row_border)
                            .bg(row_bg)
                            .shadow(card_shadow.clone())
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .hover(move |s| {
                                if checked {
                                    s.bg(mix_color(palette.surface, palette.accent, 0.13))
                                } else {
                                    s.bg(row_hover)
                                }
                            })
                            .child(
                                div()
                                    .px(SPACING.inset)
                                    .py(SPACING.stack_tight)
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.stack)
                                    .when(!show_ignored, |row| row.child(checkbox_el))
                                    .child(render_pdf_cover_thumb(cover_img, 36.0, 48.0, true, palette))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("pdf-row-open-{idx}")))
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(SPACING.inline_tight)
                                            .cursor_pointer()
                                            .tooltip(move |window, cx| {
                                                gpui_kit::component::tooltip::Tooltip::new(
                                                    tooltip_path.clone(),
                                                )
                                                .build(window, cx)
                                            })
                                            .on_click(cx.listener(move |app, _, window, cx| {
                                                app.open_kb_location(
                                                    &open_path,
                                                    Some(1),
                                                    None,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .text_size(px(t.body))
                                                    .font_medium()
                                                    .text_color(gpui_kit::rgb(palette.text))
                                                    .text_ellipsis()
                                                    .child(stem),
                                            )
                                            .when(!subtitle_text.is_empty(), |col| {
                                                col.child(
                                                    div()
                                                        .min_w_0()
                                                        .whitespace_nowrap()
                                                        .overflow_hidden()
                                                        .text_size(px(t.micro))
                                                        .text_color(if has_error {
                                                            gpui_kit::rgb(palette.danger)
                                                        } else if phase.is_some() {
                                                            gpui_kit::rgb(palette.accent)
                                                        } else {
                                                            gpui_kit::rgb(palette.muted)
                                                        })
                                                        .text_ellipsis()
                                                        .child(subtitle_text),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(SPACING.inline_tight)
                                            .flex_shrink_0()
                                            .children(ignore_btn)
                                            .children(action_btn)
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "pdf-row-tier-{idx}"
                                                    )))
                                                    .text_size(px(t.micro))
                                                    .font_medium()
                                                    .text_color(tier_color)
                                                    .when(has_error, |el| {
                                                        let tip = err_tip.clone();
                                                        el.tooltip(move |window, cx| {
                                                            gpui_kit::component::tooltip::Tooltip::new(
                                                                tip.clone(),
                                                            )
                                                            .build(window, cx)
                                                        })
                                                    })
                                                    .child(tier_label),
                                            ),
                                    ),
                            )
                            .when(phase.is_some(), |card| {
                                card.child(
                                    div()
                                        .w_full()
                                        .h(px(2.5))
                                        .bg(fg_alpha(palette.text, 0.08))
                                        .child(
                                            div()
                                                .h_full()
                                                .w(relative(progress_ratio))
                                                .bg(gpui_kit::rgb(palette.accent)),
                                        ),
                                )
                            })
                            .into_any_element()
                    } else {
                        div()
                            .id(SharedString::from(format!("pdf-mgr-row-{idx}")))
                            .w(px(card_w))
                            .flex_shrink_0()
                            .rounded(RADIUS.card)
                            .border_1()
                            .border_color(row_border)
                            .bg(row_bg)
                            .shadow(card_shadow.clone())
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .hover(move |s| {
                                if checked {
                                    s.bg(mix_color(palette.surface, palette.accent, 0.13))
                                } else {
                                    s.bg(row_hover)
                                }
                            })
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .h(px(thumb_h))
                                    .border_b_1()
                                    .border_color(fg_alpha(palette.divider, 0.75))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("pdf-row-open-{idx}")))
                                            .size_full()
                                            .cursor_pointer()
                                            .tooltip(move |window, cx| {
                                                gpui_kit::component::tooltip::Tooltip::new(
                                                    tooltip_path.clone(),
                                                )
                                                .build(window, cx)
                                            })
                                            .on_click(cx.listener(move |app, _, window, cx| {
                                                app.open_kb_location(
                                                    &open_path,
                                                    Some(1),
                                                    None,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(render_pdf_cover_thumb(
                                                cover_img,
                                                card_w - 2.0,
                                                thumb_h,
                                                false,
                                                palette,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .when(show_ignored, |checkbox| checkbox.hidden())
                                            .absolute()
                                    .top(SPACING.inline)
                                    .left(SPACING.inline)
                                            .rounded(RADIUS.chip)
                                            .bg(fg_alpha(palette.surface, 0.85))
                                            .p(px(1.5))
                                            .child(checkbox_el),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "pdf-row-tier-{idx}"
                                            )))
                                            .absolute()
                                            .top(SPACING.inline)
                                            .right(SPACING.inline)
                                            .px(SPACING.inset_compact)
                                            .py(SPACING.inline_tight)
                                            .rounded(RADIUS.chip)
                                            .bg(fg_alpha(palette.surface, 0.90))
                                            .border_1()
                                            .border_color(fg_alpha(palette.border, 0.8))
                                            .text_size(px(t.micro))
                                            .font_medium()
                                            .text_color(tier_color)
                                            .when(has_error, |el| {
                                                let tip = err_tip.clone();
                                                el.tooltip(move |window, cx| {
                                                    gpui_kit::component::tooltip::Tooltip::new(
                                                        tip.clone(),
                                                    )
                                                    .build(window, cx)
                                                })
                                            })
                                            .child(tier_label),
                                    )
                                    .when(ignore_btn.is_some() || action_btn.is_some(), |stage| {
                                        stage.child(
                                            div()
                                                .absolute()
                                                .bottom(SPACING.inline)
                                                .right(SPACING.inline)
                                                .rounded(RADIUS.chip)
                                                .bg(fg_alpha(palette.surface, 0.92))
                                                .border_1()
                                                .border_color(fg_alpha(palette.border, 0.8))
                                                .flex()
                                                .children(ignore_btn)
                                                .children(action_btn),
                                        )
                                    }),
                            )
                            .when(phase.is_some(), |card| {
                                card.child(
                                    div()
                                        .w_full()
                                        .h(px(2.5))
                                        .bg(fg_alpha(palette.text, 0.08))
                                        .child(
                                            div()
                                                .h_full()
                                                .w(relative(progress_ratio))
                                                .bg(gpui_kit::rgb(palette.accent)),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .px(SPACING.inset_compact)
                                    .py(SPACING.inline_tight)
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(SPACING.inline_tight)
                                    .child(
                                        div()
                                            .min_w_0()
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_size(px(t.meta))
                                            .line_height(relative(1.18))
                                            .font_medium()
                                            .text_color(gpui_kit::rgb(palette.text))
                                            .text_ellipsis()
                                            .child(stem),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_size(px(t.micro))
                                            .line_height(relative(1.12))
                                            .text_color(if has_error {
                                                gpui_kit::rgb(palette.danger)
                                            } else if phase.is_some() {
                                                gpui_kit::rgb(palette.accent)
                                            } else {
                                                gpui_kit::rgb(palette.muted)
                                            })
                                            .text_ellipsis()
                                            .child(if subtitle_text.is_empty() {
                                                " ".to_owned()
                                            } else {
                                                subtitle_text
                                            }),
                                    ),
                            )
                            .into_any_element()
                    }
                })
                .collect();

            let layout_el = if !use_book_tiles {
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .children(cards)
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap(SPACING.stack)
                    .children(cards)
                    .into_any_element()
            };

            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("kb-pdf-mgr-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&pdf_scroll)
                        .bg(canvas_bg)
                        .p(SPACING.inset)
                        .pr(px(16.))
                        .pb(SPACING.inset_surface)
                        .child(layout_el),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(crate::ui::scrollbar_vertical(&pdf_scroll)),
                )
                .into_any_element()
        };

        let selected_paths_for_run: Vec<String> = kb
            .pdf_items
            .iter()
            .filter(|i| kb.selected_pdfs.contains(&i.rel_path))
            .map(|i| i.rel_path.clone())
            .collect();
        let only_ocr_count = only_ocr_targets.len();

        let fill_disabled = only_ocr_count == 0 || ocr_active;
        let accurate_disabled = selected_count == 0 || ocr_active;
        let export_disabled = selected_exportable_count == 0;
        let fill_is_primary = only_ocr_count > 0 && !ocr_active;

        let footer_left: AnyElement = if ocr_active {
            div()
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .child(
                    crate::ui::icon(IconName::LoaderCircle)
                        .w(px(12.))
                        .h(px(12.))
                        .text_color(gpui_kit::rgb(palette.accent))
                        .with_timed_transformation(crate::ui::loading::spinner(850)),
                )
                .child(
                    div()
                        .text_size(px(t.meta))
                        .font_medium()
                        .text_color(gpui_kit::rgb(palette.accent))
                        .child(rp::kb_ocr_running_label(&kb.ocr_progress.len().to_string())),
                )
                .into_any_element()
        } else if show_ignored || selected_count == 0 {
            div()
                .text_size(px(t.meta))
                .text_color(gpui_kit::rgb(palette.muted))
                .child(if show_ignored {
                    rp::kb_doc_count(ignored_count)
                } else if red_count > 0 {
                    format!("{total_count} PDF · {}", rp::kb_ocr_badge(red_count))
                } else {
                    rp::kb_doc_count(total_count)
                })
                .into_any_element()
        } else {
            div()
                .text_size(px(t.meta))
                .font_medium()
                .text_color(gpui_kit::rgb(palette.text))
                .child(rp::kb_selected_count(selected_count))
                .into_any_element()
        };

        let footer = div()
            .px(SPACING.inset)
            .py(SPACING.stack_tight)
            .flex_shrink_0()
            .border_t_1()
            .border_color(gpui_kit::rgb(palette.divider))
            .bg(chrome_bg)
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(SPACING.inline)
            .child(footer_left)
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(SPACING.inline_tight)
                    .min_w_0()
                    .when(!show_ignored && only_ocr_count > 0 && !ocr_active, |bar| {
                        bar.child(
                            div()
                                .id("pdf-mgr-run-only-ocr")
                                .h(px(26.))
                                .px(SPACING.inset)
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .text_size(px(t.body))
                                .font_medium()
                                .bg(if fill_disabled {
                                    fg_alpha(palette.text, 0.06)
                                } else if fill_is_primary {
                                    gpui_kit::rgb(palette.accent).into()
                                } else {
                                    gpui_kit::rgb(palette.surface).into()
                                })
                                .border_1()
                                .border_color(if fill_is_primary {
                                    gpui_kit::rgb(palette.accent)
                                } else {
                                    gpui_kit::rgb(palette.border)
                                })
                                .text_color(if fill_disabled {
                                    fg_alpha(palette.muted, 0.6)
                                } else if fill_is_primary {
                                    gpui_kit::rgb(palette.on_accent).into()
                                } else {
                                    gpui_kit::rgb(palette.text).into()
                                })
                                .when(!fill_disabled, |el| {
                                    el.cursor_pointer()
                                        .hover(move |s| s.opacity(0.9))
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.run_pdf_ocr_batch(only_ocr_targets.clone(), true, cx);
                                        }))
                                })
                                .child(crate::ui::icon(IconName::Sparkles).w(px(12.)).h(px(12.)))
                                .child(rp::kb_fill_missing_label(only_ocr_count)),
                        )
                    })
                    .when(!show_ignored && selected_count > 0 && !ocr_active, |bar| {
                        bar.child(
                            div()
                                .id("pdf-mgr-run-selected")
                                .h(px(26.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .border_1()
                                .border_color(gpui_kit::rgb(palette.border))
                                .bg(gpui_kit::rgb(palette.surface))
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .text_size(px(t.body))
                                .font_medium()
                                .text_color(if accurate_disabled {
                                    fg_alpha(palette.muted, 0.6)
                                } else {
                                    gpui_kit::rgb(palette.text).into()
                                })
                                .when(!accurate_disabled, |el| {
                                    el.cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.run_pdf_ocr_batch(
                                                selected_paths_for_run.clone(),
                                                false,
                                                cx,
                                            );
                                        }))
                                })
                                .child(crate::ui::icon(IconName::Sparkles).w(px(12.)).h(px(12.)))
                                .child(rp::kb_refine_selected(selected_count)),
                        )
                    })
                    .when(!show_ignored && selected_count > 0, |bar| {
                        bar.child(
                            div()
                                .id("pdf-mgr-export-selected")
                                .h(px(26.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .border_1()
                                .border_color(gpui_kit::rgb(palette.border))
                                .bg(gpui_kit::rgb(palette.surface))
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .text_size(px(t.body))
                                .font_medium()
                                .text_color(if export_disabled {
                                    fg_alpha(palette.muted, 0.55)
                                } else {
                                    gpui_kit::rgb(palette.text).into()
                                })
                                .when(export_disabled, |el| {
                                    el.tooltip(|window, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(
                                            rp::KB_EXPORT_UNAVAILABLE_TIP.get(),
                                        )
                                        .build(window, cx)
                                    })
                                })
                                .when(!export_disabled, |el| {
                                    el.cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|app, _, _, cx| {
                                            app.export_selected_pdf_markdowns(cx);
                                        }))
                                })
                                .child(crate::ui::icon(IconName::FileDown).w(px(12.)).h(px(12.)))
                                .child(rp::kb_export_selected_label(selected_exportable_count)),
                        )
                    })
                    .when(ocr_active, |bar| {
                        bar.child(
                            div()
                                .id("pdf-mgr-cancel-all")
                                .h(px(26.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .border_1()
                                .border_color(mix_color(palette.border, palette.danger, 0.35))
                                .bg(mix_color(palette.surface, palette.danger, 0.08))
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .text_size(px(t.body))
                                .font_medium()
                                .text_color(gpui_kit::rgb(palette.danger))
                                .cursor_pointer()
                                .hover(move |s| s.bg(mix_color(palette.surface, palette.danger, 0.16)))
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.cancel_all_pdf_ocr(cx);
                                }))
                                .child(crate::ui::icon(IconName::Close).w(px(12.)).h(px(12.)))
                                .child(rp::KB_CANCEL_BTN.get()),
                        )
                    }),
            );

        div()
            .id("right-panel-pdf-manager")
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .font_family(crate::ui::sans_font(&self.settings.interface_font))
            .text_size(px(f32::from(self.settings.interface_font_size)))
            .rounded(px(crate::ui::PANEL_RADIUS))
            .bg(gpui_kit::rgb(palette.surface))
            .child(header)
            .child(controls)
            .child(list_body)
            .child(footer)
            .into_any_element()
    }
}

fn display_pdf_stem(rel_path: &str) -> String {
    let file_name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    file_name
        .strip_suffix(".pdf")
        .or_else(|| file_name.strip_suffix(".PDF"))
        .unwrap_or(file_name)
        .to_owned()
}