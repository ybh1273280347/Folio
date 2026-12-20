use crate::SPACING;
use gpui::{
    App, Entity, Focusable as _, FontWeight, IntoElement, Length, ParentElement, Pixels,
    RenderOnce, SharedString, StyleRefinement, Styled, Window, div, px,
};
use gpui_kit::{
    assets::IconName,
    base::StyledExt as _,
    component::{
        ActiveTheme as _, Icon, Sizable, Size,
        input::{Input, InputState},
        select::{Select, SelectDelegate, SelectItem, SelectState},
    },
};

fn dropdown_search_input_style(cx: &App) -> StyleRefinement {
    let theme = cx.theme();
    StyleRefinement::default()
        .w_full()
        .h(px(28.))
        .flex()
        .items_center()
        .gap(SPACING.inline)
        .font_family(theme.font_family.clone())
        .font_weight(FontWeight::NORMAL)
        .border_b_1()
        .border_color(theme.ring)
}

/// Searchable Folio select. The popup search input uses the shared dropdown
/// search visual contract, while the trigger keeps `gpui-kit::Select` styling.
#[derive(IntoElement)]
pub struct DropdownSearch<D>
where
    D: SelectDelegate + 'static,
    <D::Item as SelectItem>::Value: PartialEq + Clone,
{
    state: Entity<SelectState<D>>,
    style: StyleRefinement,
    appearance: bool,
    size: Option<Size>,
    placeholder: Option<SharedString>,
    search_placeholder: Option<SharedString>,
    menu_width: Option<Length>,
    menu_max_h: Option<Length>,
    highlight_matches: Option<bool>,
    disabled: Option<bool>,
    icon: Option<Icon>,
}

impl<D> DropdownSearch<D>
where
    D: SelectDelegate + 'static,
    <D::Item as SelectItem>::Value: PartialEq + Clone,
{
    pub fn new(state: &Entity<SelectState<D>>) -> Self {
        Self {
            state: state.clone(),
            style: StyleRefinement::default(),
            appearance: true,
            size: None,
            placeholder: None,
            search_placeholder: None,
            menu_width: None,
            menu_max_h: None,
            highlight_matches: None,
            disabled: None,
            icon: None,
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }

    pub fn search_placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.search_placeholder = Some(placeholder.into());
        self
    }

    pub fn menu_width(mut self, width: impl Into<Length>) -> Self {
        self.menu_width = Some(width.into());
        self
    }

    pub fn menu_max_h(mut self, max_h: impl Into<Length>) -> Self {
        self.menu_max_h = Some(max_h.into());
        self
    }

    pub fn highlight_matches(mut self, highlight: bool) -> Self {
        self.highlight_matches = Some(highlight);
        self
    }

    /// Controls the trigger's built-in decoration independently of the popup.
    pub fn appearance(mut self, appearance: bool) -> Self {
        self.appearance = appearance;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = Some(disabled);
        self
    }

    /// Overrides the trailing trigger icon (e.g. `Icon::empty()` to hide the caret).
    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = Some(icon.into());
        self
    }
}

impl<D> Styled for DropdownSearch<D>
where
    D: SelectDelegate + 'static,
    <D::Item as SelectItem>::Value: PartialEq + Clone,
{
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl<D> Sizable for DropdownSearch<D>
where
    D: SelectDelegate + 'static,
    <D::Item as SelectItem>::Value: PartialEq + Clone,
{
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.size = Some(size.into());
        self
    }
}

impl<D> RenderOnce for DropdownSearch<D>
where
    D: SelectDelegate + 'static,
    <D::Item as SelectItem>::Value: PartialEq + Clone,
{
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut select = Select::new(&self.state)
            .appearance(self.appearance)
            .search_input_style(dropdown_search_input_style(cx));
        if let Some(size) = self.size {
            select = select.with_size(size);
        }
        if let Some(placeholder) = self.placeholder {
            select = select.placeholder(placeholder);
        }
        if let Some(placeholder) = self.search_placeholder {
            select = select.search_placeholder(placeholder);
        }
        if let Some(width) = self.menu_width {
            select = select.menu_width(width);
        }
        if let Some(max_h) = self.menu_max_h {
            select = select.menu_max_h(max_h);
        }
        if let Some(highlight) = self.highlight_matches {
            select = select.highlight_matches(highlight);
        }
        if let Some(disabled) = self.disabled {
            select = select.disabled(disabled);
        }
        if let Some(icon) = self.icon {
            select = select.icon(icon);
        }
        select
            .font_family(cx.theme().font_family.clone())
            .refine_style(&self.style)
    }
}

/// Search field placed at the top of a custom dropdown or picker popover.
///
/// The caller owns `InputState`, filtering and result rows. This component
/// owns only the shared visual shell, search icon and clear control.
#[derive(IntoElement)]
pub struct DropdownSearchField {
    state: Entity<InputState>,
    text_size: Option<Pixels>,
    font_family: Option<SharedString>,
}

impl DropdownSearchField {
    pub fn new(state: &Entity<InputState>) -> Self {
        Self {
            state: state.clone(),
            text_size: None,
            font_family: None,
        }
    }

    pub fn text_size(mut self, size: Pixels) -> Self {
        self.text_size = Some(size);
        self
    }

    pub fn font_family(mut self, family: impl Into<SharedString>) -> Self {
        self.font_family = Some(family.into());
        self
    }
}

impl RenderOnce for DropdownSearchField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = self.state.read(cx).focus_handle(cx).is_focused(window);
        let theme = cx.theme();
        let mut input = Input::new(&self.state)
            .xsmall()
            .appearance(false)
            .bordered(false)
            .cleanable(true)
            .flex_1()
            .min_w_0()
            .p(SPACING.none)
            .text_size(self.text_size.unwrap_or(px(12.)));
        if let Some(family) = self.font_family {
            input = input.font_family(family);
        }
        div()
            .refine_style(&dropdown_search_input_style(cx))
            .border_color(if focused { theme.ring } else { theme.border })
            .child(
                Icon::new(IconName::Search)
                    .w(px(13.))
                    .h(px(13.))
                    .flex_shrink_0()
                    .text_color(theme.muted_foreground),
            )
            .child(input)
    }
}
