//! Process activity rows, diff patch views, model brand icons, and copy button components.

use super::*;

pub(super) fn subtle_border(_border: u32) -> Rgba {
    active_palette().subtle_border()
}

pub(super) fn fg_alpha(hex: u32, alpha: f32) -> Rgba {
    let mut c = gpui_kit::rgb(hex);
    c.a = alpha;
    c
}

#[derive(Clone, Copy)]
pub(super) struct ProcessStyle {
    pub(super) fg_secondary: Rgba,
    pub(super) fg_tertiary: Rgba,
    pub(super) hover_bg: Rgba,
    pub(super) guide_line: Rgba,
    pub(super) diff_add: Rgba,
    pub(super) diff_del: Rgba,
    pub(super) error_fg: Rgba,
    pub(super) unviewed_dot: Rgba,
    pub(super) header_size: Pixels,
    pub(super) detail_size: Pixels,
    pub(super) meta_size: Pixels,
    pub(super) icon_size: Pixels,
    pub(super) row_gap: Pixels,
    pub(super) section_gap: Pixels,
}

impl ProcessStyle {
    pub(super) fn from_theme(palette: Palette, typo: AiTypography) -> Self {
        let dark = palette.is_dark();
        Self {
            fg_secondary: fg_alpha(palette.text, 0.60),
            fg_tertiary: fg_alpha(palette.text, 0.42),
            hover_bg: fg_alpha(palette.text, 0.06),
            guide_line: fg_alpha(palette.divider, 0.10),
            diff_add: mix_color(palette.muted, 0x16a34a, if dark { 0.50 } else { 0.58 }),
            diff_del: mix_color(palette.muted, palette.danger, if dark { 0.50 } else { 0.58 }),
            error_fg: mix_color(palette.text, palette.danger, 0.80),
            unviewed_dot: gpui_kit::rgb(palette.accent),
            header_size: px(f32::from(typo.sm).clamp(12.5, 14.0)),
            detail_size: typo.sm,
            meta_size: typo.xs,
            icon_size: px(13.),
            row_gap: SPACING.inline_tight,
            section_gap: SPACING.group_tight,
        }
    }
}

pub(super) enum ProcessStep<'a> {
    Thinking {
        msg_idx: usize,
        part_idx: usize,
        text: &'a str,
        duration_ms: Option<u64>,
        streaming: bool,
    },
    Tool {
        msg_idx: usize,
        part_idx: usize,
        block: &'a ToolBlock,
    },
}

impl ProcessStep<'_> {
    pub(super) fn ids(&self) -> (usize, usize) {
        match self {
            ProcessStep::Thinking {
                msg_idx, part_idx, ..
            }
            | ProcessStep::Tool {
                msg_idx, part_idx, ..
            } => (*msg_idx, *part_idx),
        }
    }
}

pub(super) fn format_duration_compact(ms: u64) -> String {
    if ms < 1000 {
        return format!("{ms}ms");
    }
    let total_secs = (ms / 1000).max(1);
    if total_secs < 60 {
        format!("{total_secs}s")
    } else {
        format!("{}m {}s", total_secs / 60, total_secs % 60)
    }
}

pub(super) fn format_thinking_duration(ms: u64) -> String {
    crate::i18n::ai::format_duration_zh_en((ms / 1000).max(1))
}

pub(super) fn process_group_title(steps: &[ProcessStep<'_>], is_running: bool) -> String {
    let mut has_edit = false;
    let mut has_cmd = false;
    let mut has_read = false;
    let mut has_other = false;
    let mut has_thinking = false;

    for step in steps {
        match step {
            ProcessStep::Thinking { .. } => has_thinking = true,
            ProcessStep::Tool { block, .. } => match block.name.as_str() {
                "edit" | "write" | "apply_edits" => has_edit = true,
                "bash" | "powershell" | "run_python" => has_cmd = true,
                "read" | "grep" | "find" | "ls" | "batch_search" | "quick_outline" | "read_slices" => has_read = true,
                _ => has_other = true,
            },
        }
    }

    let mut verbs: Vec<&'static str> = Vec::new();
    if is_running {
        if has_edit {
            verbs.push(crate::i18n::ai::VERB_EDITING_FILE.get());
        }
        if has_cmd {
            verbs.push(crate::i18n::ai::VERB_RUNNING_CMD.get());
        }
        if has_read && verbs.is_empty() {
            verbs.push(crate::i18n::ai::VERB_READING_FILE.get());
        }
        if has_other && verbs.is_empty() {
            verbs.push(crate::i18n::ai::VERB_CALLING_TOOL.get());
        }
        if verbs.is_empty() && has_thinking {
            return crate::i18n::ai::STILL_THINKING.get().to_owned();
        }
        return format!("{}…", verbs.join(" · "));
    }

    if has_edit {
        verbs.push(crate::i18n::ai::VERB_EDITED_FILE.get());
    }
    if has_cmd {
        verbs.push(crate::i18n::ai::VERB_RAN_CMD.get());
    }
    if has_read && !has_edit && !has_cmd {
        verbs.push(crate::i18n::ai::VERB_READ_FILE.get());
    } else if has_read && verbs.len() < 2 {
        verbs.push(crate::i18n::ai::VERB_READ_FILE.get());
    }
    if has_other {
        verbs.push(crate::i18n::ai::VERB_CALLED_TOOL.get());
    }
    if verbs.is_empty() && has_thinking {
        return crate::i18n::ai::THINKING_PROCESS.get().to_owned();
    }
    verbs.join(" · ")
}

pub(super) fn process_group_icon(steps: &[ProcessStep<'_>]) -> IconName {
    let has_edit = steps
        .iter()
        .any(|s| matches!(s, ProcessStep::Tool { block, .. } if matches!(block.name.as_str(), "edit" | "write" | "apply_edits")));
    let has_cmd = steps
        .iter()
        .any(|s| matches!(s, ProcessStep::Tool { block, .. } if matches!(block.name.as_str(), "bash" | "powershell" | "run_python")));
    let has_read = steps
        .iter()
        .any(|s| matches!(s, ProcessStep::Tool { block, .. } if matches!(block.name.as_str(), "read" | "grep" | "find" | "ls" | "batch_search" | "quick_outline" | "read_slices")));
    let has_tool = steps
        .iter()
        .any(|s| matches!(s, ProcessStep::Tool { .. }));
    if has_edit {
        IconName::PencilLine
    } else if has_cmd {
        IconName::Terminal
    } else if has_read {
        IconName::FileText
    } else if has_tool {
        IconName::Wrench
    } else {
        IconName::Brain
    }
}

pub(super) fn render_process_header(
    id: SharedString,
    icon: Option<IconName>,
    label: String,
    is_running: bool,
    is_error: bool,
    expanded: bool,
    rose_elapsed: Option<f32>,
    ps: ProcessStyle,
) -> Stateful<Div> {
    let fg = if is_error { ps.error_fg } else { ps.fg_secondary };
    let chevron = div()
        .opacity(0.38)
        .group_hover(id.clone(), |s| s.opacity(0.85))
        .child(
            crate::ui::icon(IconName::ChevronRight)
                .w(px(12.))
                .h(px(12.))
                .text_color(fg)
                .with_animation(
                    (id.clone(), expanded as usize),
                    Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                    move |ic, t| {
                        let angle = if expanded {
                            t * std::f32::consts::FRAC_PI_2
                        } else {
                            (1.0 - t) * std::f32::consts::FRAC_PI_2
                        };
                        ic.rotate(gpui::radians(angle))
                    },
                ),
        );

    let title_el = if is_running {
        div()
            .text_size(ps.header_size)
            .text_color(fg)
            .with_animation(
                (id.clone(), 91usize),
                crate::ui::loading::pulse(),
                |el, t| {
                    let a = 0.55 + 0.45 * (0.5 - 0.5 * (t * std::f32::consts::TAU).cos());
                    el.opacity(a)
                },
            )
            .child(label)
            .into_any_element()
    } else {
        div()
            .text_size(ps.header_size)
            .text_color(fg)
            .child(label)
            .into_any_element()
    };

    div()
        .id(id.clone())
        .group(id.clone())
        .px(SPACING.inset_compact)
        .py(SPACING.inline_tight)
        .min_h(px(24.))
        .rounded(RADIUS.chip)
        .flex()
        .items_center()
        .gap(SPACING.inline)
        .cursor_pointer()
        .hover(move |s| s.bg(ps.hover_bg))
        .when_some(icon, |row, ic| {
            let icon_el = if is_running {
                waiting::render_rose_canvas(
                    px(f32::from(ps.header_size) * 1.5),
                    1.0,
                    1.0,
                    rose_elapsed.unwrap_or(0.0),
                    fg,
                    rose_elapsed.is_none(),
                )
            } else {
                crate::ui::icon(if is_error { IconName::ShieldAlert } else { ic })
                    .w(ps.icon_size)
                    .h(ps.icon_size)
                    .flex_shrink_0()
                    .text_color(fg)
                    .into_any_element()
            };
            row.child(icon_el)
        })
        .child(title_el)
        .child(chevron)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_command_detail_row(
    id: SharedString,
    icon: IconName,
    text: String,
    done: bool,
    is_error: bool,
    duration_ms: Option<u64>,
    text_font: &SharedString,
    meta_font: &SharedString,
    ps: ProcessStyle,
) -> Stateful<Div> {
    let fg = if is_error {
        ps.error_fg
    } else {
        ps.fg_tertiary
    };
    let icon_el = if !done {
        crate::ui::icon(IconName::RefreshCw)
            .w(ps.icon_size)
            .h(ps.icon_size)
            .flex_shrink_0()
            .text_color(fg)
            .with_timed_transformation(crate::ui::loading::spinner(900))
            .into_any_element()
    } else {
        crate::ui::icon(if is_error { IconName::ShieldAlert } else { icon })
            .w(ps.icon_size)
            .h(ps.icon_size)
            .flex_shrink_0()
            .text_color(fg)
            .into_any_element()
    };

    div()
        .id(id.clone())
        .relative()
        .px(SPACING.inset_compact)
        .py(SPACING.inline_tight)
        .min_h(px(24.))
        .rounded(RADIUS.chip)
        .flex()
        .items_center()
        .justify_between()
        .gap(SPACING.inline)
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .flex_1()
                .min_w_0()
                .child(icon_el)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(text_font.clone())
                        .text_size(ps.detail_size)
                        .text_color(fg)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(text),
                ),
        )
        .when_some(duration_ms, |r, ms| {
            r.child(
                div()
                    .flex_shrink_0()
                    .font_family(meta_font.clone())
                    .text_size(ps.meta_size)
                    .text_color(ps.fg_tertiary)
                    .child(format_duration_compact(ms)),
            )
        })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_file_edit_row(
    id: SharedString,
    diff: &FileDiff,
    is_created: bool,
    is_error: bool,
    unviewed: bool,
    code_font: &SharedString,
    palette: Palette,
    ps: ProcessStyle,
    on_open_file: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_toggle_diff: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let fg = if is_error {
        ps.error_fg
    } else {
        ps.fg_tertiary
    };
    let name_fg = if is_error {
        ps.error_fg
    } else {
        ps.fg_secondary
    };
    let file_name = Path::new(&diff.path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| diff.path.clone());
    let verb = if is_created {
        crate::i18n::ai::VERB_CREATED.get()
    } else {
        crate::i18n::ai::VERB_EDITED.get()
    };
    let file_path: SharedString = diff.path.clone().into();

    div()
        .id(id.clone())
        .relative()
        .px(SPACING.inset_compact)
        .py(SPACING.inline_tight)
        .min_h(px(24.))
        .rounded(RADIUS.chip)
        .flex()
        .items_center()
        .justify_between()
        .gap(SPACING.inline)
        .cursor_pointer()
        .hover(move |s| s.bg(ps.hover_bg))
        .on_click(on_toggle_diff)
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .flex_1()
                .min_w_0()
                .child(
                    crate::ui::icon(IconName::PencilLine)
                        .w(ps.icon_size)
                        .h(ps.icon_size)
                        .flex_shrink_0()
                        .text_color(fg),
                )
                .child(
                    div()
                        .text_size(ps.detail_size)
                        .text_color(fg)
                        .flex_shrink_0()
                        .child(verb),
                )
                .child(
                    div()
                        .id((id.clone(), 9usize))
                        .min_w_0()
                        .cursor_pointer()
                        .border_b_1()
                        .border_dashed()
                        .border_color(fg_alpha(palette.text, 0.10))
                        .text_size(ps.detail_size)
                        .text_color(name_fg)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .folio_tooltip("ai-process", file_path.clone())
                        .hover(move |s| s.underline().border_color(ps.fg_secondary))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(on_open_file)
                        .child(file_name),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .flex_shrink_0()
                        .font_family(code_font.clone())
                        .text_size(ps.meta_size)
                        .child(
                            div()
                                .text_color(ps.diff_add)
                                .child(format!("+{}", diff.added)),
                        )
                        .child(
                            div()
                                .text_color(ps.diff_del)
                                .child(format!("-{}", diff.removed)),
                        ),
                ),
        )
        .when(unviewed, |row| {
            row.child(
                div()
                    .size(px(5.))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(ps.unviewed_dot),
            )
        })
        .with_animation(
            (id, 3usize),
            Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
            |el, t| el.opacity(t).top(px(4.0 * (1.0 - t))),
        )
        .into_any_element()
}

#[derive(IntoElement)]
pub(super) struct DiffPatchView {
    pub(super) id: SharedString,
    pub(super) patch: EditPatch,
}

impl RenderOnce for DiffPatchView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = gpui_kit::component::theme::Theme::global(cx);
        let rem = window.rem_size();
        // Match the native diff's row metrics so short edits hug their content.
        let font_size = rem * (f32::from(theme.mono_font_size) / 16.);
        let line_height = font_size * 1.6;
        let height = line_height * self.patch.line_numbers.len() + rem * 0.25 * self.patch.hunk_count;
        // The native marker lane is one row wide. Include the row's left
        // padding so multi-digit numbers stay inside the scroll viewport.
        let left_inset = rem * 0.5;
        let number_size = font_size.min(
            (line_height + left_inset - px(2.)) / (self.patch.line_number_digits as f32 * 0.65),
        );
        let number_color = theme.muted_foreground;
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| {
            DiffState::new([self.patch.file], cx).with_context_lines(None)
        });
        div()
            .id(self.id)
            .min_w_0()
            .rounded(RADIUS.control)
            .overflow_hidden()
            .when(height > px(280.), |el| el.on_scroll(|_, _, cx| cx.stop_propagation()))
            .child(
                Diff::new(&state)
                    .header_visible(false)
                    .line_number(false)
                    .gutter_markers(self.patch.line_numbers.iter().cloned())
                    .render_gutter_marker(move |marker, _, _| {
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(-left_inset)
                            .right_0()
                            .pr(px(2.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .text_size(number_size)
                            .text_color(number_color)
                            .child(marker.position().line().to_string())
                    })
                    .hunk_separator(DiffHunkSeparator::Simple)
                    .change_indicator(DiffChangeIndicator::Bars)
                    .h((height + px(2.)).min(px(280.))),
            )
    }
}

pub(super) fn card_shadow(_dark: bool) -> Vec<BoxShadow> {
    active_palette().card_shadow()
}

pub(super) fn popover_shadow(_dark: bool) -> Vec<BoxShadow> {
    active_palette().popover_shadow()
}

pub(super) fn mix_color(base: u32, tint: u32, amount: f32) -> Rgba {
    let base = gpui_kit::rgb(base);
    let tint = gpui_kit::rgb(tint);
    Rgba {
        r: base.r * (1. - amount) + tint.r * amount,
        g: base.g * (1. - amount) + tint.g * amount,
        b: base.b * (1. - amount) + tint.b * amount,
        a: 1.,
    }
}

pub(super) fn short_model_name(name: &str) -> String {
    let first = name.split('·').next().unwrap_or(name).trim();
    first.chars().take(20).collect()
}

pub(super) fn thinking_short_label(level: &str) -> String {
    match level {
        "off" => "Off".into(),
        "minimal" => "Minimal".into(),
        "low" => "Low".into(),
        "medium" => "Medium".into(),
        "high" => "High".into(),
        "xhigh" => "XHigh".into(),
        "max" => "Max".into(),
        other => other.to_owned(),
    }
}

pub(super) fn model_brand_icon_path(model: &ModelInfo) -> Option<&'static str> {
    let provider = model.provider.to_ascii_lowercase();
    let id = model.id.to_ascii_lowercase();
    let name = model.name.to_ascii_lowercase();
    for s in [&id, &name, &provider] {
        if s.contains("claude") || s.contains("anthropic") {
            return Some("brand/claude.svg");
        }
        if s.contains("gemini") || s.contains("google") {
            return Some("brand/gemini.svg");
        }
        if s.contains("hunyuan")
            || s.starts_with("hy")
            || s.starts_with("Hy")
        {
            return Some("brand/hunyuan.svg");
        }
        if s.contains("deepseek") {
            return Some("brand/deepseek.svg");
        }
        if s.contains("qwen")
            || s.contains("tongyi")
            || s.contains("dashscope")
            || s.contains("alibaba")
        {
            return Some("brand/qwen.svg");
        }
        if s.contains("glm") || s.contains("zhipu") || s.contains("chatglm") {
            return Some("brand/zhipu.svg");
        }
        if s.contains("grok") || s.contains("xai") || s.contains("x-ai") {
            return Some("brand/grok.svg");
        }
        if s.contains("kimi") || s.contains("moonshot") {
            return Some("brand/kimi.svg");
        }
        if s.contains("minimax") {
            return Some("brand/minimax.svg");
        }
        if s.contains("mistral")
            || s.contains("codestral")
            || s.contains("mixtral")
            || s.contains("pixtral")
        {
            return Some("brand/mistral.svg");
        }
        if s.contains("llama") || s.contains("meta") {
            return Some("brand/meta.svg");
        }
        if s.contains("antigravity") {
            return Some("brand/antigravity.svg");
        }
        if s.contains("openai")
            || s.contains("codex")
            || s.contains("gpt")
            || s.starts_with("o1")
            || s.starts_with("o3")
            || s.starts_with("o4")
        {
            return Some("brand/codex.svg");
        }
    }
    None
}

pub(super) fn render_model_icon(model: Option<&ModelInfo>, size: Pixels, tint: u32) -> AnyElement {
    if let Some(path) = model.and_then(model_brand_icon_path) {
        if path == "brand/codex.svg" {
            return gpui::svg()
                .path(path)
                .w(size)
                .h(size)
                .flex_shrink_0()
                .text_color(gpui_kit::rgb(tint))
                .into_any_element();
        }
        return img(path)
            .w(size)
            .h(size)
            .object_fit(ObjectFit::Contain)
            .flex_shrink_0()
            .into_any_element();
    }
    crate::ui::icon(IconName::Sparkles)
        .w(size)
        .h(size)
        .flex_shrink_0()
        .text_color(gpui_kit::rgb(tint))
        .into_any_element()
}

pub(super) fn ai_copy_button(
    id: impl Into<ElementId>,
    idle_tip: &'static str,
    copied_tip: &'static str,
    text: impl Into<SharedString>,
) -> impl IntoElement {
    AiCopyButton {
        id: id.into(),
        idle_tip,
        copied_tip,
        payload: CopyPayload::Static(text.into()),
    }
}

/// Variant that computes the clipboard text lazily on click so long assistant runs
/// never concatenate or clone their full answer during `render()`.
pub(super) fn ai_copy_button_lazy(
    id: impl Into<ElementId>,
    idle_tip: &'static str,
    copied_tip: &'static str,
    compute: impl Fn(&mut App) -> String + 'static,
) -> impl IntoElement {
    AiCopyButton {
        id: id.into(),
        idle_tip,
        copied_tip,
        payload: CopyPayload::Lazy(Box::new(compute)),
    }
}

enum CopyPayload {
    Static(SharedString),
    Lazy(Box<dyn Fn(&mut App) -> String>),
}

#[derive(IntoElement)]
struct AiCopyButton {
    id: ElementId,
    idle_tip: &'static str,
    copied_tip: &'static str,
    payload: CopyPayload,
}

struct AiCopyFeedback {
    copied: bool,
    reset: Task<()>,
}

impl RenderOnce for AiCopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = active_palette();
        let feedback = window.use_keyed_state(self.id.clone(), cx, |_, _| AiCopyFeedback {
            copied: false,
            reset: Task::ready(()),
        });
        let copied = feedback.read(cx).copied;
        let payload = self.payload;
        let tip = if copied {
            self.copied_tip
        } else {
            self.idle_tip
        };
        let idle_fg = fg_alpha(palette.text, if copied { 0.85 } else { 0.55 });
        let hover_fg = fg_alpha(palette.text, 0.85);
        let hover_bg = fg_alpha(palette.text, 0.06);

        div()
            .id(self.id)
            .size(AI_COPY_BUTTON_SIZE)
            .rounded(AI_COPY_BUTTON_RADIUS)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(idle_fg)
            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
            .child(
                crate::ui::icon(if copied {
                    IconName::Check
                } else {
                    IconName::Copy
                })
                .w(AI_COPY_ICON_SIZE)
                .h(AI_COPY_ICON_SIZE),
            )
            .folio_tooltip("ai-process", tip)
            .on_click(move |_, _, cx| {
                let copied_text = match &payload {
                    CopyPayload::Static(text) => text.to_string(),
                    CopyPayload::Lazy(compute) => compute(cx),
                };
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied_text));
                feedback.update(cx, |feedback, cx| {
                    feedback.copied = true;
                    cx.notify();
                    feedback.reset = cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(1500))
                            .await;
                        let _ = this.update(cx, |feedback, cx| {
                            feedback.copied = false;
                            cx.notify();
                        });
                    });
                });
            })
    }
}