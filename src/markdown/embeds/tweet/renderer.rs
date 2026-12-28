use super::{
    TweetData, parse_tweet_url, sanitize_line,
    cache::{existing_cached_image, load_cached_tweet},
    fetch::{download_cached_image, fetch_tweet_blocking},
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ObjectFit, ParentElement, StatefulInteractiveElement, Styled,
    StyledImage,
    assets::IconName,
    base::text::editor_host::CodeBlock,
    component::{
        button::{Button, ButtonVariants},
        Icon,
    },
    div, img, prelude::FluentBuilder, px, relative, svg,
};
use markdown_editor::{BlockEditorState, BlockId};

use crate::theme::color as rgb;
use crate::ui::{RADIUS, SPACING};

const MAX_SILENT_HYDRATIONS_PER_DOC: usize = 4;

fn format_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

#[derive(Clone, Debug)]
pub enum TweetEvent {
    Updated,
    WriteBack { block: BlockId, url: String, body: String },
}

#[derive(Clone, Debug)]
struct TweetCacheEntry {
    data: TweetData,
    avatar_path: Option<PathBuf>,
    media_path: Option<PathBuf>,
    loading: bool,
}

pub struct TweetRenderer {
    entries: HashMap<String, TweetCacheEntry>,
    in_flight: HashSet<String>,
    session_failed: HashSet<String>,
    silent_hydrated_blocks: HashSet<BlockId>,
    silent_hydration_count: usize,
}

impl EventEmitter<TweetEvent> for TweetRenderer {}

impl TweetRenderer {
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

    pub fn fetch_and_writeback(&mut self, block: BlockId, url: String, cx: &mut Context<Self>) {
        let Some((canonical, _, _)) = parse_tweet_url(&url) else {
            return;
        };
        self.session_failed.remove(&canonical);
        self.start_fetch(canonical, Some(block), cx);
    }

    pub fn maybe_silent_hydrate(
        &mut self,
        block: BlockId,
        parsed: &TweetData,
        cx: &mut Context<Self>,
    ) {
        if !parsed.needs_hydration()
            || self.silent_hydrated_blocks.contains(&block)
            || self.silent_hydration_count >= MAX_SILENT_HYDRATIONS_PER_DOC
        {
            return;
        }
        let Some((canonical, _, _)) = parse_tweet_url(&parsed.url) else {
            return;
        };
        self.silent_hydrated_blocks.insert(block);
        if self.session_failed.contains(&canonical) || self.in_flight.contains(&canonical) {
            return;
        }
        if let Some(cached) = load_cached_tweet(&canonical)
            && !cached.needs_hydration()
        {
            self.ensure_images_cached(&cached, cx);
            cx.emit(TweetEvent::Updated);
            return;
        }
        self.silent_hydration_count += 1;
        self.start_fetch(canonical, None, cx);
    }

    fn ensure_images_cached(&mut self, parsed: &TweetData, cx: &mut Context<Self>) {
        let Some((canonical, _, _)) = parse_tweet_url(&parsed.url) else {
            return;
        };
        if self.entries.contains_key(&canonical) || self.in_flight.contains(&canonical) {
            return;
        }
        let avatar_local = parsed.avatar.as_deref().and_then(existing_cached_image);
        let media_local = parsed.media.as_deref().and_then(existing_cached_image);
        let need_avatar = parsed.avatar.is_some() && avatar_local.is_none();
        let need_media = parsed.media.is_some() && media_local.is_none();

        self.entries.insert(
            canonical.clone(),
            TweetCacheEntry {
                data: parsed.clone(),
                avatar_path: avatar_local,
                media_path: media_local,
                loading: false,
            },
        );
        if !need_avatar && !need_media {
            return;
        }
        self.in_flight.insert(canonical.clone());
        let av_url = parsed.avatar.clone();
        let md_url = parsed.media.clone();
        cx.spawn(async move |this, cx| {
            let (av_path, md_path) = cx
                .background_executor()
                .spawn(async move {
                    let a = av_url.as_deref().and_then(download_cached_image);
                    let m = md_url.as_deref().and_then(download_cached_image);
                    (a, m)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.in_flight.remove(&canonical);
                if let Some(entry) = this.entries.get_mut(&canonical) {
                    if av_path.is_some() {
                        entry.avatar_path = av_path;
                    }
                    if md_path.is_some() {
                        entry.media_path = md_path;
                    }
                }
                cx.emit(TweetEvent::Updated);
                cx.notify();
            });
        })
        .detach();
    }

    fn start_fetch(
        &mut self,
        canonical_url: String,
        writeback_block: Option<BlockId>,
        cx: &mut Context<Self>,
    ) {
        if self.in_flight.contains(&canonical_url) {
            return;
        }
        self.in_flight.insert(canonical_url.clone());
        self.entries
            .entry(canonical_url.clone())
            .and_modify(|e| e.loading = true)
            .or_insert_with(|| TweetCacheEntry {
                data: TweetData {
                    url: canonical_url.clone(),
                    handle: parse_tweet_url(&canonical_url).and_then(|(_, _, h)| h),
                    ..Default::default()
                },
                avatar_path: None,
                media_path: None,
                loading: true,
            });
        cx.emit(TweetEvent::Updated);
        cx.notify();

        let fetch_url = canonical_url.clone();
        cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move { fetch_tweet_blocking(&fetch_url) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.in_flight.remove(&canonical_url);
                if fetched.degraded {
                    this.session_failed.insert(canonical_url.clone());
                } else {
                    this.session_failed.remove(&canonical_url);
                }
                this.entries.insert(
                    canonical_url.clone(),
                    TweetCacheEntry {
                        data: fetched.data.clone(),
                        avatar_path: fetched.avatar_path,
                        media_path: fetched.media_path,
                        loading: false,
                    },
                );
                if let Some(block) = writeback_block
                    && !fetched.degraded
                {
                    cx.emit(TweetEvent::WriteBack {
                        block,
                        url: canonical_url.clone(),
                        body: fetched.data.serialize(),
                    });
                }
                cx.emit(TweetEvent::Updated);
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
        let parsed = TweetData::parse(&code.code());
        let canonical = parse_tweet_url(&parsed.url).map(|(c, _, _)| c);

        if interactive && canonical.is_some() {
            let needs_silent = parsed.needs_hydration();
            renderer.update(cx, |state, cx| {
                if needs_silent {
                    state.maybe_silent_hydrate(block, &parsed, cx);
                } else {
                    state.ensure_images_cached(&parsed, cx);
                }
            });
        }

        let (display, avatar_path, media_path, loading, degraded) = {
            let state = renderer.read(cx);
            if let Some(entry) = canonical.as_deref().and_then(|u| state.entries.get(u)) {
                let merged = if parsed.needs_hydration() && entry.data.avatar.is_some() {
                    entry.data.merge_missing_from(&parsed)
                } else {
                    parsed.merge_missing_from(&entry.data)
                };
                let is_degraded = !entry.loading && merged.is_degraded();
                (
                    merged,
                    entry.avatar_path.clone(),
                    entry.media_path.clone(),
                    entry.loading,
                    is_degraded,
                )
            } else {
                let av = parsed.avatar.as_deref().and_then(existing_cached_image);
                let md = parsed.media.as_deref().and_then(existing_cached_image);
                let is_degraded = parsed.is_degraded();
                (parsed.clone(), av, md, false, is_degraded)
            }
        };

        let palette = crate::theme::palette();
        let _ = editor;
        let url_open = display.url.clone();
        let url_copy = display.url.clone();
        let url_refresh = display.url.clone();
        let handle_label = display
            .handle
            .as_deref()
            .map(|h| format!("@{h}"))
            .unwrap_or_else(|| "@x".to_owned());
        let author_name = display
            .author
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| handle_label.clone());

        let avatar_el: AnyElement = if let Some(path) = avatar_path {
            img(path)
                .w(px(40.))
                .h(px(40.))
                .rounded_full()
                .object_fit(ObjectFit::Cover)
                .flex_shrink_0()
                .into_any_element()
        } else {
            div()
                .w(px(40.))
                .h(px(40.))
                .rounded_full()
                .bg(rgb(palette.hover))
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(
                    svg()
                        .path("icons/folio-x.svg")
                        .w(px(18.))
                        .h(px(18.))
                        .text_color(rgb(palette.muted)),
                )
                .into_any_element()
        };

        let header = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.stack)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .min_w_0()
                    .child(avatar_el)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(body_size * 0.9)
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(palette.text))
                                            .child(author_name),
                                    )
                                    .when(display.verified, |el| {
                                        el.child(
                                            svg()
                                                .path("icons/folio-verified.svg")
                                                .w(px(15.))
                                                .h(px(15.))
                                                .text_color(rgb(0x1d9bf0))
                                                .flex_shrink_0(),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(body_size * 0.75)
                                    .text_color(rgb(palette.muted))
                                    .child(handle_label),
                            ),
                    ),
            )
            .child(
                svg()
                    .path("icons/folio-x.svg")
                    .w(px(18.))
                    .h(px(18.))
                    .text_color(rgb(palette.text))
                    .flex_shrink_0(),
            );

        let body_el: AnyElement = if loading {
            div()
                .text_size(body_size * 0.8)
                .text_color(rgb(palette.muted))
                .child("正在通过官方 oEmbed 获取 X 推文内容…")
                .into_any_element()
        } else if degraded {
            div()
                .flex()
                .flex_col()
                .gap(SPACING.inline_tight)
                .child(
                    div()
                        .text_size(body_size * 0.8)
                        .text_color(rgb(palette.muted))
                        .child("未能获取推文正文，请检查网络或代理后点击右上角刷新重试。"),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(body_size * 0.75)
                        .text_color(rgb(palette.muted))
                        .child(display.url.clone()),
                )
                .into_any_element()
        } else {
            div()
                .w_full()
                .text_size(body_size * 0.9)
                .line_height(relative(1.5))
                .text_color(rgb(palette.text))
                .text_ellipsis()
                .line_clamp(4)
                .child(sanitize_line(display.text.as_deref().unwrap_or_default()))
                .into_any_element()
        };

        let media_el = media_path.map(|path| {
            div()
                .w_full()
                .max_h(px(280.))
                .rounded(RADIUS.card)
                .overflow_hidden()
                .border_1()
                .border_color(palette.card_border())
                .bg(rgb(palette.hover).opacity(0.25))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(path)
                        .w_full()
                        .max_h(px(280.))
                        .object_fit(ObjectFit::Contain),
                )
        });

        let date_el = display.date.clone().map(|d| {
            div()
                .text_size(body_size * 0.75)
                .text_color(rgb(palette.muted))
                .child(d)
        });

        let copy_url_for_footer = url_copy.clone();
        let footer = div()
            .w_full()
            .pt(SPACING.stack)
            .border_t_1()
                .border_color(gpui_kit::rgb(palette.divider))
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.stack)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.group_tight)
                    .when_some(display.likes, |el, likes| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    svg()
                                        .path("icons/folio-heart.svg")
                                        .w(px(15.))
                                        .h(px(15.))
                                        .text_color(rgb(0xf91880)),
                                )
                                .child(
                                    div()
                                        .text_size(body_size * 0.75)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(palette.muted))
                                        .child(format_count(likes)),
                                ),
                        )
                    })
                    .when_some(display.replies, |el, replies| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    svg()
                                        .path("icons/folio-reply.svg")
                                        .w(px(15.))
                                        .h(px(15.))
                                        .text_color(rgb(0x1d9bf0)),
                                )
                                .child(
                                    div()
                                        .text_size(body_size * 0.75)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(palette.muted))
                                        .child(format_count(replies)),
                                ),
                        )
                    })
                    .when(interactive && !copy_url_for_footer.is_empty(), |el| {
                        el.child(
                            div()
                                .id(("tweet-copy-link", block.as_u64() as usize))
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .px(SPACING.inset_compact)
                                .py(SPACING.inline_tight)
                                .rounded(RADIUS.chip)
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(palette.hover)))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_url_for_footer.clone(),
                                    ));
                                })
                                .child(
                                    Icon::new(IconName::Link)
                                        .w(px(13.))
                                        .h(px(13.))
                                        .text_color(rgb(palette.muted)),
                                )
                                .child(
                                    div()
                                        .text_size(body_size * 0.75)
                                        .text_color(rgb(palette.muted))
                                        .child("复制链接"),
                                ),
                        )
                    }),
            );

        let refresh_renderer = renderer.clone();
        let open_url_btn = url_open.clone();

        let hover_actions = interactive.then(|| {
            div()
                .absolute()
                .top(px(10.))
                .right(px(42.))
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .px(SPACING.inline_tight)
                .py(SPACING.inline_tight)
                .rounded(RADIUS.chip)
                .bg(rgb(palette.surface).opacity(0.92))
                .border_1()
                .border_color(palette.card_border())
                .when(!degraded, |el| {
                    el.opacity(0.0).group_hover("tweet-card", |s| s.opacity(1.0))
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(!url_refresh.is_empty(), |el| {
                    let tip = if loading { "正在刷新…" } else { "刷新推文" };
                    el.child(crate::ui::with_folio_tooltip(
                        ("tweet-refresh-tip", block.as_u64() as usize),
                        "embed-card",
                        tip,
                        Button::new(("tweet-refresh", block.as_u64() as usize))
                            .ghost()
                            .compact()
                            .w(px(24.))
                            .h(px(24.))
                            .icon(Icon::new(IconName::RefreshCw).w(px(13.)).h(px(13.)))
                            .accessibility_label(tip)
                            .on_click(move |_, _, cx| {
                                refresh_renderer.update(cx, |r, cx| {
                                    r.fetch_and_writeback(block, url_refresh.clone(), cx);
                                });
                            }),
                    ))
                })
                .when(!open_url_btn.is_empty(), |el| {
                    el.child(crate::ui::with_folio_tooltip(
                        ("tweet-open-tip", block.as_u64() as usize),
                        "embed-card",
                        "在浏览器中打开 (Ctrl+左键)",
                        Button::new(("tweet-open", block.as_u64() as usize))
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
        });

        div()
            .w_full()
            .flex()
            .justify_start()
            .child(
                div()
                    .id(("tweet-card", block.as_u64() as usize))
                    .group("tweet-card")
                    .relative()
                    .w_full()
                    .max_w(px(520.))
                    .p(SPACING.inset_surface)
                    .rounded(RADIUS.card)
                    .border_1()
                    .border_color(palette.card_border())
                    .bg(rgb(palette.surface))
                    .flex()
                    .flex_col()
                    .gap(SPACING.stack)
                    .when(interactive, |el| {
                        el.cursor_pointer()
                            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                                if (event.modifiers.control || event.modifiers.platform)
                                    && !url_open.is_empty()
                                {
                                    cx.open_url(&url_open);
                                    cx.stop_propagation();
                                }
                            })
                    })
                    .child(header)
                    .child(body_el)
                    .children(media_el)
                    .children(date_el)
                    .child(footer)
                    .children(hover_actions),
            )
            .into_any_element()
    }
}
