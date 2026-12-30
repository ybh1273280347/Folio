use super::*;
use crate::markdown::links::{MarkdownLinkTarget, classify_markdown_link};
use crate::ui::{FolioTooltipExt as _, InPlaceSwap, RADIUS, SPACING, SafeTriangle};
use gpui_kit::base::text::TextView;
use std::time::{Duration, Instant, SystemTime};

const FOOTNOTE_REFERENCE_PREFIX: &str = "#folio-footnote:";
const FOOTNOTE_BACKREF_PREFIX: &str = "#folio-footnote-ref:";

const PREVIEW_MAX_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug)]
struct LinkHoverState {
    pub info: LinkTrigger,
    pub target: LinkHoverTarget,
    pub open: bool,
    pub card_hovered: bool,
    pub bridge_hovered: bool,
    pub link_hovered: bool,
    pub copied: bool,
}

impl LinkHoverState {
    fn in_popover(&self) -> bool {
        self.card_hovered || self.bridge_hovered
    }

    fn in_hotzone(&self) -> bool {
        self.link_hovered || self.card_hovered || self.bridge_hovered
    }

    fn is_large_preview(&self) -> bool {
        matches!(self.target, LinkHoverTarget::InternalMarkdown { .. })
    }

    fn leave_grace_ms(&self) -> u64 {
        if self.is_large_preview() {
            folio_ui::PREVIEW_LEAVE_GRACE_MS
        } else {
            folio_ui::CARD_LEAVE_GRACE_MS
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum LinkHoverTarget {
    Annotation(u64),
    External,
    InternalMarkdown {
        title: String,
        path: PathBuf,
        body: String,
        images: Vec<PreviewImage>,
        truncated: bool,
    },
    Footnote {
        identifier: String,
        body: String,
    },
    LocalOther {
        exists: bool,
    },
    SameDocAnchor,
}

#[derive(Clone, Debug)]
pub(crate) struct PreviewImage {
    span: Range<usize>,
    url: String,
    path: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub(super) struct LinkPreviewCache {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
    body: String,
}

#[derive(Clone, Debug)]
pub(super) struct LinkEditSession {
    pub span: Option<(BlockId, std::ops::Range<usize>)>,
    pub anchor_bounds: Bounds<Pixels>,
    pub is_existing_link: bool,
}

#[derive(Clone, Debug)]
pub(super) struct FootnoteEditSession {
    pub anchor_bounds: Bounds<Pixels>,
    pub identifier: String,
    pub is_new: bool,
    pub selection: Option<markdown_editor::BlockSelection>,
}

#[derive(Clone, Debug)]
pub(crate) struct LinkTrigger {
    url: SharedString,
    bounds: Bounds<Pixels>,
    source: LinkSource,
}

#[derive(Clone, Debug)]
enum LinkSource {
    Annotation(u64),
    Editor(WeakEntity<MarkdownPane>, markdown_editor::HoveredLinkInfo),
    Answer(EntityId),
}

impl LinkTrigger {
    pub(crate) fn answer(id: EntityId, url: SharedString, bounds: Bounds<Pixels>) -> Self {
        Self { url, bounds, source: LinkSource::Answer(id) }
    }

    fn same_link(&self, other: &Self) -> bool {
        self.url == other.url && match (&self.source, &other.source) {
            (LinkSource::Editor(_, a), LinkSource::Editor(_, b)) => a.block == b.block && a.range == b.range,
            (LinkSource::Answer(a), LinkSource::Answer(b)) => a == b && self.bounds == other.bounds,
            (LinkSource::Annotation(a), LinkSource::Annotation(b)) => a == b,
            _ => false,
        }
    }
}

#[derive(Default)]
pub(crate) struct LinkPopover {
    card: Option<LinkHoverState>,
    pending: Option<LinkTrigger>,
    clock: crate::ui::HoverIntentClock,
    presence: RefCell<crate::ui::MotionPresence>,
    bounds: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    triangle: Option<SafeTriangle>,
    swap: RefCell<Option<InPlaceSwap>>,
    last_origin: std::cell::Cell<Option<Point<Pixels>>>,
    copied_task: Option<Task<()>>,
    scroll: ScrollHandle,
    cache: RefCell<Option<LinkPreviewCache>>,
}

impl LinkPopover {
    pub(super) fn has_card(&self) -> bool {
        self.card.is_some()
    }

    pub(crate) fn is_open(&self) -> bool {
        self.card.as_ref().is_some_and(|state| state.open)
    }

    pub(crate) fn tracks_answer(&self, id: EntityId) -> bool {
        self.pending.as_ref().or_else(|| self.card.as_ref().map(|s| &s.info))
            .is_some_and(|info| matches!(info.source, LinkSource::Answer(value) if value == id))
    }
}

impl MarkdownPane {
    pub(super) fn hover_annotation_badge(
        &mut self,
        id: u64,
        bounds: Bounds<Pixels>,
        hovered: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if hovered && self.active_annotation_id.is_some() {
            return;
        }
        let trigger = hovered.then(|| LinkTrigger {
            url: SharedString::default(),
            bounds,
            source: LinkSource::Annotation(id),
        });
        self.hover_link(trigger, crate::ui::is_instant_hover_modifier(window.modifiers()), cx);
    }

    pub(super) fn handle_link_hovered(&mut self, url: Option<SharedString>, instant: bool, cx: &mut Context<Self>) {
        if self.source || self.link_edit.is_some() {
            self.dismiss_link_hover(cx);
            return;
        }
        let trigger = url.and_then(|url| {
            let info = self.visual_editor.read(cx).hovered_link_info()?;
            Some(LinkTrigger {
                url,
                bounds: info.bounds,
                source: LinkSource::Editor(cx.weak_entity(), info),
            })
        });
        self.hover_link(trigger, instant, cx);
    }
}

impl LinkHost for MarkdownPane {
    fn editor(&self) -> Option<&MarkdownPane> { Some(self) }
    fn links(&self) -> &LinkPopover { &self.links }
    fn links_mut(&mut self) -> &mut LinkPopover { &mut self.links }
    fn link_pointer(&self) -> (Option<Point<Pixels>>, &crate::ui::PointerVelocityTracker) {
        (self.mouse_pos, &self.pointer_velocity)
    }
    fn can_preview(&self, cx: &App) -> bool {
        !self.source && self.link_edit.is_none() && self.footnote_edit.is_none()
            && self.visual_editor.read(cx).selection_window_bounds().is_none()
    }
    fn classify_link(&self, raw: &str) -> MarkdownLinkTarget {
        classify_markdown_link(&self.path, self.project_root.as_deref(), raw)
    }
    fn preview_root(&self) -> Option<PathBuf> { self.project_root.clone() }
    fn preview_style(&self) -> (&AppSettings, &MarkdownExtensions) {
        (&self.settings, &self.preview_extensions)
    }
    fn open_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.handle_link_click(url, window, cx);
    }
}

pub(crate) trait LinkHost: Sized + 'static {
    fn editor(&self) -> Option<&MarkdownPane> { None }
    fn links(&self) -> &LinkPopover;
    fn links_mut(&mut self) -> &mut LinkPopover;
    fn link_pointer(&self) -> (Option<Point<Pixels>>, &crate::ui::PointerVelocityTracker);
    fn can_preview(&self, cx: &App) -> bool;
    fn classify_link(&self, raw: &str) -> MarkdownLinkTarget;
    fn preview_root(&self) -> Option<PathBuf>;
    fn preview_style(&self) -> (&AppSettings, &MarkdownExtensions);
    fn open_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>);

    fn link_open_delay_ms(&self, info: &LinkTrigger) -> u64 {
        if matches!(info.source, LinkSource::Annotation(_)) {
            return folio_ui::CARD_OPEN_DELAY_MS;
        }
        let raw = info.url.as_ref().trim();
        if raw.starts_with(FOOTNOTE_REFERENCE_PREFIX)
            || raw.starts_with(FOOTNOTE_BACKREF_PREFIX)
            || raw.starts_with('#')
        {
            return folio_ui::CARD_OPEN_DELAY_MS;
        }
        if let MarkdownLinkTarget::Local { path, .. } =
            self.classify_link(raw)
        {
            let resolved = dunce::canonicalize(&path).unwrap_or(path);
            if resolved.is_file() && crate::files::is_markdown(&resolved.to_string_lossy()) {
                return folio_ui::PREVIEW_OPEN_DELAY_MS;
            }
        }
        folio_ui::CARD_OPEN_DELAY_MS
    }

    fn open_or_swap_link_hover(
        &mut self,
        info: LinkTrigger,
        cx: &mut Context<Self>,
    ) {
        let target = match info.source {
            LinkSource::Annotation(id) => LinkHoverTarget::Annotation(id),
            _ => self.editor()
                .and_then(|pane| pane.resolve_footnote_hover_target(&info.url, pane.visual_editor.read(cx)))
                .unwrap_or_else(|| self.resolve_link_hover_target(&info.url)),
        };
        let links = self.links_mut();
        links.scroll.set_offset(point(px(0.), px(0.)));
        links.triangle = None;
        let was_open = links.is_open();
        if was_open && let Some(prev_origin) = links.last_origin.get() {
            // In-place swap: keep the overlay open and crossfade/slide to the new trigger.
            *links.swap.borrow_mut() =
                Some(InPlaceSwap::start(prev_origin, prev_origin, Instant::now()));
        } else {
            *links.swap.borrow_mut() = None;
        }
        links.card = Some(LinkHoverState {
            info,
            target,
            open: true,
            card_hovered: false,
            bridge_hovered: false,
            link_hovered: true,
            copied: false,
        });
        cx.notify();
    }

    fn hover_link(
        &mut self,
        trigger: Option<LinkTrigger>,
        instant: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(info) = trigger else {
            let pos = self.link_pointer().0;
            let links = self.links_mut();
            links.pending = None;
            if let Some(state) = links.card.as_mut() {
                state.link_hovered = false;
                if state.open && !state.in_popover() {
                    if let (Some(pos), Some(bounds)) =
                        (pos, links.bounds.get())
                    {
                        links.triangle =
                            SafeTriangle::from_panel(pos, bounds, 12.0);
                    }
                    let grace = state.leave_grace_ms();
                    self.schedule_link_hover_dismiss(grace, cx);
                }
            } else {
                links.clock.cancel();
            }
            return;
        };

        // Ignore links underneath the floating card while the pointer is inside the card.
        if self.is_link_popover_hovered() {
            return;
        }

        // Avoid popping over an active text selection / floating formatting toolbar.
        if !self.can_preview(cx) {
            return;
        }

        // Re-entering the currently open link keeps it open and cancels leave grace.
        let links = self.links_mut();
        if let Some(existing) = links.card.as_mut()
            && existing.info.same_link(&info)
        {
            existing.info = info;
            existing.link_hovered = true;
            existing.open = true;
            links.pending = None;
            links.triangle = None;
            links.clock.cancel();
            cx.notify();
            return;
        }

        let now = Instant::now();
        let is_open = links.is_open();
        let triangle = links.triangle;
        let (pos, velocity) = self.link_pointer();

        // If the pointer is diagonally crossing another link en route to the open
        // preview panel (inside the safe triangle), ignore the intervening trigger.
        if is_open
            && let (Some(tri), Some(pos)) = (triangle, pos)
            && tri.protects(pos, velocity.last_position())
        {
            return;
        }

        if instant {
            self.links_mut().clock.cancel();
            self.links_mut().pending = None;
            self.open_or_swap_link_hover(info, cx);
            return;
        }

        let delay_ms = (!is_open).then(|| self.link_open_delay_ms(&info));
        self.links_mut().pending = Some(info);

        if let Some(delay_ms) = delay_ms {
            self.links_mut().clock.arm(|token| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(delay_ms)).await;
                    let _ = this.update(cx, |pane, cx| {
                        if pane.links().clock.is_current(token) {
                            pane.flush_pending_link_hover(cx);
                        }
                    });
                })
            });
        } else {
            // Another trigger takes over an already-open card/preview only after the
            // pointer slows down on it (~45 ms when slow, ~90 ms after fast travel).
            let dwell_ms = self.link_pointer().1.swap_dwell_ms(now);
            self.schedule_link_hover_swap(dwell_ms, cx);
        }
    }

    fn flush_pending_link_hover(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.links_mut().pending.take() else {
            return;
        };
        if self.is_link_popover_hovered() || !self.can_preview(cx) {
            return;
        }
        self.links_mut().clock.cancel();
        self.open_or_swap_link_hover(pending, cx);
    }

    fn schedule_link_hover_swap(
        &mut self,
        dwell_ms: u64,
        cx: &mut Context<Self>,
    ) {
        self.links_mut().clock.arm(|token| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(dwell_ms))
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    if !pane.links().clock.is_current(token) {
                        return;
                    }
                    // If the pointer is still moving fast across triggers, wait until it slows.
                    if pane.link_pointer().1.is_fast(Instant::now()) {
                        pane.schedule_link_hover_swap(folio_ui::SWAP_SLOW_DWELL_MS, cx);
                        return;
                    }
                    pane.flush_pending_link_hover(cx);
                });
            })
        });
    }

    fn set_link_card_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        let links = self.links_mut();
        let Some(state) = links.card.as_mut() else {
            return;
        };
        if state.card_hovered == hovered {
            return;
        }
        state.card_hovered = hovered;
        if state.in_hotzone() {
            state.open = true;
            links.triangle = None;
            links.pending = None;
            links.clock.cancel();
            cx.notify();
        } else if state.open {
            let grace = state.leave_grace_ms();
            self.schedule_link_hover_dismiss(grace, cx);
        }
    }

    fn set_link_bridge_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        let links = self.links_mut();
        let Some(state) = links.card.as_mut() else {
            return;
        };
        if state.bridge_hovered == hovered {
            return;
        }
        state.bridge_hovered = hovered;
        if state.in_hotzone() {
            state.open = true;
            links.triangle = None;
            links.pending = None;
            links.clock.cancel();
            cx.notify();
        } else if state.open {
            let grace = state.leave_grace_ms();
            self.schedule_link_hover_dismiss(grace, cx);
        }
    }

    fn is_link_popover_hovered(&self) -> bool {
        self.links().card
            .as_ref()
            .is_some_and(|s| s.open && s.in_popover())
    }

    fn dismiss_link_hover(&mut self, cx: &mut Context<Self>) {
        let links = self.links_mut();
        links.clock.cancel();
        links.pending = None;
        links.triangle = None;
        *links.swap.borrow_mut() = None;
        if let Some(state) = links.card.as_mut()
            && state.open
        {
            state.open = false;
            state.card_hovered = false;
            state.bridge_hovered = false;
            state.link_hovered = false;
            cx.notify();
        }
    }

    fn schedule_link_hover_dismiss(&mut self, delay_ms: u64, cx: &mut Context<Self>) {
        self.links_mut().clock.arm(|token| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(delay_ms))
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    if !pane.links().clock.is_current(token) {
                        return;
                    }
                    let (pos, velocity) = pane.link_pointer();
                    let still_protected = pane.links().triangle.is_some_and(|tri| {
                        pos.is_some_and(|pos| {
                            tri.protects(pos, velocity.last_position())
                        })
                    });
                    if still_protected {
                        pane.links_mut().triangle = None;
                        pane.schedule_link_hover_dismiss(120, cx);
                        return;
                    }
                    pane.links_mut().triangle = None;
                    if let Some(state) = pane.links_mut().card.as_mut()
                        && state.open
                        && !state.in_hotzone()
                    {
                        state.open = false;
                        cx.notify();
                    }
                });
            })
        });
    }

    fn copy_hovered_link(&mut self, url: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(url));
        if let Some(state) = self.links_mut().card.as_mut() {
            state.copied = true;
            cx.notify();
        }
        self.links_mut().copied_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1200))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if let Some(state) = pane.links_mut().card.as_mut()
                    && state.copied
                {
                    state.copied = false;
                    cx.notify();
                }
            });
        }));
    }

    fn resolve_link_hover_target(&self, raw_url: &str) -> LinkHoverTarget {
        let trimmed = raw_url.trim();
        if trimmed.starts_with('#') {
            return LinkHoverTarget::SameDocAnchor;
        }
        match self.classify_link(trimmed) {
            MarkdownLinkTarget::External(_) => LinkHoverTarget::External,
            MarkdownLinkTarget::Local { path, anchor } => {
                let resolved = dunce::canonicalize(&path).unwrap_or(path);
                let exists = resolved.is_file();
                if exists && crate::files::is_markdown(&resolved.to_string_lossy()) {
                    let title = resolved
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| resolved.to_string_lossy().into_owned());
                    let decoded_anchor = anchor
                        .filter(|a| !a.is_empty())
                        .map(|a| crate::files::percent_decode(&a));
                    let (body, truncated) =
                        self.links().load_markdown_preview_body(&resolved, decoded_anchor.as_deref());
                    let body = markdown_editor::normalize_math(&body);
                    let images = preview_images(&body, resolved.parent().unwrap());
                    LinkHoverTarget::InternalMarkdown {
                        title,
                        path: resolved,
                        body,
                        images,
                        truncated,
                    }
                } else {
                    LinkHoverTarget::LocalOther { exists }
                }
            }
            MarkdownLinkTarget::Invalid(_) => LinkHoverTarget::External,
        }
    }

    fn open_preview_link(
        &mut self,
        base: &std::path::Path,
        raw_url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(url) = preview_link_url(base, self.preview_root().as_deref(), raw_url) else {
            return;
        };
        self.dismiss_link_hover(cx);
        self.open_link(&url, window, cx);
    }
}

impl MarkdownPane {
    fn resolve_footnote_hover_target(
        &self,
        url: &str,
        editor: &markdown_editor::BlockEditorState,
    ) -> Option<LinkHoverTarget> {
        let identifier = url
            .strip_prefix(FOOTNOTE_REFERENCE_PREFIX)
            .or_else(|| {
                url
                    .strip_prefix(FOOTNOTE_BACKREF_PREFIX)
                    .and_then(|value| value.rsplit_once(':').map(|(id, _)| id))
            })?;
        let body = editor.model().footnote_body_markdown(identifier)?;
        Some(LinkHoverTarget::Footnote {
            identifier: identifier.to_owned(),
            body,
        })
    }

}

impl LinkPopover {
    fn load_markdown_preview_body(
        &self,
        path: &std::path::Path,
        anchor: Option<&str>,
    ) -> (String, bool) {
        let Ok(meta) = std::fs::metadata(path) else {
            return (String::new(), false);
        };
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let len = meta.len();

        let full_body = if let Some(cache) = self.cache.borrow().as_ref()
            && cache.path == path
            && cache.modified == modified
            && cache.len == len
        {
            cache.body.clone()
        } else {
            let Ok(raw) = std::fs::read_to_string(path) else {
                return (String::new(), false);
            };
            let body_slice =
                markdown_editor::split_frontmatter(&raw).map_or(raw.as_str(), |header| header.body);
            let full = body_slice.trim().to_owned();
            *self.cache.borrow_mut() = Some(LinkPreviewCache {
                path: path.to_path_buf(),
                modified,
                len,
                body: full.clone(),
            });
            full
        };

        let scoped = anchor
            .and_then(|frag| extract_anchor_section(&full_body, frag))
            .unwrap_or(full_body.as_str());
        truncate_preview_markdown(scoped, PREVIEW_MAX_BYTES)
    }

}

impl MarkdownPane {
    pub(super) fn open_link_edit_for_info(
        &mut self,
        info: markdown_editor::HoveredLinkInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_link_hover(cx);
        self.show_color_picker = false;
        self.link_edit = Some(LinkEditSession {
            span: Some((info.block, info.range)),
            anchor_bounds: info.bounds,
            is_existing_link: true,
        });
        self.populate_and_focus_link_inputs(
            info.url.to_string(),
            info.text.to_string(),
            window,
            cx,
        );
        cx.notify();
    }

    pub(super) fn open_link_edit_from_editor(
        &mut self,
        initial_url: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_link_hover(cx);
        self.show_color_picker = false;
        let editor = self.visual_editor.read(cx);
        if let Some(info) = editor.link_span_at_caret() {
            let url = initial_url
                .map(|u| u.to_string())
                .unwrap_or_else(|| info.url.to_string());
            self.link_edit = Some(LinkEditSession {
                span: Some((info.block, info.range)),
                anchor_bounds: info.bounds,
                is_existing_link: true,
            });
            self.populate_and_focus_link_inputs(url, info.text.to_string(), window, cx);
            cx.notify();
            return;
        }
        if let Some((block, range, text, bounds)) = editor.selection_text_span() {
            let url = initial_url.map(|u| u.to_string()).unwrap_or_default();
            let is_existing = !url.is_empty();
            self.link_edit = Some(LinkEditSession {
                span: Some((block, range)),
                anchor_bounds: bounds,
                is_existing_link: is_existing,
            });
            self.populate_and_focus_link_inputs(url, text.to_string(), window, cx);
            cx.notify();
            return;
        }
        let Some(bounds) = editor
            .selection_window_bounds()
            .or_else(|| editor.caret_window_bounds())
        else {
            return;
        };
        let url = initial_url.map(|u| u.to_string()).unwrap_or_default();
        let text = editor.selected_plain_text().unwrap_or_default();
        let is_existing = !url.is_empty();
        self.link_edit = Some(LinkEditSession {
            span: None,
            anchor_bounds: bounds,
            is_existing_link: is_existing,
        });
        self.populate_and_focus_link_inputs(url, text, window, cx);
        cx.notify();
    }

    pub(super) fn open_link_edit_at_caret(
        &mut self,
        fallback_bounds: Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_link_hover(cx);
        self.show_color_picker = false;
        self.bookmark_create = None;
        self.tweet_create = None;
        self.footnote_edit = None;
        let anchor_bounds = self
            .visual_editor
            .read(cx)
            .caret_window_bounds()
            .or(fallback_bounds)
            .unwrap_or_else(|| Bounds::new(point(px(240.), px(160.)), size(px(1.), px(22.))));
        self.link_edit = Some(LinkEditSession {
            span: None,
            anchor_bounds,
            is_existing_link: false,
        });
        self.populate_and_focus_link_inputs(String::new(), String::new(), window, cx);
        cx.notify();
    }

    fn populate_and_focus_link_inputs(
        &self,
        url: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link_input = self.link_input.clone();
        let link_text_input = self.link_text_input.clone();
        window.defer(cx, move |window, cx| {
            link_text_input.update(cx, |input, cx| {
                input.set_value(text, window, cx);
            });
            link_input.update(cx, |input, cx| {
                input.set_value(url, window, cx);
                input.focus(window, cx);
            });
        });
    }

    pub(super) fn apply_link_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.link_edit.take() else {
            return;
        };
        let url = self.link_input.read(cx).value().trim().to_string();
        let text = self.link_text_input.read(cx).value().to_string();
        let text_arg = (!text.trim().is_empty()).then_some(text.as_str());
        let url_arg = (!url.is_empty()).then_some(url.as_str());

        self.visual_editor.update(cx, |editor, cx| {
            if let Some((block, range)) = session.span {
                editor.edit_link_span(block, range, text_arg, url_arg, cx);
            } else if let Some(url) = url_arg {
                if editor.selected_plain_text().is_some_and(|s| !s.is_empty()) {
                    editor.set_link(Some(url), cx);
                } else if let Ok(mut range) = editor.capture_caret() {
                    let display = text_arg.unwrap_or(url);
                    let _ = editor.replace_captured_with_link(&mut range, display, url, cx);
                }
            }
        });
        self.defer_focus_visual(window, cx);
        cx.notify();
    }

    pub(super) fn remove_editing_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.link_edit.take() else {
            return;
        };
        self.visual_editor.update(cx, |editor, cx| {
            if let Some((block, range)) = session.span {
                editor.edit_link_span(block, range, None, None, cx);
            } else {
                editor.set_link(None, cx);
            }
        });
        self.defer_focus_visual(window, cx);
        cx.notify();
    }

    pub(super) fn close_link_edit(
        &mut self,
        restore_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.link_edit.take().is_some() {
            if restore_focus {
                self.defer_focus_visual(window, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn open_footnote_edit(
        &mut self,
        identifier: String,
        anchor_bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_link_hover(cx);
        self.link_edit = None;
        self.footnote_edit = Some(FootnoteEditSession {
            anchor_bounds,
            identifier: identifier.clone(),
            is_new: false,
            selection: None,
        });
        let body = self
            .visual_editor
            .read(cx)
            .model()
            .footnote_body_markdown(&identifier)
            .unwrap_or_default();
        let identifier_input = self.footnote_identifier_input.clone();
        let body_input = self.footnote_body_input.clone();
        window.defer(cx, move |window, cx| {
            identifier_input.update(cx, |input, cx| {
                input.set_value(identifier, window, cx);
                input.focus(window, cx);
            });
            body_input.update(cx, |input, cx| input.set_value(body, window, cx));
        });
        cx.notify();
    }

    pub(super) fn open_new_footnote_edit(
        &mut self,
        anchor_bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = self.visual_editor.read(cx);
        let selection = editor.selection().clone();
        let Some((_, _, selected_text, _)) = editor.selection_text_span() else {
            return;
        };
        let markdown_editor::BlockSelection::Text { anchor, head } = &selection else {
            return;
        };
        if anchor.block != head.block || anchor.offset == head.offset {
            return;
        }
        let identifier = selected_text.to_string();
        self.dismiss_link_hover(cx);
        self.link_edit = None;
        self.footnote_edit = Some(FootnoteEditSession {
            anchor_bounds,
            identifier: identifier.clone(),
            is_new: true,
            selection: Some(selection),
        });
        let identifier_input = self.footnote_identifier_input.clone();
        let body_input = self.footnote_body_input.clone();
        window.defer(cx, move |window, cx| {
            identifier_input.update(cx, |input, cx| {
                input.set_value(identifier, window, cx);
                input.focus(window, cx);
            });
            body_input.update(cx, |input, cx| input.set_value("", window, cx));
        });
        cx.notify();
    }

    pub(super) fn close_footnote_edit(
        &mut self,
        restore_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.footnote_edit.take().is_some() {
            if restore_focus {
                self.defer_focus_visual(window, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn apply_footnote_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.footnote_edit.take() else {
            return;
        };
        let identifier = self.footnote_identifier_input.read(cx).value().trim().to_owned();
        if identifier.is_empty() || identifier.contains(['\r', '\n', '[', ']']) {
            self.footnote_edit = Some(session);
            return;
        }
        let body = self.footnote_body_input.read(cx).value().to_string();
        if session.is_new {
            let Some(selection) = session.selection.clone() else {
                self.footnote_edit = Some(session);
                return;
            };
            let created = self.visual_editor.update(cx, |editor, cx| {
                editor.create_footnote_at_selection(selection, &identifier, &body, cx)
            });
            if !created {
                self.footnote_edit = Some(session);
                return;
            }
            self.defer_focus_visual(window, cx);
            cx.notify();
            return;
        }
        if let Err(error) = self.visual_editor.update(cx, |editor, cx| {
            editor.edit_footnote(&session.identifier, &identifier, &body, cx)
        }) {
            log::error!("Markdown footnote edit failed: {error:?}");
            self.footnote_edit = Some(session);
            cx.emit(MarkdownEvent::FootnoteEditFailed);
            return;
        }
        self.defer_focus_visual(window, cx);
        cx.notify();
    }

}

impl<T: LinkHost> LinkPopoverView for T {}

pub(crate) trait LinkPopoverView: LinkHost {
    fn render_link_hover_popover(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.editor().is_some_and(|pane| pane.source || pane.link_edit.is_some() || pane.footnote_edit.is_some()) {
            return None;
        }
        let links = self.links();
        let state = links.card.as_ref()?;
        let (settings, extensions) = self.preview_style();
        let is_large_preview = state.is_large_preview();
        let spec = if is_large_preview {
            crate::ui::motion::HOVER_PREVIEW
        } else {
            crate::ui::motion::HOVER_CARD
        };
        let travel = if is_large_preview { 8.0 } else { 4.0 };
        let sample = {
            let mut presence = links.presence.borrow_mut();
            if !presence.should_render(state.open) {
                return None;
            }
            crate::ui::sample_presence(&mut presence, state.open, spec, window)
        };
        if !state.open && !sample.active && sample.raw <= 0.0 {
            return None;
        }
        let palette = crate::theme::palette();
        let is_footnote = matches!(&state.target, LinkHoverTarget::Footnote { .. });
        let is_preview = matches!(
            &state.target,
            LinkHoverTarget::InternalMarkdown { .. } | LinkHoverTarget::Footnote { .. }
        );
        let is_annotation = matches!(state.target, LinkHoverTarget::Annotation(_));
        let card_w = if is_annotation {
            px(320.)
        } else if is_footnote {
            px(300.)
        } else if is_preview {
            px(460.)
        } else {
            px(420.)
        };
        let card_w = if is_annotation || self.editor().is_none() {
            card_w.min((pane_size.width - px(32.)).max(px(0.)))
        } else {
            card_w
        };
        let est_h = if is_annotation {
            px(202.).min((pane_size.height - px(48.)) * 0.5).max(px(0.))
        } else if is_footnote {
            px(180.)
        } else if is_preview {
            px(416.)
        } else {
            px(68.)
        };

        let rel_x = (state.info.bounds.origin.x - pane_origin.x)
            .max(px(16.))
            .min((pane_size.width - card_w - px(16.)).max(px(16.)));
        let below_y = state.info.bounds.bottom() - pane_origin.y;
        let above_y = state.info.bounds.top() - pane_origin.y - est_h;
        let place_above = below_y + est_h + px(12.) > pane_size.height && above_y >= px(12.);
        let top_y = if place_above {
            above_y.max(px(12.))
        } else {
            below_y.max(px(8.))
        };
        let direction = if place_above {
            crate::ui::PopoverDirection::Up
        } else {
            crate::ui::PopoverDirection::Down
        };

        let url_for_copy = state.info.url.to_string();
        let url_for_open = state.info.url.to_string();
        let copied = state.copied;

        let icon_btn = |id: &'static str,
                        icon_name: IconName,
                        active: bool,
                        tooltip_label: &'static str| {
            let color = if active {
                gpui_kit::rgb(palette.accent)
            } else {
                gpui_kit::rgb(palette.muted)
            };
            div()
                .id(id)
                .size(px(24.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(RADIUS.chip)
                .cursor_pointer()
                .text_color(color)
                .hover(move |s| {
                    s.bg(gpui_kit::rgb(palette.hover))
                        .text_color(gpui_kit::rgb(palette.text))
                })
                .folio_tooltip("md-link-hover", tooltip_label)
                .child(crate::ui::icon(icon_name).size(px(13.)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
        };

        let copy_btn = icon_btn(
            "md-link-hover-copy",
            if copied { IconName::Check } else { IconName::Copy },
            copied,
            if copied {
                crate::i18n::markdown::LINK_COPIED.get()
            } else {
                crate::i18n::markdown::LINK_COPY_URL.get()
            },
        )
        .on_click(cx.listener(move |pane, _, _, cx| {
            pane.copy_hovered_link(url_for_copy.clone(), cx);
        }));

        let edit_btn = match &state.info.source {
            LinkSource::Answer(_) | LinkSource::Annotation(_) => None,
            LinkSource::Editor(editor, info) => {
                let editor = editor.clone();
                let info = info.clone();
                Some(icon_btn(
                    "md-link-hover-edit",
                    IconName::PencilLine,
                    false,
                    crate::i18n::markdown::LINK_EDIT.get(),
                )
                .on_click(move |_, window, cx| {
                    let _ = editor.update(cx, |pane, cx| {
                        pane.open_link_edit_for_info(info.clone(), window, cx);
                    });
                }))
            }
        };

        let open_btn = icon_btn(
            "md-link-hover-open",
            IconName::ExternalLink,
            false,
            crate::i18n::markdown::LINK_OPEN.get(),
        )
        .on_click(cx.listener(move |pane, _, window, cx| {
            pane.dismiss_link_hover(cx);
            pane.open_link(&url_for_open, window, cx);
        }));

        let card = match &state.target {
            LinkHoverTarget::Annotation(id) => {
                let pane = self.editor()?;
                let item = pane.annotations.iter().find(|item| item.id == *id)?;
                if pane.active_annotation_id.is_some() || item.comment.trim().is_empty() {
                    return None;
                }
                crate::ui::selectable_popover_card("md-annotation-hover")
                    .w(card_w)
                    .border_color(gpui::rgba(0x00000000))
                    .shadow(vec![gpui::BoxShadow {
                        color: gpui::rgba(if palette.is_dark() { 0x00000040 } else { 0x0000001a }).into(),
                        offset: point(px(0.), px(4.)),
                        blur_radius: px(16.),
                        spread_radius: px(-2.),
                        inset: false,
                    }])
                    .overflow_hidden()
                    .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                        pane.set_link_card_hovered(*hovered, cx);
                    }))
                    .child(
                        div()
                            .relative()
                            .child(
                                div()
                                    .absolute()
                                    .left(px(5.))
                                    .top(SPACING.stack_tight)
                                    .bottom(SPACING.stack_tight)
                                    .w(px(2.))
                                    .rounded_full()
                                    .bg(annotations::ui::highlight_dot_color(&item.color, palette)),
                            )
                            .child(
                                div()
                                    .id("md-annotation-hover-scroll")
                                    .max_h((est_h - px(2.)).max(px(0.)))
                                    .overflow_y_scroll()
                                    .track_scroll(&links.scroll)
                                    .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()))
                                    .pl(SPACING.inset)
                                    .pr(SPACING.inset_compact)
                                    .py(SPACING.stack_tight)
                                    .child(annotations::ui::render_prepared_comment(
                                        ("md-annotation-hover-body", *id as usize),
                                        markdown_editor::normalize_math(&item.comment).into(),
                                        extensions.clone(),
                                        annotations::ui::annotation_markdown_style(cx),
                                        true,
                                    )),
                            )
                            .child(crate::ui::scrollbar_vertical_popover(&links.scroll)),
                    )
                    .into_any_element()
            }
            LinkHoverTarget::InternalMarkdown {
                title,
                path,
                body,
                images,
                truncated,
            } => {
                let open_url_title = state.info.url.to_string();
                let (body_size, body_font) = match state.info.source {
                    LinkSource::Answer(_) => (px(settings.ai_font_size as f32), crate::ui::sans_font(&settings.ai_font)),
                    LinkSource::Annotation(_) => unreachable!(),
                    LinkSource::Editor(..) => (
                        px(settings.markdown_font_size as f32 * crate::ui::MARKDOWN_PREVIEW_BODY_SCALE),
                        crate::ui::sans_font(&settings.markdown_font),
                    ),
                };
                let body_el = if body.is_empty() {
                    div()
                        .py(SPACING.group)
                        .text_xs()
                        .text_color(gpui_kit::rgb(palette.muted))
                        .child(crate::i18n::markdown::LINK_PREVIEW_EMPTY.get())
                        .into_any_element()
                } else {
                    let preview_path = path.clone();
                    // Keep the path visible until GPUI has actually decoded the image.
                    let mut normalized = body.clone();
                    let mut loaded = std::collections::HashMap::new();
                    for image in images.iter().rev() {
                        if let Some(path) = &image.path
                            && let Some(Ok(data)) = window.use_asset::<gpui::ImgResourceLoader>(
                                &gpui::Resource::Path(path.clone().into()),
                                cx,
                            )
                        {
                            loaded.insert(image.url.clone(), data);
                        } else {
                            let label = if image.url.starts_with("data:") {
                                "data:…"
                            } else {
                                &image.url
                            };
                            let fence = "`".repeat(label.matches('`').count() + 1);
                            normalized.replace_range(image.span.clone(), &format!("{fence} {label} {fence}"));
                        }
                    }
                    let style = link_preview_markdown_style(settings, body_size, cx);
                    div()
                        .w_full()
                        .min_w_0()
                        .font_family(body_font)
                        .text_size(body_size)
                        .line_height(relative(1.7))
                        .text_color(gpui_kit::rgb(palette.text))
                        .child({
                            let pane = cx.entity().downgrade();
                            TextView::markdown("md-link-preview-md", normalized)
                                .image_source(move |uri| {
                                    loaded.get(uri.as_ref()).cloned().map_or_else(
                                        || uri.clone().into(),
                                        gpui::ImageSource::Render,
                                    )
                                })
                                .selectable(true)
                                .markdown_extensions(extensions.clone())
                                .on_link_click(move |url, event, window, cx| {
                                    if link_activated(event)
                                        && let Some(pane) = pane.upgrade()
                                    {
                                        pane.update(cx, |pane, cx| {
                                            pane.open_preview_link(
                                                &preview_path,
                                                url.as_ref(),
                                                window,
                                                cx,
                                            );
                                        });
                                    }
                                })
                                .style(style)
                                .text_size(body_size)
                        })
                        .when(*truncated, |el| {
                            el.child(
                                div()
                                    .pt(SPACING.stack_tight)
                                    .text_xs()
                                    .text_color(gpui_kit::rgb(palette.muted))
                                    .child("…"),
                            )
                        })
                        .into_any_element()
                };

                let card_bg: Hsla = palette.elevated_surface().into();
                let hairline_border: Hsla = if palette.is_dark() {
                    gpui::rgba(0xffffff16).into()
                } else {
                    gpui::rgba(0x00000012).into()
                };
                let divider_color: Hsla = Hsla::from(gpui_kit::rgb(palette.divider)).alpha(0.48);
                let ambient_shadow = if palette.is_dark() {
                    vec![
                        gpui::BoxShadow {
                            color: gpui::rgba(0x0000005c).into(),
                            offset: point(px(0.), px(12.)),
                            blur_radius: px(32.),
                            spread_radius: px(-2.),
                            inset: false,
                        },
                        gpui::BoxShadow {
                            color: gpui::rgba(0x00000038).into(),
                            offset: point(px(0.), px(2.)),
                            blur_radius: px(8.),
                            spread_radius: px(0.),
                            inset: false,
                        },
                    ]
                } else {
                    vec![
                        gpui::BoxShadow {
                            color: gpui::rgba(0x00000017).into(),
                            offset: point(px(0.), px(12.)),
                            blur_radius: px(32.),
                            spread_radius: px(-4.),
                            inset: false,
                        },
                        gpui::BoxShadow {
                            color: gpui::rgba(0x0000000a).into(),
                            offset: point(px(0.), px(2.)),
                            blur_radius: px(8.),
                            spread_radius: px(0.),
                            inset: false,
                        },
                    ]
                };

                let offset_y = f32::from(links.scroll.offset().y);
                let max_y = f32::from(links.scroll.max_offset().y).max(0.0);
                let top_alpha = ((-offset_y - 4.0) / 20.0).clamp(0.0, 1.0);
                let bottom_alpha = if max_y > 1.0 {
                    (((max_y + offset_y) - 4.0) / 24.0).clamp(0.0, 1.0)
                } else {
                    0.0
                };

                // Avoid `popover_card`'s `on_mouse_down(stop_propagation)` here:
                // `gpui-base`'s `WindowSelectionState` starts `TextView` selection
                // on bubble-phase `MouseDownEvent` at the window root.
                div()
                    .id("md-link-preview-card")
                    .bg(palette.elevated_surface())
                    .border_1()
                    .border_color(hairline_border)
                    .shadow(ambient_shadow)
                    .text_color(gpui_kit::rgb(palette.text))
                    .occlude()
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                        pane.set_link_card_hovered(*hovered, cx);
                    }))
                    .w(card_w)
                    .rounded(RADIUS.card)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(SPACING.inset_surface)
                            .py(SPACING.stack)
                            .border_b_1()
                            .border_color(divider_color)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .child(
                                div()
                                    .id("md-link-preview-title")
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .cursor_pointer()
                                    .text_color(gpui_kit::rgb(palette.muted))
                                    .hover(move |s| s.text_color(gpui_kit::rgb(palette.accent)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |pane, _, window, cx| {
                                        pane.dismiss_link_hover(cx);
                                        pane.open_link(&open_url_title, window, cx);
                                    }))
                                    .child(
                                        crate::ui::icon(IconName::FileText)
                                            .size(px(13.))
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(if self.editor().is_some() { px(13.5) } else { body_size })
                                            .font_normal()
                                            .truncate()
                                            .child(title.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .child(copy_btn)
                                    .children(edit_btn)
                                    .child(open_btn),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .child(
                                div()
                                    .id("md-link-preview-scroll")
                                    .w_full()
                                    .max_h(px(360.))
                                    .overflow_y_scroll()
                                    .track_scroll(&links.scroll)
                                    .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| {
                                        cx.notify();
                                    }))
                                    .pl(SPACING.group)
                                    .pr(SPACING.group)
                                    .pt(SPACING.inset_surface)
                                    .pb(SPACING.group)
                                    .child(body_el),
                            )
                            .child(crate::ui::scrollbar_vertical_popover(&links.scroll))
                            .when(top_alpha > 0.01, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .right(px(8.))
                                        .h(px(20.))
                                        .bg(gpui::linear_gradient(
                                            180.,
                                            gpui::linear_color_stop(
                                                card_bg.alpha(top_alpha * 0.92),
                                                0.,
                                            ),
                                            gpui::linear_color_stop(card_bg.alpha(0.), 1.),
                                        )),
                                )
                            })
                            .when(bottom_alpha > 0.01, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .bottom_0()
                                        .left_0()
                                        .right(px(8.))
                                        .h(px(30.))
                                        .bg(gpui::linear_gradient(
                                            0.,
                                            gpui::linear_color_stop(
                                                card_bg.alpha(bottom_alpha * 0.94),
                                                0.,
                                            ),
                                            gpui::linear_color_stop(card_bg.alpha(0.), 1.),
                                        )),
                                )
                            }),
                    )
                    .into_any_element()
            }
            LinkHoverTarget::Footnote { identifier, body } => {
                let identifier = identifier.clone();
                let copy_syntax = format!("[^{identifier}]");
                let body = body.clone();
                let body_size = px(12.5);
                let body_font = crate::ui::sans_font(&settings.markdown_font);
                let LinkSource::Editor(editor, _) = &state.info.source else { unreachable!() };
                let editor = editor.clone();
                let body_el = if body.trim().is_empty() {
                    div()
                        .py(SPACING.stack_tight)
                        .text_size(body_size)
                        .text_color(gpui_kit::rgb(palette.muted))
                        .child("脚注暂无内容")
                        .into_any_element()
                } else {
                    let style = link_preview_markdown_style(settings, body_size, cx)
                        .with_paragraph_gap(rems(0.45));
                    let footnote_path = self.editor().unwrap().path.clone();
                    let pane = cx.entity().downgrade();
                    div()
                        .w_full()
                        .min_w_0()
                        .font_family(body_font)
                        .text_size(body_size)
                        .line_height(relative(1.5))
                        .text_color(gpui_kit::rgb(palette.text))
                        .child(
                            TextView::markdown(
                                "md-footnote-preview-md",
                                markdown_editor::normalize_math(&body),
                            )
                            .selectable(true)
                            .markdown_extensions(extensions.clone())
                            .on_link_click(move |url, event, window, cx| {
                                if link_activated(event)
                                    && let Some(pane) = pane.upgrade()
                                {
                                    pane.update(cx, |pane, cx| {
                                        pane.open_preview_link(
                                            &footnote_path,
                                            url.as_ref(),
                                            window,
                                            cx,
                                        );
                                    });
                                }
                            })
                            .style(style)
                            .text_size(body_size),
                        )
                        .into_any_element()
                };
                let identifier_for_edit = identifier.clone();
                let anchor_bounds = state.info.bounds;
                // Avoid `on_mouse_down(stop_propagation)` on the card container:
                // `gpui-base`'s `WindowSelectionState` starts `TextView` selection
                // on bubble-phase `MouseDownEvent` at the window root.
                div()
                    .id("md-footnote-hover-card")
                    .bg(palette.elevated_surface())
                    .border_1()
                    .border_color(if palette.is_dark() {
                        gpui::rgba(0xffffff16)
                    } else {
                        gpui::rgba(0x00000012)
                    })
                    .shadow(vec![gpui::BoxShadow {
                        color: gpui::rgba(0x00000022).into(),
                        offset: point(px(0.), px(10.)),
                        blur_radius: px(26.),
                        spread_radius: px(-3.),
                        inset: false,
                    }])
                    .text_color(gpui_kit::rgb(palette.text))
                    .occlude()
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                        pane.set_link_card_hovered(*hovered, cx);
                    }))
                    .w(card_w)
                    .rounded(RADIUS.card)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(SPACING.inset_compact)
                            .py(SPACING.inline_tight)
                            .border_b_1()
                            .border_color(Hsla::from(gpui_kit::rgb(palette.divider)).alpha(0.48))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .text_color(gpui_kit::rgb(palette.muted))
                                    .child(crate::ui::icon(IconName::NotebookPen).size(px(12.)))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(body_size)
                                            .truncate()
                                            .child(identifier),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .child(
                                        icon_btn(
                                            "md-footnote-hover-copy",
                                            if copied { IconName::Check } else { IconName::Copy },
                                            copied,
                                            if copied {
                                                crate::i18n::markdown::LINK_COPIED.get()
                                            } else {
                                                crate::i18n::common::COPY.get()
                                            },
                                        )
                                        .on_click(cx.listener(move |pane, _, _, cx| {
                                            cx.stop_propagation();
                                            pane.copy_hovered_link(copy_syntax.clone(), cx);
                                        })),
                                    )
                                    .child(
                                        icon_btn(
                                            "md-footnote-hover-edit",
                                            IconName::NotebookPen,
                                            false,
                                            "编辑脚注",
                                        )
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            let _ = editor.update(cx, |pane, cx| pane.open_footnote_edit(
                                                identifier_for_edit.clone(),
                                                anchor_bounds,
                                                window,
                                                cx,
                                            ));
                                        }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .child(
                                div()
                                    .id("md-footnote-preview-scroll")
                                    .w_full()
                                    .max_h(px(160.))
                                    .overflow_y_scroll()
                                    .track_scroll(&links.scroll)
                                    .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| {
                                        cx.notify();
                                    }))
                                    .pl(SPACING.inset)
                                    .pr(SPACING.inset)
                                    .pt(SPACING.stack_tight)
                                    .pb(SPACING.stack)
                                    .child(body_el),
                            )
                            .child(crate::ui::scrollbar_vertical_popover(&links.scroll)),
                    )
                    .into_any_element()
            }
            LinkHoverTarget::External
            | LinkHoverTarget::LocalOther { .. }
            | LinkHoverTarget::SameDocAnchor => {
                let missing_badge = matches!(
                    &state.target,
                    LinkHoverTarget::LocalOther { exists: false }
                );
                let display_url = state.info.url.to_string();
                crate::ui::popover_card("md-link-hover-card")
                    .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                        pane.set_link_card_hovered(*hovered, cx);
                    }))
                    .max_w(card_w)
                    .px(SPACING.inset)
                    .py(SPACING.stack_tight)
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .size(px(20.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .child(crate::ui::icon(IconName::Link).size(px(13.))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .max_w(px(260.))
                            .text_size(px(13.))
                            .text_color(if missing_badge {
                                gpui_kit::rgb(palette.danger)
                            } else {
                                gpui_kit::rgb(palette.muted)
                            })
                            .truncate()
                            .child(display_url),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .flex_shrink_0()
                            .child(copy_btn)
                            .children(edit_btn)
                            .child(open_btn),
                    )
                    .into_any_element()
            }
        };

        let anchor_bottom = (pane_size.height - (state.info.bounds.top() - pane_origin.y))
            .max(px(8.));
        let target_origin = point(rel_x, top_y);
        links.last_origin.set(Some(target_origin));
        let reduce_motion = cx.reduce_motion();
        let (effective_x, effective_top, swap_opacity) = {
            let mut swap_slot = links.swap.borrow_mut();
            if let Some(mut swap) = *swap_slot {
                swap.retarget(target_origin);
                let (pos, op, active) = swap.sample(Instant::now(), reduce_motion);
                if active {
                    window.request_animation_frame();
                    *swap_slot = Some(swap);
                    (pos.x, pos.y, op)
                } else {
                    *swap_slot = None;
                    (rel_x, top_y, 1.0)
                }
            } else {
                (rel_x, top_y, 1.0)
            }
        };
        let bounds_cell = links.bounds.clone();
        let mut posed_sample = sample;
        posed_sample.opacity = (sample.opacity * swap_opacity).clamp(0.0, 1.0);
        // Full-width invisible hover bridge covering the gap between trigger and card,
        // so traversing the gap never starts the leave grace timer.
        let bridge_wrapper = div()
            .id("md-link-hover-bridge")
            .absolute()
            .left(effective_x)
            .when(!place_above, |el| el.top(effective_top).pt(px(6.)))
            .when(place_above, |el| el.bottom(anchor_bottom).pb(px(6.)))
            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                pane.set_link_bridge_hovered(*hovered, cx);
            }))
            .child(
                crate::ui::popover_pose_motion(
                    div()
                        .relative()
                        .child(card)
                        .child(
                            canvas(
                                move |bounds, _, _| {
                                    bounds_cell.set(Some(bounds));
                                },
                                |_, (), _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        ),
                    direction,
                    travel,
                    posed_sample,
                    reduce_motion,
                ),
            );

        Some(deferred(bridge_wrapper).into_any_element())
    }

}

impl MarkdownPane {
    pub(super) fn render_link_edit_popover(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.source {
            return None;
        }
        let session = self.link_edit.as_ref()?;
        let palette = crate::theme::palette();
        let card_w = px(340.);
        let est_h = px(208.);

        let rel_x = (session.anchor_bounds.origin.x - pane_origin.x)
            .max(SPACING.inset_surface)
            .min(
                (pane_size.width - card_w - SPACING.inset_surface)
                    .max(SPACING.inset_surface),
            );
        let below_y = session.anchor_bounds.bottom() - pane_origin.y + SPACING.stack_tight;
        let above_y = session.anchor_bounds.top() - pane_origin.y - est_h - SPACING.stack_tight;
        let place_above =
            below_y + est_h + SPACING.inset > pane_size.height && above_y >= SPACING.inset;
        let top_y = if place_above {
            above_y.max(SPACING.inset)
        } else {
            below_y.max(SPACING.inset)
        };
        let direction = if place_above {
            crate::ui::PopoverDirection::Up
        } else {
            crate::ui::PopoverDirection::Down
        };

        let is_existing = session.is_existing_link;
        let card = crate::ui::popover_card("md-link-edit-card")
            .w(card_w)
            .p(SPACING.inset)
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .child(crate::i18n::markdown::LINK_URL_LABEL.get()),
                    )
                    .child(crate::ui::TextField::new(&self.link_input).compact()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .child(crate::i18n::markdown::LINK_TEXT_LABEL.get()),
                    )
                    .child(crate::ui::TextField::new(&self.link_text_input).compact()),
            )
            .child(
                div()
                    .pt(SPACING.inline_tight)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(if is_existing {
                        div()
                            .id("md-link-edit-remove")
                            .px(SPACING.inset_compact)
                            .py(SPACING.inline_tight)
                            .rounded(RADIUS.chip)
                            .cursor_pointer()
                            .text_xs()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .hover(move |s| {
                                s.bg(gpui_kit::rgb(palette.hover))
                                    .text_color(gpui_kit::rgb(palette.danger))
                            })
                            .child(crate::i18n::markdown::LINK_REMOVE.get())
                            .on_click(cx.listener(|pane, _, window, cx| {
                                pane.remove_editing_link(window, cx);
                            }))
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(
                                crate::ui::button_secondary(
                                    "md-link-edit-cancel",
                                    crate::i18n::common::CANCEL.get(),
                                )
                                .on_click(cx.listener(|pane, _, window, cx| {
                                    pane.close_link_edit(true, window, cx);
                                })),
                            )
                            .child(
                                crate::ui::button_primary(
                                    "md-link-edit-save",
                                    crate::i18n::common::SAVE.get(),
                                )
                                .on_click(cx.listener(|pane, _, window, cx| {
                                    pane.apply_link_edit(window, cx);
                                })),
                            ),
                    ),
            );

        Some(
            deferred(
                div()
                    .id("md-link-edit-overlay")
                    .absolute()
                    .left(rel_x)
                    .top(top_y)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(crate::ui::popover_enter(
                        card,
                        "md-link-edit-pop",
                        direction,
                    )),
            )
            .into_any_element(),
        )
    }

    pub(super) fn render_footnote_edit_popover(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.source {
            return None;
        }
        let session = self.footnote_edit.as_ref()?;
        let palette = crate::theme::palette();
        let card_w = px(380.);
        let est_h = px(330.);
        let rel_x = (session.anchor_bounds.origin.x - pane_origin.x)
            .max(SPACING.inset_surface)
            .min(
                (pane_size.width - card_w - SPACING.inset_surface)
                    .max(SPACING.inset_surface),
            );
        let below_y = session.anchor_bounds.bottom() - pane_origin.y + SPACING.stack_tight;
        let above_y = session.anchor_bounds.top() - pane_origin.y - est_h - SPACING.stack_tight;
        let place_above =
            below_y + est_h + SPACING.inset > pane_size.height && above_y >= SPACING.inset;
        let top_y = if place_above {
            above_y.max(SPACING.inset)
        } else {
            below_y.max(SPACING.inset)
        };
        let direction = if place_above {
            crate::ui::PopoverDirection::Up
        } else {
            crate::ui::PopoverDirection::Down
        };
        let card = crate::ui::popover_card("md-footnote-edit-card")
            .w(card_w)
            .p(SPACING.inset)
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(crate::ui::icon(IconName::NotebookPen).size(px(14.)))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_medium()
                            .text_color(gpui_kit::rgb(palette.text))
                            .child("编辑脚注"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .child("脚注标识"),
                    )
                    .child(crate::ui::TextField::new(&self.footnote_identifier_input).compact()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .child("脚注内容"),
                    )
                    .child(
                        crate::ui::TextAreaField::new(&self.footnote_body_input)
                            .h(px(150.))
                            .text_size(px(12.5)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(SPACING.inline)
                    .child(
                        crate::ui::button_secondary("md-footnote-edit-cancel", crate::i18n::common::CANCEL.get())
                            .on_click(cx.listener(|pane, _, window, cx| {
                                pane.close_footnote_edit(true, window, cx);
                            })),
                    )
                    .child(
                        crate::ui::button_primary("md-footnote-edit-save", crate::i18n::common::SAVE.get())
                            .on_click(cx.listener(|pane, _, window, cx| {
                                pane.apply_footnote_edit(window, cx);
                            })),
                    ),
            );
        Some(
            deferred(
                div()
                    .id("md-footnote-edit-overlay")
                    .absolute()
                    .left(rel_x)
                    .top(top_y)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(crate::ui::popover_enter(card, "md-footnote-edit-pop", direction)),
            )
            .into_any_element(),
        )
    }
}



fn preview_images(body: &str, dir: &std::path::Path) -> Vec<PreviewImage> {
    use markdown::mdast::Node;

    if !body.contains("![") {
        return Vec::new();
    }
    let options = crate::markdown::links::markdown_parse_options();
    let root = gpui_kit::base::text::editor_host::parse_mdast(body, &options)
        .expect("GFM preview parsing does not enable MDX");
    let mut definitions = std::collections::HashMap::new();
    let mut images = Vec::new();
    let mut stack = vec![&root];
    while let Some(node) = stack.pop() {
        match node {
            Node::Definition(def) => {
                definitions.entry(&def.identifier).or_insert(&def.url);
            }
            Node::Image(_) | Node::ImageReference(_) => images.push(node),
            _ => stack.extend(node.children().into_iter().flatten().rev()),
        }
    }
    images.into_iter().map(|node| {
        let url = match node {
            Node::Image(image) => &image.url,
            Node::ImageReference(image) => definitions[&image.identifier],
            _ => unreachable!(),
        };
        let position = node.position().unwrap();
        PreviewImage {
            span: position.start.offset..position.end.offset,
            url: url.clone(),
            path: crate::image::clipboard::resolve_markdown_image_path(dir, url)
                .filter(|path| crate::image::clipboard::is_supported_image_path(path)),
        }
    }).collect()
}

fn truncate_preview_markdown(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    // Prefer ending at a clean line break so headings/code fences aren't cut mid-line.
    if let Some(nl) = text[..end].rfind('\n')
        && nl > max_bytes / 2
    {
        end = nl;
    }
    (text[..end].trim_end().to_owned(), true)
}

fn extract_anchor_section<'a>(body: &'a str, anchor: &str) -> Option<&'a str> {
    let target = normalize_anchor_key(anchor);
    if target.is_empty() {
        return None;
    }
    let mut in_fence = false;
    let mut matched: Option<(usize, usize)> = None;
    let mut offset = 0usize;
    for raw_line in body.split_inclusive('\n') {
        let line = raw_line.trim_end_matches(['\r', '\n']);
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
        } else if !in_fence && let Some((level, heading_text)) = parse_atx_heading(trimmed) {
            if let Some((start, matched_level)) = matched {
                if level <= matched_level {
                    return Some(body[start..offset].trim_end());
                }
            } else if normalize_anchor_key(heading_text) == target {
                matched = Some((offset, level));
            }
        }
        offset += raw_line.len();
    }
    matched.map(|(start, _)| body[start..].trim_end())
}

fn parse_atx_heading(trimmed: &str) -> Option<(usize, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = trimmed.get(hashes..)?;
    if !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let title = rest.trim().trim_end_matches('#').trim();
    (!title.is_empty()).then_some((hashes, title))
}

fn normalize_anchor_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_sep = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_') && !out.is_empty() && !prev_sep {
            out.push('-');
            prev_sep = true;
        }
    }
    out.trim_end_matches('-').to_owned()
}

fn link_preview_markdown_style(
    settings: &AppSettings,
    body_size: Pixels,
    cx: &App,
) -> gpui_kit::base::text::TextViewStyle {
    let palette = crate::theme::palette();
    let base = gpui_kit::base::text::TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx));
    let base = markdown_editor::markdown_table_style(base);
    let selection = Hsla::from(gpui_kit::rgb(palette.accent)).alpha(if palette.is_dark() {
        0.28
    } else {
        0.16
    });
    crate::ui::apply_inline_code_style(
        base.with_paragraph_gap(rems(0.75))
            .with_heading(move |level| {
                let size = px(f32::from(body_size) * crate::ui::markdown_heading_scale(level));
                StyleRefinement::default()
                    .text_size(size)
                    .font_weight(FontWeight::SEMIBOLD)
            }),
        crate::ui::inline_code_style(settings, body_size),
    )
        .with_code_block(crate::ui::block_code_style(settings, body_size))
        .with_selection(selection)
}

/// Resolve a link clicked inside the page-preview card. Relative links are
/// relative to the previewed file, not to the document hosting the card.
fn preview_link_url(
    base: &std::path::Path,
    project_root: Option<&std::path::Path>,
    raw_url: &str,
) -> Option<String> {
    let raw = raw_url.trim();
    if raw.is_empty()
        || raw.starts_with(FOOTNOTE_REFERENCE_PREFIX)
        || raw.starts_with(FOOTNOTE_BACKREF_PREFIX)
    {
        return None;
    }
    if let Some(fragment) = raw.strip_prefix('#') {
        let mut target = url::Url::from_file_path(base).ok()?;
        if !fragment.is_empty() {
            target.set_fragment(Some(&crate::files::percent_decode(fragment)));
        }
        return Some(target.to_string());
    }
    match classify_markdown_link(base, project_root, raw) {
        MarkdownLinkTarget::External(url) => Some(url),
        MarkdownLinkTarget::Local { path, anchor } => {
            let mut target = url::Url::from_file_path(&path).ok()?;
            if let Some(anchor) = anchor.filter(|anchor| !anchor.is_empty()) {
                target.set_fragment(Some(&crate::files::percent_decode(&anchor)));
            }
            Some(target.to_string())
        }
        MarkdownLinkTarget::Invalid(_) => None,
    }
}

fn link_activated(event: &ClickEvent) -> bool {
    match event {
        ClickEvent::Mouse(click) => matches!(
            click.up.button,
            MouseButton::Left | MouseButton::Middle
        ),
        ClickEvent::Keyboard(_) => true,
        ClickEvent::Touch(click) => !click.long_press,
    }
}

#[cfg(test)]
mod tests {
    use super::{extract_anchor_section, preview_link_url, truncate_preview_markdown};

    #[test]
    fn extract_anchor_section_slices_only_matching_heading_subtree() {
        let doc = "前置段落\n\n## 观察中\n\n内容 A\n\n### 子节\n\n内容 B\n\n## 已合并改动\n\n内容 C\n";
        let section = extract_anchor_section(doc, "观察中").expect("section matched");
        assert_eq!(section, "## 观察中\n\n内容 A\n\n### 子节\n\n内容 B");
        assert!(!section.contains("前置段落"));
        assert!(!section.contains("已合并改动"));
    }

    #[test]
    fn truncate_preview_markdown_respects_utf8_and_line_breaks() {
        let short = "你好\n世界";
        assert_eq!(truncate_preview_markdown(short, 64), (short.to_owned(), false));

        let long = "第一行内容\n第二行内容\n第三行非常长的内容";
        let (cut, truncated) = truncate_preview_markdown(long, 32);
        assert!(truncated);
        assert_eq!(cut, "第一行内容\n第二行内容");
    }

    #[test]
    fn edit_link_span_updates_text_url_and_unlinks_in_single_undo_steps() {
        let mut editor = markdown_editor::BlockEditorModel::from_markdown(
            "查看 [旧名称](https://old.example.com) 文档",
            super::MarkdownExtensions::default(),
        )
        .unwrap();
        let block = editor.document().leaves().next().unwrap().id();
        let start = "查看 ".len();
        let end = start + "旧名称".len();

        assert!(editor.edit_link_span(
            block,
            start..end,
            Some("新名称"),
            Some("https://new.example.com/path"),
        ));
        assert_eq!(
            editor.source(),
            "查看 [新名称](https://new.example.com/path) 文档"
        );

        let new_end = start + "新名称".len();
        assert!(editor.edit_link_span(block, start..new_end, None, None));
        assert_eq!(editor.source(), "查看 新名称 文档");

        assert!(editor.undo());
        assert_eq!(
            editor.source(),
            "查看 [新名称](https://new.example.com/path) 文档"
        );
        assert!(editor.undo());
        assert_eq!(
            editor.source(),
            "查看 [旧名称](https://old.example.com) 文档"
        );
    }

    #[test]
    fn preview_link_url_resolves_against_the_previewed_file() {
        let base = std::env::temp_dir().join("folio-preview-base.md");
        let resolved = preview_link_url(&base, None, "sibling.md#section").expect("local link");
        let parsed = url::Url::parse(&resolved).expect("file url");
        assert_eq!(
            parsed.to_file_path().expect("file path"),
            base.parent().expect("base parent").join("sibling.md")
        );
        assert_eq!(parsed.fragment(), Some("section"));
    }

    #[test]
    fn preview_link_url_maps_anchors_to_the_previewed_file() {
        let base = std::env::temp_dir().join("folio-preview-base.md");
        let resolved = preview_link_url(&base, None, "#A%20B").expect("anchor");
        let parsed = url::Url::parse(&resolved).expect("file url");
        assert_eq!(parsed.to_file_path().expect("file path"), base);
        let fragment = parsed.fragment().expect("fragment");
        assert_eq!(crate::files::percent_decode(fragment), "A B");
    }

    #[test]
    fn preview_link_url_keeps_external_links_and_ignores_footnotes() {
        let base = std::env::temp_dir().join("folio-preview-base.md");
        assert_eq!(
            preview_link_url(&base, None, "https://example.com/a"),
            Some("https://example.com/a".to_owned())
        );
        assert_eq!(
            preview_link_url(&base, None, "#folio-footnote:note"),
            None
        );
    }
}
