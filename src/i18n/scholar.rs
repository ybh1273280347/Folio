use super::{BiText, Locale, locale};

pub const TAB_TITLE: BiText = BiText::new("学术检索", "Scholar");
pub const ACTION_OPEN_SCHOLAR: BiText = BiText::new("学术检索", "Scholar Search");
pub const MENU_SCHOLAR: BiText = BiText::new("学术检索", "Scholar Search");

pub const SEARCH_PLACEHOLDER_LOCAL: BiText =
    BiText::new("输入 arXiv ID、DOI 或论文标题…", "Search arXiv ID, DOI, or paper title…");
pub const SEARCH_PLACEHOLDER_S2: BiText =
    BiText::new("在 Semantic Scholar 中检索论文…", "Search papers on Semantic Scholar…");

pub const MODE_ARXIV: BiText = BiText::new("arXiv", "arXiv");
pub const MODE_S2: BiText = BiText::new("Semantic Scholar", "Semantic Scholar");

pub const MATCHING_PAPERS: BiText = BiText::new("匹配论文", "Matching Papers");
pub const RECENT_SEARCHES: BiText = BiText::new("最近检索", "Recent Searches");

pub const FILTER_CAT_ALL: BiText = BiText::new("全部分类", "All Fields");
pub const FILTER_YEAR_ALL: BiText = BiText::new("年份不限", "Any Year");
pub const FILTER_YEAR_1Y: BiText = BiText::new("近 1 年", "Past Year");
pub const FILTER_YEAR_3Y: BiText = BiText::new("近 3 年", "Past 3 Years");
pub const FILTER_YEAR_5Y: BiText = BiText::new("近 5 年", "Past 5 Years");
pub const FILTER_YEAR_10Y: BiText = BiText::new("近 10 年", "Past 10 Years");
pub const FILTER_YEAR_CUSTOM: BiText = BiText::new("自定义范围", "Custom Range");
pub const FILTER_YEAR_FROM_PH: BiText = BiText::new("起始年", "From");
pub const FILTER_YEAR_TO_PH: BiText = BiText::new("结束年", "To");
pub const FILTER_YEAR_APPLY: BiText = BiText::new("应用年份范围", "Apply Year Range");
pub const FILTER_YEAR_INVALID: BiText =
    BiText::new("请输入 4 位年份（如 2022）", "Enter a 4-digit year (e.g. 2022)");

pub fn filter_year_custom_label(from: Option<i32>, to: Option<i32>) -> String {
    match (locale(), from, to) {
        (Locale::ZhCn, Some(a), Some(b)) if a == b => format!("{a} 年"),
        (Locale::En, Some(a), Some(b)) if a == b => format!("{a}"),
        (_, Some(a), Some(b)) => format!("{a}–{b}"),
        (Locale::ZhCn, Some(a), None) => format!("{a} 年起"),
        (Locale::En, Some(a), None) => format!("Since {a}"),
        (Locale::ZhCn, None, Some(b)) => format!("{b} 年前"),
        (Locale::En, None, Some(b)) => format!("Up to {b}"),
        (_, None, None) => FILTER_YEAR_ALL.get().to_owned(),
    }
}
pub const FILTER_PDF_ONLY: BiText = BiText::new("仅含 PDF", "Has PDF");

pub const SORT_RELEVANCE: BiText = BiText::new("相关度", "Relevance");
pub const SORT_NEWEST: BiText = BiText::new("最新发表", "Newest");
pub const SORT_CITATIONS: BiText = BiText::new("引用量", "Citations");

pub const BTN_CITE: BiText = BiText::new("引用", "Cite");
pub const CITE_MODAL_TITLE: BiText = BiText::new("引用论文", "Cite Paper");
pub const CITE_VARIANT_OFFICIAL: BiText = BiText::new("正式发表 BibTeX", "Published BibTeX");
pub const CITE_VARIANT_ARXIV: BiText = BiText::new("arXiv BibTeX", "arXiv BibTeX");
pub const BTN_COPY_BIBTEX: BiText = BiText::new("复制 BibTeX", "Copy BibTeX");
pub const BTN_COPIED: BiText = BiText::new("已复制", "Copied");
pub const BTN_COPY_CITE_CMD: BiText = BiText::new("复制 \\cite", "Copy \\cite");
pub const TIP_CHOOSE_BIB_FILE: BiText = BiText::new("选择目标 .bib 文件", "Choose target .bib file");

pub fn btn_write_to_bib(name: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("写入 {name}"),
        Locale::En => format!("Add to {name}"),
    }
}

pub fn bib_written_status(path: &str, key: &str, created: bool) -> String {
    match locale() {
        Locale::ZhCn if created => format!("已新建并写入 {path}（{key}）"),
        Locale::ZhCn => format!("已写入 {path}（{key}）"),
        Locale::En if created => format!("Created {path} and added {key}"),
        Locale::En => format!("Added to {path} ({key})"),
    }
}

pub fn bib_exists_status(path: &str, key: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("已存在于 {path}（{key}）"),
        Locale::En => format!("Already in {path} ({key})"),
    }
}
pub const BTN_IMPORT_PDF: BiText = BiText::new("导入 PDF", "Import PDF");
pub const BTN_IMPORT_PDF_TO: BiText = BiText::new("另存 PDF 到…", "Save PDF to…");
pub const BTN_OPEN_PDF: BiText = BiText::new("打开 PDF", "Open PDF");
pub const BTN_OPEN_SPLIT: BiText = BiText::new("分栏打开", "Open in Split");
pub const BTN_IMPORT_LATEX: BiText = BiText::new("导入源码", "Import LaTeX");
pub const BTN_IMPORT_LATEX_PROJECT: BiText =
    BiText::new("导入为独立 LaTeX 项目", "Import as Standalone Project");
pub const BTN_IMPORT_LATEX_TO: BiText = BiText::new("另存源码到…", "Save LaTeX to…");
pub const BTN_OPEN_LATEX: BiText = BiText::new("打开源码", "Open LaTeX");
pub const BTN_DOWNLOADING: BiText = BiText::new("下载中…", "Downloading…");
pub const BTN_EXPAND: BiText = BiText::new("展开", "Expand");
pub const BTN_COLLAPSE: BiText = BiText::new("收起", "Collapse");

pub const TIP_OPEN_BROWSER: BiText = BiText::new("在浏览器打开原页", "Open in Browser");
pub const TIP_REFRESH_PAPER: BiText = BiText::new("刷新元数据与引用量", "Refresh Metadata & Citations");
pub const TIP_REFRESH_SEARCH: BiText = BiText::new("强制刷新当前检索", "Refresh Search");
pub const TIP_OPEN_API_SETTINGS: BiText = BiText::new("AI 与服务设置", "AI & Services Settings");
pub const TIP_CLEAR: BiText = BiText::new("清空搜索", "Clear");

pub const NO_RESULTS: BiText = BiText::new("未找到匹配论文", "No matching papers found");
pub const STATUS_FETCHING_ONLINE: BiText = BiText::new("正在联网检索…", "Fetching online…");
pub const STATUS_ENRICHING: BiText = BiText::new("正在获取引用量…", "Fetching citations…");
pub const BADGE_IMPORTED: BiText = BiText::new("已导入", "Imported");
pub const PDF_ONLY_NOTICE: BiText = BiText::new("该论文在 arXiv 仅提供 PDF，无 LaTeX 源码", "arXiv provides PDF only (no LaTeX source)");

pub fn see_all_results(query: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("查看 \"{query}\" 的全部结果"),
        Locale::En => format!("See all results for \"{query}\""),
    }
}

pub fn results_count(shown: usize, total: Option<usize>) -> String {
    match (locale(), total) {
        (Locale::ZhCn, Some(t)) if t > shown => format!("显示 {shown} 篇（约 {t} 条结果）"),
        (Locale::ZhCn, _) => format!("{shown} 篇结果"),
        (Locale::En, Some(t)) if t > shown => format!("Showing {shown} of ~{t} results"),
        (Locale::En, _) => format!("{shown} results"),
    }
}

pub fn registration_failed(path: &str, error: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("文件已保存到 {path}，项目元数据登记失败：{error}"),
        Locale::En => format!("Saved to {path}. Could not register project metadata: {error}"),
    }
}

pub fn imported_pdf_notice(rel_path: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("已导入 PDF：{rel_path}"),
        Locale::En => format!("Imported PDF: {rel_path}"),
    }
}

pub fn imported_latex_notice(dir: &str, count: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("已导入 LaTeX 源码（{count} 个文件）：{dir}"),
        Locale::En => format!("Imported LaTeX source ({count} files): {dir}"),
    }
}
