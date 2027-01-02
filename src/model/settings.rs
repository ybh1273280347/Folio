use super::appearance::*;
use super::theme::ThemeSettings;
use crate::i18n::Locale;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

/// Persisted terminal launch and display preferences; live sessions stay runtime-only.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct TerminalSettings {
    /// Empty selects the automatic PowerShell shell.
    pub shell: String,
    /// Process arguments, passed individually without shell-style string splitting.
    pub args: Vec<String>,
    /// Font family used to render terminal cells.
    pub font_family: String,
    /// Terminal font size in pixels.
    pub font_size: u8,
    /// Preferred terminal panel width in pixels.
    pub panel_width: f32,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            shell: String::new(),
            args: vec!["-NoLogo".into()],
            font_family: DEFAULT_MONOSPACE_FONT.into(),
            font_size: 14,
            panel_width: 420.,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum InternalLinkOpenTarget {
    #[default]
    MainEditor,
    SplitPane,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ToolExecutionView {
    Minimal,
    #[default]
    Standard,
    Detailed,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct TranslateSettings {
    pub baidu_app_id: String,
    pub baidu_api_key: String,
}

impl Default for TranslateSettings {
    fn default() -> Self {
        Self {
            baidu_app_id: "20261115002718243".into(),
            baidu_api_key: "7hcEk72SGfFqfKQBXQgg".into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct AiSettings {
    pub base_url: String,
    #[serde(default = "default_title_model")]
    pub title_model_id: String,
    #[serde(default)]
    pub exa_api_key: String,
    #[serde(default)]
    pub baidu_qianfan_api_key: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct RagConfig {
    pub embed_url: String,
    pub embed_model: String,
    pub embed_dim: usize,
    pub rerank_url: String,
    pub rerank_model: String,
    pub server_bin: String,
    pub embed_model_path: String,
    pub rerank_model_path: String,
    pub auto_manage_server: bool,
    pub idle_release_secs: u64,
    pub paddleocr_token: String,
}

impl Default for RagConfig {
    fn default() -> Self {
        Self {
            embed_url: "http://127.0.0.1:18101".to_owned(),
            embed_model: "Qwen3-Embedding-0.6B".to_owned(),
            embed_dim: 1024,
            rerank_url: "http://127.0.0.1:18102".to_owned(),
            rerank_model: "Qwen3-Reranker-0.6B".to_owned(),
            server_bin: String::new(),
            embed_model_path: String::new(),
            rerank_model_path: String::new(),
            auto_manage_server: true,
            idle_release_secs: 300,
            paddleocr_token: String::new(),
        }
    }
}

fn default_title_model() -> String { "workbuddy-ai/hy4flash-free".into() }

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:3425".into(),
            title_model_id: default_title_model(),
            exa_api_key: String::new(),
            baidu_qianfan_api_key: String::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct ScholarSettings {
    pub s2_api_key: String,
    /// Project-relative directory for imported PDFs and LaTeX source bundles.
    pub default_import_dir: String,
    /// Optional local path to arXiv OAI metadata JSONL snapshot for cold-start import.
    pub snapshot_path: String,
}

impl Default for ScholarSettings {
    fn default() -> Self {
        Self {
            s2_api_key: String::new(),
            default_import_dir: "papers".to_owned(),
            snapshot_path: String::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct AppSettings {
    /// Interface language (Simplified Chinese or English).
    pub locale: Locale,
    /// Themes store colors only; typography and layout remain independent settings.
    pub theme: ThemeSettings,
    /// A local image path enables the workspace backdrop.
    pub background_image: Option<PathBuf>,
    /// Opacity of the image layer, as a percentage from 0 to 100.
    pub background_image_opacity: u8,
    pub interface_font: String,
    pub editor_font: String,
    pub markdown_font: String,
    pub ai_font: String,
    /// Custom hand-drawn font for Canvas and Card Notes. Empty uses the default Excalifont + Xiaolai pair.
    pub handwritten_font: String,
    /// Default project-relative folder for newly created `.card.md` card notes.
    pub cards_directory: String,
    /// Whether sticky card notes render with the configured hand-drawn font.
    pub card_use_handwritten_font: bool,
    /// Shared glyph fallback. Empty lets the platform choose fallback faces.
    pub cjk_fallback_font: String,
    /// Scale Latin text relative to the base size. Retired cjkFontScale values do not carry over.
    pub latin_font_scale: f32,
    /// Empty selects the renderer's default monospace family.
    pub inline_code_font: String,
    /// Empty keeps the renderer's default monospace family for fenced code blocks.
    pub block_code_font: String,
    /// Inline code size relative to the body size of the current surface.
    pub inline_code_scale: f32,
    /// Fenced code size relative to the body size of the current surface.
    pub block_code_scale: f32,
    pub interface_font_size: u8,
    pub editor_font_size: u8,
    pub markdown_font_size: u8,
    pub ai_font_size: u8,
    pub markdown_font_weight: u16,
    pub ai_font_weight: u16,
    pub math_scale: f32,
    pub inline_math_scale: f32,
    pub math_font: MathFont,
    pub line_width_limited: bool,
    pub markdown_line_height: MarkdownLineHeight,
    pub internal_link_open_target: InternalLinkOpenTarget,
    pub tool_execution_view: ToolExecutionView,
    /// Shared by TeX and Markdown source editors; rendered Markdown has no source-line gutter.
    pub show_line_numbers: bool,
    pub recycle_unused_documents: bool,
    /// Open directly opened PDF documents in two-page spread mode by default.
    pub pdf_default_two_page: bool,
    pub editor_ratio: f32,
    pub sidebar_open: bool,
    pub sidebar_width: f32,
    pub log_width: f32,
    /// User-configurable terminal launch and display settings.
    pub terminal: TerminalSettings,
    pub translate: TranslateSettings,
    pub ai: AiSettings,
    pub rag: RagConfig,
    pub scholar: ScholarSettings,
    pub keybindings: BTreeMap<String, String>,
    /// User-editable foreground text color presets for the Markdown floating toolbar.
    pub text_color_presets: Vec<String>,
}

impl AppSettings {
    /// Apply only edited preferences, leaving window layout and unrelated edits intact.
    pub(crate) fn apply_preferences(&mut self, previous: &Self, next: &Self) {
        macro_rules! merge {
            ($($($field:ident).+),+ $(,)?) => {
                $(if previous.$($field).+ != next.$($field).+ {
                    self.$($field).+.clone_from(&next.$($field).+);
                })+
            };
        }
        merge!(
            locale, theme, background_image, background_image_opacity,
            interface_font, editor_font, markdown_font, ai_font,
            handwritten_font, cards_directory, card_use_handwritten_font,
            cjk_fallback_font, latin_font_scale,
            inline_code_font, block_code_font, inline_code_scale, block_code_scale,
            interface_font_size, editor_font_size, markdown_font_size, ai_font_size,
            markdown_font_weight, ai_font_weight,
            math_scale, inline_math_scale, math_font, line_width_limited, markdown_line_height,
            internal_link_open_target, tool_execution_view, show_line_numbers, recycle_unused_documents,
            pdf_default_two_page,
            terminal.shell, terminal.args, terminal.font_family, terminal.font_size, terminal.panel_width,
            translate, ai, rag, scholar, keybindings, text_color_presets,
        );
    }

    /// Keep persisted display values and live edits inside the same control ranges.
    /// Keep fractional values between steps, including the default fenced-code ratio.
    pub(crate) fn normalize_display(&mut self) {
        self.background_image_opacity = self.background_image_opacity.min(*BACKDROP_OPACITY.end());
        self.interface_font_size = self.interface_font_size.clamp(*INTERFACE_FONT_SIZE.start(), *INTERFACE_FONT_SIZE.end());
        for weight in [&mut self.markdown_font_weight, &mut self.ai_font_weight] {
            *weight = (*weight).clamp(*BODY_WEIGHT.start(), *BODY_WEIGHT.end()) / WEIGHT_STEP * WEIGHT_STEP;
        }
        for size in [&mut self.editor_font_size, &mut self.markdown_font_size, &mut self.ai_font_size] {
            *size = (*size).clamp(*BODY_FONT_SIZE.start(), *BODY_FONT_SIZE.end());
        }
        self.terminal.font_size = self.terminal.font_size.clamp(*TERMINAL_FONT_SIZE.start(), *TERMINAL_FONT_SIZE.end());
        self.terminal.panel_width = self.terminal.panel_width.clamp(*TERMINAL_PANEL_WIDTH.start(), *TERMINAL_PANEL_WIDTH.end());
        self.latin_font_scale = self.latin_font_scale.clamp(*LATIN_FONT_SCALE.start(), *LATIN_FONT_SCALE.end());
        self.inline_code_scale = self.inline_code_scale.clamp(*CODE_FONT_SCALE.start(), *CODE_FONT_SCALE.end());
        self.block_code_scale = self.block_code_scale.clamp(*CODE_FONT_SCALE.start(), *CODE_FONT_SCALE.end());
        self.math_scale = self.math_scale.clamp(*MATH_FONT_SCALE.start(), *MATH_FONT_SCALE.end());
        self.inline_math_scale = self.inline_math_scale.clamp(*MATH_FONT_SCALE.start(), *MATH_FONT_SCALE.end());
        if let MarkdownLineHeight::Custom(value) = &mut self.markdown_line_height {
            *value = if value.is_finite() {
                value.clamp(MARKDOWN_LINE_HEIGHT_MIN, MARKDOWN_LINE_HEIGHT_MAX)
            } else {
                MD_LINE_HEIGHT_RATIO
            };
        }
        for family in [
            &mut self.interface_font, &mut self.editor_font, &mut self.markdown_font,
            &mut self.ai_font, &mut self.handwritten_font, &mut self.cjk_fallback_font,
            &mut self.inline_code_font, &mut self.block_code_font, &mut self.terminal.font_family,
        ] {
            let trimmed = family.trim();
            if trimmed.len() != family.len() {
                *family = trimmed.to_owned();
            }
        }
        let cleaned_cards_dir = self
            .cards_directory
            .trim()
            .replace('\\', "/")
            .trim_matches('/')
            .to_owned();
        self.cards_directory = if cleaned_cards_dir.is_empty() {
            "Cards".to_owned()
        } else {
            cleaned_cards_dir
        };
        let cleaned_scholar_dir = self
            .scholar
            .default_import_dir
            .trim()
            .replace('\\', "/")
            .trim_matches('/')
            .to_owned();
        self.scholar.default_import_dir = if cleaned_scholar_dir.is_empty() {
            "papers".to_owned()
        } else {
            cleaned_scholar_dir
        };
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            locale: Locale::default(),
            theme: ThemeSettings::default(),
            background_image: None,
            background_image_opacity: 35,
            interface_font: String::new(),
            editor_font: String::new(),
            markdown_font: String::new(),
            ai_font: String::new(),
            handwritten_font: String::new(),
            cards_directory: "Cards".to_owned(),
            card_use_handwritten_font: true,
            cjk_fallback_font: String::new(),
            latin_font_scale: 1.0,
            inline_code_font: String::new(),
            block_code_font: String::new(),
            inline_code_scale: 0.875,
            block_code_scale: 13. / 14.,
            interface_font_size: 14,
            editor_font_size: 14,
            markdown_font_size: 14,
            ai_font_size: 14,
            markdown_font_weight: *BODY_WEIGHT.start(),
            ai_font_weight: *BODY_WEIGHT.start(),
            math_scale: 1.7,
            inline_math_scale: 1.,
            math_font: MathFont::StixTwo,
            line_width_limited: true,
            markdown_line_height: MarkdownLineHeight::Relaxed,
            internal_link_open_target: InternalLinkOpenTarget::MainEditor,
            tool_execution_view: ToolExecutionView::default(),
            show_line_numbers: false,
            recycle_unused_documents: true,
            pdf_default_two_page: false,
            editor_ratio: 0.5,
            sidebar_open: true,
            sidebar_width: 240.,
            log_width: 360.,
            terminal: TerminalSettings::default(),
            translate: TranslateSettings::default(),
            ai: AiSettings::default(),
            rag: RagConfig::default(),
            scholar: ScholarSettings::default(),
            keybindings: BTreeMap::new(),
            text_color_presets: default_text_color_presets(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_presets_in_json_use_defaults() {
        let settings: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.text_color_presets, default_text_color_presets());
    }
}
