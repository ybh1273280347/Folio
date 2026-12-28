//! GPUI BookmarkRenderer entity and bookmark card UI.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ObjectFit, ParentElement, Styled, StyledImage,
    assets::IconName,
    base::text::editor_host::CodeBlock,
    component::{
        Icon,
        button::{Button, ButtonVariants},
    },
    div, img, prelude::FluentBuilder, px, relative,
};
use markdown_editor::{BlockEditorState, BlockId};

use super::{
    BookmarkData, MAX_SILENT_HYDRATIONS_PER_DOC, existing_cached_image,
    fetch::{download_cached_image, fetch_bookmark_blocking},
    load_cached_metadata, normalize_bookmark_url,
};
use crate::theme::color as rgb;
use crate::ui::{RADIUS, SPACING};

pub enum BookmarkEvent {
    Updated,
    WriteBack { block: BlockId, url: String, body: String },
}

#[derive(Clone, Debug)]
struct CacheEntry {
    data: BookmarkData,
    favicon_path: Option<PathBuf>,
    image_path: Option<PathBuf>,
    loading: bool,
}

pub struct BookmarkRenderer {
    entries: HashMap<String, CacheEntry>,
    in_flight: HashSet<String>,
    session_failed: HashSet<String>,
    silent_hydrated_blocks: HashSet<BlockId>,
    silent_hydration_count: usize,
}

impl EventEmitter<BookmarkEvent> for BookmarkRenderer {}

impl BookmarkRenderer {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            in_flight: HashSet::new(),
            session_failed: HashSet::new(),
            silent_hydrated_blocks: HashSet::new(),
            silent_hydration_count: 0,
        }
    }

    pub fn is_idle(&self) -> bool {
        self.in_flight.is_empty()
    }

    pub fn reset_document_hydration(&mut self) {
        self.silent_hydrated_blocks.clear();
        self.silent_hydration_count = 0;
    }

    /// Explicitly fetch (or refresh) metadata for a bookmark block and write it back to Markdown.
    pub fn fetch_and_writeback(
        &mut self,
        block: BlockId,
        url: String,
        cx: &mut Context<Self>,
    ) {
        let Some(normalized) = normalize_bookmark_url(&url) else {
            return;
        };
        self.session_failed.remove(&normalized);
        self.start_fetch(normalized, Some(block), cx);
    }

    /// Bounded silent hydration on first document open (never dirties the `.md` buffer).
    pub fn maybe_silent_hydrate(
        &mut self,
        block: BlockId,
        parsed: &BookmarkData,
        cx: &mut Context<Self>,
    ) {
        if !parsed.needs_hydration()
            || self.silent_hydrated_blocks.contains(&block)
            || self.silent_hydration_count >= MAX_SILENT_HYDRATIONS_PER_DOC
        {
            return;
        }
        let Some(normalized) = normalize_bookmark_url(&parsed.url) else {
            return;
        };
        self.silent_hydrated_blocks.insert(block);
        if self.session_failed.contains(&normalized) || self.in_flight.contains(&normalized) {
            return;
        }
        // Check disk cache first for instant hydration without hitting the network.
        if let Some(cached) = load_cached_metadata(&normalized)
            && !cached.needs_hydration()
        {
            self.ensure_images_cached(&cached, cx);
            cx.emit(BookmarkEvent::Updated);
            return;
        }
        self.silent_hydration_count += 1;
        self.start_fetch(normalized, None, cx);
    }

    fn ensure_images_cached(&mut self, parsed: &BookmarkData, cx: &mut Context<Self>) {
        let Some(normalized) = normalize_bookmark_url(&parsed.url) else {
            return;
        };
        if self.entries.contains_key(&normalized) || self.in_flight.contains(&normalized) {
            return;
        }
        let favicon_local = parsed.favicon.as_deref().and_then(existing_cached_image);
        let image_local = parsed.image.as_deref().and_then(existing_cached_image);
        let need_favicon = parsed.favicon.is_some() && favicon_local.is_none();
        let need_image = parsed.image.is_some() && image_local.is_none();

        self.entries.insert(
            normalized.clone(),
            CacheEntry {
                data: parsed.clone(),
                favicon_path: favicon_local,
                image_path: image_local,
                loading: false,
            },
        );
        if !need_favicon && !need_image {
            return;
        }
        self.in_flight.insert(normalized.clone());
        let fav_url = parsed.favicon.clone();
        let img_url = parsed.image.clone();
        cx.spawn(async move |this, cx| {
            let (fav_path, img_path) = cx
                .background_executor()
                .spawn(async move {
                    let f = fav_url.as_deref().and_then(download_cached_image);
                    let i = img_url.as_deref().and_then(download_cached_image);
                    (f, i)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.in_flight.remove(&normalized);
                if let Some(entry) = this.entries.get_mut(&normalized) {
                    if fav_path.is_some() {
                        entry.favicon_path = fav_path;
                    }
                    if img_path.is_some() {
                        entry.image_path = img_path;
                    }
                }
                cx.emit(BookmarkEvent::Updated);
                cx.notify();
            });
        })
        .detach();
    }

    fn start_fetch(
        &mut self,
        normalized_url: String,
        writeback_block: Option<BlockId>,
        cx: &mut Context<Self>,
    ) {
        if self.in_flight.contains(&normalized_url) {
            return;
        }
        self.in_flight.insert(normalized_url.clone());
        self.entries
            .entry(normalized_url.clone())
            .and_modify(|e| e.loading = true)
            .or_insert_with(|| CacheEntry {
                data: BookmarkData {
                    url: normalized_url.clone(),
                    ..Default::default()
                },
                favicon_path: None,
                image_path: None,
                loading: true,
            });
        cx.emit(BookmarkEvent::Updated);
        cx.notify();

        let fetch_url = normalized_url.clone();
        cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move { fetch_bookmark_blocking(&fetch_url) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.in_flight.remove(&normalized_url);
                if fetched.degraded {
                    this.session_failed.insert(normalized_url.clone());
                } else {
                    this.session_failed.remove(&normalized_url);
                }
                this.entries.insert(
                    normalized_url.clone(),
                    CacheEntry {
                        data: fetched.data.clone(),
                        favicon_path: fetched.favicon_path,
                        image_path: fetched.image_path,
                        loading: false,
                    },
                );
                if let Some(block) = writeback_block
                    && !fetched.degraded
                {
                    cx.emit(BookmarkEvent::WriteBack {
                        block,
                        url: normalized_url.clone(),
                        body: fetched.data.serialize(),
                    });
                }
                cx.emit(BookmarkEvent::Updated);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn render_block(
        renderer: &Entity<Self>,
        editor: &Entity<BlockEditorState>,
        body_size: gpui_kit::Pixels,
        block: BlockId,
        code: &CodeBlock,
        interactive: bool,
        cx: &mut App,
    ) -> AnyElement {
        let parsed = BookmarkData::parse(&code.code());
        let normalized = normalize_bookmark_url(&parsed.url);

        if interactive && let Some(norm) = normalized.as_ref() {
            let needs_silent = parsed.needs_hydration();
            renderer.update(cx, |state, cx| {
                if needs_silent {
                    state.maybe_silent_hydrate(block, &parsed, cx);
                } else {
                    state.ensure_images_cached(&parsed, cx);
                }
            });
            let _ = norm;
        }

        let (display, favicon_path, image_path, loading, degraded) = {
            let state = renderer.read(cx);
            if let Some(entry) = normalized.as_deref().and_then(|u| state.entries.get(u)) {
                let merged = if parsed.needs_hydration() && !parsed.is_degraded() && !entry.data.is_degraded() {
                    entry.data.merge_missing_from(&parsed)
                } else {
                    parsed.merge_missing_from(&entry.data)
                };
                let is_degraded = !entry.loading && merged.is_degraded();
                (
                    merged,
                    entry.favicon_path.clone(),
                    entry.image_path.clone(),
                    entry.loading,
                    is_degraded,
                )
            } else {
                let fav = parsed.favicon.as_deref().and_then(existing_cached_image);
                let img_p = parsed.image.as_deref().and_then(existing_cached_image);
                let is_degraded = parsed.is_degraded();
                (parsed.clone(), fav, img_p, false, is_degraded)
            }
        };

        let palette = crate::theme::palette();
        let url_for_open = display.url.clone();
        let url_for_copy = display.url.clone();
        let url_for_refresh = display.url.clone();
        let url_display = display.url.clone();
        let host_display = display.host();
        let narrow_container = editor
            .read(cx)
            .block_container_width(block)
            .is_some_and(|w| w < px(420.));

        let title_text = if loading {
            format!("正在获取网页书签…  {host_display}")
        } else {
            display
                .title
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| host_display.clone())
        };

        let description_text = if loading {
            None
        } else if degraded {
            Some("未能获取网页预览，可打开 Chrome 登录后点击右侧刷新图标重试。".to_owned())
        } else {
            display.description.clone().filter(|s| !s.trim().is_empty())
        };

        let favicon_el: AnyElement = if let Some(path) = favicon_path {
            img(path)
                .w(px(16.))
                .h(px(16.))
                .rounded(RADIUS.chip)
                .object_fit(ObjectFit::Contain)
                .flex_shrink_0()
                .into_any_element()
        } else {
            Icon::new(IconName::Globe)
                .w(px(14.))
                .h(px(14.))
                .text_color(rgb(palette.muted))
                .flex_shrink_0()
                .into_any_element()
        };

        let effective_image = (!narrow_container).then_some(image_path).flatten();
        let card_height = if effective_image.is_none() && (degraded || description_text.is_none()) {
            px(34.) + body_size * 3.
        } else {
            px(38.) + body_size * 5.
        };

        let left_col = div()
            .flex_1()
            .min_w_0()
            .px(SPACING.inset_surface)
            .py(SPACING.stack)
            .flex()
            .flex_col()
            .justify_between()
            .gap(SPACING.inline)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(body_size * 0.9)
                            .line_height(relative(1.4))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(palette.text))
                            .child(title_text),
                    )
                    .when_some(description_text, |el, desc| {
                        el.child(
                            div()
                                .w_full()
                                .text_ellipsis()
                                .line_clamp(2)
                                .text_size(body_size * 0.8)
                                .line_height(relative(1.45))
                                .text_color(rgb(palette.muted))
                                .child(desc),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(favicon_el)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(body_size * 0.75)
                            .line_height(relative(1.4))
                            .text_color(rgb(palette.muted))
                            .child(url_display),
                    ),
            );

        let cover_el = effective_image.map(|path| {
            let cover_w = image::image_dimensions(&path)
                .ok()
                .filter(|&(w, h)| w > 0 && h > 0)
                .map(|(w, h)| {
                    let aspect = w as f32 / h as f32;
                    px((108.0 * aspect).clamp(108.0, 204.0))
                })
                .unwrap_or(px(160.));
            div()
                .w(cover_w)
                .h_full()
                .p(SPACING.inline_tight)
                .flex_shrink_0()
                .overflow_hidden()
                .bg(rgb(palette.hover).opacity(0.28))
                .border_l_1()
                .border_color(gpui_kit::rgb(palette.divider))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(path)
                        .w_full()
                        .h_full()
                        .rounded(RADIUS.chip)
                        .object_fit(ObjectFit::Contain),
                )
        });

        let refresh_renderer = renderer.clone();
        let open_url_btn = url_for_open.clone();

        let actions = interactive.then(|| {
            div()
                .absolute()
                .top(px(6.))
                .right(px(6.))
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .px(SPACING.inline_tight)
                .py(SPACING.inline_tight)
                .rounded(RADIUS.chip)
                .bg(rgb(palette.surface).opacity(0.92))
                .border_1()
                .border_color(palette.card_border())
                .when(!degraded, |el| el.opacity(0.0).group_hover("bookmark-card", |s| s.opacity(1.0)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(!url_for_refresh.is_empty(), |el| {
                    let tip = if loading { "正在刷新…" } else { "刷新网页书签" };
                    el.child(crate::ui::with_folio_tooltip(
                        ("bookmark-refresh-tip", block.as_u64() as usize),
                        "embed-card",
                        tip,
                        Button::new(("bookmark-refresh", block.as_u64() as usize))
                            .ghost()
                            .compact()
                            .w(px(24.))
                            .h(px(24.))
                            .icon(Icon::new(IconName::RefreshCw).w(px(13.)).h(px(13.)))
                            .accessibility_label(tip)
                            .on_click(move |_, _, cx| {
                                refresh_renderer.update(cx, |r, cx| {
                                    r.fetch_and_writeback(block, url_for_refresh.clone(), cx);
                                });
                            }),
                    ))
                })
                .when(!open_url_btn.is_empty(), |el| {
                    el.child(crate::ui::with_folio_tooltip(
                        ("bookmark-open-tip", block.as_u64() as usize),
                        "embed-card",
                        "在浏览器中打开 (Ctrl+左键)",
                        Button::new(("bookmark-open", block.as_u64() as usize))
                            .ghost()
                            .compact()
                            .w(px(24.))
                            .h(px(24.))
                            .icon(Icon::new(IconName::ExternalLink).w(px(13.)).h(px(13.)))
                            .accessibility_label("在浏览器中打开 (Ctrl+左键)")
                            .on_click(move |_, _, cx| {
                                cx.open_url(&open_url_btn);
                            }),
                    ))
                })
                .when(!url_for_copy.is_empty(), |el| {
                    el.child(crate::ui::with_folio_tooltip(
                        ("bookmark-copy-tip", block.as_u64() as usize),
                        "embed-card",
                        "复制链接",
                        Button::new(("bookmark-copy", block.as_u64() as usize))
                            .ghost()
                            .compact()
                            .w(px(24.))
                            .h(px(24.))
                            .icon(Icon::new(IconName::Copy).w(px(13.)).h(px(13.)))
                            .accessibility_label("复制链接")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(url_for_copy.clone()));
                            }),
                    ))
                })
        });

        div()
            .id(("bookmark-card", block.as_u64() as usize))
            .group("bookmark-card")
            .relative()
            .w_full()
            .min_h(card_height)
            .max_h(px(40.) + body_size * 6.)
            .rounded(RADIUS.card)
            .border_1()
            .border_color(palette.card_border())
            .bg(rgb(palette.surface))
            .overflow_hidden()
            .flex()
            .items_stretch()
            .when(interactive, |el| {
                el.cursor_pointer()
                    .hover(|s| s.bg(rgb(palette.hover).opacity(0.45)))
                    .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                        if (event.modifiers.control || event.modifiers.platform)
                            && !url_for_open.is_empty()
                        {
                            cx.open_url(&url_for_open);
                            cx.stop_propagation();
                        }
                    })
            })
            .child(left_col)
            .children(cover_el)
            .children(actions)
            .into_any_element()
    }
}