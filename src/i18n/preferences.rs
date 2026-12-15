use super::{BiText, Locale, locale};

pub const SETTINGS_TITLE: BiText = BiText::new("设置", "Settings");

// Sidebar navigation groups & items
pub const NAV_GROUP_GENERAL: BiText = BiText::new("通用与外观", "General & Appearance");
pub const NAV_GROUP_WORKSPACE: BiText = BiText::new("工作区与编辑", "Workspace & Editing");
pub const NAV_GROUP_SERVICES: BiText = BiText::new("智能与服务", "AI & Services");

pub const NAV_GENERAL: BiText = BiText::new("通用", "General");
pub const NAV_THEME: BiText = BiText::new("主题与背景", "Theme & Backdrop");
pub const NAV_FONTS: BiText = BiText::new("字体与排版", "Typography");
pub const NAV_EDITOR: BiText = BiText::new("编辑器", "Editor");
pub const NAV_TERMINAL: BiText = BiText::new("终端", "Terminal");
pub const NAV_SHORTCUTS: BiText = BiText::new("快捷键", "Shortcuts");
pub const NAV_API: BiText = BiText::new("AI 与服务", "AI & Services");

// Search & common chrome
pub const SEARCH_PLACEHOLDER: BiText = BiText::new("搜索设置", "Search");
pub const SEARCH_EMPTY: BiText = BiText::new("未找到匹配的设置项", "No settings found");
pub const RESTORE_PAGE_DEFAULTS: BiText = BiText::new("恢复默认", "Restore defaults");
pub const ADVANCED_SECTION: BiText = BiText::new("高级设置", "Advanced");

// General section
pub const SECTION_GENERAL_APP: BiText = BiText::new("应用与语言", "Application & Language");
pub const SECTION_GENERAL_FILES: BiText = BiText::new("导航与文件", "Navigation & Files");
pub const LANGUAGE_LABEL: BiText = BiText::new("界面语言", "Interface Language");
pub const LANGUAGE_DESC: BiText = BiText::new("切换界面显示语言，立即生效。", "Switch the interface display language immediately.");
pub const INTERNAL_LINK_TARGET: BiText = BiText::new("内部链接跳转位置", "Internal Link Target");
pub const INTERNAL_LINK_TARGET_DESC: BiText = BiText::new("点击文档内的双向链接或相对路径链接时的默认打开位置。", "Default pane when opening internal document links.");
pub const TARGET_MAIN_EDITOR: BiText = BiText::new("主编辑区", "Main Editor");
pub const TARGET_SPLIT_PANE: BiText = BiText::new("右侧分屏", "Right Split Pane");
pub const EXTRA_TEXT_EXTENSIONS: BiText = BiText::new("额外文本文件白名单", "Extra Text File Extensions");
pub const EXTRA_TEXT_EXTENSIONS_DESC: BiText = BiText::new("允许直接在编辑器中以纯文本打开的自定义扩展名。", "Additional file extensions treated as plain text in the editor.");
pub const EXTRA_TEXT_EXTENSIONS_PLACEHOLDER: BiText = BiText::new(
    "例如：vue, svelte, zig, wgsl（逗号或空格分隔）",
    "e.g. vue, svelte, zig, wgsl (comma or space separated)",
);

// Theme & Backdrop section
pub const SECTION_THEME_PRESETS: BiText = BiText::new("颜色主题", "Color Themes");
pub const SECTION_THEME_PRESETS_DESC: BiText = BiText::new("选择内置或已保存的主题配色，或展开自定义调色板。", "Choose a built-in or saved palette, or customize individual colors.");
pub const SECTION_BACKDROP: BiText = BiText::new("背景图", "Backdrop Image");
pub const THEME_LIGHT_SUBTITLE: BiText = BiText::new("内置浅色", "Built-in light");
pub const THEME_DARK_SUBTITLE: BiText = BiText::new("内置深色", "Built-in dark");
pub const THEME_CUSTOM_SUBTITLE: BiText = BiText::new("已保存主题", "Saved theme");
pub const THEME_UNSAVED_HINT: BiText = BiText::new("当前有未保存的配色修改", "Unsaved color edits");
pub const PALETTE_GROUP_SURFACES: BiText = BiText::new("画布与表面", "Surfaces");
pub const PALETTE_GROUP_INK: BiText = BiText::new("文字与边框", "Ink & Borders");
pub const PALETTE_GROUP_INTERACTION: BiText = BiText::new("交互与强调", "Interaction & Accent");
pub const THEME_NAME_PLACEHOLDER: BiText = BiText::new("输入主题名称以保存", "Theme name");
pub const EDIT_COLORS: BiText = BiText::new("自定义配色", "Customize Colors");
pub const COLLAPSE_COLORS: BiText = BiText::new("收起配色", "Hide Colors");
pub const SAVE_THEME: BiText = BiText::new("保存主题", "Save Theme");
pub const DELETE_THEME: BiText = BiText::new("删除主题", "Delete Theme");
pub const BACKGROUND_IMAGE: BiText = BiText::new("工作区背景图", "Workspace Background Image");
pub const BACKGROUND_IMAGE_DESC: BiText = BiText::new("在画布底层叠加柔和的自定义图片。", "Overlay a subtle custom image behind the workspace canvas.");
pub const CHOOSE_IMAGE: BiText = BiText::new("选择图片", "Choose Image");
pub const CHOOSE_BACKGROUND_TITLE: BiText = BiText::new("选择背景图", "Choose Background Image");
pub const IMAGE_FILTER: BiText = BiText::new("图片", "Images");
pub const REMOVE_IMAGE: BiText = BiText::new("移除", "Remove");
pub const IMAGE_OPACITY: BiText = BiText::new("图片不透明度", "Image Opacity");
pub const IMAGE_OPACITY_DESC: BiText = BiText::new("数值越低越柔和，避免干扰正文阅读。", "Lower values keep document text crisp and readable.");
pub const ERR_THEME_NAME_EMPTY: BiText = BiText::new("请为主题填写名称。", "Please enter a theme name.");
pub const ERR_THEME_NAME_RESERVED: BiText = BiText::new("请填写主题名称。", "Please enter a valid theme name.");

pub const COLOR_BACKGROUND: BiText = BiText::new("背景", "Background");
pub const COLOR_SURFACE: BiText = BiText::new("画布与弹窗", "Surface & Popover");
pub const COLOR_TEXT: BiText = BiText::new("正文与界面文字", "Body & UI Text");
pub const COLOR_MUTED: BiText = BiText::new("次要文字", "Muted Text");
pub const COLOR_BORDER: BiText = BiText::new("边框与分隔线", "Border & Divider");
pub const COLOR_HOVER: BiText = BiText::new("悬停背景", "Hover Background");
pub const COLOR_PRESSED: BiText = BiText::new("按下背景", "Pressed Background");
pub const COLOR_ACCENT: BiText = BiText::new("强调色", "Accent");
pub const COLOR_ON_ACCENT: BiText = BiText::new("强调色上的文字", "Text on Accent");
pub const COLOR_CODE: BiText = BiText::new("代码背景", "Code Background");
pub const COLOR_TERMINAL: BiText = BiText::new("终端背景", "Terminal Background");
pub const COLOR_SELECTION: BiText = BiText::new("选中背景", "Selection Background");
pub const COLOR_DANGER: BiText = BiText::new("错误与删除", "Danger & Error");

// Fonts & Typography section
pub const SYSTEM_DEFAULT: BiText = BiText::new("系统默认", "System Default");
pub const DEFAULT_MONOSPACE: BiText = BiText::new("默认等宽字体", "Default Monospace");
pub const SECTION_SURFACE_FONTS: BiText = BiText::new("各区域字体", "Surface Fonts");
pub const SECTION_SURFACE_FONTS_DESC: BiText = BiText::new("分别为界面、阅读、AI 对话、源码编辑器与终端设置字体和字号。", "Configure font families and sizes across each workspace area.");
pub const FONT_INTERFACE: BiText = BiText::new("界面字体", "Interface");
pub const FONT_INTERFACE_DESC: BiText = BiText::new("侧栏、标签页、菜单与弹窗文字。", "Sidebars, tabs, menus, and dialogs.");
pub const FONT_MARKDOWN: BiText = BiText::new("Markdown 正文", "Markdown Preview");
pub const FONT_MARKDOWN_DESC: BiText = BiText::new("所见即所得正文与阅读分栏排版。", "WYSIWYG document prose and reading split.");
pub const FONT_AI: BiText = BiText::new("AI 面板", "AI Panel");
pub const FONT_AI_DESC: BiText = BiText::new("AI 对话消息与输入框文字。", "AI conversation messages and composer.");
pub const FONT_EDITOR: BiText = BiText::new("源码编辑器", "Source Editor");
pub const FONT_EDITOR_DESC: BiText = BiText::new("LaTeX、Markdown 源码与代码文件。", "LaTeX, Markdown source, and code files.");
pub const FONT_TERMINAL: BiText = BiText::new("终端字体", "Terminal");
pub const FONT_TERMINAL_DESC: BiText = BiText::new("内置终端所使用的等宽字体与字号。", "Monospace family and size for the built-in terminal.");
pub const EDITOR_FONT_SAMPLE: BiText = BiText::new(
    "\\section{Introduction} % 中文注释",
    "\\section{Introduction} % Sample comment",
);
pub const SECTION_SHARED_TYPOGRAPHY: BiText = BiText::new("代码、公式与回退", "Code, Math & Fallback");
pub const SECTION_SHARED_TYPOGRAPHY_DESC: BiText = BiText::new("Markdown 与 AI 面板共享的代码块、数学公式及中文字体回退策略。", "Shared code, math, and CJK fallback settings for Markdown and AI.");
pub const INLINE_CODE_FONT: BiText = BiText::new("行内代码字体", "Inline Code Font");
pub const INLINE_CODE_DESC: BiText = BiText::new("正文与 AI 回复中反引号包裹的行内代码。", "Inline code spans inside Markdown and AI replies.");
pub const BLOCK_CODE_FONT: BiText = BiText::new("代码块字体", "Code Block Font");
pub const BLOCK_CODE_DESC: BiText = BiText::new("围栏代码块与语法高亮区域的等宽字体。", "Fenced code blocks and syntax-highlighted snippets.");
pub const MARKDOWN_FONT_SAMPLE: BiText = BiText::new(
    "调用 `merge(39, 61)` 合并两个结点。\n\n```rust\nlet root = merge(39, 61);\n```",
    "Call `merge(39, 61)` to join two nodes.\n\n```rust\nlet root = merge(39, 61);\n```",
);
pub const MATH_FONT_LABEL: BiText = BiText::new("数学字体", "Math Font");
pub const MATH_FONT_DESC: BiText = BiText::new("用于行内与块级公式排版的数学字体。", "Typeface used for inline and display equations.");
pub const INLINE_MATH_SCALE: BiText = BiText::new("行内公式比例", "Inline Math Scale");
pub const BLOCK_MATH_SCALE: BiText = BiText::new("块级公式比例", "Display Math Scale");
pub const CJK_FALLBACK_LABEL: BiText = BiText::new("中文字体回退", "CJK Fallback Font");
pub const CJK_FALLBACK_DESC: BiText = BiText::new("西文字体缺少中文字符时回退使用的字体。", "Fallback font used when the primary family lacks CJK glyphs.");
pub const FALLBACK_FONT_SAMPLE: BiText = BiText::new("Aa 中文字体预览", "Aa CJK & Latin Font Preview");

// Editor section
pub const SECTION_EDITOR_BEHAVIOR: BiText = BiText::new("编辑体验", "Editing Experience");
pub const SECTION_EDITOR_LAYOUT: BiText = BiText::new("阅读与行高", "Reading & Line Height");
pub const SHOW_LINE_NUMBERS: BiText = BiText::new("显示行号", "Show Line Numbers");
pub const SHOW_LINE_NUMBERS_DESC: BiText = BiText::new("在源码编辑器左侧显示行号边栏。", "Display line numbers in the source editor gutter.");
pub const SMOOTH_CARET: BiText = BiText::new("打字光标流畅滑动", "Smooth Typing Caret");
pub const SMOOTH_CARET_DESC: BiText = BiText::new("输入与移动光标时启用平滑过渡动效。", "Animate caret movement smoothly while typing.");
pub const LIMIT_LINE_WIDTH: BiText = BiText::new("限制正文行宽", "Limit Reading Line Width");
pub const LIMIT_LINE_WIDTH_DESC: BiText = BiText::new("居中限制长文档最大行宽，提升长文阅读舒适度。", "Constrain maximum prose line width for comfortable reading.");
pub const LINE_HEIGHT_LABEL: BiText = BiText::new("行高模式", "Line Height");
pub const LINE_HEIGHT_DESC: BiText = BiText::new("调整 Markdown 正文的垂直行距。", "Control vertical spacing between lines in Markdown.");
pub const LINE_HEIGHT_STANDARD: BiText = BiText::new("标准", "Standard");
pub const LINE_HEIGHT_RELAXED: BiText = BiText::new("宽松", "Relaxed");
pub const LINE_HEIGHT_CUSTOM: BiText = BiText::new("自定义", "Custom");
pub const LINE_HEIGHT_CUSTOM_LABEL: BiText = BiText::new("自定义行高倍数", "Custom Line Height");
pub const LINE_HEIGHT_CUSTOM_DESC: BiText = BiText::new("支持 1.0 及以上任意倍数，可微调步进。", "Custom multiplier (1.0 or higher).");
pub const LINE_HEIGHT_PREVIEW_TEXT: BiText = BiText::new(
    "行高决定了长文阅读的呼吸节奏。适当增加行距可以让中英文混排和行内公式在屏幕上更加舒展易读，减少连续阅读时的视觉疲劳。",
    "Line height shapes the breathing rhythm of long-form reading. Balanced spacing keeps mixed prose and inline math crisp and effortless to scan.",
);

// Terminal section
pub const SECTION_TERMINAL_DISPLAY: BiText = BiText::new("外观与尺寸", "Display & Layout");
pub const TERMINAL_PANEL_WIDTH: BiText = BiText::new("默认面板宽度", "Default Panel Width");
pub const TERMINAL_PANEL_WIDTH_DESC: BiText = BiText::new("右侧展开终端面板时的默认宽度。", "Default width when opening the terminal drawer.");
pub const TERMINAL_SHELL: BiText = BiText::new("Shell 命令", "Shell Command");
pub const TERMINAL_SHELL_DESC: BiText = BiText::new("留空时自动检测系统 PowerShell。", "Leave blank to auto-detect PowerShell.");
pub const TERMINAL_SHELL_PLACEHOLDER: BiText = BiText::new("自动使用 PowerShell", "Auto-detect PowerShell");
pub const TERMINAL_ARGS: BiText = BiText::new("启动参数", "Launch Arguments");
pub const TERMINAL_ARGS_DESC: BiText = BiText::new("每行一个独立进程参数，原样保留空格与引号。", "One argument per line; spaces and quotes are preserved literally.");

// AI & Services section
pub const AI_SERVICE_TITLE: BiText = BiText::new("AI 服务（Magpie 网关）", "AI Service (Magpie Gateway)");
pub const AI_SERVICE_DESC: BiText = BiText::new("配置模型网关、标题模型、工具视图与联网搜索密钥。", "Configure gateway URL, title model, tool display, and search keys.");
pub const TOOL_EXECUTION_VIEW: BiText = BiText::new("工具执行视图", "Tool Execution View");
pub const TOOL_EXECUTION_VIEW_DESC: BiText = BiText::new("控制 AI 对话中工具调用详情的展开程度。", "Control how much detail tool calls show in AI chat.");
pub const TOOL_VIEW_MINIMAL: BiText = BiText::new("极简", "Minimal");
pub const TOOL_VIEW_STANDARD: BiText = BiText::new("标准", "Standard");
pub const TOOL_VIEW_DETAILED: BiText = BiText::new("详细", "Detailed");
pub const CONFIGURED: BiText = BiText::new("已配置", "Configured");
pub const ENTER_ADDRESS: BiText = BiText::new("请填写地址", "Enter URL");
pub const TITLE_MODEL_ID: BiText = BiText::new("标题模型 ID", "Title Model ID");
pub const QIANFAN_API_KEY: BiText = BiText::new("千帆 API Key", "Qianfan API Key");
pub const QIANFAN_PLACEHOLDER: BiText = BiText::new("百度千帆 API Key", "Baidu Qianfan API Key");
pub const TRANSLATE_SERVICE_TITLE: BiText = BiText::new("翻译服务", "Translation Services");
pub const TRANSLATE_SERVICE_DESC: BiText = BiText::new("划词翻译与双语对照使用的后端服务。", "Translation backends for inline selection and bilingual view.");
pub const GOOGLE_TRANSLATE_TITLE: BiText = BiText::new("Google 翻译", "Google Translate");
pub const GOOGLE_TRANSLATE_DESC: BiText = BiText::new("开箱即用，无需额外密钥。", "Ready out of the box with no key required.");
pub const ZERO_CONFIG: BiText = BiText::new("免配置", "Ready");
pub const BAIDU_TRANSLATE_TITLE: BiText = BiText::new("百度翻译", "Baidu Translate");
pub const KEY_REQUIRED: BiText = BiText::new("需配置密钥", "Key Required");
pub const BAIDU_APP_ID_PLACEHOLDER: BiText = BiText::new("填写百度翻译 APP ID", "Enter Baidu Translate APP ID");
pub const BAIDU_API_KEY_PLACEHOLDER: BiText = BiText::new("填写百度翻译密钥（API Key）", "Enter Baidu Translate API Key");
pub const API_KEY_SECRET_LABEL: BiText = BiText::new("API Key（密钥）", "API Key");
pub const RAG_SERVICE_TITLE: BiText = BiText::new("本地知识库（RAG）与 PaddleOCR", "Local Knowledge Base (RAG) & PaddleOCR");
pub const RAG_SERVICE_DESC: BiText = BiText::new("管理 PDF 精修 OCR 凭据与本地向量检索服务。", "Manage PDF OCR credentials and local embedding/rerank servers.");
pub const RAG_OCR_PLACEHOLDER: BiText = BiText::new(
    "可选：留空时自动复用 PaddleOCR MCP Token",
    "Optional: auto-reuses PaddleOCR MCP Token when blank",
);
pub const RAG_AUTO_MANAGE: BiText = BiText::new("自动托管 llama-server", "Auto-manage llama-server");
pub const RAG_AUTO_MANAGE_DESC: BiText = BiText::new("检索时按需拉起，空闲后自动释放内存。", "Start on demand and idle-reap to save memory.");

// Shortcuts section
pub const SHORTCUTS_HINT: BiText = BiText::new("点击任意键帽开始录制，按 Esc 取消。", "Click any shortcut badge to rebind, or press Esc to cancel.");
pub const SHORTCUTS_FILTER_PLACEHOLDER: BiText = BiText::new("筛选快捷键或动作名称…", "Filter shortcuts or actions…");
pub const SHORTCUTS_EMPTY: BiText = BiText::new("没有匹配的快捷键", "No matching shortcuts");
pub const PRESS_SHORTCUT_PROMPT: BiText = BiText::new("按下快捷键… (Esc取消)", "Press keys… (Esc)");

pub fn shortcut_conflict(other: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("与「{other}」冲突"),
        Locale::En => format!("Conflicts with \"{other}\""),
    }
}

pub const CAT_WORKSPACE: BiText = BiText::new("工作区与全局", "Workspace & Global");
pub const CAT_MARKDOWN: BiText = BiText::new("Markdown 编辑", "Markdown Editing");

pub const SC_SAVE: BiText = BiText::new("保存当前文件", "Save current file");
pub const SC_SAVE_ALL: BiText = BiText::new("保存全部文件", "Save all files");
pub const SC_OPEN_PROJECT: BiText = BiText::new("打开本地项目", "Open local project");
pub const SC_OPEN_FILE: BiText = BiText::new("打开本地文件", "Open local file");
pub const SC_COMPILE: BiText = BiText::new("编译文档", "Compile document");
pub const SC_TOGGLE_SIDEBAR: BiText = BiText::new("显示 / 隐藏左侧栏", "Toggle left sidebar");
pub const SC_FIND_FILE: BiText = BiText::new("查找项目文件", "Find project file");
pub const SC_TOGGLE_AI: BiText = BiText::new("打开 / 收起 AI 助手", "Toggle AI Assistant");
pub const SC_ASK_AI: BiText = BiText::new("发送选中内容 / 文件到 AI 助手", "Ask AI (Selection / File)");
pub const SC_TOGGLE_TERMINAL: BiText = BiText::new("打开 / 收起终端", "Toggle Terminal");
pub const SC_TOGGLE_ZEN: BiText = BiText::new("进入 / 退出 Zen 模式", "Toggle Zen Mode");
pub const SC_CLOSE_TAB: BiText = BiText::new("关闭当前标签页", "Close current tab");
pub const SC_TOGGLE_SOURCE: BiText = BiText::new("切换源码 / 所见即所得", "Toggle Source / WYSIWYG");
pub const SC_MD_BOLD: BiText = BiText::new("加粗", "Bold");
pub const SC_MD_ITALIC: BiText = BiText::new("斜体", "Italic");
pub const SC_MD_UNDERLINE: BiText = BiText::new("下划线", "Underline");
pub const SC_MD_STRIKETHROUGH: BiText = BiText::new("删除线", "Strikethrough");
pub const SC_MD_CODE: BiText = BiText::new("行内代码", "Inline code");
pub const SC_MD_HIGHLIGHT: BiText = BiText::new("荧光笔高亮", "Highlight");
pub const SC_MD_LINK: BiText = BiText::new("插入 / 编辑链接", "Insert / edit link");
pub const SC_MD_FIND: BiText = BiText::new("文档内查找", "Find in document");
