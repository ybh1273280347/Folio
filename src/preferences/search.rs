//! Searchable settings catalog with scroll targets for instant navigation.

use super::PreferencesTab;
use crate::i18n::{BiText, preferences as p};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AdvancedFoldKind {
    Typography,
    Terminal,
    Rag,
}

#[derive(Clone, Copy)]
pub(super) struct SearchEntry {
    pub id: &'static str,
    pub tab: PreferencesTab,
    pub fold: Option<AdvancedFoldKind>,
    pub scroll_hint_px: f32,
    pub title: BiText,
    pub keywords: &'static str,
}

pub(super) const SEARCH_ENTRIES: &[SearchEntry] = &[
    // General
    SearchEntry {
        id: "locale",
        tab: PreferencesTab::General,
        fold: None,
        scroll_hint_px: 0.,
        title: p::LANGUAGE_LABEL,
        keywords: "language locale zh en chinese english 语言 中文 英文",
    },
    SearchEntry {
        id: "internal-link-target",
        tab: PreferencesTab::General,
        fold: None,
        scroll_hint_px: 120.,
        title: p::INTERNAL_LINK_TARGET,
        keywords: "link split pane editor wikilink 链接 分屏 跳转 双向链接",
    },
    SearchEntry {
        id: "extra-text-extensions",
        tab: PreferencesTab::General,
        fold: None,
        scroll_hint_px: 220.,
        title: p::EXTRA_TEXT_EXTENSIONS,
        keywords: "extension whitelist plain text file 扩展名 白名单 纯文本",
    },
    // Theme & Backdrop
    SearchEntry {
        id: "theme-presets",
        tab: PreferencesTab::Theme,
        fold: None,
        scroll_hint_px: 0.,
        title: p::SECTION_THEME_PRESETS,
        keywords: "theme color dark light palette custom 主题 配色 浅色 深色 调色板",
    },
    SearchEntry {
        id: "background-image",
        tab: PreferencesTab::Theme,
        fold: None,
        scroll_hint_px: 280.,
        title: p::BACKGROUND_IMAGE,
        keywords: "wallpaper backdrop image opacity 背景图 壁纸 不透明度",
    },
    // Typography
    SearchEntry {
        id: "font-interface",
        tab: PreferencesTab::Fonts,
        fold: None,
        scroll_hint_px: 0.,
        title: p::FONT_INTERFACE,
        keywords: "interface ui font size 界面 字体 字号",
    },
    SearchEntry {
        id: "font-markdown",
        tab: PreferencesTab::Fonts,
        fold: None,
        scroll_hint_px: 60.,
        title: p::FONT_MARKDOWN,
        keywords: "markdown prose preview font size 正文 预览 字体 字号",
    },
    SearchEntry {
        id: "font-ai",
        tab: PreferencesTab::Fonts,
        fold: None,
        scroll_hint_px: 130.,
        title: p::FONT_AI,
        keywords: "ai chat panel font size 对话 字体 字号",
    },
    SearchEntry {
        id: "font-editor",
        tab: PreferencesTab::Fonts,
        fold: None,
        scroll_hint_px: 200.,
        title: p::FONT_EDITOR,
        keywords: "source code editor latex mono font size 源码 编辑器 字体",
    },
    SearchEntry {
        id: "font-code-inline",
        tab: PreferencesTab::Fonts,
        fold: None,
        scroll_hint_px: 380.,
        title: p::INLINE_CODE_FONT,
        keywords: "inline code font scale 行内代码 字体 比例",
    },
    SearchEntry {
        id: "font-code-block",
        tab: PreferencesTab::Fonts,
        fold: None,
        scroll_hint_px: 450.,
        title: p::BLOCK_CODE_FONT,
        keywords: "block code font scale 代码块 字体 比例",
    },
    SearchEntry {
        id: "font-math",
        tab: PreferencesTab::Fonts,
        fold: Some(AdvancedFoldKind::Typography),
        scroll_hint_px: 640.,
        title: p::MATH_FONT_LABEL,
        keywords: "math equation latex formula scale 数学 公式 字体 比例",
    },
    SearchEntry {
        id: "font-cjk-fallback",
        tab: PreferencesTab::Fonts,
        fold: Some(AdvancedFoldKind::Typography),
        scroll_hint_px: 780.,
        title: p::CJK_FALLBACK_LABEL,
        keywords: "cjk fallback chinese scale 回退 中文字体 比例",
    },
    // Editor
    SearchEntry {
        id: "show-line-numbers",
        tab: PreferencesTab::Editor,
        fold: None,
        scroll_hint_px: 0.,
        title: p::SHOW_LINE_NUMBERS,
        keywords: "line numbers gutter source 行号",
    },
    SearchEntry {
        id: "smooth-caret",
        tab: PreferencesTab::Editor,
        fold: None,
        scroll_hint_px: 40.,
        title: p::SMOOTH_CARET,
        keywords: "smooth caret cursor animation 光标 流畅 动画",
    },
    SearchEntry {
        id: "limit-line-width",
        tab: PreferencesTab::Editor,
        fold: None,
        scroll_hint_px: 140.,
        title: p::LIMIT_LINE_WIDTH,
        keywords: "line width reading column max width 行宽 居中 阅读",
    },
    SearchEntry {
        id: "line-height",
        tab: PreferencesTab::Editor,
        fold: None,
        scroll_hint_px: 200.,
        title: p::LINE_HEIGHT_LABEL,
        keywords: "line height spacing standard relaxed custom 行高 行距",
    },
    // Terminal
    SearchEntry {
        id: "font-terminal",
        tab: PreferencesTab::Terminal,
        fold: None,
        scroll_hint_px: 0.,
        title: p::FONT_TERMINAL,
        keywords: "terminal monospace font size 终端 等宽 字体",
    },
    SearchEntry {
        id: "terminal-panel-width",
        tab: PreferencesTab::Terminal,
        fold: None,
        scroll_hint_px: 100.,
        title: p::TERMINAL_PANEL_WIDTH,
        keywords: "terminal width drawer panel 终端 宽度 面板",
    },
    SearchEntry {
        id: "terminal-shell",
        tab: PreferencesTab::Terminal,
        fold: Some(AdvancedFoldKind::Terminal),
        scroll_hint_px: 260.,
        title: p::TERMINAL_SHELL,
        keywords: "shell powershell pwsh cmd bash command 命令",
    },
    SearchEntry {
        id: "terminal-args",
        tab: PreferencesTab::Terminal,
        fold: Some(AdvancedFoldKind::Terminal),
        scroll_hint_px: 340.,
        title: p::TERMINAL_ARGS,
        keywords: "args arguments launch flags 启动参数 参数",
    },
    // Shortcuts
    SearchEntry {
        id: "shortcuts",
        tab: PreferencesTab::Shortcuts,
        fold: None,
        scroll_hint_px: 0.,
        title: p::NAV_SHORTCUTS,
        keywords: "keybinding hotkey shortcut bind 快捷键 按键 绑定",
    },
    // AI & Services
    SearchEntry {
        id: "tool-execution-view",
        tab: PreferencesTab::Api,
        fold: None,
        scroll_hint_px: 0.,
        title: p::TOOL_EXECUTION_VIEW,
        keywords: "tool call execution minimal standard detailed 工具 执行 视图",
    },
    SearchEntry {
        id: "ai-service",
        tab: PreferencesTab::Api,
        fold: None,
        scroll_hint_px: 60.,
        title: p::AI_SERVICE_TITLE,
        keywords: "ai magpie gateway base url model exa qianfan 网关 模型 密钥",
    },
    SearchEntry {
        id: "rag-ocr",
        tab: PreferencesTab::Api,
        fold: None,
        scroll_hint_px: 340.,
        title: p::RAG_SERVICE_TITLE,
        keywords: "rag ocr paddleocr knowledge base 知识库 精修 检索",
    },
    SearchEntry {
        id: "rag-advanced",
        tab: PreferencesTab::Api,
        fold: Some(AdvancedFoldKind::Rag),
        scroll_hint_px: 480.,
        title: p::RAG_AUTO_MANAGE,
        keywords: "llama-server embed rerank gguf url 向量 重排 本地模型",
    },
    SearchEntry {
        id: "translate-service",
        tab: PreferencesTab::Api,
        fold: None,
        scroll_hint_px: 660.,
        title: p::TRANSLATE_SERVICE_TITLE,
        keywords: "translate google baidu app id api key 翻译 百度 谷歌",
    },
];

pub(super) fn filter_entries(query: &str) -> Vec<&'static SearchEntry> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let tokens: Vec<&str> = q.split_whitespace().collect();
    SEARCH_ENTRIES
        .iter()
        .filter(|entry| {
            let zh = entry.title.zh.to_ascii_lowercase();
            let en = entry.title.en.to_ascii_lowercase();
            let kw = entry.keywords.to_ascii_lowercase();
            let tab_zh = entry.tab.label().zh.to_ascii_lowercase();
            let tab_en = entry.tab.label().en.to_ascii_lowercase();
            tokens.iter().all(|tok| {
                zh.contains(tok)
                    || en.contains(tok)
                    || kw.contains(tok)
                    || tab_zh.contains(tok)
                    || tab_en.contains(tok)
            })
        })
        .collect()
}
