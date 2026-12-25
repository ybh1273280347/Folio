//! Knowledge Base search input, status states, hit grouping, and highlighted result cards.

use std::collections::BTreeMap;

use gpui_kit::{
    assets::IconName,
    base::{Disableable, StyledExt},
    component::{
        button::{Button, ButtonCustomVariant, ButtonVariants},
        input::Input,
    },
    prelude::FluentBuilder,
    *,
};

use super::{
    KbFilter, KbType, fg_alpha, filter_chip, kb_desk_bg, kb_paper_shadow, mix_color,
    render_grid_rows,
};
use crate::{
    files,
    i18n::right_panel as rp,
    rag::{
        SearchHit,
        pipeline::{KbSearchSnapshots, clean_heading_text},
    },
    ui::{
        FolioDropdownMenuExt, FolioMenuItem, FolioTooltipExt, RADIUS, SPACING, with_folio_tooltip,
    },
    workspace::{Workspace, panels::RightPanelView},
};

struct FileHitGroup<'a> {
    clean_path: &'a str,
    file_name: String,
    is_pdf: bool,
    is_accurate: bool,
    hits: Vec<&'a SearchHit>,
}

fn group_hits_by_file<'a>(hits: &'a [SearchHit], filter: KbFilter) -> Vec<FileHitGroup<'a>> {
    let mut order: Vec<String> = Vec::new();
    let mut by_file: BTreeMap<String, Vec<&'a SearchHit>> = BTreeMap::new();
    for hit in hits {
        let clean = hit.path.strip_suffix("#annotations").unwrap_or(&hit.path);
        let is_pdf = files::is_pdf(std::path::Path::new(clean));
        let keep = match filter {
            KbFilter::All => true,
            KbFilter::Notes => !is_pdf,
            KbFilter::Pdf => is_pdf,
        };
        if !keep {
            continue;
        }
        if !by_file.contains_key(clean) {
            order.push(clean.to_owned());
        }
        by_file.entry(clean.to_owned()).or_default().push(hit);
    }

    order
        .into_iter()
        .filter_map(|clean_key| {
            let file_hits = by_file.remove(&clean_key)?;
            let first = file_hits[0];
            let clean_path = first.path.strip_suffix("#annotations").unwrap_or(&first.path);
            let file_name = clean_path.rsplit('/').next().unwrap_or(clean_path).to_owned();
            let is_pdf = files::is_pdf(std::path::Path::new(clean_path));
            let is_accurate = file_hits
                .iter()
                .any(|h| matches!(h.parse_tier.as_str(), "accurate" | "mineru"));
            Some(FileHitGroup {
                clean_path,
                file_name,
                is_pdf,
                is_accurate,
                hits: file_hits,
            })
        })
        .collect()
}

pub(super) fn middle_ellipsis_dir(rel_path: &str) -> Option<String> {
    let (dir, _) = rel_path.rsplit_once('/')?;
    if dir.is_empty() {
        return None;
    }
    if dir.chars().count() <= 24 {
        return Some(dir.to_owned());
    }
    let parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 3 {
        return Some(format!("{}/…/{}", parts[0], parts[parts.len() - 1]));
    }
    let head: String = dir.chars().take(10).collect();
    let tail: String = dir
        .chars()
        .rev()
        .take(10)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Some(format!("{head}…{tail}"))
}

fn section_subtitle(hit: &SearchHit, file_name: &str) -> Option<String> {
    let raw = hit.heading.rsplit(" > ").next()?.trim();
    let cleaned = clean_heading_text(raw);
    if cleaned.is_empty() || cleaned == file_name || cleaned == hit.path {
        return None;
    }
    if let Some(page) = hit.page
        && cleaned == format!("p.{page}")
    {
        return None;
    }
    Some(cleaned)
}

fn build_highlighted_text(
    text: &str,
    query: &str,
    base_style: TextStyle,
    highlight_bg: Hsla,
    highlight_fg: Hsla,
) -> StyledText {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() || text.is_empty() {
        return StyledText::new(SharedString::from(text.to_owned()))
            .with_runs(vec![base_style.to_run(text.len())]);
    }

    let lower = text.to_ascii_lowercase();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for tok in &tokens {
        let mut cursor = 0usize;
        while let Some(pos) = lower[cursor..].find(tok.as_str()) {
            let start = cursor + pos;
            let end = start + tok.len();
            if text.is_char_boundary(start) && text.is_char_boundary(end) {
                ranges.push((start, end));
            }
            cursor = end.max(cursor + 1);
        }
    }
    if ranges.is_empty() {
        return StyledText::new(SharedString::from(text.to_owned()))
            .with_runs(vec![base_style.to_run(text.len())]);
    }

    ranges.sort_by_key(|r| r.0);
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (s, e) in ranges {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }

    let hi_style = HighlightStyle {
        background_color: Some(highlight_bg),
        color: Some(highlight_fg),
        ..Default::default()
    };
    let mut runs = Vec::with_capacity(merged.len() * 2 + 1);
    let mut pos = 0usize;
    for (s, e) in merged {
        if s > pos {
            runs.push(base_style.clone().to_run(s - pos));
        }
        runs.push(base_style.clone().highlight(hi_style).to_run(e - s));
        pos = e;
    }
    if pos < text.len() {
        runs.push(base_style.to_run(text.len() - pos));
    }

    StyledText::new(SharedString::from(text.to_owned())).with_runs(runs)
}

impl Workspace {
    pub(in crate::workspace) fn render_knowledge_base_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.right_panel.kb.pdf_manager_open && self.projects.directory().is_some() && self.kb_enabled() {
            return self.render_pdf_manager_panel(window, cx);
        }
        let palette = self.settings.theme.palette;
        let t = KbType::from_ui_font(self.settings.interface_font_size);
        let chrome_bg = gpui_kit::rgb(palette.surface);
        let is_project = self.projects.directory().is_some();
        let enabled = self.kb_enabled();
        let syncing = self.kb_syncing();
        let kb = &self.right_panel.kb;
        let ocr_active = !kb.ocr_progress.is_empty();
        let has_red_dot = kb.has_ocr_red_dot();

        let menu_app = cx.entity();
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
                    .child(with_folio_tooltip(
                        "kb-back-to-hub-tip",
                        "right-panel-header",
                        crate::i18n::common::BACK_TO_HUB.get(),
                        crate::ui::panel_toolbar_button("kb-back-to-hub", palette, cx)
                            .icon(crate::ui::icon(IconName::ChevronLeft).size(px(15.)))
                            .accessibility_label(crate::i18n::common::BACK_TO_HUB.get())
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.open_right_panel(RightPanelView::Hub, window, cx);
                            })),
                    ))
                    .child(
                        crate::ui::icon(IconName::Library)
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
                            .child(rp::ACTION_KNOWLEDGE_BASE.get()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .flex_shrink_0()
                    .when(is_project && enabled, |bar| {
                        let app_menu = menu_app.clone();
                        let sync_icon = if syncing {
                            crate::ui::icon(IconName::LoaderCircle)
                                .size(px(15.))
                                .text_color(gpui_kit::rgb(palette.accent))
                                .with_timed_transformation(crate::ui::loading::spinner(900))
                                .into_any_element()
                        } else {
                            crate::ui::icon(IconName::FolderSync).size(px(15.)).into_any_element()
                        };
                        let pdf_mgr_icon = if ocr_active {
                            crate::ui::icon(IconName::LoaderCircle)
                                .size(px(15.))
                                .text_color(gpui_kit::rgb(palette.accent))
                                .with_timed_transformation(crate::ui::loading::spinner(900))
                                .into_any_element()
                        } else {
                            crate::ui::icon(IconName::BookOpenText).size(px(15.)).into_any_element()
                        };
                        let sync_tip = if syncing {
                            rp::BADGE_SYNCING.get()
                        } else {
                            rp::KB_SYNC_TOOLTIP.get()
                        };
                        bar.child(with_folio_tooltip(
                            "kb-sync-now-tip",
                            "right-panel-header",
                            sync_tip,
                            crate::ui::panel_toolbar_button("kb-sync-now", palette, cx)
                                .disabled(syncing)
                                .accessibility_label(sync_tip)
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.run_kb_sync(false, None, Vec::new(), cx);
                                }))
                                .child(sync_icon),
                        ))
                        .child(with_folio_tooltip(
                            "kb-open-pdf-manager-tip",
                            "right-panel-header",
                            rp::KB_PDF_MANAGER_TOOLTIP.get(),
                            crate::ui::panel_toolbar_button("kb-open-pdf-manager", palette, cx)
                                .relative()
                                .accessibility_label(rp::KB_PDF_MANAGER_TOOLTIP.get())
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.right_panel.kb.pdf_manager_open = true;
                                    app.refresh_kb_snapshot(cx);
                                    app.ensure_pdf_covers_loaded(cx);
                                    cx.notify();
                                }))
                                .child(pdf_mgr_icon)
                                .when(has_red_dot, |btn| {
                                    btn.child(
                                        div()
                                            .absolute()
                                            .top(px(3.))
                                            .right(px(3.))
                                            .size(px(6.))
                                            .rounded_full()
                                            .bg(gpui_kit::rgb(0xef4444)),
                                    )
                                }),
                        ))
                        .child(with_folio_tooltip(
                            "kb-more-menu-tip",
                            "right-panel-header",
                            rp::KB_MENU_TOOLTIP.get(),
                            crate::ui::panel_toolbar_button("kb-more-menu", palette, cx)
                                .disabled(syncing)
                                .icon(crate::ui::icon(IconName::Ellipsis).size(px(15.)))
                                .accessibility_label(rp::KB_MENU_TOOLTIP.get())
                                .folio_dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                    let rebuild_app = app_menu.clone();
                                    let disable_app = app_menu.clone();
                                    menu.min_w(px(164.))
                                        .item(
                                            FolioMenuItem::new(rp::KB_MENU_REBUILD.get())
                                                .icon(IconName::RotateCcw)
                                                .on_click(move |_, _, cx| {
                                                    rebuild_app.update(cx, |app, cx| {
                                                        app.run_kb_sync(true, None, Vec::new(), cx);
                                                    });
                                                }),
                                        )
                                        .separator()
                                        .item(
                                            FolioMenuItem::new(rp::KB_MENU_DISABLE.get())
                                                .icon(IconName::Trash)
                                                .danger()
                                                .on_click(move |_, window, cx| {
                                                    disable_app.update(cx, |app, cx| {
                                                        app.disable_kb(window, cx);
                                                    });
                                                }),
                                        )
                                }),
                        ))
                    })
                    .child(with_folio_tooltip(
                        "kb-maximize-tip",
                        "right-panel-header",
                        crate::i18n::ai::MAXIMIZE_RESTORE.get(),
                        crate::ui::panel_toolbar_button("kb-maximize", palette, cx)
                            .icon(crate::ui::icon(IconName::Maximize2).size(px(15.)))
                            .accessibility_label(crate::i18n::ai::MAXIMIZE_RESTORE.get())
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.right_panel.toggle_maximized();
                                cx.notify();
                            })),
                    )),
            );

        let body = if !is_project {
            self.render_kb_centered_state(
                IconName::FolderOpen,
                rp::KB_OPEN_PROJECT_HINT.get(),
                None,
                false,
                1.0,
            )
        } else if !enabled && !syncing {
            self.render_kb_centered_state(
                IconName::Library,
                rp::KB_ENABLE_TITLE.get(),
                Some(
                    Button::new("kb-enable-btn")
                        .custom(
                            ButtonCustomVariant::new(cx)
                                .color(palette.elevated_surface().into())
                                .foreground(gpui_kit::rgb(palette.text).into())
                                .hover(gpui_kit::rgb(palette.hover).into())
                                .active(gpui_kit::rgb(palette.pressed).into()),
                        )
                        .outline()
                        .border_color(palette.card_border())
                        .compact()
                        .h(px(30.))
                        .px(SPACING.inset_surface)
                        .label(rp::KB_ENABLE_BTN.get())
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.run_kb_sync(false, None, Vec::new(), cx);
                        }))
                        .into_any_element(),
                ),
                false,
                1.0,
            )
        } else {
            self.render_kb_active_body(window, cx)
        };

        div()
            .id("right-panel-kb")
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
            .child(body)
            .into_any_element()
    }

    pub(super) fn render_kb_centered_state(
        &self,
        icon: IconName,
        title: &'static str,
        action: Option<AnyElement>,
        spin: bool,
        opacity: f32,
    ) -> AnyElement {
        let palette = self.settings.theme.palette;
        let t = KbType::from_ui_font(self.settings.interface_font_size);
        let canvas_bg = kb_desk_bg(palette);
        let icon_el = if spin {
            crate::ui::icon(icon)
                .w(px(18.))
                .h(px(18.))
                .text_color(gpui_kit::rgb(palette.accent))
                .with_timed_transformation(crate::ui::loading::spinner(900))
                .into_any_element()
        } else {
            crate::ui::icon(icon)
                .w(px(18.))
                .h(px(18.))
                .text_color(gpui_kit::rgb(palette.muted))
                .into_any_element()
        };

        div()
            .flex_1()
            .min_h_0()
            .px(SPACING.group)
            .bg(canvas_bg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(SPACING.stack)
            .child(
                div()
                    .size(px(42.))
                    .rounded_full()
                    .bg(gpui_kit::rgb(palette.surface))
                    .border_1()
                    .border_color(gpui_kit::rgb(palette.border))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon_el),
            )
            .child(
                div()
                    .text_size(px(t.title))
                    .font_medium()
                    .text_color(gpui_kit::rgb(palette.text))
                    .text_center()
                    .child(title),
            )
            .when_some(action, |col, btn| {
                col.child(div().pt(SPACING.inline_tight).child(btn))
            })
            .when(opacity < 1.0, |el| el.opacity(opacity))
            .into_any_element()
    }

    fn render_kb_active_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (search_active, fade_target, loading_initial_results) = {
            let kb = &self.right_panel.kb;
            let search_active =
                !kb.last_query.is_empty() || kb.searching || kb.search_error.is_some();
            let loading_initial_results = kb.searching && !kb.has_any_results();
            (
                search_active,
                search_active && !loading_initial_results,
                loading_initial_results,
            )
        };
        if cx.reduce_motion() {
            self.right_panel.kb.results_fade.snap(fade_target);
        }
        let results_fade = crate::ui::sample_presence(
            &mut self.right_panel.kb.results_fade,
            fade_target,
            crate::ui::motion::FADE,
            window,
        );
        if !search_active && results_fade.raw <= 0.0 {
            self.right_panel.kb.snapshot = KbSearchSnapshots::default();
            self.right_panel.kb.expanded_files.clear();
        }
        let show_search_results = search_active || results_fade.active || results_fade.raw > 0.0;
        let palette = self.settings.theme.palette;
        let t = KbType::from_ui_font(self.settings.interface_font_size);
        let kb = &self.right_panel.kb;
        let syncing = self.kb_syncing();
        let search_focused = kb.search.read(cx).focus_handle(cx).is_focused(window);
        let input_non_empty = !kb.search.read(cx).value().trim().is_empty();
        let has_submitted_search = search_active;

        let ring_color = if search_focused {
            fg_alpha(palette.accent, 0.72)
        } else {
            gpui_kit::rgb(palette.border)
        };
        let outer_halo = fg_alpha(palette.accent, 0.14);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let seg_bg = fg_alpha(palette.text, 0.045);

        let search_prefix = if kb.searching {
            crate::ui::icon(IconName::LoaderCircle)
                .w(px(14.))
                .h(px(14.))
                .flex_shrink_0()
                .text_color(gpui_kit::rgb(palette.accent))
                .with_timed_transformation(crate::ui::loading::spinner(850))
                .into_any_element()
        } else {
            crate::ui::icon(IconName::Search)
                .w(px(14.))
                .h(px(14.))
                .flex_shrink_0()
                .text_color(gpui_kit::rgb(palette.muted))
                .into_any_element()
        };

        let search_bar = crate::ui::focus_halo_shell(
            search_focused,
            outer_halo,
            RADIUS.control + px(2.),
            div()
                    .w_full()
                    .h(px(32.))
                    .px(SPACING.inset)
                    .rounded(RADIUS.control)
                    .bg(gpui_kit::rgb(palette.surface))
                    .border_1()
                    .border_color(ring_color)
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(search_prefix)
                    .child(
                        Input::new(&kb.search)
                            .appearance(false)
                            .bordered(false)
                            .flex_1()
                            .min_w_0()
                            .px(SPACING.none)
                            .py(SPACING.none)
                            .text_size(px(t.body))
                            .text_color(gpui_kit::rgb(palette.text)),
                    )
                    .when(input_non_empty, |bar| {
                        bar.child(
                            div()
                                .id("kb-clear-search")
                                .size(px(20.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(gpui_kit::rgb(palette.muted))
                                .hover(move |s| s.bg(hover_bg).text_color(gpui_kit::rgb(palette.text)))
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.clear_kb_search(window, cx);
                                }))
                                .child(crate::ui::icon(IconName::Close).w(px(12.)).h(px(12.))),
                        )
                    }),
        )
        .w_full();

        let active_hits = kb.active_results();
        let groups = group_hits_by_file(active_hits, kb.filter);
        let filtered_hit_count: usize = groups.iter().map(|g| g.hits.len()).sum();
        let filtered_doc_count = groups.len();
        let total_doc_count = kb.stats.as_ref().map_or(0, |s| s.indexed_files);

        let filter_selection = kb.filter_selection.clone();
        let selection_layer = filter_selection
            .layer(kb.filter, fg_alpha(palette.accent, 0.13))
            .radius(RADIUS.chip);

        let chip = |id: &'static str, filter_val: KbFilter, icon: Option<IconName>, label: &'static str| {
            let active = kb.filter == filter_val;
            let filter_selection = filter_selection.clone();
            filter_chip(id, active, false, palette, hover_bg, t.meta)
                .when(active, |el| {
                    el.child(filter_selection.marker())
                })
                .on_click(cx.listener(move |app, _, _, cx| {
                    if app.right_panel.kb.filter == filter_val {
                        return;
                    }
                    app.right_panel.kb.filter = filter_val;
                    cx.notify();
                }))
                .when_some(icon, |el, ic| {
                    el.child(crate::ui::icon(ic).w(px(11.)).h(px(11.)))
                })
                .child(label)
        };

        let status_text = if kb.searching {
            rp::KB_SEARCHING.get().to_owned()
        } else if has_submitted_search {
            rp::kb_search_summary(filtered_hit_count, filtered_doc_count, active_hits.len() >= 20)
        } else if syncing {
            rp::BADGE_SYNCING.get().to_owned()
        } else {
            rp::kb_doc_count(total_doc_count)
        };

        let status_strip = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.inline)
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .p(SPACING.inline_tight)
                    .rounded(RADIUS.control)
                    .bg(seg_bg)
                    .gap(SPACING.inline_tight)
                    .child(selection_layer)
                    .child(chip("kb-filter-all", KbFilter::All, None, rp::KB_FILTER_ALL.get()))
                    .child(chip(
                        "kb-filter-notes",
                        KbFilter::Notes,
                        Some(IconName::FileText),
                        rp::KB_FILTER_NOTES.get(),
                    ))
                    .child(chip(
                        "kb-filter-pdf",
                        KbFilter::Pdf,
                        Some(IconName::BookOpenText),
                        rp::KB_FILTER_PDF.get(),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .text_size(px(t.meta))
                    .text_color(gpui_kit::rgb(if syncing && !has_submitted_search {
                        palette.accent
                    } else {
                        palette.muted
                    }))
                    .child(
                        crate::ui::icon(if syncing && !has_submitted_search {
                            IconName::LoaderCircle
                        } else {
                            IconName::FileText
                        })
                        .w(px(11.))
                        .h(px(11.)),
                    )
                    .child(status_text),
            );

        let error_banner = kb
            .sync_error
            .clone()
            .or_else(|| kb.search_error.clone());

        let content: AnyElement = if show_search_results {
            let opacity = if loading_initial_results {
                1.0
            } else {
                results_fade.opacity
            };
            self.render_kb_search_results(groups, opacity, window, cx)
        } else {
            div()
                .flex_1()
                .min_h_0()
                .bg(kb_desk_bg(palette))
                .into_any_element()
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(SPACING.inset)
                    .pt(SPACING.stack)
                    .pb(SPACING.stack)
                    .flex_shrink_0()
                    .bg(gpui_kit::rgb(palette.surface))
                    .border_b_1()
                    .border_color(gpui_kit::rgb(palette.divider))
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .child(search_bar)
                    .child(status_strip)
                    .when_some(error_banner, |col, msg| {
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
                                                .text_size(px(t.meta))
                                                .text_color(gpui_kit::rgb(palette.danger))
                                                .min_w_0()
                                                .child(msg),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline_tight)
                                        .flex_shrink_0()
                                        .when(!kb.accurate_configured, |actions| {
                                            actions.child(
                                                div()
                                                    .id("kb-err-settings")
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
                                            crate::ui::control("kb-dismiss-err", IconName::Close)
                                                .on_click(cx.listener(|app, _, _, cx| {
                                                    app.right_panel.kb.sync_error = None;
                                                    app.right_panel.kb.search_error = None;
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                    }),
            )
            .child(content)
            .into_any_element()
    }

    fn render_kb_search_results(
        &self,
        groups: Vec<FileHitGroup<'_>>,
        opacity: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kb = &self.right_panel.kb;
        let t = KbType::card();
        if kb.searching && groups.is_empty() {
            return self.render_kb_centered_state(
                IconName::LoaderCircle,
                rp::KB_SEARCHING.get(),
                None,
                true,
                opacity,
            );
        }
        if groups.is_empty() {
            return self.render_kb_centered_state(
                IconName::Search,
                rp::KB_NO_RESULTS.get(),
                None,
                false,
                opacity,
            );
        }

        let panel_w = self.kb_panel_width(window);
        let cols = if panel_w >= 1100.0 {
            5
        } else if panel_w >= 860.0 {
            4
        } else if panel_w >= 620.0 {
            3
        } else if panel_w >= 390.0 {
            // Side padding and the gutter leave 178 px per card at this threshold.
            2
        } else {
            1
        };
        let palette = self.settings.theme.palette;
        let is_dark = palette.is_dark();
        let canvas_bg = kb_desk_bg(palette);
        let paper_bg = palette.paper_surface();
        let card_hover = palette.paper_hover();
        let head_bg = palette.paper_header();
        let paper_border = palette.paper_border();
        let divider_color = palette.paper_divider();
        let folio_color = palette.paper_folio();
        let stack_bg = palette.paper_stack();
        let badge_bg = fg_alpha(palette.text, 0.05);
        let hi_bg = palette.paper_highlight().into();
        let hi_fg = gpui_kit::rgb(palette.text).into();
        let card_shadow = kb_paper_shadow(is_dark);

        let snippet_max_h = (t.body * 1.5 * 3.0).ceil();

        let mut snippet_style = window.text_style();
        snippet_style.font_family = crate::ui::sans_font(&self.settings.interface_font).into();
        snippet_style.font_size = px(t.body).into();
        snippet_style.color = fg_alpha(palette.text, 0.88).into();

        let cards: Vec<AnyElement> = groups
            .into_iter()
            .enumerate()
            .map(|(group_idx, group)| {
                let clean_path_owned = group.clean_path.to_owned();
                let expanded = kb.expanded_files.contains(group.clean_path);
                let total_hits = group.hits.len();
                let base_count = total_hits.min(2);
                let extra_count = total_hits.saturating_sub(base_count);
                let fold_id = SharedString::from(format!("kb-book-fold-{}", group.clean_path));
                let fold_sample = (extra_count > 0).then(|| {
                    crate::ui::sample_disclosure(fold_id.clone(), expanded, window, cx)
                });
                let fold_progress = fold_sample.map_or(0.0, |sample| sample.open);
                let show_extra = extra_count > 0 && (expanded || fold_progress > 0.001);
                let has_stack = extra_count > 0 && !expanded && fold_progress <= 0.001;
                let first_hit = group.hits[0];
                let is_tex = files::is_tex(std::path::Path::new(group.clean_path));
                let file_icon = if group.is_pdf {
                    IconName::BookOpenText
                } else if first_hit.kind == "annotation" {
                    IconName::NotebookPen
                } else {
                    IconName::FileText
                };
                let spine_hex = if group.is_pdf {
                    if is_dark { palette.accent } else { 0xb86443 }
                } else if is_tex {
                    if is_dark { 0x7e93b8 } else { 0x566b8f }
                } else {
                    palette.accent
                };
                let ribbon_bg = mix_color(palette.surface, spine_hex, if is_dark { 0.22 } else { 0.12 });
                let ribbon_hover_bg =
                    mix_color(palette.surface, spine_hex, if is_dark { 0.34 } else { 0.22 });
                let ribbon_border = fg_alpha(spine_hex, if is_dark { 0.34 } else { 0.22 });
                let ribbon_fg = if is_dark {
                    gpui_kit::rgb(palette.text)
                } else {
                    mix_color(spine_hex, palette.text, 0.58)
                };

                let header_hit = first_hit.clone();

                let body_col = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(SharedString::from(format!("kb-book-head-{group_idx}")))
                            .w_full()
                            .min_w_0()
                            .flex_shrink_0()
                            .cursor_pointer()
                            .bg(head_bg)
                            // Match the card's rounded top-right corner; GPUI's
                            // overflow_hidden clips to a rectangle, so a full-width
                            // background would paint square over the corner arc.
                            .rounded_tr(RADIUS.card)
                            .border_b_1()
                            .border_color(gpui_kit::rgb(palette.divider))
                            .px(SPACING.inset)
                            .py(SPACING.stack_tight)
                            .hover(move |s| s.bg(card_hover))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                app.open_kb_location(
                                    &header_hit.path,
                                    header_hit.page,
                                    Some(&header_hit),
                                    window,
                                    cx,
                                );
                            }))
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(SPACING.inline)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        crate::ui::icon(file_icon)
                                            .w(px(14.))
                                            .h(px(14.))
                                            .flex_shrink_0()
                                            .text_color(gpui_kit::rgb(spine_hex)),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_size(px(t.title))
                                            .font_medium()
                                            .text_color(gpui_kit::rgb(palette.text))
                                            .text_ellipsis()
                                            .child(group.file_name.clone()),
                                    ),
                            )
                            .when(group.is_accurate || total_hits > 1, |head| {
                                head.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline)
                                        .flex_shrink_0()
                                        .when(group.is_accurate, |row| {
                                            row.child(
                                                div()
                                                    .id(SharedString::from(format!("kb-acc-{group_idx}")))
                                                    .mt(px(1.))
                                                    .text_color(gpui_kit::rgb(spine_hex))
                                                    .folio_tooltip("kb-results", rp::KB_ACCURATE_BADGE.get())
                                                    .child(
                                                        crate::ui::icon(IconName::Sparkles)
                                                            .w(px(11.))
                                                            .h(px(11.)),
                                                    ),
                                            )
                                        })
                                        .when(total_hits > 1, |row| {
                                            let toggle_path = clean_path_owned.clone();
                                            let tip_text = if extra_count == 0 {
                                                rp::kb_hits_pill(total_hits)
                                            } else if expanded {
                                                rp::KB_COLLAPSE_HITS.get().to_owned()
                                            } else {
                                                rp::kb_more_hits(extra_count)
                                            };
                                            let mut badge = div()
                                                .id(SharedString::from(format!(
                                                    "kb-hits-bm-{group_idx}"
                                                )))
                                                .mt(px(-8.))
                                                .px(if extra_count > 0 { px(6.) } else { px(5.) })
                                                .pt(px(3.5))
                                                .pb(px(2.))
                                                .rounded_none()
                                                .rounded_b(RADIUS.chip)
                                                .bg(ribbon_bg)
                                                .border_x_1()
                                                .border_b_1()
                                                .border_color(ribbon_border)
                                                .flex()
                                                .items_center()
                                                .gap(px(2.))
                                                .text_size(px(t.micro))
                                                .font_medium()
                                                .text_color(ribbon_fg)
                                                .folio_tooltip("kb-results", tip_text.clone())
                                                .child(total_hits.to_string());
                                            if extra_count > 0 {
                                                let chevron = crate::ui::icon(IconName::ChevronDown)
                                                    .w(px(10.))
                                                    .h(px(10.))
                                                    .rotate(gpui::radians(
                                                        fold_progress * std::f32::consts::PI,
                                                    ));
                                                badge = badge
                                                    .cursor_pointer()
                                                    .hover(move |s| s.bg(ribbon_hover_bg))
                                                    .on_mouse_down(
                                                        gpui::MouseButton::Left,
                                                        |_, _, cx| {
                                                            cx.stop_propagation();
                                                        },
                                                    )
                                                    .on_click(cx.listener(move |app, _, _, cx| {
                                                        cx.stop_propagation();
                                                        if !app
                                                            .right_panel
                                                            .kb
                                                            .expanded_files
                                                            .remove(&toggle_path)
                                                        {
                                                            app.right_panel
                                                                .kb
                                                                .expanded_files
                                                                .insert(toggle_path.clone());
                                                        }
                                                        cx.notify();
                                                    }))
                                                    .child(chevron);
                                            }
                                            row.child(badge)
                                        }),
                                )
                            }),
                    )
                    .child({
                        let render_hit_row = |hit_idx: usize, hit: &SearchHit| {
                            let open_hit = hit.clone();
                            let subtitle = section_subtitle(hit, &group.file_name);
                            let folio_label = match (hit.page, hit.line_start) {
                                (Some(page), _) => Some(format!("p.{page}")),
                                (None, Some(line)) => Some(format!("L{line}")),
                                _ => None,
                            };
                            let extra_tag = if hit.dirty_buffer {
                                Some(rp::KB_DRAFT_BADGE.get())
                            } else if hit.kind == "annotation" {
                                Some(rp::KB_ANNOT_BADGE.get())
                            } else {
                                None
                            };
                            let styled_snippet = build_highlighted_text(
                                &hit.snippet,
                                &kb.snapshot.query,
                                snippet_style.clone(),
                                hi_bg,
                                hi_fg,
                            );

                            div()
                                .id(SharedString::from(format!(
                                    "kb-hit-{group_idx}-{hit_idx}"
                                )))
                                .w_full()
                                .min_w_0()
                                .overflow_hidden()
                                .flex_shrink_0()
                                .px(SPACING.inset)
                                .pt(SPACING.stack_tight)
                                .pb(SPACING.stack_tight)
                                .when(hit_idx > 0, |row| {
                                    row.border_t_1().border_color(divider_color)
                                })
                                // The last visible hit row is the card's bottom edge;
                                // its hover fill must follow the rounded corner.
                                .when(
                                    if show_extra {
                                        hit_idx + 1 == total_hits
                                    } else {
                                        hit_idx + 1 == base_count
                                    },
                                    |row| row.rounded_br(RADIUS.card),
                                )
                                .cursor_pointer()
                                .hover(move |s| s.bg(card_hover))
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    app.open_kb_location(
                                        &open_hit.path,
                                        open_hit.page,
                                        Some(&open_hit),
                                        window,
                                        cx,
                                    );
                                }))
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .when(
                                    subtitle.is_some() || extra_tag.is_some(),
                                    |row| {
                                        row.child(
                                            div()
                                                .w_full()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(SPACING.inline)
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .whitespace_nowrap()
                                                        .overflow_hidden()
                                                        .text_size(px(t.meta))
                                                        .font_medium()
                                                        .text_color(fg_alpha(
                                                            palette.text,
                                                            0.72,
                                                        ))
                                                        .text_ellipsis()
                                                        .children(subtitle),
                                                )
                                                .when_some(extra_tag, |r, tag| {
                                                    r.child(
                                                        div()
                                                            .px(SPACING.inline_tight)
                                                            .rounded(RADIUS.chip)
                                                            .bg(badge_bg)
                                                            .text_size(px(t.micro))
                                                            .text_color(gpui_kit::rgb(palette.muted))
                                                            .child(tag),
                                                    )
                                                }),
                                        )
                                    },
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .max_h(px(snippet_max_h))
                                        .overflow_hidden()
                                        .text_size(px(t.body))
                                        .line_height(relative(1.5))
                                        .child(styled_snippet),
                                )
                                .when_some(folio_label, |row, folio| {
                                    row.child(
                                        div()
                                            .w_full()
                                            .pt(SPACING.inline_tight)
                                            .flex()
                                            .justify_center()
                                            .text_size(px(t.micro))
                                            .text_color(folio_color)
                                            .child(folio),
                                    )
                                })
                        };

                        let base_rows: Vec<_> = group.hits[..base_count]
                            .iter()
                            .enumerate()
                            .map(|(hit_idx, hit)| render_hit_row(hit_idx, hit))
                            .collect();

                        let mut col = div()
                            .w_full()
                            .min_w_0()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .children(base_rows);
                        if show_extra && let Some(sample) = fold_sample {
                            let extra_rows: Vec<_> = group.hits[base_count..]
                                .iter()
                                .enumerate()
                                .map(|(offset, hit)| render_hit_row(base_count + offset, hit))
                                .collect();
                            let extra_box = div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .children(extra_rows);
                            col = col.child(crate::ui::disclosure_body(
                                fold_id,
                                expanded,
                                sample,
                                extra_box,
                                window,
                                cx,
                            ));
                        }
                        col
                    });

                // Book-inspired card: 3px solid spine, asymmetric radii (4px spine, 12px fore-edge)
                let main_card = div()
                    .id(SharedString::from(format!("kb-book-{group_idx}")))
                    .w_full()
                    .when(cols > 1, |el| el.min_h(px(288.)))
                    .rounded_l(RADIUS.chip)
                    .rounded_r(RADIUS.card)
                    .border_1()
                    .border_color(paper_border)
                    .bg(paper_bg)
                    .shadow(card_shadow.clone())
                    .overflow_hidden()
                    .flex()
                    .child(div().w(px(3.0)).flex_shrink_0().bg(gpui_kit::rgb(spine_hex)))
                    .child(body_col);

                // At most 1 subtle stacked sheet when collapsed with hidden hits.
                // Reserve the right stack inset consistently across all cards so
                // every card and hit row occupies the exact same width regardless of fold state.
                div()
                    .when(cols > 1, |el| el.flex_1())
                    .when(cols <= 1, |el| el.w_full())
                    .min_w_0()
                    .relative()
                    .pr(px(2.5))
                    .when(extra_count > 0, |wrap| wrap.pb(px(3.0)))
                    .when(has_stack, |wrap| {
                        wrap.child(
                            div()
                                .absolute()
                                .top(px(3.0))
                                .left(px(2.5))
                                .right(px(0.))
                                .bottom(px(0.))
                                .rounded_l(RADIUS.chip)
                                .rounded_r(RADIUS.card)
                                .border_1()
                                .border_color(paper_border)
                                .bg(stack_bg),
                        )
                    })
                    .child(main_card)
                    .into_any_element()
            })
            .collect();

        let rows = render_grid_rows(cards, cols, SPACING.stack);
        let results_scroll = window
            .use_keyed_state(("kb-results-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("kb-results-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&results_scroll)
                    .bg(canvas_bg)
                    .p(SPACING.inset)
                    .pr(px(16.))
                    .pb(SPACING.inset_surface)
                    .child(rows)
                    .when(opacity < 1.0, |el| el.opacity(opacity)),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(crate::ui::scrollbar_vertical(&results_scroll)),
            )
            .into_any_element()
    }
}