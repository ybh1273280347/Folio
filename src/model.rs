use crate::i18n::{BiText, Locale, preferences as pref_i18n};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
    path::PathBuf,
};

pub(crate) const DEFAULT_SANS_FONT: &str = "Segoe UI";
const DEFAULT_MONOSPACE_FONT: &str = "Consolas";
pub(crate) const BACKDROP_OPACITY: RangeInclusive<u8> = 0..=100;
pub(crate) const INTERFACE_FONT_SIZE: RangeInclusive<u8> = 11..=20;
pub(crate) const BODY_FONT_SIZE: RangeInclusive<u8> = 11..=26;
pub(crate) const TERMINAL_FONT_SIZE: RangeInclusive<u8> = 10..=32;
pub(crate) const TERMINAL_PANEL_WIDTH: RangeInclusive<f32> = 280. ..=1600.;
pub(crate) const LATIN_FONT_SCALE: RangeInclusive<f32> = 0.8..=1.4;
pub(crate) const CODE_FONT_SCALE: RangeInclusive<f32> = 0.5..=1.5;
pub(crate) const MARKDOWN_LINE_HEIGHT_MIN: f32 = 1.0;
pub(crate) const MARKDOWN_LINE_HEIGHT_MAX: f32 = 5.0;
pub(crate) const MATH_FONT_SCALE: RangeInclusive<f32> = 0.5..=3.;

pub(crate) fn adjust_body_font_size(size: u8, delta: i16) -> u8 {
    (i16::from(size) + delta)
        .clamp(i16::from(*BODY_FONT_SIZE.start()), i16::from(*BODY_FONT_SIZE.end())) as u8
}

pub(crate) fn sans_family(family: &str) -> &str {
    let family = family.trim();
    if family.is_empty() { DEFAULT_SANS_FONT } else { family }
}

pub(crate) fn monospace_family(family: &str) -> &str {
    if family.is_empty() { DEFAULT_MONOSPACE_FONT } else { family }
}

#[derive(Clone, Copy, Debug)]
pub struct ShortcutDef {
    pub id: &'static str,
    pub category: BiText,
    pub label: BiText,
    pub default_key: &'static str,
}

pub const SHORTCUT_DEFS: &[ShortcutDef] = &[
    ShortcutDef {
        id: "save",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_SAVE,
        default_key: "ctrl-s",
    },
    ShortcutDef {
        id: "save_all",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_SAVE_ALL,
        default_key: "ctrl-alt-s",
    },
    ShortcutDef {
        id: "open_project",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_OPEN_PROJECT,
        default_key: "ctrl-o",
    },
    ShortcutDef {
        id: "open_file",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_OPEN_FILE,
        default_key: "ctrl-shift-o",
    },
    ShortcutDef {
        id: "compile",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_COMPILE,
        default_key: "ctrl-enter",
    },
    ShortcutDef {
        id: "synctex_forward",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_SYNCTEX_FORWARD,
        default_key: "ctrl-shift-j",
    },
    ShortcutDef {
        id: "latex_find_refs",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_LATEX_FIND_REFS,
        default_key: "shift-f12",
    },
    ShortcutDef {
        id: "latex_rename",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_LATEX_RENAME,
        default_key: "f2",
    },
    ShortcutDef {
        id: "latex_inline_math",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_LATEX_INLINE_MATH,
        default_key: "ctrl-shift-m",
    },
    ShortcutDef {
        id: "toggle_sidebar",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_TOGGLE_SIDEBAR,
        default_key: "ctrl-\\",
    },
    ShortcutDef {
        id: "find_file",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_FIND_FILE,
        default_key: "ctrl-p",
    },
    ShortcutDef {
        id: "toggle_ai",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_TOGGLE_AI,
        default_key: "ctrl-shift-a",
    },
    ShortcutDef {
        id: "ask_ai",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_ASK_AI,
        default_key: "ctrl-shift-l",
    },
    ShortcutDef {
        id: "toggle_terminal",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_TOGGLE_TERMINAL,
        default_key: "ctrl-`",
    },
    ShortcutDef {
        id: "toggle_zen",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_TOGGLE_ZEN,
        default_key: "f11",
    },
    ShortcutDef {
        id: "close_tab",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_CLOSE_TAB,
        default_key: "ctrl-w",
    },
    ShortcutDef {
        id: "toggle_source",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_TOGGLE_SOURCE,
        default_key: "ctrl-/",
    },
    ShortcutDef {
        id: "md_bold",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_BOLD,
        default_key: "ctrl-b",
    },
    ShortcutDef {
        id: "md_italic",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_ITALIC,
        default_key: "ctrl-i",
    },
    ShortcutDef {
        id: "md_underline",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_UNDERLINE,
        default_key: "ctrl-u",
    },
    ShortcutDef {
        id: "md_strikethrough",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_STRIKETHROUGH,
        default_key: "ctrl-shift-s",
    },
    ShortcutDef {
        id: "md_code",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_CODE,
        default_key: "ctrl-e",
    },
    ShortcutDef {
        id: "md_highlight",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_HIGHLIGHT,
        default_key: "ctrl-shift-h",
    },
    ShortcutDef {
        id: "md_link",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_LINK,
        default_key: "ctrl-k",
    },
    ShortcutDef {
        id: "md_find",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_FIND,
        default_key: "ctrl-f",
    },
];

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Xelatex,
    Pdflatex,
    Lualatex,
}

impl Default for Engine {
    fn default() -> Self {
        Self::Xelatex
    }
}

impl Engine {
    pub fn display_name(self) -> &'static str {
        self.to_latex_core().display_name()
    }

    pub fn to_latex_core(self) -> folio_latex_core::LatexEngine {
        match self {
            Self::Xelatex => folio_latex_core::LatexEngine::Xelatex,
            Self::Pdflatex => folio_latex_core::LatexEngine::Pdflatex,
            Self::Lualatex => folio_latex_core::LatexEngine::Lualatex,
        }
    }

    pub fn from_latex_core(engine: folio_latex_core::LatexEngine) -> Self {
        match engine {
            folio_latex_core::LatexEngine::Xelatex => Self::Xelatex,
            folio_latex_core::LatexEngine::Pdflatex => Self::Pdflatex,
            folio_latex_core::LatexEngine::Lualatex => Self::Lualatex,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub main_file: String,
    pub engine: Engine,
    #[serde(default)]
    pub shell_escape: bool,
    #[serde(default)]
    pub document_engines: BTreeMap<String, Engine>,
}

impl Project {
    pub fn root_path(&self) -> std::path::PathBuf {
        std::path::PathBuf::from(&self.folder)
    }

    /// Engine for `target` (normalized forward-slash relative path), falling back to project default.
    pub fn effective_engine(&self, target: &str) -> Engine {
        let key = target.trim().replace('\\', "/");
        self.document_engines
            .get(&key)
            .copied()
            .unwrap_or(self.engine)
    }

    /// Remember an engine choice for a specific main TeX file and keep the project default in sync
    /// when `target` is the project's primary `main_file`.
    pub fn set_document_engine(&mut self, target: &str, engine: Engine) {
        let key = target.trim().replace('\\', "/");
        if !key.is_empty() {
            self.document_engines.insert(key.clone(), engine);
        }
        if key.is_empty() || key == self.main_file.trim().replace('\\', "/") {
            self.engine = engine;
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectConfig {
    pub projects: Vec<Project>,
    pub active_id: Option<String>,
    #[serde(default)]
    pub active_workspace: Option<WorkspaceLocation>,
    #[serde(default)]
    pub recent_project_ids: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum WorkspaceLocation {
    Default,
    Project(String),
    LooseFiles,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSession {
    pub tabs: Vec<String>,
    pub active: String,
    pub reading_panes: Vec<String>,
    #[serde(default)]
    pub collapsed_folders: Option<BTreeSet<String>>,
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            projects: Vec::new(),
            active_id: None,
            active_workspace: None,
            recent_project_ids: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum MathFont {
    #[default]
    StixTwo,
    LatinModern,
    TexGyrePagella,
}
impl MathFont {
    pub const ALL: [Self; 3] = [Self::StixTwo, Self::LatinModern, Self::TexGyrePagella];
    pub fn family(self) -> &'static str {
        match self {
            Self::StixTwo => "STIX Two Math",
            Self::LatinModern => "Latin Modern Math",
            Self::TexGyrePagella => "TeX Gyre Pagella Math",
        }
    }
    pub fn filename(self) -> &'static str {
        match self {
            Self::StixTwo => "STIXTwoMath-Regular.otf",
            Self::LatinModern => "latinmodern-math.otf",
            Self::TexGyrePagella => "texgyrepagella-math.otf",
        }
    }
}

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

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "mode", content = "value")]
pub enum MarkdownLineHeight {
    Standard,
    #[default]
    Relaxed,
    Custom(f32),
}

impl MarkdownLineHeight {
    pub const fn ratio(self) -> Option<f32> {
        match self {
            Self::Standard => None,
            Self::Relaxed => Some(crate::ui::MD_LINE_HEIGHT_RATIO),
            Self::Custom(value) => Some(value),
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

pub const MAX_TEXT_COLOR_PRESETS: usize = 10;

pub const DEFAULT_TEXT_COLOR_PRESETS: &[&str] = &[
    "#dc2626", // Red
    "#ea580c", // Orange
    "#16a34a", // Green
    "#0d9488", // Teal
    "#2563eb", // Blue
    "#7c3aed", // Purple
];

pub fn default_text_color_presets() -> Vec<String> {
    DEFAULT_TEXT_COLOR_PRESETS
        .iter()
        .map(|hex| (*hex).to_owned())
        .collect()
}

pub fn normalize_hex_color(raw: &str) -> Option<String> {
    let hex = raw.trim().strip_prefix('#').unwrap_or_else(|| raw.trim());
    let expanded = match hex.len() {
        3 => {
            let mut chars = hex.chars();
            let (r, g, b) = (chars.next()?, chars.next()?, chars.next()?);
            if !r.is_ascii_hexdigit() || !g.is_ascii_hexdigit() || !b.is_ascii_hexdigit() {
                return None;
            }
            format!("{r}{r}{g}{g}{b}{b}")
        }
        6 => {
            if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            hex.to_owned()
        }
        _ => return None,
    };
    Some(format!("#{}", expanded.to_ascii_lowercase()))
}

pub fn parse_rgb_hex(raw: &str) -> Option<u32> {
    let normalized = normalize_hex_color(raw)?;
    u32::from_str_radix(&normalized[1..], 16).ok()
}

pub fn sanitize_text_color_presets(list: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in list {
        if let Some(normalized) = normalize_hex_color(&item)
            && !out.contains(&normalized)
        {
            out.push(normalized);
            if out.len() >= MAX_TEXT_COLOR_PRESETS {
                break;
            }
        }
    }
    out
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct AppSettings {
    /// Interface language (Simplified Chinese or English).
    pub locale: Locale,
    /// Themes store colors only; typography and layout remain independent settings.
    pub theme: crate::theme::ThemeSettings,
    /// A local image path enables the workspace backdrop.
    pub background_image: Option<PathBuf>,
    /// Opacity of the image layer, as a percentage from 0 to 100.
    pub background_image_opacity: u8,
    pub interface_font: String,
    pub editor_font: String,
    pub markdown_font: String,
    pub ai_font: String,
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
            interface_font, editor_font, markdown_font, ai_font, cjk_fallback_font, latin_font_scale,
            inline_code_font, block_code_font, inline_code_scale, block_code_scale,
            interface_font_size, editor_font_size, markdown_font_size, ai_font_size,
            math_scale, inline_math_scale, math_font, line_width_limited, markdown_line_height,
            internal_link_open_target, tool_execution_view, show_line_numbers, recycle_unused_documents,
            pdf_default_two_page,
            terminal.shell, terminal.args, terminal.font_family, terminal.font_size, terminal.panel_width,
            translate, ai, rag, keybindings, text_color_presets,
        );
    }

    /// Keep persisted display values and live edits inside the same control ranges.
    /// Keep fractional values between steps, including the default fenced-code ratio.
    pub(crate) fn normalize_display(&mut self) {
        self.background_image_opacity = self.background_image_opacity.min(*BACKDROP_OPACITY.end());
        self.interface_font_size = self.interface_font_size.clamp(*INTERFACE_FONT_SIZE.start(), *INTERFACE_FONT_SIZE.end());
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
                crate::ui::MD_LINE_HEIGHT_RATIO
            };
        }
        for family in [
            &mut self.interface_font, &mut self.editor_font, &mut self.markdown_font,
            &mut self.ai_font, &mut self.cjk_fallback_font, &mut self.inline_code_font,
            &mut self.block_code_font, &mut self.terminal.font_family,
        ] {
            let trimmed = family.trim();
            if trimmed.len() != family.len() {
                *family = trimmed.to_owned();
            }
        }
    }

    pub fn key_for(&self, id: &str) -> String {
        if let Some(custom) = self.keybindings.get(id).filter(|k| !k.trim().is_empty()) {
            return custom.clone();
        }
        SHORTCUT_DEFS
            .iter()
            .find(|def| def.id == id)
            .map(|def| def.default_key.to_owned())
            .unwrap_or_default()
    }

    pub fn format_key_badge(raw: &str) -> String {
        raw.split('-')
            .filter(|part| !part.is_empty())
            .map(|part| match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => "Ctrl".to_owned(),
                "alt" => "Alt".to_owned(),
                "shift" => "Shift".to_owned(),
                "cmd" | "super" | "win" => "Win".to_owned(),
                "enter" => "Enter".to_owned(),
                "escape" | "esc" => "Esc".to_owned(),
                "backspace" => "Backspace".to_owned(),
                "delete" => "Del".to_owned(),
                "space" => "Space".to_owned(),
                "\\" => "\\".to_owned(),
                "/" => "/".to_owned(),
                other => other.to_ascii_uppercase(),
            })
            .collect::<Vec<_>>()
            .join(" + ")
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            locale: Locale::default(),
            theme: crate::theme::ThemeSettings::default(),
            background_image: None,
            background_image_opacity: 35,
            interface_font: String::new(),
            editor_font: String::new(),
            markdown_font: String::new(),
            ai_font: String::new(),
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
            keybindings: BTreeMap::new(),
            text_color_presets: default_text_color_presets(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_color_normalization_and_parsing() {
        assert_eq!(normalize_hex_color("DC2626").as_deref(), Some("#dc2626"));
        assert_eq!(normalize_hex_color(" #f0a ").as_deref(), Some("#ff00aa"));
        assert_eq!(normalize_hex_color("#12345"), None);
        assert_eq!(normalize_hex_color("#zzzzzz"), None);
        assert_eq!(parse_rgb_hex("#2563EB"), Some(0x2563eb));
    }

    #[test]
    fn preset_sanitization_dedups_and_enforces_cap() {
        let input: Vec<String> = (0..15)
            .map(|i| format!("#{i:02x}1122"))
            .chain(["invalid".to_owned(), "#001122".to_owned()])
            .collect();
        let sanitized = sanitize_text_color_presets(input);
        assert_eq!(sanitized.len(), MAX_TEXT_COLOR_PRESETS);
        assert_eq!(sanitized[0], "#001122");
        assert_eq!(sanitized[MAX_TEXT_COLOR_PRESETS - 1], "#091122");
    }

    #[test]
    fn missing_presets_in_json_use_defaults() {
        let settings: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.text_color_presets, default_text_color_presets());
    }
}

