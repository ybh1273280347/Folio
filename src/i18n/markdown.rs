use super::{BiText, Locale, locale};

// Slash command titles
pub const SLASH_TEXT: BiText = BiText::new("正文段落", "Paragraph");
pub const SLASH_H1: BiText = BiText::new("一级标题", "Heading 1");
pub const SLASH_H2: BiText = BiText::new("二级标题", "Heading 2");
pub const SLASH_H3: BiText = BiText::new("三级标题", "Heading 3");
pub const SLASH_H4: BiText = BiText::new("四级标题", "Heading 4");
pub const SLASH_BULLET: BiText = BiText::new("无序列表", "Bulleted List");
pub const SLASH_ORDERED: BiText = BiText::new("有序列表", "Numbered List");
pub const SLASH_TODO: BiText = BiText::new("任务待办", "To-do List");
pub const SLASH_QUOTE: BiText = BiText::new("引用块", "Quote");
pub const SLASH_DETAILS: BiText = BiText::new("可折叠区域", "Collapsible Section");
pub const SLASH_CODE: BiText = BiText::new("代码块", "Code Block");
pub const SLASH_TABLE: BiText = BiText::new("Markdown 表格 (3×3)", "Markdown table (3×3)");
pub const SLASH_HTML_TABLE: BiText = BiText::new("HTML 表格 (3×3)", "HTML table (3×3)");
pub const MERGE_CELLS: BiText = BiText::new("合并单元格", "Merge cells");
pub const SPLIT_CELL: BiText = BiText::new("拆分单元格", "Split cell");
pub const TABLE_PASTE_MISMATCH: BiText = BiText::new(
    "无法粘贴。请检查目标区域是否足够大，且合并单元格的位置与来源一致。",
    "Cannot paste. Check that the target fits the copied area and has matching merged cells.",
);
pub const SLASH_MATH: BiText = BiText::new("数学公式块", "Math Block");
pub const SLASH_DIVIDER: BiText = BiText::new("分割线", "Divider");
pub const SLASH_COLUMNS_2: BiText = BiText::new("两栏布局", "2 Columns");
pub const SLASH_COLUMNS_3: BiText = BiText::new("三栏布局", "3 Columns");
pub const SLASH_LINK: BiText = BiText::new("链接", "Link");
pub const SLASH_IMAGE: BiText = BiText::new("插入本地图片", "Insert Local Image");
pub const SLASH_CARD: BiText = BiText::new("嵌入卡片笔记", "Embed Card Note");
pub const SLASH_NEW_CARD: BiText = BiText::new("新建卡片笔记", "New Card Note");
pub const SLASH_BOOKMARK: BiText = BiText::new("网页书签", "Web Bookmark");
pub const SLASH_TWEET: BiText = BiText::new("X 推文", "X Post");
pub const SLASH_EMOJI: BiText = BiText::new("表情符号", "Emoji");

pub const SLASH_SECTION_RECENT: BiText = BiText::new("最近使用", "Recent");
pub const SLASH_SECTION_BASIC: BiText = BiText::new("基本区块", "Basic blocks");
pub const SLASH_SECTION_MEDIA: BiText = BiText::new("媒体与嵌入", "Media & embeds");

pub const BOOKMARK_INPUT_PLACEHOLDER: BiText = BiText::new("以 https://... 格式粘贴", "Paste https://... URL");
pub const BOOKMARK_CREATE_BUTTON: BiText = BiText::new("创建书签", "Create bookmark");
pub const BOOKMARK_HELPER_TEXT: BiText = BiText::new("从链接创建可视化书签。", "Create a visual bookmark from a link.");
pub const BOOKMARK_INVALID_URL: BiText = BiText::new("请输入有效的 http:// 或 https:// 链接", "Enter a valid http:// or https:// URL");

pub const TWEET_INPUT_PLACEHOLDER: BiText = BiText::new("粘贴 X / Twitter 推文链接…", "Paste X / Twitter post URL…");
pub const TWEET_CREATE_BUTTON: BiText = BiText::new("嵌入推文", "Embed post");
pub const TWEET_HELPER_TEXT: BiText = BiText::new("通过官方 oEmbed 创建 X 推文卡片。", "Create an X post card via official oEmbed.");
pub const TWEET_INVALID_URL: BiText = BiText::new("请输入有效的 x.com 或 twitter.com 推文链接", "Enter a valid x.com or twitter.com status URL");

pub const DETAILS_TEMPLATE: BiText = BiText::new(
    "<details open>\n<summary>标题</summary>\n\n正文\n\n</details>",
    "<details open>\n<summary>Title</summary>\n\nContent\n\n</details>",
);

// Placeholders
pub const LINK_INPUT_PLACEHOLDER: BiText = BiText::new("输入链接 URL 或页面路径", "Enter URL or page path");
pub const LINK_TEXT_PLACEHOLDER: BiText = BiText::new("输入显示文本", "Enter link text");
pub const LINK_URL_LABEL: BiText = BiText::new("链接地址", "URL or page");
pub const LINK_TEXT_LABEL: BiText = BiText::new("链接文本", "Link text");
pub const LINK_REMOVE: BiText = BiText::new("移除超链接", "Remove link");
pub const LINK_COPY_URL: BiText = BiText::new("复制链接", "Copy link");
pub const LINK_COPIED: BiText = BiText::new("已复制", "Copied");
pub const LINK_EDIT: BiText = BiText::new("编辑链接", "Edit link");
pub const LINK_OPEN: BiText = BiText::new("打开链接", "Open link");
pub const LINK_PREVIEW_EMPTY: BiText = BiText::new("（空白文档）", "(Empty document)");
pub const SEARCH_DOC_PLACEHOLDER: BiText = BiText::new("在文档中查找…", "Find in document…");
pub const REPLACE_WITH_PLACEHOLDER: BiText = BiText::new("替换为…", "Replace with…");
pub const ANNOTATION_PLACEHOLDER: BiText = BiText::new("输入批注内容 (回车保存)…", "Add annotation (Enter to save)…");

// Image insertion
pub const DIALOG_INSERT_IMAGE: BiText = BiText::new("插入本地图片", "Insert Local Image");
pub const IMAGE_FILTER_LABEL: BiText = BiText::new("图片", "Images");
pub const IMAGE_ALT: BiText = BiText::new("图片", "Image");
pub fn image_markdown_insertion(filename: &str) -> String {
    format!("![{}](<{filename}>)", IMAGE_ALT.get())
}

// Toolbar & menus
pub const BLOCK_TEXT: BiText = BiText::new("正文", "Text");
pub const BLOCK_H1: BiText = BiText::new("一级标题 H1", "Heading 1");
pub const BLOCK_H2: BiText = BiText::new("二级标题 H2", "Heading 2");
pub const BLOCK_H3: BiText = BiText::new("三级标题 H3", "Heading 3");
pub const BLOCK_H4: BiText = BiText::new("四级标题 H4", "Heading 4");
pub const BLOCK_BULLET: BiText = BiText::new("无序列表", "Bulleted list");
pub const BLOCK_ORDERED: BiText = BiText::new("有序列表", "Numbered list");
pub const BLOCK_TODO: BiText = BiText::new("任务列表", "To-do list");
pub const BLOCK_QUOTE: BiText = BiText::new("引用块", "Quote");
pub const BLOCK_CODE: BiText = BiText::new("代码块", "Code block");
pub const HIGHLIGHTER_LABEL: BiText = BiText::new("荧光笔", "Highlight");
pub const TEXT_COLOR_LABEL: BiText = BiText::new("字体颜色", "Text color");
pub const COLOR_PRESETS_EDIT: BiText = BiText::new("编辑", "Edit");
pub const COLOR_PRESETS_DONE: BiText = BiText::new("完成", "Done");
pub const COLOR_PRESET_ADD: BiText = BiText::new("添加色号", "Add color");
pub const COLOR_PRESET_RESET: BiText = BiText::new("恢复默认", "Reset");
pub const COLOR_HEX_PLACEHOLDER: BiText = BiText::new("#rrggbb 如 #dc2626", "#rrggbb e.g. #dc2626");
pub const FOOTNOTE_EDIT_FAILED: BiText = BiText::new("脚注未保存。请检查标识符是否重复，或在源码模式中核对引用。", "Footnote not saved. Check for duplicate identifiers or review the references in source mode.");
pub const COLOR_HEX_INVALID: BiText = BiText::new("请输入 3 或 6 位十六进制色号", "Enter 3 or 6 hex digits");

pub fn emoji_header_query(query: &str) -> String {
    format!(":{query}")
}
pub fn slash_header_query(query: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("过滤: /{query}"),
        Locale::En => format!("Filter: /{query}"),
    }
}

pub fn wikilink_header_query(query: &str) -> String {
    format!("[[{query}")
}
pub fn wikilink_embed_header_query(query: &str, cards_only: bool) -> String {
    if query.is_empty() {
        if cards_only {
            match locale() {
                Locale::ZhCn => "嵌入卡片笔记".to_owned(),
                Locale::En => "Embed card note".to_owned(),
            }
        } else {
            match locale() {
                Locale::ZhCn => "嵌入卡片或图片".to_owned(),
                Locale::En => "Embed card or image".to_owned(),
            }
        }
    } else if cards_only {
        match locale() {
            Locale::ZhCn => format!("嵌入卡片 · {query}"),
            Locale::En => format!("Embed card · {query}"),
        }
    } else {
        format!("![[{query}")
    }
}
pub const WIKILINK_NEW_CARD_ACTION: BiText =
    BiText::new("新建卡片笔记并嵌入", "Create & embed new card");
pub const WIKILINK_CURRENT_DOC_BADGE: BiText = BiText::new("本文标题", "This doc");
pub const WIKILINK_EMBED_IMAGE_TOOLTIP: BiText = BiText::new("嵌入图片 (Shift+Enter)", "Embed image (Shift+Enter)");
pub const WIKILINK_INSERT_LINK_TOOLTIP: BiText = BiText::new("插入链接 (Shift+Enter)", "Insert link (Shift+Enter)");

pub const BLOCK_ACTION_TURN_INTO: BiText = BiText::new("转换成", "Turn into");
pub const BLOCK_ACTION_COLOR: BiText = BiText::new("颜色", "Color");
pub const BLOCK_ACTION_INDENT: BiText = BiText::new("增加缩进", "Increase indent");
pub const BLOCK_ACTION_OUTDENT: BiText = BiText::new("减少缩进", "Decrease indent");
pub const BLOCK_ACTION_IMAGE_CAPTION: BiText = BiText::new("图片标题 (Ctrl+Alt+M)", "Image caption (Ctrl+Alt+M)");
pub const BLOCK_ACTION_MOVE_OUT_OF_COLUMN: BiText = BiText::new("移出分栏", "Move out of column");
pub const BLOCK_ACTION_UNWRAP_COLUMNS: BiText = BiText::new("取消分栏", "Remove columns layout");
pub const BLOCK_ACTION_DELETE: BiText = BiText::new("删除", "Delete");

pub const BLOCK_COLOR_RECENT: BiText = BiText::new("最近使用", "Recently used");
pub const BLOCK_COLOR_TEXT_SECTION: BiText = BiText::new("文本颜色", "Text color");
pub const BLOCK_COLOR_BG_SECTION: BiText = BiText::new("背景颜色", "Background color");
pub const BLOCK_COLOR_DEFAULT_TEXT: BiText = BiText::new("默认文本", "Default text");
pub const BLOCK_COLOR_DEFAULT_BG: BiText = BiText::new("默认背景", "Default background");
pub const BLOCK_COLOR_TEXT_RED: BiText = BiText::new("红色文本", "Red text");
pub const BLOCK_COLOR_TEXT_ORANGE: BiText = BiText::new("橙色文本", "Orange text");
pub const BLOCK_COLOR_TEXT_GREEN: BiText = BiText::new("绿色文本", "Green text");
pub const BLOCK_COLOR_TEXT_TEAL: BiText = BiText::new("青色文本", "Teal text");
pub const BLOCK_COLOR_TEXT_BLUE: BiText = BiText::new("蓝色文本", "Blue text");
pub const BLOCK_COLOR_TEXT_PURPLE: BiText = BiText::new("紫色文本", "Purple text");
pub const BLOCK_COLOR_BG_YELLOW: BiText = BiText::new("黄色背景", "Yellow background");
pub const BLOCK_COLOR_BG_GREEN: BiText = BiText::new("绿色背景", "Green background");
pub const BLOCK_COLOR_BG_BLUE: BiText = BiText::new("蓝色背景", "Blue background");
pub const BLOCK_COLOR_BG_PINK: BiText = BiText::new("粉色背景", "Pink background");
pub const BLOCK_COLOR_BG_ORANGE: BiText = BiText::new("橙色背景", "Orange background");

pub const SAVE_ANNOTATION: BiText = BiText::new("保存批注", "Save annotation");
pub const LOADING_MORE_CONTENT: BiText = BiText::new("正在加载后续内容…", "Loading remaining content…");

// Front Matter inline editing
pub const FM_DELETE_ROW: BiText = BiText::new("删除该行", "Delete property");
pub const FM_ADD_PROPERTY: BiText = BiText::new("添加属性", "Add property");
pub const FM_ADD_ITEM_PLACEHOLDER: BiText = BiText::new("添加…", "Add…");
pub const FM_KEY_PLACEHOLDER: BiText = BiText::new("属性名", "Property name");

pub const FIND_CASE_SENSITIVE: BiText = BiText::new("区分大小写", "Match Case");
pub const FIND_WHOLE_WORD: BiText = BiText::new("全字匹配", "Match Whole Word");
pub const FIND_REGEX: BiText = BiText::new("正则表达式 (Alt+R)", "Regular Expression (Alt+R)");
pub const FIND_INVALID_REGEX: BiText = BiText::new("无效正则", "Invalid regex");
pub const FIND_TOGGLE_REPLACE: BiText = BiText::new("替换 (Ctrl+H)", "Replace (Ctrl+H)");
pub const FIND_PREV: BiText = BiText::new("上一个 (Shift+Enter)", "Previous (Shift+Enter)");
pub const FIND_NEXT: BiText = BiText::new("下一个 (Enter)", "Next (Enter)");
pub const FIND_CLOSE: BiText = BiText::new("关闭 (Esc)", "Close (Esc)");
pub const REPLACE_ONE: BiText = BiText::new("替换当前 (Enter)", "Replace (Enter)");
pub const REPLACE_ALL: BiText = BiText::new("全部替换", "Replace All");
pub const DOC_ANNOTATIONS: BiText = BiText::new("文档批注", "Document Annotations");
pub const DOC_ANNOTATIONS_EMPTY: BiText = BiText::new("暂无批注", "No annotations");
pub const PIN_ANNOTATION: BiText = BiText::new("置顶批注", "Pin annotation");
pub const UNPIN_ANNOTATION: BiText = BiText::new("取消置顶", "Unpin annotation");

// Modals
pub const EDIT_FORMULA_TITLE: BiText = BiText::new("编辑公式", "Edit Formula");
pub const OVERWRITE_IMAGE_TITLE: BiText = BiText::new("替换同名图片？", "Replace Existing Image?");
pub const IMAGE_IMPORT_FAILED: BiText = BiText::new("图片导入失败", "Image Import Failed");

// Outline (src/markdown/outline.rs)
pub const OUTLINE_TITLE: BiText = BiText::new("文档大纲", "Outline");
pub const OUTLINE_EMPTY: BiText = BiText::new("暂无标题", "No headings");

// Empty-page templates
pub const UNTITLED_PAGE_PLACEHOLDER: BiText = BiText::new("无标题页", "Untitled");
pub const TEMPLATE_TODO_LABEL: BiText = BiText::new("待办事项清单", "To-do list");
pub const TEMPLATE_TODO_TITLE: BiText = BiText::new("学习进度跟踪", "Study Progress Tracker");
pub const TEMPLATE_TODO_TODAY_FALLBACK: BiText = BiText::new("今天", "Today");
pub const TEMPLATE_TODO_CH1: BiText = BiText::new("第一章", "Chapter 1");
pub const TEMPLATE_TODO_CH2: BiText = BiText::new("第二章", "Chapter 2");
pub const TEMPLATE_TODO_CH3: BiText = BiText::new("第三章", "Chapter 3");

pub fn today_date_or_fallback() -> String {
    let formatted = chrono::Local::now().format("%Y-%m-%d").to_string();
    if formatted.trim().is_empty() {
        TEMPLATE_TODO_TODAY_FALLBACK.get().to_owned()
    } else {
        formatted
    }
}

pub fn todo_template_markdown() -> String {
    format!(
        "# {}\n\n## {}\n\n- [ ] {}\n- [ ] {}\n- [ ] {}\n",
        TEMPLATE_TODO_TITLE.get(),
        today_date_or_fallback(),
        TEMPLATE_TODO_CH1.get(),
        TEMPLATE_TODO_CH2.get(),
        TEMPLATE_TODO_CH3.get(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_template_contains_heading_date_and_chapters() {
        let md = todo_template_markdown();
        let date = today_date_or_fallback();
        assert!(md.starts_with(&format!("# {}\n\n## {date}\n\n", TEMPLATE_TODO_TITLE.get())));
        assert!(md.contains(&format!("- [ ] {}\n", TEMPLATE_TODO_CH1.get())));
        assert!(md.contains(&format!("- [ ] {}\n", TEMPLATE_TODO_CH2.get())));
        assert!(md.contains(&format!("- [ ] {}\n", TEMPLATE_TODO_CH3.get())));
    }
}
