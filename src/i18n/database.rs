use super::{BiText, Locale, locale};
use crate::database::model::{BuiltInColumn, ColumnStat, FilterOp, PropertyType, RowHeight};

pub const TAB_TITLE: BiText = BiText::new("数据库视图", "Database View");
pub const TOOLTIP_OPEN_PROJECT_DB: BiText =
    BiText::new("以数据库视图浏览项目", "Browse Project as Database View");
pub const BTN_SAVE_AS_BASE: BiText = BiText::new("保存为 .base", "Save as .base");

pub const SEARCH_PLACEHOLDER: BiText = BiText::new("搜索文档或属性…", "Search documents or properties…");
pub const BTN_SEARCH_TOOLTIP: BiText = BiText::new("表内搜索 (Ctrl+F)", "Find in Table (Ctrl+F)");
pub const FIND_NO_RESULTS: BiText = BiText::new("无结果", "No matches");
pub const BTN_REFRESH: BiText = BiText::new("刷新数据", "Refresh");
pub const BTN_FILTER: BiText = BiText::new("筛选", "Filter");
pub const BTN_SORT: BiText = BiText::new("排序", "Sort");
pub const BTN_GROUP: BiText = BiText::new("分组", "Group");
pub const BTN_COLUMNS: BiText = BiText::new("字段", "Fields");
pub const BTN_ROW_HEIGHT: BiText = BiText::new("行高", "Row Height");
pub const BTN_NEW_NOTE: BiText = BiText::new("新建笔记", "New Note");
pub const BTN_ADD_PROPERTY: BiText = BiText::new("添加属性", "Add Property");
pub const BTN_OPEN_SPLIT: BiText = BiText::new("打开", "Open");
pub const OPEN_SPLIT_TOOLTIP: BiText = BiText::new("在右侧分栏阅读", "Open in Split Pane");
pub const OPEN_TAB_TOOLTIP: BiText = BiText::new("在主标签页打开", "Open in Main Tab");

pub const FILTER_LOGIC_AND: BiText = BiText::new("满足所有条件 (且)", "Match all (AND)");
pub const FILTER_LOGIC_OR: BiText = BiText::new("满足任一条件 (或)", "Match any (OR)");
pub const BTN_ADD_FILTER: BiText = BiText::new("+ 添加筛选条件", "+ Add filter");
pub const BTN_CLEAR_FILTERS: BiText = BiText::new("清空筛选", "Clear all");
pub const BTN_ADD_SORT: BiText = BiText::new("+ 添加排序规则", "+ Add sort");
pub const BTN_CLEAR_SORTS: BiText = BiText::new("清除排序", "Clear sorts");
pub const SORT_ASC: BiText = BiText::new("升序", "Asc");
pub const SORT_DESC: BiText = BiText::new("降序", "Desc");
pub const GROUP_NONE: BiText = BiText::new("不分组", "No grouping");

pub const PLACEHOLDER_NOTE_TITLE: BiText = BiText::new("输入新笔记标题，回车创建…", "New note title, Enter to create…");
pub const PLACEHOLDER_PROP_NAME: BiText = BiText::new("属性名（如 status / year）", "Property name (e.g. status)");
pub const PLACEHOLDER_OPTION_SEARCH: BiText = BiText::new("搜索或输入新选项…", "Search or create option…");
pub const PLACEHOLDER_TAG_SEARCH: BiText = BiText::new("搜索或新建标签…", "Search or create tag…");
pub const PLACEHOLDER_DATE: BiText = BiText::new("YYYY-MM-DD", "YYYY-MM-DD");
pub const PLACEHOLDER_TEXT_EDIT: BiText = BiText::new("输入值，回车保存…", "Enter value…");

pub const BTN_TODAY: BiText = BiText::new("今天", "Today");
pub const BTN_TOMORROW: BiText = BiText::new("明天", "Tomorrow");
pub const BTN_NEXT_WEEK: BiText = BiText::new("+7天", "+7d");
pub const BTN_CLEAR: BiText = BiText::new("清空", "Clear");
pub const BTN_CREATE: BiText = BiText::new("创建", "Create");
pub const BTN_CANCEL: BiText = BiText::new("取消", "Cancel");

pub const COL_MENU_SORT_ASC: BiText = BiText::new("升序排列", "Sort Ascending");
pub const COL_MENU_SORT_DESC: BiText = BiText::new("降序排列", "Sort Descending");
pub const COL_MENU_GROUP_BY: BiText = BiText::new("按此列分组", "Group by This Field");
pub const COL_MENU_HIDE: BiText = BiText::new("隐藏列", "Hide Field");
pub const COL_MENU_CHANGE_TYPE: BiText = BiText::new("更改类型", "Change Type");

pub const EMPTY_ROWS: BiText = BiText::new("当前条件下暂无文档", "No matching documents");
pub const EMPTY_ROWS_DESC: BiText = BiText::new(
    "尝试调整筛选或搜索条件，或者直接新建一篇笔记。",
    "Adjust your filters or search query, or create a new note.",
);
pub const PARSE_ERROR_PREFIX: BiText = BiText::new("无法解析 .base 文件：", "Failed to parse .base file: ");

pub fn row_height_label(height: RowHeight) -> &'static str {
    match (locale(), height) {
        (Locale::ZhCn, RowHeight::Compact) => "紧凑",
        (Locale::ZhCn, RowHeight::Standard) => "标准",
        (Locale::ZhCn, RowHeight::Comfortable) => "舒适",
        (Locale::En, RowHeight::Compact) => "Compact",
        (Locale::En, RowHeight::Standard) => "Standard",
        (Locale::En, RowHeight::Comfortable) => "Comfortable",
    }
}

pub fn doc_count_label(shown: usize, total: usize) -> String {
    row_count_summary(shown, total)
}

pub fn row_count_summary(filtered: usize, total: usize) -> String {
    match locale() {
        Locale::ZhCn => {
            if filtered == total {
                format!("{total} 篇文档")
            } else {
                format!("{filtered} / {total} 篇文档")
            }
        }
        Locale::En => {
            if filtered == total {
                format!("{total} docs")
            } else {
                format!("{filtered} / {total} docs")
            }
        }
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
