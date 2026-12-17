use super::*;

/// Shared confirmation modal for destructive actions across app surfaces.
pub fn confirmation_modal(
    title: impl IntoElement,
    description: Option<String>,
    cancel_label: impl Into<SharedString>,
    confirm_label: impl Into<SharedString>,
    confirm_id: impl Into<ElementId>,
    open: bool,
    sample: MotionSample,
    on_cancel: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_confirm: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let actions = div()
        .flex()
        .justify_end()
        .gap(SPACING.inline)
        .child(button_secondary("confirmation-cancel", cancel_label).on_click(on_cancel))
        .child(button_danger(confirm_id, confirm_label).on_click(on_confirm));
    modal_overlay_pose(title, description, actions, open, sample)
}
