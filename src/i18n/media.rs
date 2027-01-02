use super::{BiText, Locale, locale};
use std::path::Path;

// Translate popover (src/translate/popover.rs)
pub const TRANSLATE_TITLE: BiText = BiText::new("翻译", "Translate");
pub const OCR_TITLE: BiText = BiText::new("识别文字", "Recognize text");
pub const OCR_LOADING: BiText = BiText::new("正在识别文字…", "Recognizing text…");
pub const OCR_EMPTY: BiText = BiText::new("未识别到文字", "No text detected");
pub const TRANSLATE_LOADING: BiText = BiText::new("正在翻译…", "Translating…");
pub const TRANSLATE_COPIED: BiText = BiText::new("已复制译文", "Translation copied");
pub const TRANSLATE_COPY: BiText = BiText::new("复制译文", "Copy translation");
pub const TRANSLATE_CLOSE_ESC: BiText = BiText::new("关闭 (Esc)", "Close (Esc)");
pub const PROVIDER_GOOGLE: BiText = BiText::new("Google 翻译", "Google Translate");
pub const PROVIDER_BAIDU: BiText = BiText::new("百度翻译", "Baidu Translate");
pub const ERR_BAIDU_NO_KEYS: BiText = BiText::new(
    "请在 设置 → API 服务 中填写百度翻译 APP ID 与密钥",
    "Please enter Baidu Translate APP ID and API Key in Settings → API Services",
);
pub const ERR_GOOGLE_FORMAT: BiText = BiText::new("Google 翻译返回格式异常", "Unexpected Google Translate response format");
pub const ERR_NO_TRANSLATION: BiText = BiText::new("未获取到有效译文", "No valid translation returned");
pub const ERR_BAIDU_NO_TRANSLATION: BiText = BiText::new("百度翻译未返回有效译文", "Baidu Translate returned no valid translation");
pub const PROVIDER_BAIDU_SHORT: BiText = BiText::new("百度", "Baidu");

pub fn http_init_session(provider: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("初始化 {provider} WinHTTP 会话失败"),
        Locale::En => format!("Failed to initialize {provider} WinHTTP session"),
    }
}
pub fn http_connect(provider: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("连接 {provider} 失败"),
        Locale::En => format!("Failed to connect to {provider}"),
    }
}
pub fn http_open_req(provider: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("创建 {provider} 请求失败"),
        Locale::En => format!("Failed to create {provider} request"),
    }
}
pub fn http_send_req(provider: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("请求 {provider} 失败（网络超时或未通）"),
        Locale::En => format!("Request to {provider} failed (timeout or unreachable)"),
    }
}
pub fn http_recv_timeout(provider: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("接收 {provider} 响应超时"),
        Locale::En => format!("Timed out receiving response from {provider}"),
    }
}
pub fn http_rate_limit(provider: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("{provider} 请求过于频繁 (HTTP 429)"),
        Locale::En => format!("{provider} rate limit exceeded (HTTP 429)"),
    }
}
pub fn http_status(provider: &str, status: u32) -> String {
    match locale() {
        Locale::ZhCn => format!("{provider} 返回状态码 HTTP {status}"),
        Locale::En => format!("{provider} returned HTTP {status}"),
    }
}
pub fn http_read_err(provider: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("读取 {provider} 响应出错"),
        Locale::En => format!("Failed to read {provider} response"),
    }
}
pub fn http_too_large(provider: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("{provider} 响应体积过大"),
        Locale::En => format!("{provider} response too large"),
    }
}
pub fn http_invalid_utf8(provider: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("{provider} 响应不是有效的 UTF-8 文本"),
        Locale::En => format!("{provider} response is not valid UTF-8"),
    }
}
#[cfg(not(windows))]
pub fn curl_invoke_failed(provider: &str, err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("调用 curl 请求 {provider} 失败：{err}"),
        Locale::En => format!("Failed to invoke curl for {provider}: {err}"),
    }
}
#[cfg(not(windows))]
pub fn curl_req_failed(provider: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("请求 {provider} 失败"),
        Locale::En => format!("Request to {provider} failed"),
    }
}

pub fn translate_auto_arrow(target: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("自动 → {target}"),
        Locale::En => format!("Auto → {target}"),
    }
}
pub fn lang_name(code: &str) -> String {
    match (locale(), code.to_ascii_lowercase().as_str()) {
        (Locale::ZhCn, "zh-cn" | "zh" | "zh-hans") => "中文".to_owned(),
        (Locale::ZhCn, "zh-tw" | "zh-hant" | "cht") => "繁中".to_owned(),
        (Locale::ZhCn, "en") => "英语".to_owned(),
        (Locale::ZhCn, "ja" | "jp") => "日语".to_owned(),
        (Locale::ZhCn, "ko" | "kor") => "韩语".to_owned(),
        (Locale::ZhCn, "fr" | "fra") => "法语".to_owned(),
        (Locale::ZhCn, "de") => "德语".to_owned(),
        (Locale::ZhCn, "es" | "spa") => "西语".to_owned(),
        (Locale::ZhCn, "ru") => "俄语".to_owned(),
        (Locale::ZhCn, "la") => "拉丁语".to_owned(),

        (Locale::En, "zh-cn" | "zh" | "zh-hans") => "Chinese".to_owned(),
        (Locale::En, "zh-tw" | "zh-hant" | "cht") => "Trad. Chinese".to_owned(),
        (Locale::En, "en") => "English".to_owned(),
        (Locale::En, "ja" | "jp") => "Japanese".to_owned(),
        (Locale::En, "ko" | "kor") => "Korean".to_owned(),
        (Locale::En, "fr" | "fra") => "French".to_owned(),
        (Locale::En, "de") => "German".to_owned(),
        (Locale::En, "es" | "spa") => "Spanish".to_owned(),
        (Locale::En, "ru") => "Russian".to_owned(),
        (Locale::En, "la") => "Latin".to_owned(),
        (_, other) => other.to_owned(),
    }
}
pub fn err_google_and_baidu(google_err: &str, baidu_err: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("{google_err}；百度备用也失败：{baidu_err}"),
        Locale::En => format!("{google_err}; Baidu fallback failed: {baidu_err}"),
    }
}
pub fn err_parse_google(e: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("解析 Google 翻译响应失败：{e}"),
        Locale::En => format!("Failed to parse Google Translate response: {e}"),
    }
}
pub fn err_parse_baidu(e: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("解析百度翻译响应失败：{e}"),
        Locale::En => format!("Failed to parse Baidu Translate response: {e}"),
    }
}
pub fn err_baidu_code(code: &str, msg: &str) -> String {
    let detail = match (locale(), code) {
        (Locale::ZhCn, "52001") => "请求超时",
        (Locale::ZhCn, "52002") => "百度服务系统错误",
        (Locale::ZhCn, "52003") => "未授权用户，请检查 APP ID 是否正确及是否已开通通用文本翻译",
        (Locale::ZhCn, "54001") => "签名错误，请检查 APP ID 与密钥是否匹配",
        (Locale::ZhCn, "54003") => "访问频率受限，请稍后再试",
        (Locale::ZhCn, "54004") => "百度翻译账户余额不足",
        (Locale::ZhCn, "54005") => "请求文本过长",
        (Locale::ZhCn, "58000") => "客户端 IP 非法（如设置了 IP 白名单）",
        (Locale::En, "52001") => "Request timed out",
        (Locale::En, "52002") => "Baidu service system error",
        (Locale::En, "52003") => "Unauthorized user; check APP ID and General Text Translation access",
        (Locale::En, "54001") => "Signature error; verify APP ID and API Key match",
        (Locale::En, "54003") => "Rate limit exceeded; try again later",
        (Locale::En, "54004") => "Insufficient Baidu Translate account balance",
        (Locale::En, "54005") => "Query text too long",
        (Locale::En, "58000") => "Invalid client IP (check IP allowlist)",
        _ => msg,
    };
    match locale() {
        Locale::ZhCn => format!("百度翻译错误 ({code})：{detail}"),
        Locale::En => format!("Baidu Translate error ({code}): {detail}"),
    }
}

// PDF viewer & annotations (src/pdf/)
pub const PDF_ANN_PLACEHOLDER: BiText = BiText::new("输入 PDF 批注内容（回车保存）…", "Enter PDF annotation (Enter to save)…");
pub const PDF_CLEAR_HIGHLIGHT: BiText = BiText::new("清除荧光", "Clear highlight");
pub const PDF_ADD_NOTE: BiText = BiText::new("添加批注", "Add note");
pub const PDF_DELETE_NOTE: BiText = BiText::new("删除批注", "Delete note");
pub const PDF_ANN_EMPTY: BiText = BiText::new("暂无批注", "No annotations");
pub const PDF_ANN_REGION_LABEL: BiText = BiText::new("框选区域", "Selected region");
pub const PDF_SEARCH_PLACEHOLDER: BiText = BiText::new("查找 PDF", "Find in PDF");
pub const PDF_SEARCHING: BiText = BiText::new("搜索中…", "Searching…");
pub const PDF_HIGHLIGHT: BiText = BiText::new("荧光高亮", "Highlight");
pub const PDF_HIGHLIGHTER: BiText = BiText::new("荧光笔", "Highlighter");
pub const PDF_CLEAR: BiText = BiText::new("清除", "Clear");
pub const PDF_EDIT_TEXT: BiText = BiText::new("编辑正文", "Edit text");
pub const PDF_FINISH_EDIT: BiText = BiText::new("退出编辑模式", "Exit edit mode");
pub const PDF_SAVE_TEXT: BiText = BiText::new("保存到原文件", "Save to original");
pub const PDF_COPY: BiText = BiText::new("复制", "Copy");
pub const PDF_ASK_AI: BiText = BiText::new("问 AI", "Ask AI");
pub const PDF_SEND_TO_CANVAS: BiText = BiText::new("添加到画布", "Add to Canvas");
pub const PDF_ADD_BOOKMARK: BiText = BiText::new("添加书签", "Add bookmark");
pub const PDF_REMOVE_BOOKMARK: BiText = BiText::new("取消书签", "Remove bookmark");
pub const PDF_BOOKMARK_PAGE: BiText = BiText::new("收藏当前页书签 (⌘D)", "Bookmark page (⌘D)");
pub const PDF_UNBOOKMARK_PAGE: BiText = BiText::new("取消当前页书签 (⌘D)", "Remove page bookmark (⌘D)");
pub const PDF_PREV_PAGE: BiText = BiText::new("上一页 (PageUp)", "Previous page (PageUp)");
pub const PDF_NEXT_PAGE: BiText = BiText::new("下一页 (PageDown)", "Next page (PageDown)");
pub const PDF_PAGE_JUMP_TIP: BiText = BiText::new(
    "点击输入页码跳转 · 滚轮翻页 (Enter 确认，Esc 取消)",
    "Click to enter page · Scroll to flip (Enter to jump, Esc to cancel)",
);
pub const PDF_ZOOM_OUT: BiText = BiText::new("缩小 (⌘−)", "Zoom out (⌘−)");
pub const PDF_FIT_PAGE: BiText = BiText::new("适应页面", "Fit page");
pub const PDF_TWO_PAGE: BiText = BiText::new("双页翻阅", "Two-page view");
pub const PDF_CONTINUOUS: BiText = BiText::new("连续滚动", "Continuous scrolling");
pub const PDF_ZOOM_IN: BiText = BiText::new("放大 (⌘+)", "Zoom in (⌘+)");
pub const PDF_ACTUAL_SIZE: BiText = BiText::new("实际大小 100% (⌘0)", "Actual size 100% (⌘0)");
pub const PDF_PREV_MATCH: BiText = BiText::new("上一处匹配 (⇧⏎ / ⌘⇧G)", "Previous match (⇧⏎ / ⌘⇧G)");
pub const PDF_NEXT_MATCH: BiText = BiText::new("下一处匹配 (⏎ / ⌘G)", "Next match (⏎ / ⌘G)");
pub const PDF_CLOSE_FIND: BiText = BiText::new("关闭 (Esc)", "Close (Esc)");
pub const PDF_SCROLL_TOP: BiText = BiText::new("回到顶部 (Home)", "Back to top (Home)");
pub const PDF_SCROLL_BOTTOM: BiText = BiText::new("直达底部", "Jump to bottom");
pub const PDF_NO_OUTLINE: BiText = BiText::new("当前文档无目录", "No outline available");
pub const PDF_NO_BOOKMARKS: BiText = BiText::new("暂无书签", "No bookmarks yet");
pub const PDF_TAB_ALL_PAGES: BiText = BiText::new("全部页面", "All Pages");
pub const PDF_TAB_BOOKMARKS: BiText = BiText::new("书签", "Bookmarks");
pub const PDF_TAB_OUTLINE: BiText = BiText::new("文档大纲", "Outline");
pub const PDF_TAB_ANNOTATIONS: BiText = BiText::new("批注", "Annotations");
pub const PDF_OPEN_FAILED: BiText = BiText::new("无法打开此 PDF", "This PDF couldn't be opened");
pub const PDF_LOADING: BiText = BiText::new("正在加载 PDF…", "Loading PDF…");

pub fn pdf_page_number(page: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("第 {page} 页"),
        Locale::En => format!("Page {page}"),
    }
}
pub fn pdf_err_read(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("无法读取文件：{err}"),
        Locale::En => format!("Couldn't read the file: {err}"),
    }
}
pub fn pdf_err_open(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("无法打开 PDF：{err}"),
        Locale::En => format!("Couldn't open the PDF: {err}"),
    }
}

pub fn pdf_ann_count(count: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("PDF 批注 ({count})"),
        Locale::En => format!("PDF Annotations ({count})"),
    }
}

// HTML WebView2 preview (src/html.rs)
pub const HTML_ERR_NO_HWND: BiText = BiText::new("无法获取父窗口句柄", "Failed to get parent window handle");
pub const HTML_STATUS_FAILED: BiText = BiText::new("加载失败", "Failed to load");
pub const HTML_STATUS_LOADING: BiText = BiText::new("正在加载…", "Loading…");
pub const HTML_BACK: BiText = BiText::new("后退", "Back");
pub const HTML_FORWARD: BiText = BiText::new("前进", "Forward");
pub const HTML_REFRESH: BiText = BiText::new("刷新页面", "Refresh");
pub const HTML_OPEN_BROWSER: BiText = BiText::new("在默认浏览器中打开", "Open in default browser");
pub const HTML_CLOSE_TAB: BiText = BiText::new("关闭标签页", "Close tab");
pub const HTML_INIT_FAILED: BiText = BiText::new("WebView2 初始化失败", "WebView2 initialization failed");
pub const HTML_PAUSED: BiText = BiText::new("网页视图已暂停显示", "Web preview paused");
pub const HTML_INITIALIZING: BiText = BiText::new("正在初始化 WebView2…", "Initializing WebView2…");
pub const HTML_ERR_ENV_NULL: BiText = BiText::new("WebView2 环境回调返回空指针", "WebView2 environment callback returned null");
#[cfg(not(windows))]
pub const HTML_ERR_NON_WINDOWS: BiText = BiText::new("非 Windows 平台暂不支持 WebView2 虚拟主机映射", "WebView2 virtual host mapping is only supported on Windows");

pub fn html_err_start(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("无法启动 WebView2：{err}"),
        Locale::En => format!("Failed to start WebView2: {err}"),
    }
}
pub fn html_err_env_create(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("WebView2 环境创建失败：{err}"),
        Locale::En => format!("Failed to create WebView2 environment: {err}"),
    }
}
pub fn html_err_env_options(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("CreateCoreWebView2EnvironmentWithOptions 调用失败：{err}"),
        Locale::En => format!("CreateCoreWebView2EnvironmentWithOptions failed: {err}"),
    }
}
pub fn html_err_isolated_retry(first: &str, second: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("{first}；隔离目录重试仍失败：{second}"),
        Locale::En => format!("{first}; retry with isolated directory failed: {second}"),
    }
}
pub fn html_err_webview2_3(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("无法获取 ICoreWebView2_3 接口：{err}"),
        Locale::En => format!("Failed to acquire ICoreWebView2_3 interface: {err}"),
    }
}
pub fn html_err_host_mapping(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("SetVirtualHostNameToFolderMapping 失败：{err}"),
        Locale::En => format!("SetVirtualHostNameToFolderMapping failed: {err}"),
    }
}

// Mermaid, Math, Compiler, Build Log, Markdown PDF
pub const MERMAID_PENDING: BiText = BiText::new("图表排版中…", "Rendering diagram…");
pub const MERMAID_EMPTY: BiText = BiText::new("Mermaid 图表为空", "Mermaid diagram is empty");
pub const MERMAID_NO_SVG: BiText = BiText::new("未生成 SVG 输出", "No SVG output generated");
pub const MERMAID_BITMAP_ALLOC: BiText = BiText::new("无法分配图表位图", "Failed to allocate diagram bitmap");
pub const MERMAID_VIEW_FULLSIZE: BiText = BiText::new("查看大图", "View full size");
pub const LIGHTBOX_CLOSE: BiText = BiText::new("关闭 (Esc)", "Close (Esc)");
pub const COPY_IMAGE: BiText = BiText::new("复制图像", "Copy Image");
pub const COPY_IMAGE_FAILED: BiText = BiText::new("复制图像失败", "Failed to copy image");

pub fn mermaid_render_failed(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("Mermaid 渲染失败：{err}"),
        Locale::En => format!("Mermaid render failed: {err}"),
    }
}
pub fn mermaid_svg_parse_failed(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("SVG 解析失败：{err}"),
        Locale::En => format!("SVG parse failed: {err}"),
    }
}

pub const MATH_PENDING: BiText = BiText::new("公式排版中…", "Typesetting formula…");
pub fn math_layout_failed(latex: &str, err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("{latex}  ·  公式排版失败：{err}"),
        Locale::En => format!("{latex}  ·  Formula layout failed: {err}"),
    }
}
pub fn cjk_font_load_failed(msg: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("中文字体加载失败：{msg}"),
        Locale::En => format!("Failed to load CJK font: {msg}"),
    }
}

pub const COMPILER_MAIN_TEX_ONLY: BiText = BiText::new("主文件必须是 .tex 文件。", "Main file must be a .tex file.");
pub const BUILD_LOG_COPY_ALL: BiText = BiText::new("复制原始日志", "Copy Raw Log");
pub const BUILD_DIAG_TAB: BiText = BiText::new("诊断", "Diagnostics");
pub const BUILD_RAW_TAB: BiText = BiText::new("原始日志", "Raw Log");
pub const BUILD_DIAG_COPY_CTX: BiText = BiText::new("复制诊断上下文", "Copy Diagnostics Context");
pub const BUILD_DIAG_COPIED: BiText = BiText::new("已复制", "Copied");
pub const BUILD_DIAG_BADGE_ERR: BiText = BiText::new("错误", "ERR");
pub const BUILD_DIAG_BADGE_WARN: BiText = BiText::new("警告", "WARN");
pub const BUILD_DIAG_BADGE_INFO: BiText = BiText::new("提示", "INFO");
pub const BUILD_DIAG_EMPTY: BiText = BiText::new("本次编译无错误或警告。", "No errors or warnings in this build.");
pub const BUILD_DIAG_ENABLE_SHELL_ESCAPE: BiText = BiText::new("启用 -shell-escape 并重编", "Enable -shell-escape & Rebuild");
pub fn build_diag_switch_engine(engine: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("切换至 {engine} 并重编"),
        Locale::En => format!("Switch to {engine} & Rebuild"),
    }
}
pub const LATEX_NAV_TITLE: BiText = BiText::new("文档结构", "Document");
pub const LATEX_NAV_OUTLINE: BiText = BiText::new("大纲", "Outline");
pub const LATEX_NAV_FLOATS: BiText = BiText::new("图表", "Floats");
pub const LATEX_NAV_NO_OUTLINE: BiText = BiText::new("未检测到章节标题", "No section headings found");
pub const LATEX_NAV_NO_FLOATS: BiText = BiText::new("暂无带 \\label 的图/表/算法", "No labeled figures, tables, or algorithms");
pub const LATEX_FLOAT_FIG: BiText = BiText::new("图", "Fig");
pub const LATEX_FLOAT_TAB: BiText = BiText::new("表", "Tab");
pub const LATEX_FLOAT_ALG: BiText = BiText::new("算法", "Alg");
pub const LATEX_FLOAT_REF: BiText = BiText::new("标签", "Ref");
pub const LATEX_FLOAT_INSERT_REF: BiText = BiText::new("插入 \\ref 引用", "Insert \\ref");
pub const LATEX_MATH_EDIT_TITLE: BiText = BiText::new("编辑 LaTeX 公式", "Edit LaTeX Formula");
pub const LATEX_RENAME_TITLE: BiText = BiText::new("重命名", "Rename");
pub const LATEX_RENAME_APPLY: BiText = BiText::new("应用", "Apply");
pub const LATEX_KIND_LABEL: BiText = BiText::new("标签", "Label");
pub const LATEX_KIND_CITATION: BiText = BiText::new("文献引用", "Citation");
pub const LATEX_REF_DEF: BiText = BiText::new("定义", "DEF");
pub const LATEX_REF_USE: BiText = BiText::new("引用", "REF");
pub const LATEX_FIND_REFS_NONE: BiText = BiText::new("请将光标放在 \\label、\\ref 或 \\cite 键上。", "Place cursor on a \\label, \\ref, or \\cite key.");
pub fn latex_page_short(page: u32) -> String {
    format!("P{page}")
}
pub fn latex_rename_done(replacements: usize, files: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("已跨 {files} 个文件更新 {replacements} 处引用。"),
        Locale::En => format!("Updated {replacements} occurrence(s) across {files} file(s)."),
    }
}
pub const LATEX_MENU_ADD_BIB_BY_ID: BiText =
    BiText::new("通过 DOI / arXiv 追加文献…", "Add Reference by DOI / arXiv…");
pub const LATEX_MENU_OPEN_CITED_PDF: BiText =
    BiText::new("分栏打开引用论文 PDF", "Open Cited Paper PDF in Split");
pub const LATEX_BIB_ADD_TITLE: BiText = BiText::new("追加参考文献", "Add Reference");
pub const LATEX_BIB_ADD_PLACEHOLDER: BiText = BiText::new(
    "输入 arXiv ID、DOI 或论文链接，回车检索…",
    "Paste arXiv ID, DOI, or paper URL, press Enter…",
);
pub const LATEX_BIB_ADD_FETCH: BiText = BiText::new("检索", "Fetch");
pub const LATEX_BIB_ADD_FETCHING: BiText = BiText::new("检索中…", "Fetching…");
pub const LATEX_BIB_ADD_CONFIRM: BiText = BiText::new("写入", "Add");
pub const LATEX_BIB_ADD_TARGET: BiText = BiText::new("目标文件", "Target");
pub const LATEX_BIB_ADD_INSERT_CITE: BiText =
    BiText::new("同时在光标处插入 \\cite", "Also insert \\cite at cursor");
pub const LATEX_BIB_ADD_EMPTY: BiText =
    BiText::new("请输入 arXiv ID、DOI 或论文链接。", "Enter an arXiv ID, DOI, or paper URL.");
pub const LATEX_BIB_ADD_NOT_FOUND: BiText =
    BiText::new("未找到匹配论文，请检查编号或尝试完整标题。", "No matching paper found. Check the ID or try the full title.");
pub const LATEX_BIB_ADD_NEED_PROJECT: BiText =
    BiText::new("请先打开一个项目空间再写入 .bib 文件。", "Open a project space to write into a .bib file.");
pub const LATEX_BIB_CONFLICT: BiText =
    BiText::new("目标 .bib 文件存在未解决的外部冲突，请先保存或处理冲突。", "Target .bib file has an unresolved conflict.");

pub fn latex_hover_citations(formatted_count: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("被引用 {formatted_count} 次"),
        Locale::En => format!("{formatted_count} citations"),
    }
}
pub fn latex_hover_published_venue(venue: &str, year: Option<i32>) -> String {
    match (locale(), year) {
        (Locale::ZhCn, Some(y)) => format!("学术库记录已发表于 {venue} ({y})"),
        (Locale::ZhCn, None) => format!("学术库记录已发表于 {venue}"),
        (Locale::En, Some(y)) => format!("Published record: {venue} ({y})"),
        (Locale::En, None) => format!("Published record: {venue}"),
    }
}
pub fn latex_hover_local_pdf(rel_path: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("已导入 PDF：`{rel_path}`"),
        Locale::En => format!("Imported PDF: `{rel_path}`"),
    }
}

pub const MD_PDF_CANCELLED: BiText = BiText::new("PDF 导出已取消。", "PDF export cancelled.");
pub const MD_PDF_FONT_EMBED: BiText = BiText::new("无法将当前字体嵌入 PDF", "Unable to embed current font into PDF");
pub const MD_PDF_GRADIENT_BG: BiText = BiText::new("PDF 不支持当前渐变背景", "PDF export does not support this gradient background");
pub const MD_PDF_GRADIENT_PATH: BiText = BiText::new("PDF 不支持当前渐变路径", "PDF export does not support this gradient path");
pub const MD_PDF_MERMAID_SIZE: BiText = BiText::new("Mermaid 图表尺寸无效", "Invalid Mermaid diagram size");
pub const MD_PDF_MERMAID_DRAW: BiText = BiText::new("Mermaid 图表绘制失败", "Failed to draw Mermaid diagram");

pub fn md_pdf_mermaid_svg(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("Mermaid SVG 解析失败：{err}"),
        Locale::En => format!("Failed to parse Mermaid SVG: {err}"),
    }
}
pub fn md_pdf_write_failed(err: &dyn std::fmt::Debug) -> String {
    match locale() {
        Locale::ZhCn => format!("PDF 写入失败：{err:?}"),
        Locale::En => format!("Failed to write PDF: {err:?}"),
    }
}
pub fn md_pdf_exported(path: &Path) -> String {
    match locale() {
        Locale::ZhCn => format!("已按当前 Markdown 字体、公式、换行导出矢量 PDF（文字可选择和复制）：{}", path.display()),
        Locale::En => format!("Exported vector PDF with current Markdown fonts, math, and wrapping (selectable text): {}", path.display()),
    }
}

// Terminal (src/terminal/)
pub const DRAG_LOOSE_FILE: BiText = BiText::new("独立文件不可删除", "Loose file cannot be deleted");
pub const DRAG_INVALID_FOLDER: BiText = BiText::new("不能移入这里", "Cannot move here");
pub const DRAG_TRASH: BiText = BiText::new("移入废纸篓", "Move to Trash");
pub const DRAG_PROJECT_ROOT: BiText = BiText::new("项目根目录", "Project root");
pub const DRAG_OPEN_MAIN: BiText = BiText::new("主标签页打开", "Open in tab");
pub const DRAG_OPEN_SPLIT: BiText = BiText::new("右侧分屏打开", "Open to right");
pub const TERM_PROCESS_ENDED: BiText = BiText::new("终端进程已结束", "Terminal process ended");
pub const TERM_STARTING: BiText = BiText::new("正在启动…", "Starting…");
pub const TERM_NEW_OR_AGENT: BiText = BiText::new("新建终端或启动 Agent", "New terminal or launch Agent");
pub const TERM_MENU_SHELL: BiText = BiText::new("终端", "Terminal");
pub const TERM_MENU_START_AGENT: BiText = BiText::new("启动 Agent", "Start an agent");

pub fn term_exited_code(code: impl std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("已退出 · {code}"),
        Locale::En => format!("Exited · {code}"),
    }
}
pub fn term_exit_status_err(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("读取退出状态失败：{err}"),
        Locale::En => format!("Failed to read exit status: {err}"),
    }
}
pub fn term_default_title(id: u64) -> String {
    match locale() {
        Locale::ZhCn => format!("终端 {id}"),
        Locale::En => format!("Terminal {id}"),
    }
}
pub fn term_err_conpty(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("无法创建 Windows ConPTY：{err}"),
        Locale::En => format!("Failed to create Windows ConPTY: {err}"),
    }
}
pub fn term_err_spawn(shell: &Path, err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("无法启动 {}：{err}", shell.display()),
        Locale::En => format!("Failed to launch {}: {err}", shell.display()),
    }
}
pub fn term_err_job(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("无法管理终端进程：{err}"),
        Locale::En => format!("Failed to manage terminal process: {err}"),
    }
}

// Draw.io WebView2 editor (src/web_view/drawio.rs)
pub const DRAWIO_INITIALIZING: BiText = BiText::new("正在初始化 draw.io…", "Initializing draw.io…");
pub const DRAWIO_PAUSED: BiText = BiText::new("绘图视图已暂停显示", "Diagram editor paused");
pub const DRAWIO_INIT_FAILED: BiText = BiText::new("draw.io 初始化失败", "draw.io initialization failed");
pub const DRAWIO_STATUS_SAVED: BiText = BiText::new("已保存", "Saved");
pub const DRAWIO_STATUS_SAVING: BiText = BiText::new("保存中…", "Saving…");
pub const DRAWIO_STATUS_UNSAVED: BiText = BiText::new("未保存", "Unsaved");
pub const DRAWIO_SAVE: BiText = BiText::new("保存", "Save");
pub const DRAWIO_EXPORT_PDF: BiText = BiText::new("导出 PDF", "Export PDF");
pub const DRAWIO_EXPORT_SVG: BiText = BiText::new("导出 SVG", "Export SVG");
pub const DRAWIO_EXPORT_PNG: BiText = BiText::new("导出 PNG", "Export PNG");
pub const DRAWIO_ERR_MISSING_ASSETS: BiText = BiText::new(
    "未找到 draw.io 离线资源目录（resources/drawio），请先运行 scripts/install-drawio.ps1",
    "draw.io offline assets (resources/drawio) not found; run scripts/install-drawio.ps1 first",
);
pub fn drawio_exported(path: &Path) -> String {
    match locale() {
        Locale::ZhCn => format!("已导出：{}", path.display()),
        Locale::En => format!("Exported: {}", path.display()),
    }
}
pub fn drawio_err_io(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("draw.io 文件读写失败：{err}"),
        Locale::En => format!("draw.io file I/O failed: {err}"),
    }
}
pub fn drawio_err_export(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("draw.io 导出失败：{err}"),
        Locale::En => format!("draw.io export failed: {err}"),
    }
}

// Image viewer (src/image/viewer.rs)
pub const IMG_ACTUAL_SIZE: BiText = BiText::new("100%", "100%");
pub const IMG_TOOLTIP_ZOOM_OUT: BiText = BiText::new("缩小 (Ctrl+-)", "Zoom Out (Ctrl+-)");
pub const IMG_TOOLTIP_ZOOM_IN: BiText = BiText::new("放大 (Ctrl+=)", "Zoom In (Ctrl+=)");
pub const IMG_TOOLTIP_FIT: BiText = BiText::new("适应窗口 (Ctrl+0)", "Fit to Window (Ctrl+0)");
pub const IMG_TOOLTIP_ACTUAL: BiText = BiText::new("实际大小 100% (Ctrl+1)", "Actual Size 100% (Ctrl+1)");
pub const IMG_SVG_COMPLEX_NOTICE: BiText = BiText::new(
    "检测到公式或表格等复杂富文本，静态预览可能不完整；建议在 draw.io 导出时取消勾选「格式化文本」或改用内置 .drawio 编辑器打开。",
    "Complex rich text (math/table) detected; static SVG preview may be incomplete. Uncheck 'Formatted Text' in draw.io or open as .drawio.",
);
pub fn img_load_failed(err: &dyn std::fmt::Display) -> String {
    match locale() {
        Locale::ZhCn => format!("无法加载图像：{err}"),
        Locale::En => format!("Failed to load image: {err}"),
    }
}

// PDF structural toolbox (src/workspace/pdf_tools.rs, file tree & tab bar menus)
pub const PDF_TOOLS_MENU: BiText = BiText::new("PDF 工具", "PDF Tools");
pub const PDF_TOOL_METADATA: BiText = BiText::new("文档属性与元数据…", "Document Properties & Metadata…");
pub const PDF_TOOL_MERGE: BiText = BiText::new("合并 PDF…", "Merge PDFs…");
pub const PDF_TOOL_SPLIT: BiText = BiText::new("拆分 / 抽取页面…", "Split / Extract Pages…");
pub const PDF_TOOL_EDIT_PAGES: BiText = BiText::new("旋转 / 删页 / 重排…", "Rotate / Delete / Reorder Pages…");
pub const PDF_TOOL_SECURITY: BiText = BiText::new("加密 / 解除密码另存…", "Encrypt / Decrypt Copy…");
pub const PDF_LOCKED_TITLE: BiText = BiText::new("此 PDF 受密码保护", "Password-Protected PDF");
pub const PDF_UNLOCK_BTN: BiText = BiText::new("解锁", "Unlock");
pub const PDF_UNLOCK_WRONG_PW: BiText = BiText::new("密码不正确，请重试", "Incorrect password, please try again");

pub fn pdf_merge_selected(count: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("合并选中的 {count} 个 PDF…"),
        Locale::En => format!("Merge {count} Selected PDFs…"),
    }
}

pub const PDF_META_TITLE_FIELD: BiText = BiText::new("标题", "Title");
pub const PDF_META_AUTHOR_FIELD: BiText = BiText::new("作者", "Author");
pub const PDF_META_SUBJECT_FIELD: BiText = BiText::new("主题", "Subject");
pub const PDF_META_KEYWORDS_FIELD: BiText = BiText::new("关键词", "Keywords");
pub const PDF_OUTPUT_FILENAME: BiText = BiText::new("输出文件名（另存到同目录）", "Output Filename (saved in same folder)");
pub const PDF_PASSWORD_OPEN: BiText = BiText::new("原文件密码", "Document Password");
pub const PDF_PASSWORD_USER: BiText = BiText::new("打开密码（必填）", "Open Password (required)");
pub const PDF_PASSWORD_OWNER: BiText = BiText::new("权限密码（可选，留空同打开密码）", "Owner Password (optional)");
pub const PDF_UNLOCK_READ: BiText = BiText::new("解锁读取", "Unlock");
pub const PDF_LOCKED_HINT: BiText = BiText::new(
    "此 PDF 已加密，请输入密码后再读取或编辑。",
    "This PDF is encrypted. Enter its password to inspect or process it.",
);
pub const PDF_SAVE_COPY: BiText = BiText::new("生成副本", "Save Copy");
pub const PDF_SAVE_IN_PLACE: BiText = BiText::new("保存", "Save");
pub const PDF_META_SAVED_IN_PLACE: BiText = BiText::new("已更新 PDF 元数据", "PDF metadata updated");
pub const PDF_RUNNING: BiText = BiText::new("处理中…", "Processing…");
pub const PDF_ADD_FILES: BiText = BiText::new("添加 PDF…", "Add PDFs…");
pub const PDF_SPLIT_TAB_EXTRACT: BiText = BiText::new("抽取指定页", "Extract");
pub const PDF_SPLIT_TAB_EVERY: BiText = BiText::new("按页数拆分", "Every N Pages");
pub const PDF_SPLIT_TAB_RANGES: BiText = BiText::new("按多段拆分", "By Ranges");
pub const PDF_PAGE_RANGE_LABEL: BiText = BiText::new("页码范围", "Page Range");
pub const PDF_PAGE_RANGE_PH: BiText = BiText::new("例如 1-3, 5, end-1-end, odd, even", "e.g. 1-3, 5, end-1-end, odd, even");
pub const PDF_SPLIT_EVERY_LABEL: BiText = BiText::new("每份页数", "Pages per File");
pub const PDF_SPLIT_RANGES_LABEL: BiText = BiText::new("多段范围（分号 ; 分隔）", "Ranges (separated by ;)");
pub const PDF_SPLIT_RANGES_PH: BiText = BiText::new("例如 1-3; 4-6; 7-end", "e.g. 1-3; 4-6; 7-end");
pub const PDF_EDIT_TAB_ROTATE: BiText = BiText::new("旋转页面", "Rotate");
pub const PDF_EDIT_TAB_DELETE: BiText = BiText::new("删除页面", "Delete");
pub const PDF_EDIT_TAB_REORDER: BiText = BiText::new("重排页面", "Reorder");
pub const PDF_ROTATE_ANGLE_LABEL: BiText = BiText::new("旋转角度", "Rotation Angle");
pub const PDF_ROTATE_RANGE_LABEL: BiText = BiText::new("作用页码（留空表示全部页面）", "Target Pages (blank = all pages)");
pub const PDF_DELETE_RANGE_LABEL: BiText = BiText::new("要删除的页码", "Pages to Delete");
pub const PDF_REORDER_RANGE_LABEL: BiText = BiText::new("新的页面顺序", "New Page Order");
pub const PDF_REORDER_RANGE_PH: BiText = BiText::new("例如 3, 1, 2, 4-end 或 reverse", "e.g. 3, 1, 2, 4-end or reverse");
pub const PDF_SEC_TAB_ENCRYPT: BiText = BiText::new("AES-256 加密另存", "Encrypt (AES-256)");
pub const PDF_SEC_TAB_DECRYPT: BiText = BiText::new("解除密码另存", "Decrypt Copy");
pub const PDF_ENCRYPTED_BADGE: BiText = BiText::new("已加密", "Encrypted");
pub const PDF_UNENCRYPTED_BADGE: BiText = BiText::new("未加密", "Unencrypted");

pub fn pdf_saved_single(name: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("已生成 PDF：{name}"),
        Locale::En => format!("Saved PDF: {name}"),
    }
}

pub fn pdf_saved_multiple(count: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("已拆分生成 {count} 个 PDF 文件"),
        Locale::En => format!("Created {count} split PDF files"),
    }
}

pub fn pdf_info_summary(pages: usize, size_text: &str, version: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("{pages} 页 · {size_text} · PDF {version}"),
        Locale::En => format!("{pages} pages · {size_text} · PDF {version}"),
    }
}

pub fn pdf_range_preview_extract(selected: usize, total: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("共 {total} 页 · 将抽取 {selected} 页"),
        Locale::En => format!("{total} pages total · {selected} will be extracted"),
    }
}

pub fn pdf_range_preview_delete(removed: usize, total: usize) -> String {
    let kept = total.saturating_sub(removed);
    match locale() {
        Locale::ZhCn => format!("共 {total} 页 · 删除 {removed} 页，保留 {kept} 页"),
        Locale::En => format!("{total} pages total · remove {removed}, keep {kept}"),
    }
}

pub fn pdf_range_preview_reorder(output: usize, total: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("原 {total} 页 · 输出 {output} 页"),
        Locale::En => format!("{total} source pages · {output} output pages"),
    }
}

pub fn pdf_split_every_preview(parts: usize, total: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("共 {total} 页 · 将拆分为 {parts} 份 PDF"),
        Locale::En => format!("{total} pages total · will create {parts} PDF files"),
    }
}
