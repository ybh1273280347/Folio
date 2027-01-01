//! Workspace keybinding registration and card resize handle / drag payloads.

use std::rc::Rc;

use gpui_kit::{
    base::{ResizeHandleState, transition},
    component::ActiveTheme as _,
};

use super::*;

pub(super) fn card_resize_handle<T: 'static, E: 'static + Render>(
    id: impl Into<ElementId>,
    axis: Axis,
    zen_mode: bool,
) -> gpui_kit::base::ResizeHandle<T, E> {
    if zen_mode {
        return resize_handle(id, axis);
    }
    // Rounded cards already carry their own hairline border, and the handle's
    // full-height divider line would otherwise run straight past the rounded
    // corners. Keep only the drag pill while engaged, and draw nothing at rest.
    let appearance: gpui_kit::base::ResizeHandleRenderer = Rc::new(|handle, window, cx| {
        let state = handle.state();
        if matches!(state, ResizeHandleState::Idle) {
            return Some(Empty.into_any_element());
        }
        let axis = handle.axis();
        let (target_length, target_opacity) = match state {
            ResizeHandleState::Idle => (px(0.), 0.),
            ResizeHandleState::Hovered => (px(20.), 0.35),
            ResizeHandleState::Pressed => (px(28.), 0.6),
            ResizeHandleState::Dragging => (px(44.), 0.9),
        };
        let motion = cx.theme().motion_tokens();
        let policy = Transition::new(motion.duration_fast).easing(motion.easing_move.clone());
        let length = transition(
            "resizable-handle-indicator-length",
            target_length,
            policy.clone(),
            window,
            cx,
        );
        let opacity = transition(
            "resizable-handle-indicator-opacity",
            target_opacity,
            policy,
            window,
            cx,
        )
        .clamp(0., 1.);
        let band = div().flex_none().flex().map(|band| match axis {
            Axis::Horizontal => band.w(px(1.)).h_full().items_center(),
            _ => band.h(px(1.)).w_full().items_start().justify_center(),
        });
        Some(
            band.when(length > px(0.5), |band| {
                let pill = div()
                    .flex_none()
                    .rounded(cx.theme().radius_full())
                    .bg(cx.theme().muted_foreground)
                    .opacity(opacity)
                    .map(|pill| match axis {
                        Axis::Horizontal => pill
                            .w(px(3.))
                            .h(length)
                            .ml((px(3.) - px(1.)) * -0.5),
                        _ => pill
                            .h(px(3.))
                            .w(length)
                            .mt((px(3.) - px(1.)) * -0.5),
                    });
                band.child(match handle.edge() {
                    Some(_) => deferred(pill).into_any_element(),
                    None => pill.into_any_element(),
                })
            })
            .into_any_element(),
        )
    });
    gpui_kit::base::resize_handle(id, axis).with_appearance(appearance)
}

#[derive(Clone)]
pub(super) struct SidebarResizeDrag;

impl Render for SidebarResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone)]
pub(super) struct RightPanelResizeDrag;

impl Render for RightPanelResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone)]
pub(super) struct BuildLogResizeDrag;

impl Render for BuildLogResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub fn bind_shortcuts(settings: &AppSettings, cx: &mut App) {
    let mut bindings = vec![
        KeyBinding::new("ctrl-c", gpui_kit::component::input::Copy, Some("FolioPdf")),
        KeyBinding::new("ctrl-c", CopyFileTreeItem, Some("FolioFileTree")),
        KeyBinding::new("ctrl-x", CutFileTreeItem, Some("FolioFileTree")),
        KeyBinding::new("ctrl-v", PasteToFileTree, Some("FolioFileTree")),
        KeyBinding::new("ctrl-d", DuplicateFileTreeItem, Some("FolioFileTree")),
        KeyBinding::new("shift-alt-c", CopyFilePath, Some("FolioFileTree")),
        KeyBinding::new("f2", RenameFileTreeItem, Some("FolioFileTree")),
        KeyBinding::new("alt-t", EditTags, Some("FolioFileTree")),
        KeyBinding::new("delete", DeleteFileTreeItem, Some("FolioFileTree")),
        KeyBinding::new("ctrl-z", UndoFileDelete, Some("FolioFileTree")),
        // Scope Dismiss to FolioWorkspace so deeper views (e.g. Canvas, Markdown editor)
        // handle Escape first regardless of key-binding registration order.
        KeyBinding::new("escape", Dismiss, Some("FolioWorkspace && !GpuiXterm")),
    ];
    fn push_key<A: Action>(
        bindings: &mut Vec<KeyBinding>,
        key: String,
        action: A,
        ctx: Option<&'static str>,
    ) {
        let trimmed = key.trim().to_owned();
        if !trimmed.is_empty() {
            let static_key: &'static str = Box::leak(trimmed.into_boxed_str());
            // GPUI evaluates the negation across the complete focus context stack.
            // Workspace shortcuts must not steal control sequences from a TUI.
            bindings.push(KeyBinding::new(static_key, action, ctx.or(Some("!GpuiXterm"))));
        }
    }
    push_key(&mut bindings, settings.key_for("save"), Save, None);
    push_key(&mut bindings, settings.key_for("save_all"), SaveAll, None);
    push_key(
        &mut bindings,
        settings.key_for("open_project"),
        OpenProject,
        None,
    );
    push_key(&mut bindings, settings.key_for("open_file"), OpenFile, None);
    push_key(&mut bindings, settings.key_for("compile"), Compile, None);
    push_key(
        &mut bindings,
        settings.key_for("synctex_forward"),
        SyncTexForward,
        None,
    );
    push_key(
        &mut bindings,
        settings.key_for("latex_find_refs"),
        LatexFindReferences,
        Some("Input"),
    );
    push_key(
        &mut bindings,
        settings.key_for("latex_rename"),
        LatexRenameSymbol,
        Some("Input"),
    );
    push_key(
        &mut bindings,
        settings.key_for("latex_inline_math"),
        LatexInlineMath,
        Some("Input"),
    );
    push_key(&mut bindings, "ctrl-b".into(), LatexBold, Some("Input"));
    push_key(&mut bindings, "ctrl-i".into(), LatexEmph, Some("Input"));
    push_key(
        &mut bindings,
        "ctrl-space".into(),
        gpui_kit::component::input::ShowCompletions,
        Some("Input"),
    );
    push_key(
        &mut bindings,
        settings.key_for("toggle_sidebar"),
        ToggleSidebar,
        None,
    );
    push_key(&mut bindings, settings.key_for("find_file"), FindFile, None);
    push_key(&mut bindings, settings.key_for("close_tab"), CloseTab, None);
    // Panel shortcuts remain available inside terminal TUIs, unlike document-editing shortcuts.
    push_key(&mut bindings, settings.key_for("toggle_ai"), ToggleAi, Some("FolioWorkspace"));
    push_key(&mut bindings, settings.key_for("ask_ai"), AskAi, None);
    push_key(&mut bindings, settings.key_for("toggle_terminal"), ToggleTerminal, Some("FolioWorkspace"));
    push_key(&mut bindings, settings.key_for("toggle_zen"), ToggleZen, Some("FolioWorkspace"));
    push_key(
        &mut bindings,
        settings.key_for("toggle_source"),
        crate::markdown::ToggleSource,
        None,
    );
    push_key(
        &mut bindings,
        settings.key_for("md_bold"),
        markdown_editor::ToggleBold,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_italic"),
        markdown_editor::ToggleItalic,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_underline"),
        markdown_editor::ToggleUnderline,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_strikethrough"),
        markdown_editor::ToggleStrikethrough,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_code"),
        markdown_editor::ToggleCode,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_highlight"),
        markdown_editor::ToggleHighlight,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_link"),
        markdown_editor::EditLink,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_find"),
        crate::markdown::FindInDocument,
        Some("FolioMarkdownVisual || FolioChat"),
    );
    bindings.push(KeyBinding::new(
        "ctrl-h",
        crate::markdown::ReplaceInDocument,
        Some("FolioMarkdownVisual"),
    ));
    cx.bind_keys(bindings);
}
