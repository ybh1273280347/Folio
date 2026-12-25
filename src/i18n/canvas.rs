use super::{BiText, Locale, locale};

// Image dialog
pub const DIALOG_INSERT_IMAGE: BiText = BiText::new("插入图片到画布", "Insert Image to Canvas");
pub const IMAGE_FILTER_LABEL: BiText = BiText::new("图片文件", "Image Files");

pub fn anchor_kind_label(kind: &str) -> &'static str {
    match (locale(), kind) {
        (Locale::ZhCn, "doc") => "文档",
        (Locale::ZhCn, "section") => "章节",
        (Locale::ZhCn, "quote") => "摘录",
        (Locale::ZhCn, "pdf-page") => "PDF页",
        (Locale::ZhCn, "pdf-annot") => "批注",
        (Locale::En, "doc") => "Doc",
        (Locale::En, "section") => "Section",
        (Locale::En, "quote") => "Quote",
        (Locale::En, "pdf-page") => "PDF Page",
        (Locale::En, "pdf-annot") => "Annotation",
        (_, "file") => BiText::new("文件", "File").get(),
        _ => BiText::new("引用", "Ref").get(),
    }
}

pub fn err_json_parse(detail: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("画布 JSON 解析失败：{detail}"),
        Locale::En => format!("Canvas JSON parse failed: {detail}"),
    }
}

pub fn err_create_image_dir(detail: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("创建图片目录失败：{detail}"),
        Locale::En => format!("Failed to create image directory: {detail}"),
    }
}

pub fn err_copy_image(detail: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("复制图片失败：{detail}"),
        Locale::En => format!("Failed to copy image: {detail}"),
    }
}

// Target canvas picker (from Markdown / PDF)
pub const PICKER_TITLE: BiText = BiText::new("发送到画布", "Send to Canvas");
pub const PICKER_OPEN_TAB_BADGE: BiText = BiText::new("已打开", "Open");
pub const PICKER_NEW_PLACEHOLDER: BiText = BiText::new("输入新画布文件名…", "New canvas filename…");
pub const PICKER_BTN_CREATE_AND_ADD: BiText = BiText::new("新建并添加", "Create & Add");

pub fn toast_added_to_canvas(name: &str) -> String {
    match locale() {
        Locale::ZhCn => format!("已添加到画布：{name}"),
        Locale::En => format!("Added to canvas: {name}"),
    }
}

pub fn pdf_page_annotation_preview(page: usize) -> String {
    match locale() {
        Locale::ZhCn => format!("PDF 第 {page} 页批注"),
        Locale::En => format!("PDF page {page} annotation"),
    }
}

// Export & backlinks
pub const TOOLTIP_EXPORT: BiText = BiText::new(
    "导出为 PNG / SVG / PDF（未选中时默认导出全部）",
    "Export to PNG / SVG / PDF (exports all when nothing is selected)",
);
pub const ERR_EXPORT_EMPTY: BiText = BiText::new(
    "当前画布中没有可导出的内容。",
    "Nothing to export on the canvas.",
);
pub const TOOLTIP_BACKLINKS: BiText =
    BiText::new("查看引用此文档的知识画布", "Canvases referencing this document");
pub const BACKLINKS_MENU_HEADER: BiText = BiText::new("画布反向引用", "Canvas Backlinks");
