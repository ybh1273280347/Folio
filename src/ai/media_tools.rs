//! Favorite model persistence, clipboard/file image encoding, and tool call summary/diff builders.

use super::*;

fn favorite_models_path() -> Option<PathBuf> {
    crate::storage::data_directory()
        .ok()
        .map(|d| d.join("ai-favorite-models.json"))
}

pub(super) fn load_favorite_models() -> HashSet<String> {
    let Some(path) = favorite_models_path() else {
        return HashSet::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return HashSet::new();
    };
    serde_json::from_str::<Vec<String>>(&text)
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

pub(super) fn save_favorite_models(favs: &HashSet<String>) {
    let Some(path) = favorite_models_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut items: Vec<&String> = favs.iter().collect();
    items.sort();
    if let Ok(json) = serde_json::to_string_pretty(&items) {
        let _ = std::fs::write(path, json);
    }
}

pub(super) fn is_image_file_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
    )
}

fn convert_bytes_to_png(bytes: &[u8], src_format: image::ImageFormat) -> Result<Vec<u8>, String> {
    let decoded = image::load_from_memory_with_format(bytes, src_format)
        .map_err(|e| crate::i18n::ai::err_decode_image(&e))?;
    let mut out = Vec::new();
    decoded
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|e| crate::i18n::ai::err_encode_png(&e))?;
    Ok(out)
}

pub(super) fn clipboard_image_to_pasted(id: u64, img: &gpui::Image) -> Result<PastedImage, String> {
    let (gpui_fmt, mime, bytes) = match img.format {
        ImageFormat::Png => (ImageFormat::Png, "image/png", img.bytes.clone()),
        ImageFormat::Jpeg => (ImageFormat::Jpeg, "image/jpeg", img.bytes.clone()),
        ImageFormat::Webp => (ImageFormat::Webp, "image/webp", img.bytes.clone()),
        ImageFormat::Gif => (ImageFormat::Gif, "image/gif", img.bytes.clone()),
        ImageFormat::Bmp => (
            ImageFormat::Png,
            "image/png",
            convert_bytes_to_png(&img.bytes, image::ImageFormat::Bmp)?,
        ),
        ImageFormat::Tiff => (
            ImageFormat::Png,
            "image/png",
            convert_bytes_to_png(&img.bytes, image::ImageFormat::Tiff)?,
        ),
        ImageFormat::Svg => return Err(crate::i18n::ai::ERR_PASTE_SVG.get().to_owned()),
        ImageFormat::Ico | ImageFormat::Pnm => {
            return Err(crate::i18n::ai::ERR_PASTE_IMAGE_FORMAT.get().to_owned())
        }
    };
    let data_b64 = encode_base64(&bytes);
    let render_img = Arc::new(gpui::Image::from_bytes(gpui_fmt, bytes));
    Ok(PastedImage {
        id,
        image: render_img,
        mime_type: mime.to_owned(),
        data_b64,
        label: crate::i18n::ai::image_label(id),
    })
}

impl PastedImage {
    pub(super) fn from_pi(id: u64, block: &Value) -> Option<Self> {
        if block["type"].as_str()? != "image" {
            return None;
        }
        let mime_type = block["mimeType"].as_str()?;
        let format = match mime_type {
            "image/png" => ImageFormat::Png,
            "image/jpeg" => ImageFormat::Jpeg,
            "image/webp" => ImageFormat::Webp,
            "image/gif" => ImageFormat::Gif,
            _ => return None,
        };
        let data = block["data"].as_str()?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
        Some(Self {
            id,
            image: Arc::new(gpui::Image::from_bytes(format, bytes)),
            mime_type: mime_type.to_owned(),
            data_b64: data.to_owned(),
            label: crate::i18n::ai::image_label(id),
        })
    }
}

pub(super) fn file_path_to_pasted_image(id: u64, path: &Path) -> Result<PastedImage, String> {
    let bytes = std::fs::read(path).map_err(|e| crate::i18n::ai::err_read_image(&e))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let (gpui_fmt, mime, final_bytes) = match ext.as_str() {
        "png" => (ImageFormat::Png, "image/png", bytes),
        "jpg" | "jpeg" => (ImageFormat::Jpeg, "image/jpeg", bytes),
        "webp" => (ImageFormat::Webp, "image/webp", bytes),
        "gif" => (ImageFormat::Gif, "image/gif", bytes),
        "bmp" => (
            ImageFormat::Png,
            "image/png",
            convert_bytes_to_png(&bytes, image::ImageFormat::Bmp)?,
        ),
        _ => return Err(crate::i18n::ai::ERR_UNSUPPORTED_IMAGE_FORMAT.get().to_owned()),
    };
    let label = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| crate::i18n::ai::image_label(id));
    let data_b64 = encode_base64(&final_bytes);
    let render_img = Arc::new(gpui::Image::from_bytes(gpui_fmt, final_bytes));
    Ok(PastedImage {
        id,
        image: render_img,
        mime_type: mime.to_owned(),
        data_b64,
        label,
    })
}

pub(super) fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub(super) fn parse_model(val: &Value) -> Option<ModelInfo> {
    let id = val.get("id")?.as_str()?.to_owned();
    let provider = val
        .get("provider")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let name = val
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&id)
        .to_owned();
    let reasoning = val
        .get("reasoning")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Some(ModelInfo {
        provider,
        id,
        name,
        reasoning,
    })
}

pub(super) fn extract_text_content(val: Option<&Value>) -> String {
    let Some(val) = val else {
        return String::new();
    };
    match val {
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|b| {
                if b.get("type").and_then(|v| v.as_str()) == Some("text") {
                    b.get("text").and_then(|v| v.as_str()).map(str::to_owned)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

pub(super) fn extract_path_arg(args: &Value) -> Option<String> {
    args.get("path")
        .or_else(|| args.get("file_path"))
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

pub(super) fn summarize_tool_call(name: &str, args: &Value, diffs: &[FileDiff]) -> String {
    if let Some(first) = diffs.first() {
        let fname = Path::new(&first.path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| first.path.clone());
        return crate::i18n::ai::edited_diff(&fname, first.added, first.removed);
    }
    match name {
        "folio_tags_list" => crate::i18n::ai::TOOL_TAGS_LIST.get().into(),
        "folio_files_query" => crate::i18n::ai::TOOL_FILES_QUERY.get().into(),
        "folio_file_tags_update" => {
            if let Some(folder) = args["under_directory"].as_str() {
                crate::i18n::ai::tool_edit_folder_tags(folder)
            } else {
                crate::i18n::ai::tool_edit_files_tags(args["paths"].as_array().map_or(0, Vec::len))
            }
        }
        "folio_tags_manage" => crate::i18n::ai::tool_manage_tag(args["tag"].as_str().unwrap_or_default()),
        "folio_kb_search" => {
            let summary = args["intent"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| args["searches"][0]["query"].as_str())
                .unwrap_or("");
            let query: String = summary.chars().take(48).collect();
            crate::i18n::ai::tool_kb_search(&query)
        }
        "folio_kb_status" => crate::i18n::ai::TOOL_KB_STATUS.get().into(),
        "folio_kb_reindex" => crate::i18n::ai::TOOL_KB_REINDEX.get().into(),
        "folio_graph_neighbors" => crate::i18n::ai::tool_graph_neighbors(args["path"].as_str().unwrap_or_default()),
        "folio_graph_overview" => crate::i18n::ai::TOOL_GRAPH_OVERVIEW.get().into(),
        "folio_graph_path" => crate::i18n::ai::tool_graph_path(
            args["from_path"].as_str().unwrap_or_default(),
            args["to_path"].as_str().unwrap_or_default(),
        ),
        "folio_pdf_read" => crate::i18n::ai::tool_pdf_read(args["path"].as_str().unwrap_or_default()),
        "folio_tex_compile" => {
            if let Some(folder) = args["under_directory"].as_str() {
                crate::i18n::ai::tool_compile_tex_folder(folder)
            } else if let Some(paths) = args["paths"].as_array() {
                crate::i18n::ai::tool_compile_tex_files(paths.len())
            } else {
                crate::i18n::ai::TOOL_COMPILE_TEX.get().into()
            }
        }
        "folio_drawio_read" => crate::i18n::ai::tool_drawio("read", args["path"].as_str().unwrap_or_default()),
        "folio_drawio_create" => crate::i18n::ai::tool_drawio("create", args["path"].as_str().unwrap_or_default()),
        "folio_drawio_update" => crate::i18n::ai::tool_drawio("update", args["path"].as_str().unwrap_or_default()),
        "folio_drawio_get_selection" => "读取 Draw.io 选区".into(),
        "folio_drawio_edit_cells" => format!(
            "编辑 Draw.io 元素 ({})",
            args["operations"].as_array().map_or(0, Vec::len)
        ),
        "folio_canvas_read" => format!("读取画布 {}", args["path"].as_str().unwrap_or_default()),
        "folio_canvas_get_selection" => "读取当前画布选区".into(),
        "folio_canvas_create" => format!("新建画布 {}", args["path"].as_str().unwrap_or_default()),
        "folio_canvas_apply_ops" => format!(
            "修改画布 ({} 项操作)",
            args["ops"].as_array().map_or(0, Vec::len)
        ),
        "folio_canvas_layout" => format!("整理画布导图布局 {}", args["path"].as_str().unwrap_or_default()),
        "run_python" => crate::i18n::ai::TOOL_RUN_PYTHON.get().into(),
        "bash" | "powershell" => args
            .get("command")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or(name)
            .chars()
            .take(64)
            .collect(),
        "read" | "edit" | "write" => {
            let path = extract_path_arg(args).unwrap_or_default();
            format!("{name} {path}")
        }
        "grep" | "find" | "ls" => {
            let pat = args
                .get("pattern")
                .or_else(|| args.get("path"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            format!("{name} {pat}")
        }
        _ => format!("{name} {}", serde_json::to_string(args).expect("tool arguments are JSON")),
    }
}

pub(super) fn build_diffs_for_tool(
    name: &str,
    args: &Value,
    write_before: Option<&str>,
    edit_patch: Option<&str>,
) -> Vec<FileDiff> {
    let path = extract_path_arg(args).unwrap_or_else(|| "file".to_owned());
    match name {
        "edit" => {
            if let Some(patch) = edit_patch
                && let Some(diff) = FileDiff::from_edit_patch(path.clone(), patch)
            {
                return vec![diff];
            }
            let edits = args.get("edits").and_then(Value::as_array)
                .map_or(std::slice::from_ref(args), Vec::as_slice);
            let mut diff = FileDiff { path, ..Default::default() };
            for edit in edits {
                let old_t = edit
                    .get("oldText")
                    .or_else(|| edit.get("old_text"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let new_t = edit
                    .get("newText")
                    .or_else(|| edit.get("new_text"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !old_t.is_empty() || !new_t.is_empty() {
                    if !diff.lines.is_empty() && diff.lines.last() != Some(&DiffLine::Ellipsis) {
                        diff.lines.push(DiffLine::Ellipsis);
                    }
                    diff.append_preview(old_t, new_t, false);
                }
            }
            if diff.lines.is_empty() { Vec::new() } else { vec![diff] }
        }
        "write" => {
            let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
            if content.is_empty() && write_before.is_none() {
                return Vec::new();
            }
            let mut diff = FileDiff { path, ..Default::default() };
            diff.append_preview(write_before.unwrap_or(""), content, true);
            vec![diff]
        }
        _ => Vec::new(),
    }
}

pub(super) fn path_for_prompt(cwd: &Path, file: &Path) -> String {
    if let Ok(rel) = file.strip_prefix(cwd) {
        return rel.to_string_lossy().replace('\\', "/");
    }
    file.to_string_lossy().replace('\\', "/")
}