//! Appearance, editor, terminal, shortcut, and service preferences modal modeled after T3Code's settings layout.

mod components;
mod editor;
mod general;
mod search;
mod services;
mod shortcuts;
mod terminal;
mod theme;
mod typography;

use self::{
    components::{TypeScale, kbd_cap},
    search::{SearchEntry, filter_entries},
};
use crate::i18n::{BiText, preferences as p};
use crate::theme::color as rgb;
use crate::{
    model::{
        AppSettings, BACKDROP_OPACITY, MathFont, TERMINAL_PANEL_WIDTH, monospace_family,
    },
    theme::ColorRole,
    ui::{RADIUS, SPACING},
};
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{
        color_picker::{ColorPickerEvent, ColorPickerState},
        input::{InputEvent, InputState, TextareaState},
        select::{SearchableVec, SelectEvent, SelectState},
        slider::{SliderEvent, SliderState},
    },
    prelude::FluentBuilder,
    *,
};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PreferencesTab {
    General,
    Theme,
    Fonts,
    Editor,
    Terminal,
    Shortcuts,
    Api,
}

impl PreferencesTab {
    pub(super) fn label(self) -> BiText {
        match self {
            Self::General => p::NAV_GENERAL,
            Self::Theme => p::NAV_THEME,
            Self::Fonts => p::NAV_FONTS,
            Self::Editor => p::NAV_EDITOR,
            Self::Terminal => p::NAV_TERMINAL,
            Self::Shortcuts => p::NAV_SHORTCUTS,
            Self::Api => p::NAV_API,
        }
    }

    pub(super) fn icon(self) -> IconName {
        match self {
            Self::General => IconName::SlidersHorizontal,
            Self::Theme => IconName::Palette,
            Self::Fonts => IconName::Type,
            Self::Editor => IconName::SquarePen,
            Self::Terminal => IconName::SquareTerminal,
            Self::Shortcuts => IconName::Keyboard,
            Self::Api => IconName::Sparkles,
        }
    }
}

const NAV_GROUPS: &[(BiText, &[PreferencesTab])] = &[
    (
        p::NAV_GROUP_GENERAL,
        &[
            PreferencesTab::General,
            PreferencesTab::Theme,
            PreferencesTab::Fonts,
        ],
    ),
    (
        p::NAV_GROUP_WORKSPACE,
        &[
            PreferencesTab::Editor,
            PreferencesTab::Terminal,
            PreferencesTab::Shortcuts,
        ],
    ),
    (p::NAV_GROUP_SERVICES, &[PreferencesTab::Api]),
];

/// Emitted when the user requests closing the settings modal from its header button or Escape.
pub struct ClosePreferences;

/// A preference edit is relative to the panel's last published values. Layout
/// and editor shortcuts can update the authoritative copy independently.
pub struct SettingsChanged {
    previous: AppSettings,
    next: AppSettings,
}

impl SettingsChanged {
    pub(crate) fn apply_to(&self, current: &AppSettings) -> AppSettings {
        let mut merged = current.clone();
        merged.apply_preferences(&self.previous, &self.next);
        merged
    }
}

#[cfg(test)]
mod tests {
    use super::{PreferencesTab, SettingsChanged, search::filter_entries};
    use crate::model::AppSettings;

    #[test]
    fn terminal_font_edit_keeps_concurrent_resize_and_editor_zoom() {
        let previous = AppSettings::default();
        let mut next = previous.clone();
        next.terminal.font_size = 19;
        let mut current = previous.clone();
        current.terminal.panel_width = 520.;
        current.editor_font_size = 21;

        let merged = SettingsChanged { previous, next }.apply_to(&current);

        assert_eq!(
            (
                merged.terminal.font_size,
                merged.terminal.panel_width,
                merged.editor_font_size
            ),
            (19, 520., 21)
        );
    }

    #[test]
    fn settings_search_matches_bilingual_queries_and_items() {
        let ocr = filter_entries("paddleocr");
        assert!(ocr.iter().any(|entry| entry.tab == PreferencesTab::Api));
        let math = filter_entries("公式");
        assert!(math.iter().any(|entry| entry.id == "font-math"));
        assert!(filter_entries("   ").is_empty());
    }
}

pub struct Preferences {
    pub(super) settings: AppSettings,
    published_settings: AppSettings,
    tab: PreferencesTab,
    content_scroll: ScrollHandle,
    search_input: Entity<InputState>,
    search_query: String,
    search_active_index: usize,
    pub(super) shortcut_filter: Entity<InputState>,
    pub(super) shortcut_filter_query: String,
    highlighted_target: Option<&'static str>,
    highlight_task: Task<()>,
    pub(super) recording: Option<&'static str>,
    pub(super) focus: FocusHandle,
    system_fonts: Vec<String>,
    pub(super) interface_font: Entity<SelectState<SearchableVec<String>>>,
    pub(super) editor_font: Entity<SelectState<SearchableVec<String>>>,
    pub(super) markdown_font: Entity<SelectState<SearchableVec<String>>>,
    pub(super) ai_font: Entity<SelectState<SearchableVec<String>>>,
    pub(super) cjk_fallback_font: Entity<SelectState<SearchableVec<String>>>,
    pub(super) handwritten_font: Entity<SelectState<SearchableVec<String>>>,
    pub(super) inline_code_font: Entity<SelectState<SearchableVec<String>>>,
    pub(super) block_code_font: Entity<SelectState<SearchableVec<String>>>,
    pub(super) math_font: Entity<SelectState<SearchableVec<String>>>,
    pub(super) line_height_input: Entity<InputState>,
    pub(super) cards_directory_input: Entity<InputState>,
    pub(super) background_image_opacity: Entity<SliderState>,
    pub(super) background_image_error: Option<String>,
    pub(super) theme_name: Entity<InputState>,
    pub(super) theme_colors: Vec<(ColorRole, Entity<ColorPickerState>)>,
    pub(super) terminal_shell: Entity<InputState>,
    pub(super) terminal_args: Entity<TextareaState>,
    pub(super) terminal_font_family: Entity<SelectState<SearchableVec<String>>>,
    pub(super) terminal_panel_width: Entity<SliderState>,
    pub(super) baidu_app_id: Entity<InputState>,
    pub(super) baidu_api_key: Entity<InputState>,
    pub(super) ai_base_url: Entity<InputState>,
    pub(super) ai_title_model: Entity<InputState>,
    pub(super) ai_exa_key: Entity<InputState>,
    pub(super) ai_qianfan_key: Entity<InputState>,
    pub(super) rag_ocr_token: Entity<InputState>,
    pub(super) rag_server_bin: Entity<InputState>,
    pub(super) rag_embed_url: Entity<InputState>,
    pub(super) rag_embed_model_path: Entity<InputState>,
    pub(super) rag_rerank_url: Entity<InputState>,
    pub(super) rag_rerank_model_path: Entity<InputState>,
    pub(super) scholar_s2_key: Entity<InputState>,
    pub(super) scholar_import_dir: Entity<InputState>,
    pub(super) copied_api_field: Option<&'static str>,
    copied_api_task: Task<()>,
    pub(super) editing_theme: bool,
    pub(super) theme_delete_name: Option<String>,
    pub(super) theme_delete_open: bool,
    pub(super) theme_delete_presence: crate::ui::MotionPresence,
    pub(super) error: Option<String>,
}

impl EventEmitter<SettingsChanged> for Preferences {}
impl EventEmitter<ClosePreferences> for Preferences {}

impl Preferences {
    pub(super) fn render_theme_delete_confirmation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.theme_delete_name.is_none()
            || !self.theme_delete_presence.should_render(self.theme_delete_open)
        {
            return None;
        }
        if cx.reduce_motion() {
            self.theme_delete_presence.snap(self.theme_delete_open);
        }
        let sample = crate::ui::sample_presence(
            &mut self.theme_delete_presence,
            self.theme_delete_open,
            crate::ui::motion::MODAL,
            window,
        );
        if !self.theme_delete_open && !sample.active {
            self.theme_delete_name = None;
            return None;
        }
        let name = self.theme_delete_name.as_ref().expect("theme deletion is pending");
        let title = p::DIALOG_DELETE_THEME_TITLE.get().to_owned();
        let description = p::dialog_delete_theme_description(name);
        Some(
            crate::ui::confirmation_modal(
                title,
                Some(description),
                crate::i18n::common::CANCEL.get(),
                crate::i18n::common::DELETE.get(),
                "confirm-delete-theme",
                self.theme_delete_open,
                sample,
                cx.listener(|panel, _, _, cx| {
                    panel.theme_delete_open = false;
                    cx.notify();
                }),
                cx.listener(|panel, _, window, cx| {
                    let name = panel.theme_delete_name.as_ref().expect("theme deletion is pending").clone();
                    panel.theme_delete_open = false;
                    let was_active = panel.settings.theme.active == name;
                    panel.settings.theme.saved.remove(&name);
                    if was_active {
                        panel.select_theme("浅色", window, cx);
                    } else {
                        panel.changed(cx);
                    }
                }),
            )
            .into_any_element(),
        )
    }

    pub fn new(settings: AppSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(p::SEARCH_PLACEHOLDER.get())
        });
        cx.subscribe_in(&search_input, window, |panel, state, event: &InputEvent, _window, cx| {
            match event {
                InputEvent::Change => {
                    panel.search_query = state.read(cx).value().to_string();
                    panel.search_active_index = 0;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let results = filter_entries(&panel.search_query);
                    if let Some(entry) = results.get(panel.search_active_index).copied() {
                        panel.jump_to_search_entry(entry, cx);
                    }
                }
                _ => {}
            }
        })
        .detach();

        let shortcut_filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder(p::SHORTCUTS_FILTER_PLACEHOLDER.get())
        });
        cx.subscribe(&shortcut_filter, |panel, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.shortcut_filter_query = state.read(cx).value().to_string();
                cx.notify();
            }
        })
        .detach();

        let background_image_opacity = cx.new(|_| {
            SliderState::new()
                .min(f32::from(*BACKDROP_OPACITY.start()))
                .max(f32::from(*BACKDROP_OPACITY.end()))
                .step(1.)
                .default_value(f32::from(settings.background_image_opacity))
        });
        cx.subscribe(&background_image_opacity, |panel, _, event: &SliderEvent, cx| {
            if let SliderEvent::Change(value) = event {
                let opacity = value.end().round() as u8;
                if panel.settings.background_image_opacity != opacity {
                    panel.settings.background_image_opacity = opacity;
                    panel.changed(cx);
                }
            }
        })
        .detach();

        let theme_name = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(p::THEME_NAME_PLACEHOLDER.get());
            if settings.theme.active != "自定义（未保存）" {
                input.set_value(settings.theme.active.clone(), window, cx);
            }
            input
        });

        let theme_colors = ColorRole::ALL
            .iter()
            .map(|(role, _)| {
                let role = *role;
                let picker = cx.new(|cx| {
                    let mut state = ColorPickerState::new(window, cx);
                    state.set_value(gpui_kit::rgb(settings.theme.palette.get(role)), window, cx);
                    state
                });
                cx.subscribe(&picker, move |panel, _, event: &ColorPickerEvent, cx| {
                    if let ColorPickerEvent::Change(Some(color)) = event {
                        let color = color.to_rgb();
                        let hex = ((color.r * 255.).round() as u32) << 16
                            | ((color.g * 255.).round() as u32) << 8
                            | (color.b * 255.).round() as u32;
                        panel.settings.theme.palette.set(role, hex);
                        panel.settings.theme.active = "自定义（未保存）".into();
                        panel.changed(cx);
                    }
                })
                .detach();
                (role, picker)
            })
            .collect();

        let terminal_shell = cx.new(|cx| {
            InputState::new(window, cx).placeholder(p::TERMINAL_SHELL_PLACEHOLDER.get())
        });
        if !settings.terminal.shell.is_empty() {
            terminal_shell.update(cx, |input, cx| {
                input.set_value(settings.terminal.shell.clone(), window, cx);
            });
        }
        cx.subscribe(&terminal_shell, |panel, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.terminal.shell = state.read(cx).value().to_string();
                panel.changed(cx);
            }
        })
        .detach();

        let terminal_args_value = settings.terminal.args.join("\n");
        let terminal_args = cx.new(|cx| {
            TextareaState::new(window, cx).default_value(terminal_args_value)
        });
        cx.subscribe(&terminal_args, |panel, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let lines = state.read(cx).value().to_string();
                panel.settings.terminal.args = lines.lines().map(str::to_owned).collect();
                panel.changed(cx);
            }
        })
        .detach();

        let terminal_panel_width = cx.new(|_| {
            SliderState::new()
                .min(*TERMINAL_PANEL_WIDTH.start())
                .max(*TERMINAL_PANEL_WIDTH.end())
                .step(10.)
                .default_value(settings.terminal.panel_width)
        });
        cx.subscribe(&terminal_panel_width, |panel, _, event: &SliderEvent, cx| {
            if let SliderEvent::Change(value) = event {
                panel.settings.terminal.panel_width = (value.end() / 10.).round() * 10.;
                panel.changed(cx);
            }
        })
        .detach();

        let mut fonts = cx.text_system().all_font_names();
        fonts.sort();
        fonts.dedup();
        let system_fonts = fonts.clone();

        let terminal_font_family = cx.new(|cx| {
            SelectState::new(SearchableVec::new(fonts.clone()), None, window, cx).searchable(true)
        });
        terminal_font_family.update(cx, |state, cx| {
            state.set_selected_value(
                &monospace_family(&settings.terminal.font_family).to_owned(),
                window,
                cx,
            );
        });
        cx.subscribe(
            &terminal_font_family,
            |panel, _, event: &SelectEvent<SearchableVec<String>>, cx| {
                if let SelectEvent::Confirm(Some(font)) = event {
                    panel.settings.terminal.font_family = font.clone();
                    panel.changed(cx);
                }
            },
        )
        .detach();

        fonts.insert(0, p::SYSTEM_DEFAULT.get().into());
        let mut font_selector = || {
            cx.new(|cx| {
                SelectState::new(SearchableVec::new(fonts.clone()), None, window, cx)
                    .searchable(true)
            })
        };
        let interface_font = font_selector();
        let editor_font = font_selector();
        let markdown_font = font_selector();
        let ai_font = font_selector();
        let cjk_fallback_font = font_selector();

        fonts[0] = p::DEFAULT_HANDWRITTEN.get().into();
        let handwritten_font = cx.new(|cx| {
            SelectState::new(SearchableVec::new(fonts.clone()), None, window, cx).searchable(true)
        });
        handwritten_font.update(cx, |state, cx| {
            state.set_selected_value(
                &if settings.handwritten_font.is_empty() {
                    p::DEFAULT_HANDWRITTEN.get().into()
                } else {
                    settings.handwritten_font.clone()
                },
                window,
                cx,
            );
        });
        cx.subscribe(
            &handwritten_font,
            |panel, _, event: &SelectEvent<SearchableVec<String>>, cx| {
                if let SelectEvent::Confirm(Some(font)) = event {
                    panel.settings.handwritten_font =
                        if font == p::DEFAULT_HANDWRITTEN.zh || font == p::DEFAULT_HANDWRITTEN.en {
                            String::new()
                        } else {
                            font.clone()
                        };
                    panel.changed(cx);
                }
            },
        )
        .detach();

        fonts[0] = p::DEFAULT_MONOSPACE.get().into();
        let inline_code_font = cx.new(|cx| {
            SelectState::new(SearchableVec::new(fonts.clone()), None, window, cx).searchable(true)
        });
        let block_code_font = cx.new(|cx| {
            SelectState::new(SearchableVec::new(fonts), None, window, cx).searchable(true)
        });

        for (selector, selected, inline) in [
            (&inline_code_font, &settings.inline_code_font, true),
            (&block_code_font, &settings.block_code_font, false),
        ] {
            selector.update(cx, |state, cx| {
                state.set_selected_value(
                    &if selected.is_empty() {
                        p::DEFAULT_MONOSPACE.get().into()
                    } else {
                        selected.clone()
                    },
                    window,
                    cx,
                );
            });
            cx.subscribe(
                selector,
                move |panel, _, event: &SelectEvent<SearchableVec<String>>, cx| {
                    if let SelectEvent::Confirm(Some(font)) = event {
                        let selected = if inline {
                            &mut panel.settings.inline_code_font
                        } else {
                            &mut panel.settings.block_code_font
                        };
                        *selected =
                            if font == p::DEFAULT_MONOSPACE.zh || font == p::DEFAULT_MONOSPACE.en {
                                String::new()
                            } else {
                                font.clone()
                            };
                        panel.changed(cx);
                    }
                },
            )
            .detach();
        }

        let math_font = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(
                    MathFont::ALL
                        .iter()
                        .map(|font| font.family().to_owned())
                        .collect::<Vec<_>>(),
                ),
                None,
                window,
                cx,
            )
        });
        math_font.update(cx, |state, cx| {
            state.set_selected_value(&settings.math_font.family().to_owned(), window, cx)
        });
        cx.subscribe(
            &math_font,
            |panel, _, event: &SelectEvent<SearchableVec<String>>, cx| {
                if let SelectEvent::Confirm(Some(family)) = event {
                    panel.settings.math_font = MathFont::ALL
                        .into_iter()
                        .find(|font| font.family() == family)
                        .expect("listed math font");
                    panel.changed(cx);
                }
            },
        )
        .detach();

        let initial_line_height = match settings.markdown_line_height {
            crate::model::MarkdownLineHeight::Custom(value) => value,
            _ => crate::model::MD_LINE_HEIGHT_RATIO,
        };
        let line_height_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(format_line_height(initial_line_height), window, cx);
            input
        });
        cx.subscribe_in(
            &line_height_input,
            window,
            |panel, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    if matches!(
                        panel.settings.markdown_line_height,
                        crate::model::MarkdownLineHeight::Custom(_)
                    ) && let Some(value) = parse_line_height(&input.read(cx).value())
                    {
                        panel.settings.markdown_line_height =
                            crate::model::MarkdownLineHeight::Custom(value);
                        panel.changed(cx);
                    }
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    if let crate::model::MarkdownLineHeight::Custom(current) =
                        panel.settings.markdown_line_height
                    {
                        let value = parse_line_height(&input.read(cx).value()).unwrap_or(current);
                        panel.settings.markdown_line_height =
                            crate::model::MarkdownLineHeight::Custom(value);
                        input.update(cx, |state, cx| {
                            state.set_value(format_line_height(value), window, cx);
                        });
                        panel.changed(cx);
                    }
                }
                _ => {}
            },
        )
        .detach();

        let cards_directory_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Cards");
            input.set_value(settings.cards_directory.clone(), window, cx);
            input
        });
        cx.subscribe_in(
            &cards_directory_input,
            window,
            |panel, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let value = input
                        .read(cx)
                        .value()
                        .trim()
                        .replace('\\', "/")
                        .trim_matches('/')
                        .to_owned();
                    if !value.is_empty() && panel.settings.cards_directory != value {
                        panel.settings.cards_directory = value;
                        panel.changed(cx);
                    }
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    let value = input
                        .read(cx)
                        .value()
                        .trim()
                        .replace('\\', "/")
                        .trim_matches('/')
                        .to_owned();
                    let next = if value.is_empty() {
                        "Cards".to_owned()
                    } else {
                        value
                    };
                    panel.settings.cards_directory = next.clone();
                    input.update(cx, |state, cx| {
                        state.set_value(next, window, cx);
                    });
                    panel.changed(cx);
                }
                _ => {}
            },
        )
        .detach();

        let font_selectors: [(_, _, fn(&mut AppSettings) -> &mut String); 5] = [
            (&interface_font, &settings.interface_font, |s| &mut s.interface_font),
            (&editor_font, &settings.editor_font, |s| &mut s.editor_font),
            (&markdown_font, &settings.markdown_font, |s| &mut s.markdown_font),
            (&ai_font, &settings.ai_font, |s| &mut s.ai_font),
            (&cjk_fallback_font, &settings.cjk_fallback_font, |s| &mut s.cjk_fallback_font),
        ];
        for (state, selected, field) in font_selectors {
            state.update(cx, |state, cx| {
                state.set_selected_value(
                    &if selected.is_empty() {
                        p::SYSTEM_DEFAULT.get().into()
                    } else {
                        selected.clone()
                    },
                    window,
                    cx,
                )
            });
            cx.subscribe(
                state,
                move |panel, _, event: &SelectEvent<SearchableVec<String>>, cx| {
                    if let SelectEvent::Confirm(Some(font)) = event {
                        *field(&mut panel.settings) =
                            if font == p::SYSTEM_DEFAULT.zh || font == p::SYSTEM_DEFAULT.en {
                                String::new()
                            } else {
                                font.clone()
                            };
                        panel.changed(cx);
                    }
                },
            )
            .detach();
        }

        let baidu_app_id = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(p::BAIDU_APP_ID_PLACEHOLDER.get())
                .masked(true)
        });
        if !settings.translate.baidu_app_id.is_empty() {
            baidu_app_id.update(cx, |input, cx| {
                input.set_value(settings.translate.baidu_app_id.clone(), window, cx);
            });
        }
        cx.subscribe(&baidu_app_id, |panel, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.translate.baidu_app_id = state.read(cx).value().trim().to_owned();
                panel.changed(cx);
            }
        })
        .detach();

        let baidu_api_key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(p::BAIDU_API_KEY_PLACEHOLDER.get())
                .masked(true)
        });
        if !settings.translate.baidu_api_key.is_empty() {
            baidu_api_key.update(cx, |input, cx| {
                input.set_value(settings.translate.baidu_api_key.clone(), window, cx);
            });
        }
        cx.subscribe(&baidu_api_key, |panel, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.translate.baidu_api_key = state.read(cx).value().trim().to_owned();
                panel.changed(cx);
            }
        })
        .detach();

        let ai_base_url = cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:3425"));
        if !settings.ai.base_url.is_empty() {
            ai_base_url.update(cx, |input, cx| {
                input.set_value(settings.ai.base_url.clone(), window, cx);
            });
        }
        cx.subscribe(&ai_base_url, |panel, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.ai.base_url = state.read(cx).value().trim().to_owned();
                panel.changed(cx);
            }
        })
        .detach();

        let ai_title_model =
            cx.new(|cx| InputState::new(window, cx).placeholder("workbuddy-ai/hy4flash-free"));
        ai_title_model.update(cx, |input, cx| {
            input.set_value(settings.ai.title_model_id.clone(), window, cx)
        });
        cx.subscribe(&ai_title_model, |panel, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.ai.title_model_id = input.read(cx).value().trim().to_owned();
                panel.changed(cx);
            }
        })
        .detach();

        let ai_exa_key =
            cx.new(|cx| InputState::new(window, cx).placeholder("Exa API Key").masked(true));
        ai_exa_key.update(cx, |input, cx| {
            input.set_value(settings.ai.exa_api_key.clone(), window, cx)
        });
        cx.subscribe(&ai_exa_key, |panel, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.ai.exa_api_key = input.read(cx).value().trim().to_owned();
                panel.changed(cx);
            }
        })
        .detach();

        let ai_qianfan_key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(p::QIANFAN_PLACEHOLDER.get())
                .masked(true)
        });
        ai_qianfan_key.update(cx, |input, cx| {
            input.set_value(settings.ai.baidu_qianfan_api_key.clone(), window, cx)
        });
        cx.subscribe(&ai_qianfan_key, |panel, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.ai.baidu_qianfan_api_key = input.read(cx).value().trim().to_owned();
                panel.changed(cx);
            }
        })
        .detach();

        let rag_ocr_token = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(p::RAG_OCR_PLACEHOLDER.get())
                .masked(true)
        });
        rag_ocr_token.update(cx, |input, cx| {
            input.set_value(settings.rag.paddleocr_token.clone(), window, cx)
        });
        cx.subscribe(&rag_ocr_token, |panel, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.rag.paddleocr_token = input.read(cx).value().trim().to_owned();
                panel.changed(cx);
            }
        })
        .detach();

        let scholar_s2_key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(p::SCHOLAR_S2_KEY_PLACEHOLDER.get())
                .masked(true)
        });
        scholar_s2_key.update(cx, |input, cx| {
            input.set_value(settings.scholar.s2_api_key.clone(), window, cx)
        });
        cx.subscribe(&scholar_s2_key, |panel, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.scholar.s2_api_key = input.read(cx).value().trim().to_owned();
                panel.changed(cx);
            }
        })
        .detach();

        let scholar_import_dir = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("papers");
            input.set_value(settings.scholar.default_import_dir.clone(), window, cx);
            input
        });
        cx.subscribe_in(
            &scholar_import_dir,
            window,
            |panel, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let value = input
                        .read(cx)
                        .value()
                        .trim()
                        .replace('\\', "/")
                        .trim_matches('/')
                        .to_owned();
                    if !value.is_empty() && panel.settings.scholar.default_import_dir != value {
                        panel.settings.scholar.default_import_dir = value;
                        panel.changed(cx);
                    }
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    let value = input
                        .read(cx)
                        .value()
                        .trim()
                        .replace('\\', "/")
                        .trim_matches('/')
                        .to_owned();
                    let next = if value.is_empty() {
                        crate::model::ScholarSettings::default().default_import_dir
                    } else {
                        value
                    };
                    if input.read(cx).value().as_str() != next {
                        input.update(cx, |state, cx| state.set_value(next.clone(), window, cx));
                    }
                    if panel.settings.scholar.default_import_dir != next {
                        panel.settings.scholar.default_import_dir = next;
                        panel.changed(cx);
                    }
                }
                _ => {}
            },
        )
        .detach();

        let rag_server_bin =
            cx.new(|cx| InputState::new(window, cx).placeholder("llama-server"));
        rag_server_bin.update(cx, |input, cx| {
            input.set_value(settings.rag.server_bin.clone(), window, cx)
        });
        cx.subscribe(&rag_server_bin, |panel, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.rag.server_bin = input.read(cx).value().trim().to_owned();
                panel.changed(cx);
            }
        })
        .detach();

        let rag_embed_url =
            cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:18101"));
        rag_embed_url.update(cx, |input, cx| {
            input.set_value(settings.rag.embed_url.clone(), window, cx)
        });
        cx.subscribe(&rag_embed_url, |panel, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.rag.embed_url = input.read(cx).value().trim().to_owned();
                panel.changed(cx);
            }
        })
        .detach();

        let rag_embed_model_path = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Qwen3-Embedding-0.6B-Q8_0.gguf")
        });
        rag_embed_model_path.update(cx, |input, cx| {
            input.set_value(settings.rag.embed_model_path.clone(), window, cx)
        });
        cx.subscribe(&rag_embed_model_path, |panel, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.rag.embed_model_path = input.read(cx).value().trim().to_owned();
                panel.changed(cx);
            }
        })
        .detach();

        let rag_rerank_url =
            cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:18102"));
        rag_rerank_url.update(cx, |input, cx| {
            input.set_value(settings.rag.rerank_url.clone(), window, cx)
        });
        cx.subscribe(&rag_rerank_url, |panel, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.rag.rerank_url = input.read(cx).value().trim().to_owned();
                panel.changed(cx);
            }
        })
        .detach();

        let rag_rerank_model_path = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Qwen3-Reranker-0.6B-Q8_0.gguf")
        });
        rag_rerank_model_path.update(cx, |input, cx| {
            input.set_value(settings.rag.rerank_model_path.clone(), window, cx)
        });
        cx.subscribe(&rag_rerank_model_path, |panel, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.settings.rag.rerank_model_path = input.read(cx).value().trim().to_owned();
                panel.changed(cx);
            }
        })
        .detach();

        Self {
            published_settings: settings.clone(),
            settings,
            tab: PreferencesTab::General,
            content_scroll: ScrollHandle::new(),
            search_input,
            search_query: String::new(),
            search_active_index: 0,
            shortcut_filter,
            shortcut_filter_query: String::new(),
            highlighted_target: None,
            highlight_task: Task::ready(()),
            recording: None,
            focus: cx.focus_handle(),
            system_fonts,
            interface_font,
            editor_font,
            markdown_font,
            ai_font,
            cjk_fallback_font,
            handwritten_font,
            inline_code_font,
            block_code_font,
            math_font,
            line_height_input,
            cards_directory_input,
            background_image_opacity,
            background_image_error: None,
            theme_name,
            theme_colors,
            terminal_shell,
            terminal_args,
            terminal_font_family,
            terminal_panel_width,
            baidu_app_id,
            baidu_api_key,
            ai_base_url,
            ai_title_model,
            ai_exa_key,
            ai_qianfan_key,
            rag_ocr_token,
            rag_server_bin,
            rag_embed_url,
            rag_embed_model_path,
            rag_rerank_url,
            rag_rerank_model_path,
            scholar_s2_key,
            scholar_import_dir,
            copied_api_field: None,
            copied_api_task: Task::ready(()),
            editing_theme: false,
            theme_delete_name: None,
            theme_delete_open: false,
            theme_delete_presence: crate::ui::MotionPresence::default(),
            error: None,
        }
    }

    pub fn select_api_tab(&mut self, cx: &mut Context<Self>) {
        self.switch_tab(PreferencesTab::Api, cx);
    }

    fn switch_tab(&mut self, tab: PreferencesTab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.content_scroll.set_offset(point(px(0.), px(0.)));
        }
        self.recording = None;
        cx.notify();
    }

    pub fn focus_panel(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    pub(super) fn is_highlighted(&self, target_id: &'static str) -> bool {
        self.highlighted_target == Some(target_id)
    }

    fn jump_to_search_entry(&mut self, entry: &'static SearchEntry, cx: &mut Context<Self>) {
        if self.tab != entry.tab {
            self.tab = entry.tab;
        }
        self.recording = None;
        self.content_scroll
            .set_offset(point(px(0.), px(-entry.scroll_hint_px)));
        self.highlighted_target = Some(entry.id);
        let target_id = entry.id;
        self.highlight_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2400))
                .await;
            let _ = this.update(cx, |panel, cx| {
                if panel.highlighted_target == Some(target_id) {
                    panel.highlighted_target = None;
                    cx.notify();
                }
            });
        });
        cx.notify();
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_query.clear();
        self.search_active_index = 0;
        self.search_input.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
        });
        cx.notify();
    }

    pub fn sync(&mut self, settings: &AppSettings, window: &mut Window, cx: &mut Context<Self>) {
        self.published_settings.clone_from(settings);
        self.settings = settings.clone();
        self.background_image_opacity.update(cx, |state, cx| {
            state.set_value(f32::from(settings.background_image_opacity), window, cx)
        });
        self.sync_theme_colors(window, cx);
        if settings.theme.active != "自定义（未保存）" {
            self.theme_name.update(cx, |input, cx| {
                input.set_value(settings.theme.active.clone(), window, cx);
            });
        }
        self.recording = None;
        for (selector, selected) in [
            (&self.interface_font, &settings.interface_font),
            (&self.editor_font, &settings.editor_font),
            (&self.markdown_font, &settings.markdown_font),
            (&self.ai_font, &settings.ai_font),
            (&self.cjk_fallback_font, &settings.cjk_fallback_font),
        ] {
            selector.update(cx, |state, cx| {
                state.set_selected_value(
                    &if selected.is_empty() {
                        p::SYSTEM_DEFAULT.get().into()
                    } else {
                        selected.clone()
                    },
                    window,
                    cx,
                );
            });
        }
        self.handwritten_font.update(cx, |state, cx| {
            state.set_selected_value(
                &if settings.handwritten_font.is_empty() {
                    p::DEFAULT_HANDWRITTEN.get().into()
                } else {
                    settings.handwritten_font.clone()
                },
                window,
                cx,
            );
        });
        for (selector, selected) in [
            (&self.inline_code_font, &settings.inline_code_font),
            (&self.block_code_font, &settings.block_code_font),
        ] {
            selector.update(cx, |state, cx| {
                state.set_selected_value(
                    &if selected.is_empty() {
                        p::DEFAULT_MONOSPACE.get().into()
                    } else {
                        selected.clone()
                    },
                    window,
                    cx,
                );
            });
        }
        self.math_font.update(cx, |state, cx| {
            state.set_selected_value(&settings.math_font.family().to_owned(), window, cx)
        });
        if let crate::model::MarkdownLineHeight::Custom(value) = settings.markdown_line_height {
            let current = parse_line_height(&self.line_height_input.read(cx).value());
            if current.is_none_or(|parsed| (parsed - value).abs() > 1e-4) {
                self.line_height_input.update(cx, |input, cx| {
                    input.set_value(format_line_height(value), window, cx);
                });
            }
        }
        self.cards_directory_input.update(cx, |input, cx| {
            if input.value().trim() != settings.cards_directory {
                input.set_value(settings.cards_directory.clone(), window, cx);
            }
        });
        self.terminal_shell.update(cx, |input, cx| {
            input.set_value(settings.terminal.shell.clone(), window, cx);
        });
        let terminal_args = settings.terminal.args.join("\n");
        self.terminal_args.update(cx, |input, cx| {
            input.set_value(terminal_args.clone(), window, cx);
        });
        self.terminal_font_family.update(cx, |state, cx| {
            state.set_selected_value(
                &monospace_family(&settings.terminal.font_family).to_owned(),
                window,
                cx,
            );
        });
        self.terminal_panel_width.update(cx, |state, cx| {
            state.set_value(settings.terminal.panel_width, window, cx)
        });
        self.baidu_app_id.update(cx, |input, cx| {
            input.set_value(settings.translate.baidu_app_id.clone(), window, cx);
        });
        self.baidu_api_key.update(cx, |input, cx| {
            input.set_value(settings.translate.baidu_api_key.clone(), window, cx);
        });
        self.ai_base_url.update(cx, |input, cx| {
            input.set_value(settings.ai.base_url.clone(), window, cx);
        });
        self.ai_title_model.update(cx, |input, cx| {
            input.set_value(settings.ai.title_model_id.clone(), window, cx)
        });
        self.ai_exa_key.update(cx, |input, cx| {
            input.set_value(settings.ai.exa_api_key.clone(), window, cx)
        });
        self.ai_qianfan_key.update(cx, |input, cx| {
            input.set_value(settings.ai.baidu_qianfan_api_key.clone(), window, cx)
        });
        self.rag_ocr_token.update(cx, |input, cx| {
            input.set_value(settings.rag.paddleocr_token.clone(), window, cx)
        });
        self.rag_server_bin.update(cx, |input, cx| {
            input.set_value(settings.rag.server_bin.clone(), window, cx)
        });
        self.rag_embed_url.update(cx, |input, cx| {
            input.set_value(settings.rag.embed_url.clone(), window, cx)
        });
        self.rag_embed_model_path.update(cx, |input, cx| {
            input.set_value(settings.rag.embed_model_path.clone(), window, cx)
        });
        self.rag_rerank_url.update(cx, |input, cx| {
            input.set_value(settings.rag.rerank_url.clone(), window, cx)
        });
        self.rag_rerank_model_path.update(cx, |input, cx| {
            input.set_value(settings.rag.rerank_model_path.clone(), window, cx)
        });
        self.scholar_s2_key.update(cx, |input, cx| {
            input.set_value(settings.scholar.s2_api_key.clone(), window, cx)
        });
        self.scholar_import_dir.update(cx, |input, cx| {
            if input.value().trim() != settings.scholar.default_import_dir {
                input.set_value(settings.scholar.default_import_dir.clone(), window, cx);
            }
        });
    }

    pub fn set_background_image_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.background_image_error = error;
        cx.notify();
    }

    pub fn refresh_locale(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(p::SEARCH_PLACEHOLDER.get(), window, cx);
        });
        self.shortcut_filter.update(cx, |input, cx| {
            input.set_placeholder(p::SHORTCUTS_FILTER_PLACEHOLDER.get(), window, cx);
        });
        self.theme_name.update(cx, |input, cx| {
            input.set_placeholder(p::THEME_NAME_PLACEHOLDER.get(), window, cx);
        });
        self.terminal_shell.update(cx, |input, cx| {
            input.set_placeholder(p::TERMINAL_SHELL_PLACEHOLDER.get(), window, cx);
        });
        self.baidu_app_id.update(cx, |input, cx| {
            input.set_placeholder(p::BAIDU_APP_ID_PLACEHOLDER.get(), window, cx);
        });
        self.baidu_api_key.update(cx, |input, cx| {
            input.set_placeholder(p::BAIDU_API_KEY_PLACEHOLDER.get(), window, cx);
        });
        self.ai_qianfan_key.update(cx, |input, cx| {
            input.set_placeholder(p::QIANFAN_PLACEHOLDER.get(), window, cx);
        });
        self.rag_ocr_token.update(cx, |input, cx| {
            input.set_placeholder(p::RAG_OCR_PLACEHOLDER.get(), window, cx);
        });
        let system_default = p::SYSTEM_DEFAULT.get().to_owned();
        let default_items: Vec<String> = std::iter::once(system_default.clone())
            .chain(self.system_fonts.iter().cloned())
            .collect();
        for (selector, selected) in [
            (&self.interface_font, &self.settings.interface_font),
            (&self.editor_font, &self.settings.editor_font),
            (&self.markdown_font, &self.settings.markdown_font),
            (&self.ai_font, &self.settings.ai_font),
            (&self.cjk_fallback_font, &self.settings.cjk_fallback_font),
        ] {
            selector.update(cx, |state, cx| {
                state.set_items(SearchableVec::new(default_items.clone()), window, cx);
                state.set_selected_value(
                    if selected.is_empty() {
                        &system_default
                    } else {
                        selected
                    },
                    window,
                    cx,
                );
            });
        }
        let default_handwritten = p::DEFAULT_HANDWRITTEN.get().to_owned();
        let handwritten_items: Vec<String> = std::iter::once(default_handwritten.clone())
            .chain(self.system_fonts.iter().cloned())
            .collect();
        self.handwritten_font.update(cx, |state, cx| {
            state.set_items(SearchableVec::new(handwritten_items), window, cx);
            state.set_selected_value(
                if self.settings.handwritten_font.is_empty() {
                    &default_handwritten
                } else {
                    &self.settings.handwritten_font
                },
                window,
                cx,
            );
        });
        let default_mono = p::DEFAULT_MONOSPACE.get().to_owned();
        let mono_items: Vec<String> = std::iter::once(default_mono.clone())
            .chain(self.system_fonts.iter().cloned())
            .collect();
        for (selector, selected) in [
            (&self.inline_code_font, &self.settings.inline_code_font),
            (&self.block_code_font, &self.settings.block_code_font),
        ] {
            selector.update(cx, |state, cx| {
                state.set_items(SearchableVec::new(mono_items.clone()), window, cx);
                state.set_selected_value(
                    if selected.is_empty() {
                        &default_mono
                    } else {
                        selected
                    },
                    window,
                    cx,
                );
            });
        }
    }

    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        if self.published_settings != self.settings {
            let next = self.settings.clone();
            let previous = std::mem::replace(&mut self.published_settings, next.clone());
            cx.emit(SettingsChanged { previous, next });
        }
        cx.notify();
    }

    pub(crate) fn set_save_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        if self.error != error {
            self.error = error;
            cx.notify();
        }
    }

    fn sync_theme_colors(&self, window: &mut Window, cx: &mut Context<Self>) {
        for (role, picker) in &self.theme_colors {
            picker.update(cx, |state, cx| {
                state.set_value(gpui_kit::rgb(self.settings.theme.palette.get(*role)), window, cx);
            });
        }
    }

    pub(super) fn select_theme(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.theme.select(name);
        self.sync_theme_colors(window, cx);
        self.theme_name.update(cx, |input, cx| {
            input.set_value(name, window, cx);
        });
        self.changed(cx);
    }

    pub(super) fn copy_api_value(&mut self, field: &'static str, value: String, cx: &mut Context<Self>) {
        if value.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(value));
        self.copied_api_field = Some(field);
        cx.notify();
        self.copied_api_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |panel, cx| {
                if panel.copied_api_field == Some(field) {
                    panel.copied_api_field = None;
                    cx.notify();
                }
            });
        });
    }

    fn current_tab_has_changes(&self) -> bool {
        let s = &self.settings;
        let d = AppSettings::default();
        match self.tab {
            PreferencesTab::General => {
                s.locale != d.locale
                    || s.internal_link_open_target != d.internal_link_open_target
            }
            PreferencesTab::Theme => {
                s.theme.active != d.theme.active
                    || s.theme.palette != d.theme.palette
                    || s.background_image != d.background_image
                    || s.background_image_opacity != d.background_image_opacity
            }
            PreferencesTab::Fonts => {
                s.interface_font != d.interface_font
                    || s.editor_font != d.editor_font
                    || s.markdown_font != d.markdown_font
                    || s.ai_font != d.ai_font
                    || s.cjk_fallback_font != d.cjk_fallback_font
                    || s.handwritten_font != d.handwritten_font
                    || s.card_use_handwritten_font != d.card_use_handwritten_font
                    || (s.latin_font_scale - d.latin_font_scale).abs() > 1e-4
                    || s.inline_code_font != d.inline_code_font
                    || s.block_code_font != d.block_code_font
                    || s.math_font != d.math_font
                    || s.interface_font_size != d.interface_font_size
                    || s.editor_font_size != d.editor_font_size
                    || s.markdown_font_size != d.markdown_font_size
                    || s.ai_font_size != d.ai_font_size
                    || s.markdown_font_weight != d.markdown_font_weight
                    || s.ai_font_weight != d.ai_font_weight
                    || (s.inline_code_scale - d.inline_code_scale).abs() > 1e-4
                    || (s.block_code_scale - d.block_code_scale).abs() > 1e-4
                    || (s.math_scale - d.math_scale).abs() > 1e-4
                    || (s.inline_math_scale - d.inline_math_scale).abs() > 1e-4
            }
            PreferencesTab::Editor => {
                s.show_line_numbers != d.show_line_numbers
                    || s.recycle_unused_documents != d.recycle_unused_documents
                    || s.line_width_limited != d.line_width_limited
                    || s.markdown_line_height != d.markdown_line_height
                    || s.pdf_default_two_page != d.pdf_default_two_page
                    || s.cards_directory != d.cards_directory
            }
            PreferencesTab::Terminal => s.terminal != d.terminal,
            PreferencesTab::Shortcuts => !s.keybindings.is_empty(),
            PreferencesTab::Api => {
                s.tool_execution_view != d.tool_execution_view
                    || s.scholar.default_import_dir != d.scholar.default_import_dir
            }
        }
    }

    fn reset_current_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let d = AppSettings::default();
        match self.tab {
            PreferencesTab::General => {
                self.settings.locale = d.locale;
                self.settings.internal_link_open_target = d.internal_link_open_target;
            }
            PreferencesTab::Theme => {
                self.settings.theme.restore_presets();
                self.settings.background_image = d.background_image;
                self.settings.background_image_opacity = d.background_image_opacity;
            }
            PreferencesTab::Fonts => {
                self.settings.interface_font = d.interface_font;
                self.settings.editor_font = d.editor_font;
                self.settings.markdown_font = d.markdown_font;
                self.settings.ai_font = d.ai_font;
                self.settings.cjk_fallback_font = d.cjk_fallback_font;
                self.settings.handwritten_font = d.handwritten_font;
                self.settings.card_use_handwritten_font = d.card_use_handwritten_font;
                self.settings.latin_font_scale = d.latin_font_scale;
                self.settings.inline_code_font = d.inline_code_font;
                self.settings.block_code_font = d.block_code_font;
                self.settings.math_font = d.math_font;
                self.settings.interface_font_size = d.interface_font_size;
                self.settings.editor_font_size = d.editor_font_size;
                self.settings.markdown_font_size = d.markdown_font_size;
                self.settings.ai_font_size = d.ai_font_size;
                self.settings.markdown_font_weight = d.markdown_font_weight;
                self.settings.ai_font_weight = d.ai_font_weight;
                self.settings.inline_code_scale = d.inline_code_scale;
                self.settings.block_code_scale = d.block_code_scale;
                self.settings.math_scale = d.math_scale;
                self.settings.inline_math_scale = d.inline_math_scale;
            }
            PreferencesTab::Editor => {
                self.settings.show_line_numbers = d.show_line_numbers;
                self.settings.recycle_unused_documents = d.recycle_unused_documents;
                self.settings.line_width_limited = d.line_width_limited;
                self.settings.markdown_line_height = d.markdown_line_height;
                self.settings.pdf_default_two_page = d.pdf_default_two_page;
                self.settings.cards_directory = d.cards_directory;
            }
            PreferencesTab::Terminal => {
                self.settings.terminal = d.terminal;
            }
            PreferencesTab::Shortcuts => {
                self.settings.keybindings.clear();
                self.recording = None;
            }
            PreferencesTab::Api => {
                self.settings.tool_execution_view = d.tool_execution_view;
                self.settings.scholar.default_import_dir = d.scholar.default_import_dir;
            }
        }
        self.changed(cx);
        let next = self.settings.clone();
        self.sync(&next, window, cx);
    }
}

impl Render for Preferences {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.settings.theme.palette;
        let scale = TypeScale::from_ui(self.settings.interface_font_size);
        let sidebar_scroll = window
            .use_keyed_state("preferences-sidebar-scroll", cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let is_searching = !self.search_query.trim().is_empty();
        let search_results = if is_searching {
            filter_entries(&self.search_query)
        } else {
            Vec::new()
        };
        if !search_results.is_empty() && self.search_active_index >= search_results.len() {
            self.search_active_index = search_results.len() - 1;
        }

        let nav_item = |id: &'static str,
                        tab: PreferencesTab,
                        active: bool,
                        cx: &mut Context<Self>| {
            div()
                .id(id)
                .min_w_0()
                .h(px(34.))
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .px(SPACING.inset)
                .rounded(RADIUS.control)
                .cursor_pointer()
                .text_size(scale.base)
                .when(active, |s| s.font_medium().text_color(rgb(palette.text)))
                .when(!active, |s| {
                    s.text_color(rgb(palette.muted))
                        .hover(|h| h.bg(rgb(palette.hover)).text_color(rgb(palette.text)))
                        .active(|a| a.bg(rgb(palette.pressed)))
                })
                .child(crate::ui::icon(tab.icon()).size(px(15.)).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(tab.label().get()),
                )
                .on_click(cx.listener(move |panel, _, _, cx| {
                    panel.switch_tab(tab, cx);
                }))
        };

        let search_box = div()
            .h(px(34.))
            .px(SPACING.inset)
            .rounded(RADIUS.control)
            .bg(palette.settings_card_bg())
            .border_1()
            .border_color(palette.subtle_border())
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .child(
                crate::ui::icon(IconName::Search)
                    .size(px(14.))
                    .text_color(rgb(palette.muted))
                    .flex_shrink_0(),
            )
            .child(
                div().flex_1().min_w_0().child(
                    gpui_kit::component::input::Input::new(&self.search_input)
                        .appearance(false)
                        .text_size(scale.base),
                ),
            )
            .when(is_searching, |box_el| {
                box_el.child(
                    div()
                        .id("clear-settings-search")
                        .w(px(18.))
                        .h(px(18.))
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_color(rgb(palette.muted))
                        .hover(|s| s.bg(rgb(palette.hover)).text_color(rgb(palette.text)))
                        .child(crate::ui::icon(IconName::X).size(px(11.)))
                        .on_click(cx.listener(|panel, _, window, cx| {
                            panel.clear_search(window, cx);
                        })),
                )
            })
            .when(!is_searching, |box_el| {
                box_el.child(kbd_cap("/", palette, scale))
            });

        let sidebar_body = if is_searching {
            if search_results.is_empty() {
                div()
                    .px(SPACING.inline)
                    .py(SPACING.section)
                    .text_center()
                    .text_size(scale.sub)
                    .text_color(rgb(palette.muted))
                    .child(p::SEARCH_EMPTY.get())
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .children(search_results.iter().enumerate().map(|(idx, &entry)| {
                        let active = idx == self.search_active_index;
                        div()
                            .id(SharedString::from(format!("search-hit-{}", entry.id)))
                            .px(SPACING.inset)
                            .py(SPACING.stack_tight)
                            .rounded(RADIUS.control)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .when(active, |el| el.bg(rgb(palette.hover)))
                            .when(!active, |el| el.hover(|h| h.bg(rgb(palette.hover))))
                            .child(
                                crate::ui::icon(entry.tab.icon())
                                    .size(px(14.))
                                    .text_color(rgb(palette.muted))
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(scale.base)
                                            .font_medium()
                                            .text_color(rgb(palette.text))
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .child(entry.title.get()),
                                    )
                                    .child(
                                        div()
                                            .text_size(scale.group)
                                            .text_color(rgb(palette.muted))
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .child(entry.tab.label().get()),
                                    ),
                            )
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                panel.jump_to_search_entry(entry, cx);
                            }))
                    }))
                    .into_any_element()
            }
        } else {
            div()
                .relative()
                .flex()
                .flex_col()
                .gap(SPACING.group_tight)
                .children(NAV_GROUPS.iter().map(|(heading, tabs)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACING.inline_tight)
                        .child(
                            div()
                                .px(SPACING.inset)
                                .pb(SPACING.inline_tight)
                                .text_size(scale.group)
                                .font_medium()
                                .text_color(rgb(palette.muted))
                                .child(heading.get()),
                        )
                        .children(tabs.iter().map(|&tab| {
                            let id = match tab {
                                PreferencesTab::General => "pref-tab-general",
                                PreferencesTab::Theme => "pref-tab-theme",
                                PreferencesTab::Fonts => "pref-tab-fonts",
                                PreferencesTab::Editor => "pref-tab-editor",
                                PreferencesTab::Terminal => "pref-tab-terminal",
                                PreferencesTab::Shortcuts => "pref-tab-shortcuts",
                                PreferencesTab::Api => "pref-tab-api",
                            };
                            nav_item(id, tab, self.tab == tab, cx)
                        }))
                }))
                .into_any_element()
        };

        let body = match self.tab {
            PreferencesTab::General => self.render_general(scale, cx),
            PreferencesTab::Theme => self.render_theme(scale, window.bounds().size.width, cx),
            PreferencesTab::Fonts => self.render_fonts(scale, cx),
            PreferencesTab::Editor => self.render_editor(scale, cx),
            PreferencesTab::Terminal => self.render_terminal(scale, cx),
            PreferencesTab::Shortcuts => self.render_shortcuts(scale, cx),
            PreferencesTab::Api => self.render_api(scale, cx),
        };
        let body = div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .items_stretch()
            .child(body)
            .into_any_element();

        let can_restore = self.current_tab_has_changes();
        let top_bar = div()
            .h(px(48.))
            .flex_shrink_0()
            .px(SPACING.group)
            .rounded_tr(RADIUS.dialog)
            .border_b_1()
            .border_color(palette.divider())
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.stack)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .text_size(scale.base)
                    .child(
                        div()
                            .text_color(rgb(palette.muted))
                            .child(p::SETTINGS_TITLE.get()),
                    )
                    .child(
                        crate::ui::icon(IconName::ChevronRight)
                            .size(px(14.))
                            .text_color(rgb(palette.muted)),
                    )
                    .child(
                        div()
                            .font_medium()
                            .text_color(rgb(palette.text))
                            .child(self.tab.label().get()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .id("restore-page-defaults")
                            .h(px(30.))
                            .px(SPACING.inset)
                            .rounded(RADIUS.control)
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .text_size(scale.base)
                            .when(can_restore, |btn| {
                                btn.cursor_pointer()
                                    .text_color(rgb(palette.muted))
                                    .hover(|s| s.bg(rgb(palette.hover)).text_color(rgb(palette.text)))
                                    .active(|s| s.bg(rgb(palette.pressed)))
                                    .on_click(cx.listener(|panel, _, window, cx| {
                                        panel.reset_current_tab(window, cx);
                                    }))
                            })
                            .when(!can_restore, |btn| {
                                btn.text_color(rgb(palette.muted)).opacity(0.42)
                            })
                            .child(crate::ui::icon(IconName::RotateCcw).size(px(13.)))
                            .child(p::RESTORE_PAGE_DEFAULTS.get()),
                    )
                    .child(
                        crate::ui::control("close-preferences", IconName::Close)
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(ClosePreferences);
                            })),
                    ),
            );

        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|panel, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.to_ascii_lowercase();
                if let Some(id) = panel.recording {
                    cx.stop_propagation();
                    if matches!(
                        key.as_str(),
                        "control" | "ctrl" | "shift" | "alt" | "meta" | "super" | "win"
                    ) {
                        return;
                    }
                    if key == "escape"
                        && !event.keystroke.modifiers.control
                        && !event.keystroke.modifiers.alt
                        && !event.keystroke.modifiers.shift
                    {
                        panel.recording = None;
                        cx.notify();
                        return;
                    }
                    let mut parts = Vec::new();
                    if event.keystroke.modifiers.control || event.keystroke.modifiers.platform {
                        parts.push("ctrl".to_owned());
                    }
                    if event.keystroke.modifiers.alt {
                        parts.push("alt".to_owned());
                    }
                    if event.keystroke.modifiers.shift {
                        parts.push("shift".to_owned());
                    }
                    parts.push(key);
                    let combo = parts.join("-");
                    panel.settings.keybindings.insert(id.to_owned(), combo);
                    panel.recording = None;
                    panel.changed(cx);
                    return;
                }

                let is_find = key == "f"
                    && (event.keystroke.modifiers.control || event.keystroke.modifiers.platform)
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.shift;
                let is_slash = key == "/"
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.shift
                    && !panel.search_input.focus_handle(cx).is_focused(window)
                    && !panel.shortcut_filter.focus_handle(cx).is_focused(window);

                if is_find || is_slash {
                    cx.stop_propagation();
                    panel.search_input.update(cx, |input, cx| input.focus(window, cx));
                    return;
                }

                if !panel.search_query.trim().is_empty() {
                    let results = filter_entries(&panel.search_query);
                    if key == "down" && !results.is_empty() {
                        cx.stop_propagation();
                        panel.search_active_index = (panel.search_active_index + 1) % results.len();
                        cx.notify();
                        return;
                    }
                    if key == "up" && !results.is_empty() {
                        cx.stop_propagation();
                        panel.search_active_index =
                            (panel.search_active_index + results.len() - 1) % results.len();
                        cx.notify();
                        return;
                    }
                }

                if key == "escape"
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.shift
                {
                    cx.stop_propagation();
                    if !panel.search_query.trim().is_empty() {
                        panel.clear_search(window, cx);
                    } else {
                        cx.emit(ClosePreferences);
                    }
                }
            }))
            .flex()
            .size_full()
            .rounded(RADIUS.dialog)
            .font_family(crate::ui::sans_font(&self.settings.interface_font))
            .text_size(scale.base)
            .text_color(rgb(palette.text))
            .child(
                // Left sidebar navigation (corner-matched to the outer dialog radius)
                div()
                    .w(px(216.))
                    .h_full()
                    .flex_shrink_0()
                    .rounded_tl(RADIUS.dialog)
                    .rounded_bl(RADIUS.dialog)
                    .bg(palette.settings_sidebar_bg())
                    .border_r_1()
                    .border_color(palette.divider())
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .p(SPACING.inset)
                            .pb(SPACING.inset_compact)
                            .child(search_box),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("preferences-sidebar-scroll")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&sidebar_scroll)
                                    .child(
                                        div()
                                            .pl(SPACING.inset)
                                            .pr(px(16.))
                                            .pt(SPACING.inline_tight)
                                            .pb(SPACING.inset_surface)
                                            .child(sidebar_body),
                                    ),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .child(crate::ui::scrollbar_vertical(&sidebar_scroll)),
                            ),
                    ),
            )
            .child(
                // Right main content column (crisp paper surface contrasting with the tinted sidebar)
                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .min_h_0()
                    .rounded_tr(RADIUS.dialog)
                    .rounded_br(RADIUS.dialog)
                    .bg(rgb(palette.surface))
                    .flex()
                    .flex_col()
                    .child(top_bar)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .rounded_br(RADIUS.dialog)
                            .child(
                                div()
                                    .id("preferences-scroll-viewport")
                                    .size_full()
                                    .min_h_0()
                                    .min_w_0()
                                    .rounded_br(RADIUS.dialog)
                                    .track_scroll(&self.content_scroll)
                                    .overflow_y_scroll()
                                    .child(
                                        div()
                                            .w_full()
                                            .max_w(px(700.))
                                            .mx_auto()
                                            .px(SPACING.group)
                                            .pt(SPACING.group)
                                            .pb(SPACING.page)
                                            .flex()
                                            .flex_col()
                                            .gap(SPACING.group_tight)
                                            .child(body)
                                            .children(self.error.iter().map(|error| {
                                                div()
                                                    .px(SPACING.inset_surface)
                                                    .py(SPACING.stack)
                                                    .rounded(RADIUS.card)
                                                    .bg(palette.danger_surface())
                                                    .text_size(scale.sub)
                                                    .text_color(rgb(palette.danger))
                                                    .child(error.clone())
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .child(crate::ui::scrollbar_vertical(&self.content_scroll)),
                            ),
                    ),
            )
            .when_some(self.render_theme_delete_confirmation(window, cx), |root, confirmation| {
                root.child(confirmation)
            })
    }
}

pub(super) fn format_line_height(value: f32) -> String {
    let s = format!("{:.3}", value);
    let s = s.trim_end_matches('0');
    if s.ends_with('.') {
        format!("{s}0")
    } else {
        s.to_owned()
    }
}

pub(super) fn parse_line_height(raw: &str) -> Option<f32> {
    let value = raw.trim().parse::<f32>().ok()?;
    if value.is_finite() {
        Some(value.clamp(
            crate::model::MARKDOWN_LINE_HEIGHT_MIN,
            crate::model::MARKDOWN_LINE_HEIGHT_MAX,
        ))
    } else {
        None
    }
}

pub(super) fn step_line_height(current: f32, delta: f32) -> f32 {
    let stepped = ((current + delta) * 1000.0).round() / 1000.0;
    stepped.clamp(
        crate::model::MARKDOWN_LINE_HEIGHT_MIN,
        crate::model::MARKDOWN_LINE_HEIGHT_MAX,
    )
}
