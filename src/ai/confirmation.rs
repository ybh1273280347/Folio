//! Inline receipts for executed tag tools and the shared surface used by AI confirmations.
use super::*;
use crate::tags::agent::{FileTagDelta, TagConfirmation};
use crate::ui::{RADIUS, SPACING};

#[derive(Clone, Debug)]
pub(super) enum ConfirmationContent {
    Message(String),
    Command(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ApprovalState {
    Pending,
    Applied,
    Undone,
    Declined,
    Expired,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug)]
pub(super) struct TagApproval {
    pub(super) preview: TagConfirmation,
    pub(super) state: ApprovalState,
}

impl TagApproval {
    pub(super) fn from_result(details: &Value) -> Option<Self> {
        let preview = serde_json::from_value(details.get("tagApproval")?.clone()).ok()?;
        let state = match details["status"].as_str()? {
            "ok" | "partial" => ApprovalState::Applied,
            "declined" => ApprovalState::Declined,
            "cancelled" => ApprovalState::Cancelled,
            "error"
                if matches!(
                    details["error"]["code"].as_str(),
                    Some("stale_preview" | "project_not_active" | "directory_workspace_required")
                ) =>
            {
                ApprovalState::Expired
            }
            _ => ApprovalState::Failed,
        };
        Some(Self { preview, state })
    }
}

pub(super) fn conversation_surface(palette: Palette) -> Div {
    div()
        .rounded(RADIUS.card)
        .border_1()
        .border_color(subtle_border(palette.border))
        .bg(gpui_kit::rgb(palette.surface))
        .shadow(card_shadow(palette.is_dark()))
}

impl ChatPane {

    pub(super) fn render_confirmation(
        &self,
        pending: &PendingExtensionUi,
        content: &ConfirmationContent,
        palette: Palette,
        typo: AiTypography,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (icon, body, shell, action) = match content {
            ConfirmationContent::Message(message) => (
                IconName::Shield,
                div()
                    .text_size(typo.sm)
                    .line_height(relative(1.45))
                    .text_color(gpui_kit::rgb(palette.text))
                    .child(message.clone())
                    .into_any_element(),
                false,
                crate::i18n::ai::APPROVE.get(),
            ),
            ConfirmationContent::Command(command) => {
                let (font, size) = crate::theme::tool_typography(&self.settings);
                (
                    IconName::Terminal,
                    crate::ui::approval_command_body(command, font.into(), size, palette),
                    true,
                    crate::i18n::ai::RUN_COMMAND.get(),
                )
            }
        };
        let deny = pending.id.clone();
        let allow = pending.id.clone();
        let session = pending.id.clone();
        let mut card = crate::ui::ApprovalCard::new(
            format!("confirmation-{}", pending.id),
            pending.title.clone(),
            body,
            palette,
        )
        .icon(icon)
        .action(
            "deny",
            crate::i18n::ai::DECLINE.get(),
            crate::ui::ApprovalActionKind::GhostDanger,
            cx.listener(move |pane, _, _, cx| pane.respond_confirm(&deny, false, false, cx)),
        );
        if shell {
            card = card.action(
                "allow-session",
                crate::i18n::ai::ALLOW_FOR_SESSION.get(),
                crate::ui::ApprovalActionKind::Secondary,
                cx.listener(move |pane, _, _, cx| {
                    pane.respond_confirm(&session, true, true, cx)
                }),
            );
        }
        card = card.action(
            "allow",
            action,
            crate::ui::ApprovalActionKind::Primary,
            cx.listener(move |pane, _, _, cx| pane.respond_confirm(&allow, true, false, cx)),
        );
        div()
            .mx(SPACING.stack)
            .mb(SPACING.inline)
            .child(card)
            .into_any_element()
    }

    pub(super) fn render_tag_approval(
        &self,
        block: &ToolBlock,
        palette: Palette,
        typo: AiTypography,
        ui_font: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let approval = block
            .approval
            .as_ref()
            .expect("approval timeline node has a receipt");
        div()
            .font_family(ui_font.clone())
            .child(self.render_tag_review(&block.id, approval, palette, typo, window, cx))
            .into_any_element()
    }

    pub(super) fn render_applied_approval_group(
        &self,
        blocks: &[&ToolBlock],
        palette: Palette,
        typo: AiTypography,
        ui_font: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group_key = blocks[0].id.clone();
        let expanded = self.expanded_approval_groups.contains(&group_key);
        let all_undone = blocks.iter().all(|b| {
            b.approval
                .as_ref()
                .is_some_and(|a| a.state == ApprovalState::Undone)
        });
        let mut total_files = 0usize;
        let mut applied_ids: Vec<String> = Vec::new();
        for block in blocks {
            if let Some(approval) = &block.approval {
                if approval.state == ApprovalState::Applied {
                    applied_ids.push(block.id.clone());
                }
                if let TagConfirmation::Files { files, .. } = &approval.preview {
                    total_files += files.len();
                }
            }
        }
        let summary = if all_undone {
            if total_files > 0 {
                crate::i18n::ai::batch_undone_files(total_files)
            } else {
                crate::i18n::ai::batch_undone_changes(blocks.len())
            }
        } else if total_files > 0 {
            crate::i18n::ai::batch_updated_files(total_files)
        } else {
            crate::i18n::ai::batch_completed_changes(blocks.len())
        };
        let success = if palette.is_dark() { 0x8ccaa6 } else { 0x32664b };
        let muted = gpui_kit::rgb(palette.muted);
        let text_hover = gpui_kit::rgb(palette.text);
        let hover_bg = gpui_kit::hsla(0., 0., if palette.is_dark() { 1. } else { 0. }, 0.04);
        let toggle_key = group_key.clone();
        let row_id = SharedString::from(format!("tag-group-{group_key}"));

        let chevron = div()
            .flex_shrink_0()
            .opacity(0.5)
            .group_hover(row_id.clone(), |s| s.opacity(0.85))
            .child(
                crate::ui::icon(IconName::ChevronRight)
                    .size(px(12.))
                    .text_color(muted)
                    .with_animation(
                        (row_id.clone(), expanded as usize),
                        Animation::new(Duration::from_millis(200)).with_easing(ease_out_quint()),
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

        let header_size = px(f32::from(typo.sm).clamp(12.0, 13.5));

        let right_action = if all_undone {
            div()
                .text_size(header_size)
                .text_color(muted)
                .flex_shrink_0()
                .child(crate::i18n::ai::UNDONE.get())
                .into_any_element()
        } else {
            let undo_ids = applied_ids;
            div()
                .id(SharedString::from(format!("tag-group-undo-{group_key}")))
                .px(SPACING.inline_tight)
                .text_size(header_size)
                .text_color(muted)
                .flex_shrink_0()
                .cursor_pointer()
                .hover(move |s| s.text_color(text_hover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |pane, _, _, cx| {
                    cx.stop_propagation();
                    let mut previews = Vec::new();
                    for id in undo_ids.iter().rev() {
                        if let Some(preview) = pane.session.borrow_mut().undo_tag_approval(id) {
                            previews.push(preview);
                        }
                    }
                    if !previews.is_empty() {
                        cx.emit(AiPaneEvent::UndoTags(previews));
                        cx.notify();
                    }
                }))
                .child(crate::i18n::ai::UNDO.get())
                .into_any_element()
        };

        div()
            .font_family(ui_font.clone())
            .flex()
            .flex_col()
            .gap(SPACING.inline_tight)
            .child(
                div()
                    .id(row_id.clone())
                    .group(row_id)
                    .w_full()
                    .min_h(px(24.))
                    .px(SPACING.inset_compact)
                    .py(SPACING.inline_tight)
                    .rounded(RADIUS.chip)
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .cursor_pointer()
                    .when(all_undone, |d| d.opacity(0.65))
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |pane, _, _, cx| {
                        if !pane.expanded_approval_groups.remove(&toggle_key) {
                            pane.expanded_approval_groups.insert(toggle_key.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        crate::ui::icon(IconName::Check)
                            .size(px(12.5))
                            .flex_shrink_0()
                            .text_color(if all_undone {
                                muted
                            } else {
                                gpui_kit::rgb(success)
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_ellipsis()
                            .text_size(header_size)
                            .text_color(muted)
                            .child(summary),
                    )
                    .child(right_action)
                    .child(chevron),
            )
            .when(expanded, |col| {
                col.child(crate::ui::popover_enter(
                    div()
                        .ml(SPACING.stack)
                        .pl(SPACING.inset)
                        .border_l_1()
                        .border_color(subtle_border(palette.divider))
                        .flex()
                        .flex_col()
                        .gap(SPACING.inline_tight)
                        .children(
                            blocks
                                .iter()
                                .map(|block| self.render_tag_approval(block, palette, typo, ui_font, window, cx)),
                        ),
                    SharedString::from(format!("ai-approval-group-body-{group_key}")),
                    crate::ui::PopoverDirection::Down,
                ))
            })
            .into_any_element()
    }

    fn render_tag_review(
        &self,
        id: &str,
        approval: &TagApproval,
        palette: Palette,
        typo: AiTypography,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = approval.state;
        let muted = gpui_kit::rgb(palette.muted);
        let text_hover = gpui_kit::rgb(palette.text);
        let summary = review_summary(&approval.preview, state);
        let icon = if matches!(state, ApprovalState::Applied | ApprovalState::Undone) {
            IconName::Check
        } else {
            IconName::Tag
        };
        let toggle = id.to_owned();
        let expanded = self.expanded_tag_receipts.contains(id);
        let details = expanded.then(|| {
            crate::ui::popover_enter(
                div().child(tag_preview(&approval.preview, palette, typo, window, cx)),
                SharedString::from(format!("ai-tag-receipt-body-{id}")),
                crate::ui::PopoverDirection::Down,
            )
            .into_any_element()
        });
        let row_id = SharedString::from(format!("tag-review-{id}"));
        let hover_bg = gpui_kit::hsla(0., 0., if palette.is_dark() { 1. } else { 0. }, 0.04);
        let chevron = div()
            .flex_shrink_0()
            .opacity(0.5)
            .group_hover(row_id.clone(), |s| s.opacity(0.85))
            .child(
                crate::ui::icon(IconName::ChevronRight)
                    .size(px(12.))
                    .text_color(muted)
                    .with_animation(
                        (row_id.clone(), expanded as usize),
                        Animation::new(Duration::from_millis(200)).with_easing(ease_out_quint()),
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

        let header_size = px(f32::from(typo.sm).clamp(12.0, 13.5));

        let right_action = match state {
            ApprovalState::Applied => {
                let undo_id = id.to_owned();
                Some(
                    div()
                        .id(SharedString::from(format!("tag-undo-{id}")))
                        .px(SPACING.inline_tight)
                        .text_size(header_size)
                        .text_color(muted)
                        .flex_shrink_0()
                        .cursor_pointer()
                        .hover(move |s| s.text_color(text_hover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(preview) = pane.session.borrow_mut().undo_tag_approval(&undo_id) {
                                cx.emit(AiPaneEvent::UndoTags(vec![preview]));
                                cx.notify();
                            }
                        }))
                        .child(crate::i18n::ai::UNDO.get())
                        .into_any_element(),
                )
            }
            ApprovalState::Undone => Some(
                div()
                    .text_size(header_size)
                    .text_color(muted)
                    .flex_shrink_0()
                    .child(crate::i18n::ai::UNDONE.get())
                    .into_any_element(),
            ),
            _ => None,
        };

        let inline_chips = if state == ApprovalState::Applied {
            uniform_tag_chips(&approval.preview, palette, typo)
        } else {
            None
        };

        div()
            .flex()
            .flex_col()
            .gap(SPACING.inline_tight)
            .child(
                div()
                    .id(row_id.clone())
                    .group(row_id)
                    .w_full()
                    .min_h(px(24.))
                    .px(SPACING.inset_compact)
                    .py(SPACING.inline_tight)
                    .rounded(RADIUS.chip)
                    .flex()
                    .items_center()
                    .min_w_0()
                    .gap(SPACING.inline)
                    .cursor_pointer()
                    .when(state == ApprovalState::Undone, |d| d.opacity(0.65))
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |pane, _, _, cx| {
                        if !pane.expanded_tag_receipts.remove(&toggle) {
                            pane.expanded_tag_receipts.insert(toggle.clone());
                        }
                        cx.notify();
                    }))
                    .child(div().flex_1().min_w_0().child(review_heading(
                        icon,
                        &summary,
                        inline_chips,
                        state,
                        palette,
                        typo,
                    )))
                    .children(right_action)
                    .child(chevron),
            )
            .when_some(details, |col, body| {
                col.child(
                    div()
                        .ml(SPACING.stack)
                        .pl(SPACING.inset)
                        .pb(SPACING.inline_tight)
                        .border_l_1()
                        .border_color(subtle_border(palette.divider))
                        .child(body),
                )
            })
            .into_any_element()
    }
}

fn review_heading(
    icon: IconName,
    title: &str,
    tags: Option<Div>,
    state: ApprovalState,
    palette: Palette,
    typo: AiTypography,
) -> Div {
    let muted = gpui_kit::rgb(palette.muted);
    let success = if palette.is_dark() {
        0x8ccaa6
    } else {
        0x32664b
    };
    let (label, tone) = match state {
        ApprovalState::Pending => (
            crate::i18n::common::PENDING_APPROVAL.get(),
            if palette.is_dark() {
                0xf3c680
            } else {
                0x956016
            },
        ),
        ApprovalState::Applied | ApprovalState::Undone => ("", success),
        ApprovalState::Declined => (crate::i18n::ai::STATE_DECLINED.get(), palette.muted),
        ApprovalState::Expired => (crate::i18n::ai::STATE_EXPIRED.get(), palette.muted),
        ApprovalState::Cancelled => (crate::i18n::ai::STATE_CANCELLED.get(), palette.muted),
        ApprovalState::Failed => (crate::i18n::ai::STATE_FAILED.get(), palette.danger),
    };
    let glyph = crate::ui::icon(icon)
        .size(px(12.5))
        .text_color(gpui_kit::rgb(match state {
            ApprovalState::Applied => success,
            ApprovalState::Failed => palette.danger,
            ApprovalState::Pending => palette.accent,
            ApprovalState::Undone
            | ApprovalState::Declined
            | ApprovalState::Expired
            | ApprovalState::Cancelled => palette.muted,
        }));
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(SPACING.inline)
        .child(glyph.into_any_element())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(SPACING.inline_tight)
                .child(
                    div()
                        .max_w_full()
                        .min_w_0()
                        .text_ellipsis()
                        .text_size(px(f32::from(typo.sm).clamp(12.0, 13.5)))
                        .when(state == ApprovalState::Pending, |d| d.font_medium())
                        .text_color(match state {
                            ApprovalState::Pending => gpui_kit::rgb(palette.text),
                            ApprovalState::Failed => gpui_kit::rgb(palette.danger),
                            ApprovalState::Applied
                            | ApprovalState::Undone
                            | ApprovalState::Declined
                            | ApprovalState::Expired
                            | ApprovalState::Cancelled => muted,
                        })
                        .child(title.to_owned()),
                )
                .children(tags),
        )
        .when(
            !matches!(state, ApprovalState::Applied | ApprovalState::Undone),
            |row| {
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .flex_shrink_0()
                        .px(SPACING.inset_compact)
                        .rounded_full()
                        .bg(mix_color(palette.surface, tone, 0.10))
                        .text_size(typo.xs)
                        .text_color(gpui_kit::rgb(tone))
                        .child(
                            div()
                                .size(px(4.))
                                .rounded_full()
                                .bg(gpui_kit::rgb(tone)),
                        )
                        .child(label),
                )
            },
        )
}

/// A single delta shared by every file is presented once, above the file list.
fn common_delta(files: &[FileTagDelta]) -> Option<&FileTagDelta> {
    files.first().filter(|first| {
        files
            .iter()
            .all(|file| file.add == first.add && file.remove == first.remove)
    })
}

fn review_summary(preview: &TagConfirmation, state: ApprovalState) -> String {
    let applied = state == ApprovalState::Applied;
    let undone = state == ApprovalState::Undone;
    match preview {
        TagConfirmation::Batch { changes } if undone => crate::i18n::ai::batch_undone_changes(changes.len()),
        TagConfirmation::Batch { changes } if applied => crate::i18n::ai::batch_completed_changes(changes.len()),
        TagConfirmation::Batch { changes } => changes.iter().map(|item| review_summary(item, state)).collect::<Vec<_>>().join(" · "),
        TagConfirmation::Files {
            files,
            color_changes,
            ..
        } => {
            if files.is_empty() {
                return crate::i18n::ai::review_color_changes(color_changes.len(), applied, undone);
            }
            let count = files.len();
            match common_delta(files) {
                Some(delta) if delta.remove.is_empty() => {
                    crate::i18n::ai::review_add_tags(&delta.add, count, applied, undone)
                }
                Some(delta) if delta.add.is_empty() => {
                    crate::i18n::ai::review_remove_tags(&delta.remove, count, applied, undone)
                }
                _ => crate::i18n::ai::review_update_tags(count, applied, undone),
            }
        }
        TagConfirmation::Rename { from, to, .. } if undone => {
            crate::i18n::ai::review_rename_undone(from, to)
        }
        TagConfirmation::Rename { from, to, .. } if applied => {
            crate::i18n::ai::review_rename_applied(from, to)
        }
        TagConfirmation::Color { tag, .. } if undone => crate::i18n::ai::review_color_undone(tag),
        TagConfirmation::Color { tag, .. } if applied => crate::i18n::ai::review_color_applied(tag),
        TagConfirmation::Rename { .. } => crate::i18n::ai::TAG_RENAME_TITLE.get().into(),
        TagConfirmation::Color { .. } => crate::i18n::ai::TAG_COLOR_TITLE.get().into(),
    }
}

fn uniform_tag_chips(
    preview: &TagConfirmation,
    palette: Palette,
    typo: AiTypography,
) -> Option<Div> {
    let TagConfirmation::Files {
        files,
        created_tags,
        label_colors,
        ..
    } = preview
    else {
        return None;
    };
    let delta = common_delta(files)?;
    let muted = gpui_kit::rgb(palette.muted);
    Some(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(SPACING.inline_tight)
            .children(delta.add.iter().flat_map(|tag| {
                let swatch = tag_swatch(*label_colors.get(tag).unwrap_or(&0), tag, typo)
                    .into_any_element();
                if created_tags.contains(tag) {
                    vec![
                        swatch,
                        div()
                            .text_size(typo.xs)
                            .text_color(muted)
                            .child(crate::i18n::ai::NEW_BADGE_DOT.get())
                            .into_any_element(),
                    ]
                } else {
                    vec![swatch]
                }
            }))
            .children(delta.remove.iter().map(|tag| {
                tag_chip(
                    format!("− {tag}"),
                    gpui_kit::rgb(palette.danger),
                    mix_color(palette.surface, palette.danger, 0.09),
                    typo,
                )
            })),
    )
}

fn common_dir_prefix(files: &[FileTagDelta]) -> String {
    let dirs: Vec<&str> = files
        .iter()
        .map(|f| f.path.rsplit_once('/').map_or("", |(d, _)| d))
        .collect();
    let Some(first) = dirs.first().copied() else {
        return String::new();
    };
    if first.is_empty() {
        return String::new();
    }
    let mut prefix = first;
    for dir in &dirs[1..] {
        while !prefix.is_empty() && *dir != prefix && !dir.starts_with(&format!("{prefix}/")) {
            prefix = prefix.rsplit_once('/').map_or("", |(p, _)| p);
        }
    }
    prefix.to_owned()
}

fn tag_preview(
    preview: &TagConfirmation,
    palette: Palette,
    typo: AiTypography,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Stateful<Div> {
    let muted = gpui_kit::rgb(palette.muted);
    let mut body = div()
        .id("receipt-preview")
        .min_w_0()
        .flex()
        .flex_col()
        .gap(SPACING.inline_tight)
        .pt(SPACING.inline_tight);
    match preview {
        TagConfirmation::Batch { changes } => body.children(changes.iter().enumerate().map(|(i, change)| {
            tag_preview(change, palette, typo, window, cx).id(("tag-change", i))
        })),
        TagConfirmation::Files {
            files,
            created_tags,
            color_changes,
            label_colors,
        } => {
            let uniform = common_delta(files).is_some();
            let common_dir = common_dir_prefix(files);
            body = body.when(!uniform && !created_tags.is_empty(), |body| {
                body.child(
                    div()
                        .pl(SPACING.inline_tight)
                        .flex()
                        .flex_wrap()
                        .gap(SPACING.inline_tight)
                        .items_center()
                        .text_size(typo.xs)
                        .text_color(muted)
                        .child(crate::i18n::ai::NEW_BADGE.get())
                        .children(created_tags.iter().map(|tag| {
                            tag_swatch(*label_colors.get(tag).unwrap_or(&0), tag, typo)
                        })),
                )
            });
            body = body.children(color_changes.iter().filter_map(|change| {
                let from = change.from?;
                Some(
                    div()
                        .pl(SPACING.inline_tight)
                        .flex()
                        .flex_wrap()
                        .gap(SPACING.inline)
                        .items_center()
                        .text_size(typo.xs)
                        .text_color(muted)
                        .child(crate::i18n::ai::tag_recolor_affected(&change.tag, change.affected))
                        .child(tag_transition(
                            color_swatch(from, typo),
                            color_swatch(change.to, typo),
                            palette,
                        )),
                )
            }));
            if !common_dir.is_empty() {
                body = body.child(
                    div()
                        .px(SPACING.inline_tight)
                        .pb(SPACING.inline_tight)
                        .text_size(typo.xs)
                        .text_color(muted)
                        .child(crate::i18n::ai::dir_file_count(&common_dir, files.len())),
                );
            }
            let file_scroll = window
                .use_keyed_state(
                    (
                        SharedString::from(format!(
                            "receipt-file-scroll-{}",
                            files.first().map(|f| f.path.as_str()).unwrap_or("")
                        )),
                        3usize,
                    ),
                    cx,
                    |_, _| ScrollHandle::new(),
                )
                .read(cx)
                .clone();
            let list = div()
                .relative()
                .child(
                    div()
                        .id("receipt-file-list")
                        .flex()
                        .flex_col()
                        .gap(SPACING.none)
                        .when(files.len() > 6, |l| {
                            l.max_h(px(200.))
                                .overflow_y_scroll()
                                .track_scroll(&file_scroll)
                                .pr(px(16.))
                        })
                        .children(files.iter().map(|file| {
                    let name = file
                        .path
                        .rsplit_once('/')
                        .map_or(file.path.as_str(), |(_, n)| n);
                    let display = if common_dir.is_empty() {
                        file.path.as_str()
                    } else {
                        file.path
                            .strip_prefix(&format!("{common_dir}/"))
                            .unwrap_or(name)
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .min_h(px(24.))
                        .px(SPACING.inline_tight)
                        .child(div().flex_shrink_0().child(crate::ui::file_icon(
                            &file.path,
                            !crate::files::is_text(Path::new(name)),
                            false,
                        )))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_ellipsis()
                                .text_size(typo.xs)
                                .text_color(muted)
                                .child(display.to_owned()),
                        )
                })),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(crate::ui::scrollbar_vertical(&file_scroll)),
                );
            body.child(list)
        }
        TagConfirmation::Rename { from, to, affected } => body
            .child(tag_transition(
                tag_chip(
                    from.clone(),
                    gpui_kit::rgb(palette.text),
                    gpui_kit::rgb(palette.hover),
                    typo,
                ),
                tag_chip(
                    to.clone(),
                    gpui_kit::rgb(palette.text),
                    mix_color(palette.surface, palette.accent, 0.13),
                    typo,
                ),
                palette,
            ))
            .child(
                div()
                    .text_size(typo.xs)
                    .text_color(muted)
                    .child(crate::i18n::ai::affects_files(*affected)),
            ),
        TagConfirmation::Color {
            tag,
            from,
            to,
            affected,
        } => body
            .child(
                div()
                    .text_size(typo.xs)
                    .text_color(muted)
                    .child(crate::i18n::ai::tag_affects_files(tag, *affected)),
            )
            .child(tag_transition(
                color_swatch(*from, typo),
                color_swatch(*to, typo),
                palette,
            )),
    }
}

fn swatch_colors(index: u8) -> (&'static str, u32, u32) {
    let (label, bg, ink) = *crate::ui::TAG_COLORS
        .get(index as usize)
        .unwrap_or(&crate::ui::TAG_COLORS[0]);
    (label.get(), bg, ink)
}

fn color_swatch(index: u8, typo: AiTypography) -> Div {
    tag_swatch(index, swatch_colors(index).0, typo)
}

fn tag_swatch(index: u8, label: &str, typo: AiTypography) -> Div {
    let (_, bg, ink) = swatch_colors(index);
    tag_chip(
        label.to_owned(),
        gpui_kit::rgb(ink),
        gpui_kit::rgb(bg),
        typo,
    )
}

fn tag_transition(before: Div, after: Div, palette: Palette) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(SPACING.inline)
        .child(before)
        .child(
            div()
                .text_color(gpui_kit::rgb(palette.muted))
                .child(crate::ui::icon(IconName::ChevronRight).size(px(11.))),
        )
        .child(after)
}

fn tag_chip(label: String, text: Rgba, background: Rgba, typo: AiTypography) -> Div {
    div()
        .max_w_full()
        .min_w_0()
        .px(SPACING.inset_compact)
        .py(SPACING.inline_tight)
        .rounded_full()
        .text_ellipsis()
        .bg(background)
        .text_color(text)
        .text_size(px(f32::from(typo.xs).min(11.)))
        .child(label)
}
