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
        (Locale::ZhCn, "link") => "链接",
        (Locale::En, "doc") => "Doc",
        (Locale::En, "section") => "Section",
        (Locale::En, "quote") => "Quote",
        (Locale::En, "pdf-page") => "PDF Page",
        (Locale::En, "pdf-annot") => "Annotation",
        (Locale::En, "link") => "Link",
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

// Top toolbar
pub const TOOL_LOCK: BiText = BiText::new(
    "锁定当前工具（绘制后保持连续使用）",
    "Keep selected tool active after drawing",
);
pub const TOOL_HAND: BiText = BiText::new("抓手平移 (H)", "Hand / Pan (H)");
pub const TOOL_SELECT: BiText = BiText::new("选择 (V)", "Selection (V)");
pub const TOOL_RECT: BiText = BiText::new("矩形 (R)", "Rectangle (R)");
pub const TOOL_DIAMOND: BiText = BiText::new("菱形 (D)", "Diamond (D)");
pub const TOOL_ELLIPSE: BiText = BiText::new("椭圆 (O)", "Ellipse (O)");
pub const TOOL_ARROW: BiText = BiText::new("箭头 (A)", "Arrow (A)");
pub const TOOL_LINE: BiText = BiText::new("直线 (L)", "Line (L)");
pub const TOOL_PEN: BiText = BiText::new("画笔 (P)", "Freedraw (P)");
pub const TOOL_TEXT: BiText = BiText::new("文本 (T)", "Text (T)");
pub const TOOL_NOTE: BiText = BiText::new("引用笔记 (N)", "Reference Note (N)");
pub const TOOL_ERASER: BiText = BiText::new(
    "橡皮擦 (E) — 拖拽预览，按 Esc 或切工具可取消，按住 Alt 反选",
    "Eraser (E) — drag to preview, Esc or switch tool to cancel, Alt to unmark",
);
pub const MORE_INSERT_IMAGE: BiText = BiText::new("插入本地图片…", "Insert Image…");
pub const MORE_INSERT_LINK_CARD: BiText = BiText::new("插入外部链接卡片…", "Insert External Link Card…");
pub const MORE_INSERT_NOTE: BiText = BiText::new("引用项目笔记…", "Reference Project Note…");

// Left style panel sections (follows app language)
pub const SEC_STROKE: BiText = BiText::new("描边", "Stroke");
pub const SEC_BACKGROUND: BiText = BiText::new("背景", "Background");
pub const SEC_FILL: BiText = BiText::new("填充", "Fill");
pub const SEC_STROKE_WIDTH: BiText = BiText::new("线宽", "Stroke width");
pub const SEC_STROKE_STYLE: BiText = BiText::new("线型", "Stroke style");
pub const SEC_SLOPPINESS: BiText = BiText::new("手绘感", "Sloppiness");
pub const SEC_EDGES: BiText = BiText::new("边角", "Edges");
pub const SEC_OPACITY: BiText = BiText::new("不透明度", "Opacity");
pub const SEC_FONT_SIZE: BiText = BiText::new("字号", "Font size");
pub const SEC_FONT_FAMILY: BiText = BiText::new("字体", "Font family");
pub const SEC_TEXT_ALIGN: BiText = BiText::new("对齐", "Text align");
pub const SEC_BRUSH: BiText = BiText::new("笔刷", "Brush");
pub const SEC_LAYERS: BiText = BiText::new("层级", "Layers");
pub const SEC_ACTIONS: BiText = BiText::new("操作", "Actions");

// Style option tooltips
pub const STROKE_NONE: BiText = BiText::new("无描边", "No stroke");
pub const BG_TRANSPARENT: BiText = BiText::new("透明背景", "Transparent");
pub const MORE_COLORS: BiText = BiText::new("展开更多颜色", "More colors");
pub const FILL_HACHURE: BiText = BiText::new("条纹", "Hachure");
pub const FILL_CROSSHATCH: BiText = BiText::new("网格", "Cross-hatch");
pub const FILL_SOLID: BiText = BiText::new("实心", "Solid");
pub const STYLE_SOLID: BiText = BiText::new("实线", "Solid");
pub const STYLE_DASHED: BiText = BiText::new("虚线", "Dashed");
pub const STYLE_DOTTED: BiText = BiText::new("点线", "Dotted");
pub const LINE_STRAIGHT: BiText = BiText::new("折线", "Straight");
pub const LINE_CURVED: BiText = BiText::new("平滑曲线", "Curved");
pub const ROUGH_CLEAN: BiText = BiText::new("工整", "Architect");
pub const ROUGH_ARTIST: BiText = BiText::new("手绘", "Artist");
pub const ROUGH_CARTOONIST: BiText = BiText::new("狂野", "Cartoonist");
pub const EDGE_SHARP: BiText = BiText::new("直角", "Sharp");
pub const EDGE_ROUNDED: BiText = BiText::new("圆角", "Rounded");
pub const FONT_HAND: BiText = BiText::new("手绘字体", "Hand-drawn");
pub const FONT_UI: BiText = BiText::new("常规字体（跟随设置）", "Regular (follows UI font settings)");
pub const BRUSH_INK: BiText = BiText::new("钢笔", "Ink");
pub const BRUSH_PENCIL: BiText = BiText::new("铅笔", "Pencil");
pub const BRUSH_DRY: BiText = BiText::new("飞白", "Dry");
pub const LAYER_BACK: BiText = BiText::new("置于底层", "Send to back");
pub const LAYER_BACKWARD: BiText = BiText::new("下移一层", "Send backward");
pub const LAYER_FORWARD: BiText = BiText::new("上移一层", "Bring forward");
pub const LAYER_FRONT: BiText = BiText::new("置于顶层", "Bring to front");
pub const ACTION_DUPLICATE: BiText = BiText::new("创建副本 (Ctrl+D)", "Duplicate (Ctrl+D)");
pub const ACTION_DELETE: BiText = BiText::new("删除 (Delete)", "Delete (Delete)");
pub const ACTION_LINK: BiText = BiText::new("挂载 / 编辑链接 (Ctrl+K)", "Attach / Edit Link (Ctrl+K)");

// Link dialog & card
pub const LINK_DIALOG_CREATE_TITLE: BiText = BiText::new("插入外部链接卡片", "Insert External Link Card");
pub const LINK_DIALOG_ATTACH_TITLE: BiText = BiText::new("挂载链接到元素", "Attach Link to Element");
pub const LINK_URL_PLACEHOLDER: BiText = BiText::new("输入链接地址，如 https://github.com/...", "Enter URL, e.g. https://github.com/...");
pub const LINK_TITLE_PLACEHOLDER: BiText = BiText::new("卡片标题（可选，留空显示域名）", "Card title (optional, defaults to host)");
pub const LINK_PICK_DOC: BiText = BiText::new("选择项目文档…", "Pick Project Document…");
pub const LINK_REMOVE: BiText = BiText::new("移除链接", "Remove Link");
pub const LINK_CONFIRM: BiText = BiText::new("确定", "Confirm");
pub const LINK_CANCEL: BiText = BiText::new("取消", "Cancel");
pub const LINK_INVALID_URL: BiText = BiText::new("请输入有效的 http:// 或 https:// 链接。", "Please enter a valid http:// or https:// URL.");
pub const DOC_OPEN_HINT: BiText = BiText::new("点击打开文档", "Click to open document");

// Context menu & zoom
pub const CTX_LINK: BiText = BiText::new("挂载 / 编辑链接 (Ctrl+K)", "Attach / Edit Link (Ctrl+K)");
pub const CTX_NOTE: BiText = BiText::new("在此处引用笔记…", "Reference Note Here…");
pub const CTX_NEW_CARD: BiText = BiText::new("在此处新建卡片笔记", "New Card Note Here");
pub const PICKER_NEW_CARD: BiText = BiText::new("新建卡片并放入画布", "New card note here");
pub const CTX_LINK_CARD: BiText = BiText::new("在此处插入外部链接…", "Insert Link Card Here…");
pub const CTX_IMAGE: BiText = BiText::new("插入本地图片…", "Insert Image…");
pub const CTX_FIT: BiText = BiText::new("适应全部内容 (Ctrl+0)", "Zoom to Fit (Ctrl+0)");
pub const ZOOM_OUT: BiText = BiText::new("缩小 (Ctrl+-)", "Zoom Out (Ctrl+-)");
pub const ZOOM_FIT: BiText = BiText::new("适应全部内容 (Ctrl+0)", "Zoom to Fit (Ctrl+0)");
pub const ZOOM_IN: BiText = BiText::new("放大 (Ctrl+=)", "Zoom In (Ctrl+=)");
pub const ZOOM_100: BiText = BiText::new("复位 100%", "Reset to 100%");
