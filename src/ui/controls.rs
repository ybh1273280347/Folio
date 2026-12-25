//! Shared Folio UI controls: buttons, icon controls, copy button, zoom HUD,
//! typography styles, character count badge, and tag color palette.

use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{
        Icon, Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
    },
    prelude::FluentBuilder,
    *,
};

use super::{RADIUS, SPACING};

/// Read the current draft only when clicked; feedback belongs to this document's button.
pub fn copy_document_button(
    id: impl Into<ElementId>,
    read_text: impl Fn(&App) -> String + 'static,
) -> impl IntoElement {
    CopyDocumentButton { id: id.into(), read_text: Box::new(read_text) }
}

#[derive(IntoElement)]
struct CopyDocumentButton {
    id: ElementId,
    read_text: Box<dyn Fn(&App) -> String>,
}

struct CopyFeedback {
    copied: bool,
    reset: Task<()>,
}

impl RenderOnce for CopyDocumentButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let feedback = window.use_keyed_state(self.id.clone(), cx, |_, _| CopyFeedback {
            copied: false, reset: Task::ready(()),
        });
        let copied = feedback.read(cx).copied;
        let tip = if copied {
            crate::i18n::common::COPIED_FULL_TEXT.get()
        } else {
            crate::i18n::common::COPY_FULL_TEXT.get()
        };
        let tip_id = SharedString::from(format!("copy-doc-tip-{}", self.id));
        super::with_folio_tooltip(
            tip_id,
            "tab-bar",
            tip,
            Button::new(self.id)
                .ghost()
                .compact()
                .w(px(26.))
                .h(px(26.))
                .rounded(RADIUS.chip)
                .icon(icon(if copied { IconName::Check } else { IconName::Copy }).size(px(15.)))
                .accessibility_label(tip)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string((self.read_text)(cx)));
                    feedback.update(cx, |feedback, cx| {
                        feedback.copied = true;
                        cx.notify();
                        // Repeated clicks replace the pending reset instead of starting a polling loop.
                        feedback.reset = cx.spawn(async move |this, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(1500))
                                .await;
                            let _ = this.update(cx, |feedback, cx| {
                                feedback.copied = false;
                                cx.notify();
                            });
                        });
                    });
                }),
        )
    }
}

pub fn inline_code_style(settings: &crate::model::AppSettings, body_size: Pixels) -> StyleRefinement {
    let mut style = StyleRefinement::default()
        .text_size(body_size * settings.inline_code_scale)
        .bg(gpui_kit::rgb(settings.theme.palette.code_background));
    if !settings.inline_code_font.is_empty() {
        style = style.font_family(settings.inline_code_font.clone());
    }
    style
}

/// Apply inline-code styling to a `TextViewStyle`, promoting any solid fill into
/// `code_background`/`inline_code` so `<mark>` highlights can override the pill fill.
pub fn apply_inline_code_style(
    mut base: gpui_kit::base::text::TextViewStyle,
    mut inline_style: StyleRefinement,
) -> gpui_kit::base::text::TextViewStyle {
    if let Some(bg) = inline_style
        .background
        .as_ref()
        .and_then(|fill| fill.color())
        .and_then(|bg| bg.as_solid())
    {
        inline_style.background = None;
        let mut inline_code = base.inline_code();
        inline_code.background_color = Some(bg);
        base = base.with_code_background(bg).with_inline_code(inline_code);
    }
    base.with_inline_code_style(inline_style)
}

/// Shared corner radius for Markdown code blocks,
/// aligned with the WYSIWYG Markdown editor (`gpui-kit-markdown-editor`).
pub const MD_BLOCK_RADIUS: Pixels = RADIUS.control;

pub fn block_code_style(settings: &crate::model::AppSettings, body_size: Pixels) -> StyleRefinement {
    let mut style = StyleRefinement::default()
        .text_size(body_size * settings.block_code_scale)
        .rounded(MD_BLOCK_RADIUS)
        .bg(gpui_kit::rgb(settings.theme.palette.code_background));
    if !settings.block_code_font.is_empty() {
        style = style.font_family(settings.block_code_font.clone());
    }
    style
}

pub const MD_LINE_HEIGHT_RATIO: f32 = 1.82;
pub const MD_PARAGRAPH_GAP_EM: f32 = 0.92;
/// Body size of the Markdown link hover preview, relative to the document body.
pub(crate) const MARKDOWN_PREVIEW_BODY_SCALE: f32 = 0.95;

pub fn markdown_paragraph_gap(body_size: Pixels, rem_size: Pixels) -> Rems {
    let rem_px = f32::from(rem_size).max(1.0);
    rems(MD_PARAGRAPH_GAP_EM * f32::from(body_size) / rem_px)
}

/// Relative size of a heading level against the body text it sits in.
///
/// Every Markdown surface scales headings through this one table, so no renderer
/// pins heading pixels independently of the reader's body font size. Levels 1-4
/// follow 1.8 / 1.5 / 1.25 / 1.1; deeper levels stay at the body size.
pub fn markdown_heading_scale(level: u8) -> f32 {
    match level {
        1 => 1.8,
        2 => 1.5,
        3 => 1.25,
        4 => 1.1,
        _ => 1.0,
    }
}

pub fn markdown_heading_style(body_size: Pixels, level: u8) -> StyleRefinement {
    let heading_size = body_size * markdown_heading_scale(level);
    StyleRefinement::default()
        .text_size(heading_size)
        .font_weight(FontWeight::NORMAL)
        .pb(heading_size * 0.6)
}

/// Insert before scrollable children so Ctrl+wheel is consumed in capture,
/// before their native bubble-phase scrolling can change the offset.
pub fn ctrl_scroll_capture(
    listener: impl Fn(&ScrollEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && event.modifiers.control
                    && hitbox.should_handle_scroll(window)
                {
                    // Consume even at the zoom limits. Overlays occlude this
                    // hitbox, so their scrolling and inputs remain local.
                    cx.stop_propagation();
                    if event.delta.pixel_delta(px(20.)).y != px(0.) {
                        listener(event, window, cx);
                    }
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// Transient bottom-right pill badge showing the current font size on Ctrl+wheel zoom.
pub struct ZoomHud {
    font_size: u8,
    visible: bool,
    fading: bool,
    generation: u64,
    fade_generation: u64,
    timer: Task<()>,
}

impl Default for ZoomHud {
    fn default() -> Self {
        Self {
            font_size: 14,
            visible: false,
            fading: false,
            generation: 0,
            fade_generation: 0,
            timer: Task::ready(()),
        }
    }
}

impl ZoomHud {
    pub fn show<T: 'static>(
        &mut self,
        font_size: u8,
        cx: &mut Context<T>,
        access: fn(&mut T) -> &mut Self,
    ) {
        if !self.visible {
            self.generation = self.generation.wrapping_add(1);
        }
        self.font_size = font_size;
        self.visible = true;
        self.fading = false;
        self.timer = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(950))
                .await;
            let keep_going = this
                .update(cx, |owner, cx| {
                    let hud = access(owner);
                    if !hud.visible {
                        return false;
                    }
                    hud.fading = true;
                    hud.fade_generation = hud.fade_generation.wrapping_add(1);
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !keep_going {
                return;
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(250))
                .await;
            let _ = this.update(cx, |owner, cx| {
                let hud = access(owner);
                hud.visible = false;
                hud.fading = false;
                cx.notify();
            });
        });
    }

    pub fn render(&self, id: &'static str) -> Option<AnyElement> {
        if !self.visible {
            return None;
        }
        let palette = crate::theme::palette();
        let mut bg = palette.elevated_surface();
        bg.a = 0.92;
        let mut border = palette.card_border();
        border.a = 0.90;

        let pill = div()
            .px(SPACING.inset)
            .py(SPACING.inline_tight)
            .rounded_full()
            .bg(bg)
            .border_1()
            .border_color(border)
            .shadow(vec![
                BoxShadow::new(px(0.), px(2.), hsla(0., 0., 0., if palette.is_dark() { 0.24 } else { 0.06 }))
                    .blur_radius(px(8.)),
            ])
            .text_xs()
            .font_medium()
            .text_color(gpui_kit::rgb(palette.text))
            .child(format!("{}px", self.font_size));

        let animated = if self.fading {
            pill.with_animation(
                (id, self.fade_generation.wrapping_mul(2).wrapping_add(1)),
                Animation::new(std::time::Duration::from_millis(250))
                    .with_easing(ease_out_quint()),
                |el, t| el.opacity(1. - t),
            )
            .into_any_element()
        } else {
            pill.with_animation(
                (id, self.generation.wrapping_mul(2)),
                Animation::new(std::time::Duration::from_millis(120))
                    .with_easing(ease_out_quint()),
                |el, t| el.opacity(t),
            )
            .into_any_element()
        };

        Some(
            div()
                .absolute()
                .bottom_3()
                .right_3()
                .child(animated)
                .into_any_element(),
        )
    }
}

/// Whitespace-free character count, pinned to the editor's bottom-right corner.
///
/// The pill is display-only: without a mouse handler it never takes clicks or
/// scroll gestures away from the document behind it.
pub fn char_count_badge(count: usize, prefix: Option<AnyElement>) -> impl IntoElement {
    let palette = crate::theme::palette();
    let mut bg = gpui_kit::rgb(palette.background);
    bg.a = 0.88;
    let mut border = gpui_kit::rgb(palette.border);
    border.a = 0.88;

    div()
        .absolute()
        .bottom_2()
        .right_4()
        .flex()
        .items_center()
        .px(SPACING.inline)
        .py(SPACING.inline_tight)
        .rounded_full()
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(px(11.))
        .text_color(gpui_kit::rgb(palette.muted))
        .children(prefix)
        .child(format!(
            "{} {}",
            group_digits(count),
            crate::i18n::common::CHAR_COUNT_UNIT.get()
        ))
}

fn group_digits(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

pub fn icon(name: IconName) -> Icon {
    Icon::new(name).w(px(14.)).h(px(14.))
}

pub(crate) fn panel_toolbar_button(
    id: impl Into<ElementId>,
    palette: crate::theme::Palette,
    cx: &App,
) -> Button {
    let foreground: Hsla = gpui_kit::rgb(palette.text).into();
    // Tint the local surface so feedback stays visible even when the toolbar itself uses palette.hover.
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(foreground)
                .hover(Hsla { a: 0.08, ..foreground })
                .active(Hsla { a: 0.14, ..foreground }),
        )
        .compact()
        .with_size(px(16.))
        .w(px(26.))
        .h(px(26.))
        .rounded(RADIUS.chip)
}

// ---------------------------------------------------------------------------
// Interaction feel
//
// Every clickable surface has three distinct states: rest, hover and pressed.
// The pressed state is what makes a click feel "solid": the surface darkens a
// step further, any outer lift shadow collapses and a faint inset shadow makes
// it read as pushed in. Keep new controls on these helpers instead of writing
// ad-hoc `.hover()` colours, otherwise the pressed feedback gets lost.
// ---------------------------------------------------------------------------

/// Neutral pressed tint shared by legacy inline hover/press rules.
pub const PRESSED_BG: u32 = 0xe4e3df;

pub(super) fn inset_press(alpha: f32) -> Vec<BoxShadow> {
    vec![BoxShadow::new(px(0.), px(1.), hsla(0., 0., 0., alpha)).blur_radius(px(2.)).inset()]
}

/// Raised look for bordered/filled buttons: a short drop shadow plus a hairline
/// top highlight so the surface reads as slightly convex.
pub(super) fn raised(alpha: f32, highlight: f32) -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(1.), hsla(0., 0., 0., alpha)).blur_radius(px(2.)),
        BoxShadow::new(px(0.), px(1.), hsla(0., 0., 1., highlight)).inset(),
    ]
}

pub fn control(id: impl Into<ElementId>, name: IconName) -> Stateful<Div> {
    control_sized(id, name, 27., 14.)
}

pub(crate) fn control_sized(
    id: impl Into<ElementId>,
    name: IconName,
    box_size: f32,
    icon_size: f32,
) -> Stateful<Div> {
    let palette = crate::theme::palette();
    control_sized_with_hover(id, name, box_size, icon_size, move |s| {
        s.bg(gpui_kit::rgb(palette.hover))
            .text_color(gpui_kit::rgb(palette.text))
    })
}

pub(crate) fn control_sized_with_hover(
    id: impl Into<ElementId>,
    name: IconName,
    box_size: f32,
    icon_size: f32,
    hover: impl FnOnce(StyleRefinement) -> StyleRefinement,
) -> Stateful<Div> {
    let palette = crate::theme::palette();
    control_sized_base(id, name, box_size, icon_size)
        .hover(hover)
        .active(move |s| {
            s.bg(gpui_kit::rgb(palette.pressed))
                .text_color(gpui_kit::rgb(palette.text))
                .shadow(inset_press(0.10))
        })
}

pub(crate) fn control_sized_base(
    id: impl Into<ElementId>,
    name: IconName,
    box_size: f32,
    icon_size: f32,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(box_size))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(RADIUS.chip)
        .cursor_pointer()
        .text_color(gpui_kit::rgb(crate::theme::palette().muted))
        .child(icon(name).size(px(icon_size)))
}


pub(super) fn button_base(id: impl Into<ElementId>, text: SharedString) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .min_h(px(27.))
        .px(SPACING.inset_compact)
        .py(SPACING.inline_tight)
        .rounded(RADIUS.control)
        .cursor_pointer()
        // Pass "" to build a custom body (icon + text) with `.child(...)`.
        .when(!text.is_empty(), |el| el.child(label(text)))
}

/// Ghost button: transparent at rest, tinted on hover, pushed-in on press.
pub fn button(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let palette = crate::theme::palette();
    button_base(id, text.into())
        .text_color(gpui_kit::rgb(palette.text))
        .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
        .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)).shadow(inset_press(0.08)))
}

/// Bordered neutral button with a slight lift (e.g. "编译", "取消").
pub fn button_secondary(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let palette = crate::theme::palette();
    let card_border = palette.card_border();
    button_base(id, text.into())
        .text_color(gpui_kit::rgb(palette.text))
        .bg(palette.elevated_surface())
        .border_1()
        .border_color(card_border)
        .shadow(raised(if palette.is_dark() { 0.16 } else { 0.04 }, 0.0))
        .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)).border_color(card_border))
        .active(move |s| {
            s.bg(gpui_kit::rgb(palette.pressed))
                .border_color(card_border)
                .shadow(inset_press(0.10))
        })
}

/// Filled brand button for the main affirmative action.
pub fn button_primary(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let palette = crate::theme::palette();
    let hover = palette.accent_hover();
    let active = palette.accent_active();
    button_base(id, text.into())
        .px(SPACING.inset)
        .font_medium()
        .text_color(gpui_kit::rgb(palette.on_accent))
        .bg(gpui_kit::rgb(palette.accent))
        .border_1()
        .border_color(hover)
        .shadow(raised(0.12, 0.12))
        .hover(move |s| s.bg(hover).border_color(active))
        .active(move |s| s.bg(active).border_color(active).shadow(inset_press(0.20)))
}

/// Filled red button for destructive confirmations ("删除", "移除项目"...).
pub fn button_danger(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let palette = crate::theme::palette();
    let hover = palette.danger_hover();
    let active = palette.danger_active();
    button_base(id, text.into())
        .px(SPACING.inset)
        .font_medium()
        .text_color(gpui_kit::rgb(palette.on_accent))
        .bg(gpui_kit::rgb(palette.danger))
        .border_1()
        .border_color(hover)
        .shadow(raised(0.12, 0.12))
        .hover(move |s| s.bg(hover).border_color(active))
        .active(move |s| s.bg(active).border_color(active).shadow(inset_press(0.22)))
}

pub const MAIN_TEX_COLOR: u32 = 0x5c7f9f;

/// Tag surfaces and their matching text colors in picker order.
pub const TAG_COLORS: [(crate::i18n::BiText, u32, u32); 6] = [
    (crate::i18n::tags::TAG_COLOR_GRAY, 0xe2e8f0, 0x334155),
    (crate::i18n::tags::TAG_COLOR_BLUE, 0xbae6fd, 0x075985),
    (crate::i18n::tags::TAG_COLOR_GREEN, 0xbbf7d0, 0x166534),
    (crate::i18n::tags::TAG_COLOR_ORANGE, 0xfed7aa, 0x9a3412),
    (crate::i18n::tags::TAG_COLOR_RED, 0xfecdd3, 0x9f1239),
    (crate::i18n::tags::TAG_COLOR_PURPLE, 0xe9d5ff, 0x6b21a8),
];


pub fn label(text: SharedString) -> AnyElement {
    let (icon, caption) = match text.as_ref() {
        "×" => (IconName::Close, ""),
        "+" => (IconName::Plus, ""),
        "−" => (IconName::Minus, ""),
        "□" => (IconName::Maximize2, ""),
        "☰" => (IconName::PanelLeftClose, ""),
        "⌕" => (IconName::Search, ""),
        "▱" => (IconName::FolderOpen, ""),
        "◫" => (IconName::PanelRightOpen, ""),
        "☷" => (IconName::ListTree, ""),
        "▦" => (IconName::Table2, ""),
        "▧" => (IconName::Images, ""),
        "⌄" => (IconName::ChevronDown, ""),
        "源码" | "所见即所得" | "Source" | "WYSIWYG" => (IconName::CodeXml, ""),
        "B" => (IconName::Bold, ""),
        "I" => (IconName::Italic, ""),
        "H" => (IconName::Heading2, ""),
        "•" => (IconName::List, ""),
        "☑" => (IconName::ListTodo, ""),
        "∑" => (IconName::Sigma, ""),
        "+  添加本地项目" | "+  Add Local Project" => (IconName::Plus, crate::i18n::workspace::ADD_LOCAL_PROJECT.get()),
        "‹" => (IconName::ChevronLeft, ""),
        "›" => (IconName::ChevronRight, ""),
        "↓" => (IconName::ArrowDown, ""),
        "✓" => (IconName::Check, ""),
        "📁+" => (IconName::FolderPlus, ""),
        "导出" | "Export" => (IconName::Download, ""),
        "⚙  设置" | "⚙  Settings" => (IconName::Settings, crate::i18n::workspace::SETTINGS_LABEL.get()),
        "终端" | "Terminal" => (IconName::SquareTerminal, ""),
        "▶  编译" | "▶  Compile" => (IconName::Play, ""),
        "■  停止" | "■  Stop" => (IconName::Square, ""),
        _ => return div().child(text).into_any_element(),
    };
    div()
        .flex()
        .items_center()
        .gap(SPACING.inline_tight)
        .flex_shrink_0()
        .child(self::icon(icon))
        .children((!caption.is_empty()).then_some(caption))
        .into_any_element()
}

#[cfg(test)]
mod inline_code_style_tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn apply_inline_code_style_promotes_bg_so_mark_highlights_win() {
        let code_bg: gpui_kit::Hsla = gpui_kit::rgb(0x123456).into();
        let style = apply_inline_code_style(
            gpui_kit::base::text::TextViewStyle::default(),
            StyleRefinement::default().text_size(px(13.)).bg(code_bg),
        );
        assert!(style.inline_code_style().background.is_none());
        assert_eq!(style.code_background(), code_bg);
        assert_eq!(style.inline_code().background_color, Some(code_bg));
    }
}