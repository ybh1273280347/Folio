use gpui_kit::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton, Render,
    ScrollHandle, SharedString, StyleRefinement, WeakFocusHandle, Window,
    assets::IconName,
    base::text::{MarkdownExtensions, TextView, TextViewStyle},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    div, px, rems, rgba, *,
};

use crate::math::{MathDisplaySize, MathRenderer};
use crate::model::AppSettings;
use crate::ui::{RADIUS, SPACING};

pub struct TableLightboxClose;

pub struct TableLightbox {
    id: SharedString,
    markdown: SharedString,
    settings: AppSettings,
    extensions: MarkdownExtensions,
    scroll_handle: ScrollHandle,
    focus_handle: FocusHandle,
    previous_focus: Option<WeakFocusHandle>,
}

impl EventEmitter<TableLightboxClose> for TableLightbox {}

impl Focusable for TableLightbox {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TableLightbox {
    pub fn new(
        markdown: SharedString,
        settings: AppSettings,
        math: &Entity<MathRenderer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let previous_focus = window.focused(cx).map(|focus| focus.downgrade());
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let normalized = markdown_editor::normalize_math(markdown.as_ref());
        let extensions = crate::markdown::extensions::preview_markdown_extensions(
            math,
            MathDisplaySize::Markdown,
            cx,
        );
        let id = SharedString::from(format!("table-lightbox-md-{}", cx.entity_id().as_u64()));

        Self {
            id,
            markdown: normalized.into(),
            settings,
            extensions: markdown_editor::preserve_source_extensions(extensions),
            scroll_handle: ScrollHandle::new(),
            focus_handle,
            previous_focus,
        }
    }

    pub(crate) fn release(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(focus) = self
            .previous_focus
            .as_ref()
            .and_then(WeakFocusHandle::upgrade)
        {
            focus.focus(window, cx);
        }
    }

    fn text_view_style(&self, body_size: Pixels, cx: &App) -> TextViewStyle {
        let palette = crate::theme::palette();
        let base = TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx));
        let base = markdown_editor::markdown_table_style(base);
        let selection = Hsla::from(gpui_kit::rgb(palette.accent)).alpha(if palette.is_dark() {
            0.28
        } else {
            0.16
        });
        crate::ui::apply_inline_code_style(
            base.with_paragraph_gap(rems(0.75))
                .with_heading(move |level| {
                    let size =
                        px(f32::from(body_size) * crate::ui::markdown_heading_scale(level));
                    StyleRefinement::default()
                        .text_size(size)
                        .font_weight(FontWeight::SEMIBOLD)
                }),
            crate::ui::inline_code_style(&self.settings, body_size),
        )
        .with_code_block(crate::ui::block_code_style(&self.settings, body_size))
        .with_selection(selection)
    }
}

impl Render for TableLightbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = crate::theme::palette();
        let backdrop = if palette.is_dark() {
            rgba(0x09090bcc)
        } else {
            rgba(0x18181bb3)
        };
        let viewport = window.viewport_size();
        let max_card_w = (f32::from(viewport.width) - 128.0).clamp(480.0, 1280.0);
        let max_card_h = (f32::from(viewport.height) - 96.0).max(240.0);

        let body_size = px(self.settings.markdown_font_size as f32);
        let font_family = crate::ui::sans_font(&self.settings.markdown_font);
        let md_style = self.text_view_style(body_size, cx);

        let table_view = TextView::markdown(self.id.clone(), self.markdown.clone())
            .selectable(true)
            .markdown_extensions(self.extensions.clone())
            .style(md_style)
            .font_family(font_family)
            .text_embolden(crate::model::stroke_strength(self.settings.markdown_font_weight))
            .text_size(body_size);

        let card = div()
            .id("table-lightbox-card")
            .w(px(max_card_w))
            .max_w_full()
            .overflow_hidden()
            .rounded(RADIUS.card)
            .bg(crate::theme::color(palette.surface))
            .border_1()
            .border_color(crate::theme::color(palette.border))
            .shadow(palette.modal_shadow())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(
                        div()
                            .id("table-lightbox-scroll")
                            .w_full()
                            .max_h(px(max_card_h))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .px(SPACING.section)
                            .py(SPACING.group)
                            .child(table_view),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(crate::ui::scrollbar_vertical(&self.scroll_handle)),
                    ),
            );

        let close_button = div()
            .id("table-lightbox-close-wrap")
            .absolute()
            .top(SPACING.inset_surface)
            .right(SPACING.inset_surface)
            .rounded_full()
            .bg(crate::theme::color(palette.surface))
            .border_1()
            .border_color(crate::theme::color(palette.border))
            .shadow_md()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                crate::ui::with_folio_tooltip(
                    "table-lightbox-close-tip",
                    "table-lightbox",
                    crate::i18n::media::LIGHTBOX_CLOSE.get(),
                    Button::new("table-lightbox-close")
                        .ghost()
                        .compact()
                        .with_size(px(14.))
                        .h(px(32.))
                        .w(px(32.))
                        .rounded_full()
                        .icon(crate::ui::icon(IconName::Close))
                        .accessibility_label(crate::i18n::media::LIGHTBOX_CLOSE.get())
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(TableLightboxClose);
                        })),
                ),
            );

        div()
            .id("table-lightbox-stage")
            .occlude()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .bg(backdrop)
            .key_context("FolioTableLightbox")
            .track_focus(&self.focus_handle)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    cx.emit(TableLightboxClose);
                }),
            )
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(TableLightboxClose);
                }
            }))
            .child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(SPACING.canvas)
                    .py(SPACING.page)
                    .child(card),
            )
            .child(close_button)
    }
}
