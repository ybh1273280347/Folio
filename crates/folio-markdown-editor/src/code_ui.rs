//! Code controls belong to the rendered block, independently of hover and caret state.
use std::{cell::Cell, rc::Rc, time::Duration};
use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, Styled, Subscription, Task, Window, div, px,
};
use gpui_kit::{
    assets::IconName,
    base::{ElementExt as _, text::editor_host::RenderContext},
    component::{
        ActiveTheme as _, Icon, Sizable, Size,
        button::{Button, ButtonVariants},
        select::{
            SearchableVec, SelectEvent, SelectItem, SelectState,
        },
    },
};
use crate::{BlockEditorState, BlockId};

// Only the menu is bounded; imported fences retain their original language token.
const LANGUAGES: &[(&str, &str)] = &[
    ("", "纯文本"), ("rust", "Rust"), ("python", "Python"),
    ("javascript", "JavaScript"), ("typescript", "TypeScript"), ("tsx", "TSX"),
    ("c", "C"), ("cpp", "C++"), ("csharp", "C#"), ("java", "Java"),
    ("go", "Go"), ("bash", "Shell / Bash"), ("powershell", "PowerShell"),
    ("html", "HTML"), ("css", "CSS"), ("sql", "SQL"),
    ("latex", "LaTeX"), ("markdown", "Markdown"), ("mermaid", "Mermaid"),
];

pub(crate) fn is_runnable_shell_language(language: &str) -> bool {
    matches!(
        language.trim().to_ascii_lowercase().as_str(),
        "powershell"
            | "pwsh"
            | "ps1"
            | "posh"
            | "bash"
            | "sh"
            | "shell"
            | "zsh"
            | "cmd"
            | "bat"
            | "batch"
            | "console"
            | "shellsession"
    )
}

#[derive(Clone)]
struct Language {
    token: String,
    label: SharedString,
}

impl SelectItem for Language {
    type Value = String;
    fn title(&self) -> SharedString { self.label.clone() }
    fn display_title(&self) -> Option<AnyElement> {
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .child(
                    Icon::new(IconName::CodeXml)
                        .w(px(14.))
                        .h(px(14.))
                        .flex_shrink_0(),
                )
                .child(div().min_w_0().truncate().child(self.label.clone()))
                .into_any_element(),
        )
    }
    fn value(&self) -> &String { &self.token }
    fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        self.token.to_lowercase().contains(&query) || self.label.to_lowercase().contains(&query)
    }
}

fn languages(current: &str) -> SearchableVec<Language> {
    let mut items: Vec<_> = LANGUAGES.iter().map(|&(token, label)| Language {
        token: token.to_owned(), label: label.into(),
    }).collect();
    if !LANGUAGES.iter().any(|&(token, _)| token == current) {
        items.push(Language { token: current.to_owned(), label: current.to_owned().into() });
    }
    SearchableVec::new(items)
}

// Window-keyed state disappears when this block leaves the rendered viewport.
struct CodeTools {
    selector: Entity<SelectState<SearchableVec<Language>>>,
    copied: bool,
    reset_copy: Task<()>,
    _selection: Subscription,
}

impl CodeTools {
    fn new(editor: Entity<BlockEditorState>, block: BlockId, language: &str,
        window: &mut Window, cx: &mut Context<Self>) -> Self
    {
        let selector = cx.new(|cx| {
            let mut state = SelectState::new(languages(language), None, window, cx).searchable(true);
            state.set_selected_value(&language.to_owned(), window, cx);
            state
        });
        let selection = cx.subscribe_in(&selector, window,
            move |_, _, event: &SelectEvent<SearchableVec<Language>>, window, cx| {
                if let SelectEvent::Confirm(Some(token)) = event {
                    editor.update(cx, |editor, cx| {
                        editor.set_code_language(block,
                            (!token.is_empty()).then(|| token.clone()), cx);
                    });
                    // Select restores its own focus after confirmation; return to writing afterwards.
                    let editor = editor.clone();
                    window.defer(cx, move |window, cx| {
                        editor.update(cx, |editor, cx| editor.focus(window, cx));
                    });
                }
            });
        Self { selector, copied: false, reset_copy: Task::ready(()), _selection: selection }
    }

    fn copied(&mut self, cx: &mut Context<Self>) {
        self.copied = true;
        cx.notify();
        // Replacing the task restarts the feedback interval on repeated copies.
        self.reset_copy = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |this, cx| {
                this.copied = false;
                cx.notify();
            });
        });
    }
}

// One surface owns the header and body background and outline.
pub(crate) fn container(context: &RenderContext) -> gpui::Div {
    let style = context.style();
    div()
        .relative()
        .w_full()
        .min_w_0()
        .bg(style.code_block().background.clone()
            .unwrap_or_else(|| style.code_background().into()))
        .border_1()
        .border_color(style.border())
        .rounded(px(8.))
}

pub(crate) fn source_container(
    context: &RenderContext, state: &Entity<BlockEditorState>, block: BlockId,
    progress: Option<f32>, window: &mut Window, cx: &mut App,
) -> gpui::Div {
    const COLLAPSE_THRESHOLD: usize = 18;
    let open = state.read(cx).is_fold_open(block);
    let body_fraction = progress.unwrap_or(if open { 1.0 } else { 0.0 });
    let panel = container(context).child(header(state, block, body_fraction, window, cx));
    let editor = state.read(cx);
    if !editor.content_folding || body_fraction <= 0.0
        || editor.model().document().block(block).unwrap().text().unwrap()
            .lines().nth(COLLAPSE_THRESHOLD).is_none()
    {
        return panel;
    }

    // The surface renderer appends the body after these children.
    let top = Rc::new(Cell::new(px(0.)));
    let measured_top = top.clone();
    let state = state.clone();
    panel.pb(px(28. * body_fraction))
        .on_prepaint(move |bounds, _, _| measured_top.set(bounds.top()))
        .child(
            div().absolute().bottom(px(3.)).right(px(10.))
                .opacity(body_fraction)
                .block_mouse_except_scroll()
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    state.update(cx, |editor, cx| {
                        editor.collapse_code_from_bottom(block, top.get(), cx);
                    });
                })
                .child(folio_ui::with_folio_tooltip(
                    ("collapse-code-tip", block.as_u64() as usize),
                    "md-code-tools",
                    "折叠代码块",
                    Button::new(("collapse-code", block.as_u64() as usize))
                        .ghost()
                        .compact()
                        .w(px(48.))
                        .h(px(22.))
                        .icon(
                            Icon::new(IconName::ArrowUp)
                                .w(px(14.))
                                .h(px(14.))
                                .text_color(cx.theme().muted_foreground),
                        )
                        .accessibility_label("折叠代码块"),
                )),
        )
}

fn header(
    state: &Entity<BlockEditorState>, block: BlockId,
    body_fraction: f32, window: &mut Window, cx: &mut App,
) -> AnyElement {
    let language = state.read(cx).model().document().block(block)
        .and_then(|block| block.code_language()).unwrap_or("").to_owned();
    let readonly = state.read(cx).is_readonly();
    let tools = window.use_keyed_state(("code-tools", block.as_u64() as usize), cx,
        |window, cx| CodeTools::new(state.clone(), block, &language, window, cx));
    let selector = tools.read(cx).selector.clone();
    // Only external language changes (including undo) resync; typing a query must retain it.
    if selector.read(cx).selected_value() != Some(&language) {
        selector.update(cx, |selector, cx| {
            selector.set_items(languages(&language), window, cx);
            selector.set_selected_value(&language, window, cx);
        });
    }
    let copied = tools.read(cx).copied;
    let source = state.read(cx).code_preview_source() == Some(block);
    let copy_editor = state.clone();
    let source_editor = state.clone();
    let copy_tip = if copied { "已复制" } else { "复制代码" };
    let copy = folio_ui::with_folio_tooltip(
        ("copy-code-tip", block.as_u64() as usize),
        "md-code-tools",
        copy_tip,
        Button::new(("copy", block.as_u64() as usize))
            .ghost()
            .compact()
            .w(px(28.))
            .h(px(28.))
            .icon(
                Icon::new(if copied { IconName::Check } else { IconName::Copy })
                    .w(px(14.))
                    .h(px(14.)),
            )
            .accessibility_label(copy_tip)
            .on_click(move |_, _, cx| {
                let text = copy_editor
                    .read(cx)
                    .model()
                    .document()
                    .block(block)
                    .and_then(|block| block.text())
                    .map(str::to_owned);
                if let Some(text) = text {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    tools.update(cx, |tools, cx| tools.copied(cx));
                }
            }),
    );
    let mut actions = div().flex().items_center().gap(px(4.));
    if is_runnable_shell_language(&language) {
        let run_editor = state.clone();
        let run_language = language.clone();
        actions = actions.child(folio_ui::with_folio_tooltip(
            ("run-code-tip", block.as_u64() as usize),
            "md-code-tools",
            "在终端中运行",
            Button::new(("run-code", block.as_u64() as usize))
                .ghost()
                .compact()
                .w(px(28.))
                .h(px(28.))
                .icon(Icon::new(IconName::Play).w(px(14.)).h(px(14.)))
                .accessibility_label("在终端中运行")
                .on_click(move |_, _, cx| {
                    let text = run_editor
                        .read(cx)
                        .model()
                        .document()
                        .block(block)
                        .and_then(|block| block.text())
                        .map(str::to_owned);
                    if let Some(code) = text.filter(|code| !code.trim().is_empty()) {
                        let language = SharedString::from(run_language.clone());
                        run_editor.update(cx, |_, cx| {
                            cx.emit(super::state::BlockEditorEvent::CodeBlockRunRequested {
                                language,
                                code: code.into(),
                            });
                        });
                    }
                }),
        ));
    }
    actions = actions.child(copy);
    if source {
        actions = actions.child(folio_ui::with_folio_tooltip(
            ("code-preview-done-tip", block.as_u64() as usize),
            "md-code-tools",
            "完成编辑",
            Button::new(("code-preview", block.as_u64() as usize))
                .ghost()
                .compact()
                .w(px(28.))
                .h(px(28.))
                .icon(Icon::new(IconName::Check).w(px(14.)).h(px(14.)))
                .accessibility_label("完成编辑")
                .on_click(move |_, _, cx| {
                    source_editor.update(cx, |state, cx| state.exit_code_preview_source(cx));
                }),
        ));
    }
    if state.read(cx).content_folding {
        actions = actions.child(super::element::content_fold_button(state, block, "代码块", window, cx));
    }
    let theme = cx.theme();
    let language_select = folio_ui::DropdownSearch::new(&selector)
        .appearance(false)
        .with_size(Size::Medium)
        .w_full()
        .h(px(28.))
        .px_2()
        .py_0()
        .border_0()
        .icon(Icon::empty())
        .text_color(theme.foreground)
        .text_size(px(14.))
        .menu_width(px(220.))
        .search_placeholder("搜索语言…")
        .disabled(readonly);
    let mut trigger = div()
        .w(px(176.))
        .h(px(28.))
        .rounded(px(6.));
    if readonly {
        trigger = trigger.opacity(0.5);
    } else {
        trigger = trigger.hover(|style| style.bg(theme.foreground.opacity(0.07)));
    }
    let header = div()
        .id(("code-tools", block.as_u64() as usize))
        .w_full()
        .px_2p5()
        .py(px(5.))
        .flex()
        .items_center()
        .justify_between()
        .font_family(theme.font_family.clone())
        .border_color(theme.divider.opacity(0.45 * body_fraction));
    let header = if body_fraction > 0.0 { header.border_b_1() } else { header };
    header
        .block_mouse_except_scroll()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(trigger.child(language_select))
        .child(actions)
        .into_any_element()
}

pub(crate) fn frontmatter_header(
    state: &Entity<BlockEditorState>,
    block: BlockId,
    cx: &mut App,
) -> AnyElement {
    let source_editor = state.clone();
    let theme = cx.theme();
    div()
        .id(("frontmatter-tools", block.as_u64() as usize))
        .w_full()
        .px_2p5()
        .py_1()
        .flex()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(theme.divider.opacity(0.45))
        .block_mouse_except_scroll()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("YAML"),
        )
        .child(folio_ui::with_folio_tooltip(
            ("frontmatter-done-tip", block.as_u64() as usize),
            "md-code-tools",
            "完成编辑 (Esc)",
            Button::new(("frontmatter-done", block.as_u64() as usize))
                .ghost()
                .compact()
                .w(px(24.))
                .h(px(24.))
                .icon(Icon::new(IconName::Check).w(px(13.)).h(px(13.)))
                .accessibility_label("完成编辑 (Esc)")
                .on_click(move |_, _, cx| {
                    source_editor.update(cx, |state, cx| state.exit_code_preview_source(cx));
                }),
        ))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::is_runnable_shell_language;

    #[test]
    fn recognizes_runnable_shell_languages() {
        for lang in [
            "powershell",
            "PowerShell",
            " pwsh ",
            "ps1",
            "bash",
            "SH",
            "shell",
            "zsh",
            "cmd",
            "bat",
            "console",
            "shellsession",
        ] {
            assert!(is_runnable_shell_language(lang), "expected runnable: {lang}");
        }
        for lang in ["", "rust", "python", "javascript", "mermaid", "yaml"] {
            assert!(!is_runnable_shell_language(lang), "expected non-runnable: {lang}");
        }
    }
}
