use crate::i18n::{BiText, Locale, locale};
use folio_properties::PropertyType;
use crate::database::{
    model::{BuiltInColumn, ColumnStat, FilterOp},
    query::DatePreset,
};

pub const TAB_TITLE: BiText = BiText::new("数据库视图", "Database View");
pub const TOOLTIP_OPEN_PROJECT_DB: BiText =
    BiText::new("以数据库视图浏览项目", "Browse Project as Database View");
pub const BTN_SAVE_AS_BASE: BiText = BiText::new("保存为 .base", "Save as .base");

pub const SEARCH_PLACEHOLDER: BiText = BiText::new("搜索文档或属性…", "Search documents or properties…");
pub const BTN_SEARCH_TOOLTIP: BiText = BiText::new("表内搜索 (Ctrl+F)", "Find in Table (Ctrl+F)");
pub const BTN_FULLSCREEN: BiText = BiText::new("全屏查看", "Fullscreen");
pub const BTN_EXIT_FULLSCREEN: BiText = BiText::new("退出全屏 (Esc)", "Exit Fullscreen (Esc)");
pub const FIND_NO_RESULTS: BiText = BiText::new("无结果", "No matches");
pub const BTN_REFRESH: BiText = BiText::new("刷新数据", "Refresh");
pub const BTN_FILTER: BiText = BiText::new("筛选", "Filter");
pub const BTN_SORT: BiText = BiText::new("排序", "Sort");
pub const BTN_GROUP: BiText = BiText::new("分组", "Group");
pub const BTN_COLUMNS: BiText = BiText::new("字段", "Fields");
pub const BTN_NEW_NOTE: BiText = BiText::new("新建文件", "New File");
pub const BTN_NEW_SHORT: BiText = BiText::new("新建", "New");
pub const BTN_ADD_FILES: BiText = BiText::new("添加文件", "Add Files");
pub const BTN_ADD_PROPERTY: BiText = BiText::new("添加属性", "Add Property");

pub const SOURCE_POP_TITLE: BiText = BiText::new("数据源", "Data Source");
pub const SOURCE_MODE_MANUAL: BiText = BiText::new("自选清单", "Manual List");
pub const SOURCE_MODE_AUTO: BiText = BiText::new("自动规则", "Auto Scope");
pub const SOURCE_MANUAL_SUB: BiText = BiText::new("手动增删任意文件", "Pick files manually");
pub const SOURCE_AUTO_SUB: BiText = BiText::new("随目录自动同步", "Sync from folder");
pub const SOURCE_ALL_PROJECT: BiText = BiText::new("全项目", "All Project");
pub const SOURCE_INCLUDE_SUBFOLDERS: BiText = BiText::new("包含子文件夹", "Include subfolders");
pub const PICKER_SEARCH_PLACEHOLDER: BiText =
    BiText::new("搜索要添加的文件…", "Search files to add…");
pub const PICKER_EMPTY: BiText = BiText::new("没有可添加的文件", "No matching files");
pub const PICKER_FILTER_FOLDER: BiText = BiText::new("目录", "Folder");
pub const PICKER_FILTER_ALL_FOLDERS: BiText = BiText::new("全部目录", "All folders");
pub const PICKER_FILTER_KIND: BiText = BiText::new("类型", "Type");
pub const PICKER_FILTER_ALL_KINDS: BiText = BiText::new("全部类型", "All types");
pub const PICKER_FILTER_TAG: BiText = BiText::new("标签", "Tags");
pub const PICKER_FILTER_ALL_TAGS: BiText = BiText::new("全部标签", "All tags");
pub const PICKER_SELECT_VISIBLE: BiText = BiText::new("全选当前结果", "Select all shown");
pub const PICKER_DESELECT_VISIBLE: BiText = BiText::new("取消全选当前结果", "Deselect all shown");
pub const PICKER_CLEAR_FILTERS: BiText = BiText::new("清除筛选", "Clear filters");
pub const ROW_MENU_UNTRACK: BiText = BiText::new("移出此表", "Remove from View");
pub const ROW_UNTRACK_TOOLTIP: BiText = BiText::new("移出此表（保留原文件）", "Remove from View (keeps file)");
pub const BTN_BATCH_UNTRACK: BiText = BiText::new("移出此表", "Remove from View");
pub const EMPTY_MANUAL_HINT: BiText = BiText::new("暂无跟踪文件，可添加或从左侧拖入", "No tracked files yet — add or drop files here");
pub const MENU_ADD_TO_DATABASE: BiText = BiText::new("添加到数据库", "Add to Database");
pub const MENU_NEW_MANUAL_BASE: BiText = BiText::new("新建自选数据库…", "New Manual Database…");
pub const DEFAULT_MANUAL_BASE_NAME: BiText = BiText::new("自选追踪", "Tracked Files");

pub const LOGIC_ALL: BiText = BiText::new("所有", "all");
pub const LOGIC_ANY: BiText = BiText::new("任一", "any");
pub const BOOL_TRUE: BiText = BiText::new("已勾选", "Checked");
pub const BOOL_FALSE: BiText = BiText::new("未勾选", "Unchecked");
pub const PLACEHOLDER_PICK_OPTION: BiText = BiText::new("选择…", "Select…");
pub const BTN_ADD_FILTER: BiText = BiText::new("+ 添加条件", "+ Add filter");
pub const BTN_CLEAR_FILTERS: BiText = BiText::new("清空", "Clear");
pub const BTN_ADD_SORT: BiText = BiText::new("+ 添加排序", "+ Add sort");
pub const BTN_CLEAR_SORTS: BiText = BiText::new("清空", "Clear");
pub const BTN_SHOW_ALL: BiText = BiText::new("全部显示", "Show all");
pub const BTN_HIDE_ALL: BiText = BiText::new("全部隐藏", "Hide all");
pub const BTN_COLLAPSE_ALL: BiText = BiText::new("全部折叠", "Collapse all");
pub const BTN_EXPAND_ALL: BiText = BiText::new("全部展开", "Expand all");
pub const SORT_ASC: BiText = BiText::new("升序", "Asc");
pub const SORT_DESC: BiText = BiText::new("降序", "Desc");
pub const GROUP_NONE: BiText = BiText::new("不分组", "No grouping");
pub const GROUP_UNSET: BiText = BiText::new("未设置", "Unset");

pub const PLACEHOLDER_NOTE_TITLE: BiText = BiText::new("输入文件名，回车创建…", "File name, Enter to create…");
pub const LABEL_FILE_TYPE: BiText = BiText::new("类型", "Type");
pub const LABEL_TARGET_FOLDER: BiText = BiText::new("目录", "Folder");
pub const PLACEHOLDER_FOLDER_PATH: BiText = BiText::new("根目录（可输入新子目录）", "Root (or type new subfolder)");
pub const LABEL_OPEN_AFTER_CREATE: BiText = BiText::new("创建后分栏预览", "Open preview after create");
pub const PLACEHOLDER_FOLDER_SEARCH: BiText = BiText::new("搜索或输入新目录…", "Search or create folder…");
pub const ROW_MENU_OPEN_TAB: BiText = BiText::new("在主标签页打开", "Open in Main Tab");
pub const ROW_MENU_OPEN_SPLIT: BiText = BiText::new("在阅读分栏打开", "Open in Split Preview");
pub const ROW_MENU_RENAME: BiText = BiText::new("重命名", "Rename");
pub const ROW_MENU_MOVE_FOLDER: BiText = BiText::new("移动到目录…", "Move to Folder…");
pub const ROW_MENU_DELETE: BiText = BiText::new("移入回收站", "Move to Trash");
pub const ROW_ACTIONS_TOOLTIP: BiText = BiText::new("文件操作", "File Actions");
pub const CREATE_AND_MOVE_PREFIX: BiText = BiText::new("创建并移动到 ", "Create & move to ");
pub const BTN_BATCH_MOVE: BiText = BiText::new("移动到目录…", "Move to Folder…");
pub const BTN_BATCH_TAGS: BiText = BiText::new("编辑标签…", "Edit Tags…");
pub const BTN_MANAGE_TAGS: BiText = BiText::new("管理标签", "Manage Tags");
pub const BTN_BATCH_DELETE: BiText = BiText::new("移入回收站", "Move to Trash");
pub const DRAG_UNTRACK: BiText = BiText::new("→ 移出此表", "→ Remove from View");
pub const DRAG_MOVE_FOLDER: BiText = BiText::new("→ 移动到目录", "→ Move to Folder");
pub const DRAG_TRASH: BiText = BiText::new("→ 移入回收站", "→ Move to Trash");
pub const BTN_CLEAR_SELECTION: BiText = BiText::new("取消选择", "Clear selection");
pub const TOOLTIP_SELECT_ALL: BiText = BiText::new("全选 / 取消全选", "Select / Deselect all");
pub const PLACEHOLDER_PROP_NAME: BiText = BiText::new("属性名（如 status / year）", "Property name (e.g. status)");
pub const PLACEHOLDER_OPTION_SEARCH: BiText = BiText::new("搜索或输入新选项…", "Search or create option…");
pub const PLACEHOLDER_TAG_SEARCH: BiText = BiText::new("搜索或新建标签…", "Search or create tag…");
pub const PLACEHOLDER_DATE: BiText = BiText::new("YYYY-MM-DD", "YYYY-MM-DD");
pub const PLACEHOLDER_TEXT_EDIT: BiText = BiText::new("输入值，回车保存…", "Enter value…");

pub const BTN_TODAY: BiText = BiText::new("今天", "Today");
pub const BTN_CLEAR: BiText = BiText::new("清除", "Clear");
pub const BTN_CREATE: BiText = BiText::new("创建", "Create");
pub const BTN_CONFIRM: BiText = BiText::new("确认", "Done");
pub const BTN_CANCEL: BiText = BiText::new("取消", "Cancel");

pub const COL_MENU_SORT_ASC: BiText = BiText::new("升序排列", "Sort Ascending");
pub const COL_MENU_SORT_DESC: BiText = BiText::new("降序排列", "Sort Descending");
pub const COL_MENU_GROUP_BY: BiText = BiText::new("按此列分组", "Group by This Field");
pub const COL_MENU_UNGROUP: BiText = BiText::new("取消按此分组", "Ungroup This Field");
pub const COL_MENU_TYPE: BiText = BiText::new("类型", "Type");
pub const COL_MENU_RENAME: BiText = BiText::new("重命名", "Rename");
pub const COL_MENU_MOVE_LEFT: BiText = BiText::new("左移", "Move Left");
pub const COL_MENU_MOVE_RIGHT: BiText = BiText::new("右移", "Move Right");
pub const COL_MENU_HIDE: BiText = BiText::new("隐藏列", "Hide Field");
pub const OPT_DELETE: BiText = BiText::new("删除选项", "Delete option");

pub const EMPTY_ROWS: BiText = BiText::new("暂无文档", "No documents");
pub const PARSE_ERROR_PREFIX: BiText = BiText::new("无法解析 .base 文件：", "Failed to parse .base file: ");

pub const QF_TITLE: BiText = BiText::new("快捷筛选", "Quick Filter");
pub const QF_CLEAR: BiText = BiText::new("清除", "Clear");
pub const QF_CLEAR_ALL_TOOLTIP: BiText = BiText::new("清空全部快捷筛选", "Clear all quick filters");
pub const QF_ALL_MODE: BiText = BiText::new("全部", "All");
pub const QF_ANY_MODE: BiText = BiText::new("任一", "Any");
pub const QF_UNSET: BiText = BiText::new("空", "Empty");
pub const QF_ROOT_FOLDER: BiText = BiText::new("根目录", "Root");
pub const QF_BOOL_ALL: BiText = BiText::new("全部", "All");
pub const QF_BOOL_TRUE: BiText = BiText::new("已勾选", "Checked");
pub const QF_BOOL_FALSE: BiText = BiText::new("未勾选", "Unchecked");
pub const QF_TEXT_PLACEHOLDER: BiText = BiText::new("包含关键词…", "Contains…");
pub const QF_OPTION_SEARCH: BiText = BiText::new("搜索选项…", "Search options…");
pub const QF_MIN_PLACEHOLDER: BiText = BiText::new("最小", "Min");
pub const QF_MAX_PLACEHOLDER: BiText = BiText::new("最大", "Max");
pub const TIME_FMT_LABEL: BiText = BiText::new("时间格式", "Time Format");
pub const TIME_FMT_ABS: BiText = BiText::new("绝对", "Absolute");
pub const TIME_FMT_REL: BiText = BiText::new("相对", "Relative");

pub fn date_preset_label(preset: DatePreset) -> &'static str {
    match (locale(), preset) {
        (Locale::ZhCn, DatePreset::Today) => "今天",
        (Locale::ZhCn, DatePreset::Last7Days) => "近 7 天",
        (Locale::ZhCn, DatePreset::Last30Days) => "近 30 天",
        (Locale::ZhCn, DatePreset::OlderThan30Days) => "30 天前",
        (Locale::ZhCn, DatePreset::Empty) => "未设置",
        (Locale::En, DatePreset::Today) => "Today",
        (Locale::En, DatePreset::Last7Days) => "Last 7 days",
        (Locale::En, DatePreset::Last30Days) => "Last 30 days",
        (Locale::En, DatePreset::OlderThan30Days) => "Older than 30d",
        (Locale::En, DatePreset::Empty) => "Unset",
    }
}

pub fn selected_count(count: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("已选 {count} 项"),
        Locale::En => format!("{count} selected"),
    }
}

pub fn doc_count_label(shown: usize, total: usize) -> String {
    if shown == total {
        format!("{total}")
    } else {
        format!("{shown}/{total}")
    }
}

pub fn source_folder_capsule(folder: Option<&str>) -> String {
    match (locale(), folder.filter(|s| !s.is_empty())) {
        (Locale::ZhCn, Some(f)) => format!("目录 · {f}"),
        (Locale::ZhCn, None) => "全项目".to_owned(),
        (Locale::En, Some(f)) => format!("Folder · {f}"),
        (Locale::En, None) => "All Project".to_owned(),
    }
}

pub fn convert_to_manual_label(count: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("转为自选清单（保留当前 {count} 篇）"),
        Locale::En => format!("Convert to Manual ({count} files)"),
    }
}

pub fn missing_files_prune_label(count: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("清理 {count} 个已失效文件"),
        Locale::En => format!("Remove {count} missing files"),
    }
}

pub fn picker_add_confirm(count: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("加入 ({count})"),
        Locale::En => format!("Add ({count})"),
    }
}

pub fn picker_kind_label(kind: super::model::DocumentKind) -> &'static str {
    use super::model::DocumentKind;
    match (locale(), kind) {
        (_, DocumentKind::Markdown) => "Markdown",
        (_, DocumentKind::Pdf) => "PDF",
        (_, DocumentKind::Canvas) => "Canvas",
        (_, DocumentKind::Drawio) => "Draw.io",
        (_, DocumentKind::Html) => "HTML",
        (Locale::ZhCn, DocumentKind::Image) => "图片",
        (Locale::En, DocumentKind::Image) => "Image",
        (Locale::ZhCn, DocumentKind::Text) => "文本 / 代码",
        (Locale::En, DocumentKind::Text) => "Text / Code",
        (_, DocumentKind::Base) => "Base",
    }
}

pub fn filter_logic_sentence() -> (&'static str, &'static str) {
    match locale() {
        Locale::ZhCn => ("符合以下", "条件"),
        Locale::En => ("Match", "of"),
    }
}

pub fn instant_folder_scope(folder: Option<&str>) -> String {
    match (locale(), folder.filter(|s| !s.is_empty())) {
        (Locale::ZhCn, Some(f)) => format!("文件夹 {f}"),
        (Locale::ZhCn, None) => "全部项目文件".to_owned(),
        (Locale::En, Some(f)) => format!("Folder {f}"),
        (Locale::En, None) => "All project files".to_owned(),
    }
}

pub fn builtin_label(col: BuiltInColumn) -> &'static str {
    match (locale(), col) {
        (Locale::ZhCn, BuiltInColumn::Title) => "文档",
        (Locale::ZhCn, BuiltInColumn::Kind) => "类型",
        (Locale::ZhCn, BuiltInColumn::Folder) => "目录",
        (Locale::ZhCn, BuiltInColumn::Tags) => "标签",
        (Locale::ZhCn, BuiltInColumn::Modified) => "修改时间",
        (Locale::ZhCn, BuiltInColumn::Backlinks) => "反链",
        (Locale::En, BuiltInColumn::Title) => "Title",
        (Locale::En, BuiltInColumn::Kind) => "Type",
        (Locale::En, BuiltInColumn::Folder) => "Folder",
        (Locale::En, BuiltInColumn::Tags) => "Tags",
        (Locale::En, BuiltInColumn::Modified) => "Modified",
        (Locale::En, BuiltInColumn::Backlinks) => "Backlinks",
    }
}

pub fn property_type_label(ty: PropertyType) -> &'static str {
    match (locale(), ty) {
        (Locale::ZhCn, PropertyType::Text) => "文本",
        (Locale::ZhCn, PropertyType::Number) => "数字",
        (Locale::ZhCn, PropertyType::Select) => "单选",
        (Locale::ZhCn, PropertyType::MultiSelect) => "多选",
        (Locale::ZhCn, PropertyType::Date) => "日期",
        (Locale::ZhCn, PropertyType::Bool) => "复选框",
        (Locale::ZhCn, PropertyType::Url) => "链接",
        (Locale::En, PropertyType::Text) => "Text",
        (Locale::En, PropertyType::Number) => "Number",
        (Locale::En, PropertyType::Select) => "Select",
        (Locale::En, PropertyType::MultiSelect) => "Multi-select",
        (Locale::En, PropertyType::Date) => "Date",
        (Locale::En, PropertyType::Bool) => "Checkbox",
        (Locale::En, PropertyType::Url) => "URL",
    }
}

pub fn filter_op_label(op: FilterOp) -> &'static str {
    match (locale(), op) {
        (Locale::ZhCn, FilterOp::Is) => "等于",
        (Locale::ZhCn, FilterOp::IsNot) => "不等于",
        (Locale::ZhCn, FilterOp::Contains) => "包含",
        (Locale::ZhCn, FilterOp::NotContains) => "不包含",
        (Locale::ZhCn, FilterOp::Gt) => ">",
        (Locale::ZhCn, FilterOp::Ge) => ">=",
        (Locale::ZhCn, FilterOp::Lt) => "<",
        (Locale::ZhCn, FilterOp::Le) => "<=",
        (Locale::ZhCn, FilterOp::Before) => "早于",
        (Locale::ZhCn, FilterOp::After) => "晚于",
        (Locale::ZhCn, FilterOp::IsEmpty) => "为空",
        (Locale::ZhCn, FilterOp::IsNotEmpty) => "不为空",
        (Locale::ZhCn, FilterOp::HasAny) => "包含任一",
        (Locale::ZhCn, FilterOp::HasAll) => "包含全部",
        (Locale::ZhCn, FilterOp::HasNone) => "不包含",
        (Locale::En, FilterOp::Is) => "is",
        (Locale::En, FilterOp::IsNot) => "is not",
        (Locale::En, FilterOp::Contains) => "contains",
        (Locale::En, FilterOp::NotContains) => "does not contain",
        (Locale::En, FilterOp::Gt) => ">",
        (Locale::En, FilterOp::Ge) => ">=",
        (Locale::En, FilterOp::Lt) => "<",
        (Locale::En, FilterOp::Le) => "<=",
        (Locale::En, FilterOp::Before) => "before",
        (Locale::En, FilterOp::After) => "after",
        (Locale::En, FilterOp::IsEmpty) => "is empty",
        (Locale::En, FilterOp::IsNotEmpty) => "is not empty",
        (Locale::En, FilterOp::HasAny) => "has any",
        (Locale::En, FilterOp::HasAll) => "has all",
        (Locale::En, FilterOp::HasNone) => "has none",
    }
}

pub fn stat_label(stat: ColumnStat) -> &'static str {
    match (locale(), stat) {
        (Locale::ZhCn, ColumnStat::None) => "无统计",
        (Locale::ZhCn, ColumnStat::Count) => "总数",
        (Locale::ZhCn, ColumnStat::NonEmpty) => "已填",
        (Locale::ZhCn, ColumnStat::Empty) => "未填",
        (Locale::ZhCn, ColumnStat::Sum) => "求和",
        (Locale::ZhCn, ColumnStat::Avg) => "均值",
        (Locale::ZhCn, ColumnStat::Min) => "最小",
        (Locale::ZhCn, ColumnStat::Max) => "最大",
        (Locale::En, ColumnStat::None) => "None",
        (Locale::En, ColumnStat::Count) => "Count",
        (Locale::En, ColumnStat::NonEmpty) => "Filled",
        (Locale::En, ColumnStat::Empty) => "Empty",
        (Locale::En, ColumnStat::Sum) => "Sum",
        (Locale::En, ColumnStat::Avg) => "Avg",
        (Locale::En, ColumnStat::Min) => "Min",
        (Locale::En, ColumnStat::Max) => "Max",
    }
}
