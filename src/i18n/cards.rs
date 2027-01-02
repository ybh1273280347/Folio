//! Bilingual UI strings for Card Notes and the Card Wall (Inspiration Board).

use super::{BiText, Locale, locale};

pub const WALL_TITLE: BiText = BiText::new("灵感集", "Cards");
pub const NAV_TOOLTIP: BiText = BiText::new("灵感集（卡片墙）", "Card Wall");
pub const SUBTITLE_ALL: BiText = BiText::new("全部卡片", "All Cards");
pub const SUBTITLE_FILTERED: BiText = BiText::new("筛选结果", "Filtered");

pub const SEARCH_PLACEHOLDER: BiText = BiText::new("搜索卡片内容或话题…", "Search cards or topics…");
pub const SEARCH_TOOLTIP: BiText = BiText::new("搜索卡片", "Search cards");
pub const FILTER_TOOLTIP: BiText = BiText::new("按话题与纸色筛选", "Filter by topic or color");
pub const SORT_NEWEST_TOOLTIP: BiText = BiText::new("排序：最新优先（点击切换）", "Sort: Newest first");
pub const SORT_OLDEST_TOOLTIP: BiText = BiText::new("排序：最早优先（点击切换）", "Sort: Oldest first");
pub const NEW_CARD_TOOLTIP: BiText = BiText::new("记下一个新想法", "New card note");
pub const NEW_CARD_TILE: BiText = BiText::new("记下一个新想法", "Capture a new thought");
pub const COMPOSER_PLACEHOLDER: BiText = BiText::new(
    "随手记下一个想法… 支持加粗、列表、待办、公式（Ctrl+Enter 保存）",
    "Capture a thought… Bold, lists, tasks, math (Ctrl+Enter to save)",
);

pub const CLEAR_FILTERS: BiText = BiText::new("清除筛选", "Clear");

pub const EMPTY_TITLE: BiText = BiText::new("还没有卡片笔记", "No card notes yet");
pub const EMPTY_HINT: BiText = BiText::new(
    "点击上方或卡片入口，几秒钟记下一个独立想法。",
    "Capture a short idea above—each card is a standalone `.card.md` file.",
);
pub const EMPTY_FILTER_TITLE: BiText = BiText::new("没有匹配的卡片", "No matching cards");

pub const EDIT_CONFLICT: BiText = BiText::new(
    "卡片已被修改，请先复制当前编辑内容，再重新打开卡片核对。",
    "This card has changed. Copy your edits before reopening the card to compare.",
);
pub const READ_FAILED: BiText = BiText::new("无法读取卡片源文件", "Cannot read the card source");

pub const ACTION_EDIT: BiText = BiText::new("原地编辑", "Edit in place");
pub const ACTION_EDIT_TOPICS: BiText = BiText::new("编辑话题", "Edit topics");
pub const TOPIC_INPUT_PLACEHOLDER: BiText = BiText::new("+ 话题…", "+ Topic…");
pub const ACTION_DONE: BiText = BiText::new("完成", "Done");
pub const ACTION_OPEN_SOURCE: BiText = BiText::new("打开源文件", "Open source file");
pub const ACTION_CONVERT_TO_MD: BiText = BiText::new("转为普通 Markdown 笔记", "Convert to Markdown note");
pub const ACTION_CONVERT_TO_CARD: BiText = BiText::new("转为卡片笔记", "Convert to Card Note");
pub const ACTION_DELETE: BiText = BiText::new("移入回收站", "Move to Trash");
pub const ACTION_SAVE: BiText = BiText::new("保存", "Save");
pub const ACTION_CANCEL: BiText = BiText::new("取消", "Cancel");

pub const COLOR_SAND: BiText = BiText::new("暖白", "Sand");
pub const COLOR_WHEAT: BiText = BiText::new("麦黄", "Wheat");
pub const COLOR_SAGE: BiText = BiText::new("灰绿", "Sage");
pub const COLOR_MIST: BiText = BiText::new("雾蓝", "Mist");
pub const COLOR_LAVENDER: BiText = BiText::new("淡紫", "Lavender");
pub const COLOR_BLUSH: BiText = BiText::new("柔粉", "Blush");

pub const OVER_LIMIT_TOOLTIP: BiText = BiText::new(
    "已超出 280 字建议上限，可一键转为普通 Markdown 笔记",
    "Exceeds the 280-char card guideline; convert to a regular Markdown note anytime",
);
pub const CLOSE_WALL_TOOLTIP: BiText = BiText::new("返回文档", "Back to documents");
pub const EMBED_BADGE: BiText = BiText::new("随想", "Card");
pub const CANVAS_PICKER_BADGE: BiText = BiText::new("卡片", "Card");
pub const EMBED_MISSING: BiText = BiText::new("引用的卡片不存在或已移动", "Referenced card note not found or moved");
pub const WIKILINK_EMBED_CARD_TOOLTIP: BiText = BiText::new("嵌入便签卡片 (Shift+Enter)", "Embed card note (Shift+Enter)");

pub fn card_count_label(shown: usize, total: usize, filtered: bool) -> String {
    match locale() {
        Locale::ZhCn => {
            if filtered {
                format!("{} · {shown} / {total} 篇笔记", SUBTITLE_FILTERED.zh)
            } else {
                format!("{} · {total} 篇笔记", SUBTITLE_ALL.zh)
            }
        }
        Locale::En => {
            if filtered {
                format!("{} · {shown} / {total}", SUBTITLE_FILTERED.en)
            } else if total == 1 {
                format!("{} · 1 note", SUBTITLE_ALL.en)
            } else {
                format!("{} · {total} notes", SUBTITLE_ALL.en)
            }
        }
    }
}

pub fn err_convert_too_long(effective: usize, limit: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("文档篇幅为 {effective} 字（上限 {limit} 字），超出卡片笔记限制，无法转换。"),
        Locale::En => format!("Document length is {effective} chars (limit {limit}); too long to convert to a card note."),
    }
}

pub fn err_no_workspace_for_cards() -> &'static str {
    match locale() {
        Locale::ZhCn => "请先打开一个项目空间，再使用卡片笔记。",
        Locale::En => "Open a workspace folder first to use Card Notes.",
    }
}

pub fn time_just_now() -> &'static str {
    match locale() {
        Locale::ZhCn => "刚刚",
        Locale::En => "Just now",
    }
}

pub fn time_today() -> &'static str {
    match locale() {
        Locale::ZhCn => "今天",
        Locale::En => "Today",
    }
}

pub fn time_yesterday() -> &'static str {
    match locale() {
        Locale::ZhCn => "昨天",
        Locale::En => "Yesterday",
    }
}
