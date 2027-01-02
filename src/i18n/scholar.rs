use super::{BiText, Locale, locale};

pub const TAB_TITLE: BiText = BiText::new("学术检索", "Scholar");
pub const ACTION_OPEN_SCHOLAR: BiText = BiText::new("学术检索", "Scholar Search");
pub const MENU_SCHOLAR: BiText = BiText::new("学术检索", "Scholar Search");

pub const SEARCH_PLACEHOLDER_LOCAL: BiText =
    BiText::new("输入 arXiv ID、DOI 或论文标题…", "Search arXiv ID, DOI, or paper title…");
pub const SEARCH_PLACEHOLDER_S2: BiText =
    BiText::new("在 Semantic Scholar 中检索论文…", "Search papers on Semantic Scholar…");

pub const MODE_LOCAL_ARXIV: BiText = BiText::new("本地 / arXiv", "Local / arXiv");
pub const MODE_S2: BiText = BiText::new("Semantic Scholar", "Semantic Scholar");

pub const MATCHING_PAPERS: BiText = BiText::new("匹配论文", "Matching Papers");
pub const RECENT_SEARCHES: BiText = BiText::new("最近检索", "Recent Searches");

pub const FILTER_CAT_ALL: BiText = BiText::new("全部分类", "All Fields");
pub const FILTER_YEAR_ALL: BiText = BiText::new("年份不限", "Any Year");
pub const FILTER_YEAR_1Y: BiText = BiText::new("近 1 年", "Past Year");
pub const FILTER_YEAR_3Y: BiText = BiText::new("近 3 年", "Past 3 Years");
pub const FILTER_YEAR_5Y: BiText = BiText::new("近 5 年", "Past 5 Years");
pub const FILTER_YEAR_2020: BiText = BiText::new("2020 年起", "Since 2020");
pub const FILTER_PDF_ONLY: BiText = BiText::new("仅含 PDF", "Has PDF");

pub const SORT_RELEVANCE: BiText = BiText::new("相关度", "Relevance");
pub const SORT_NEWEST: BiText = BiText::new("最新发表", "Newest");
pub const SORT_CITATIONS: BiText = BiText::new("引用量", "Citations");

pub const BTN_ONLINE_SUPPLEMENT: BiText = BiText::new("联网补充", "Fetch Online");
pub const BTN_COPY_BIBTEX: BiText = BiText::new("复制 BibTeX", "Copy BibTeX");
pub const BTN_COPIED: BiText = BiText::new("已复制", "Copied");
pub const BTN_COPY_ARXIV_BIBTEX: BiText = BiText::new("复制 arXiv 版", "Copy arXiv BibTeX");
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
pub const BTN_SAVE: BiText = BiText::new("保存", "Save");
pub const BTN_PICK_SNAPSHOT: BiText = BiText::new("选择快照并导入", "Import Snapshot…");
pub const BTN_RESUME_IMPORT: BiText = BiText::new("继续导入", "Resume Import");
pub const BTN_CANCEL_IMPORT: BiText = BiText::new("停止导入", "Stop Import");

pub const TIP_OPEN_BROWSER: BiText = BiText::new("在浏览器打开原页", "Open in Browser");
pub const TIP_REFRESH_PAPER: BiText = BiText::new("刷新元数据与引用量", "Refresh Metadata & Citations");
pub const TIP_SETTINGS: BiText = BiText::new("数据源与冷启动设置", "Data Sources & Cold-Start Settings");
pub const TIP_CLEAR: BiText = BiText::new("清空搜索", "Clear");

pub const SETTINGS_S2_KEY_LABEL: BiText = BiText::new("Semantic Scholar API Key", "Semantic Scholar API Key");
pub const SETTINGS_S2_KEY_PLACEHOLDER: BiText =
    BiText::new("选填；配置后享受专属检索与引用配额", "Optional; unlocks dedicated search & citation quota");
pub const SETTINGS_IMPORT_DIR_LABEL: BiText = BiText::new("默认导入目录", "Default Import Folder");
pub const SETTINGS_SNAPSHOT_LABEL: BiText = BiText::new("冷启动 arXiv 快照（JSONL）", "Cold-Start arXiv Snapshot (JSONL)");
pub const SCOPE_CS_CORE: BiText = BiText::new("CS 核心（推荐）", "CS Core (Recommended)");
pub const SCOPE_ALL: BiText = BiText::new("全学科", "All Disciplines");

pub const NO_RESULTS: BiText = BiText::new("未找到匹配论文", "No matching papers found");
pub const STATUS_FETCHING_ONLINE: BiText = BiText::new("联网检索中…", "Fetching online…");
pub const STATUS_ENRICHING: BiText = BiText::new("补充引用量…", "Updating citations…");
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

pub fn local_db_count(count: u64) -> String {
    match locale() {
        Locale::ZhCn => {
            if count >= 10_000 {
                format!("本地库 {:.1} 万篇", count as f64 / 10_000.0)
            } else {
                format!("本地库 {count} 篇")
            }
        }
        Locale::En => {
            if count >= 1_000 {
                format!("{:.1}k local", count as f64 / 1_000.0)
            } else {
                format!("{count} local")
            }
        }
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
