//! Workspace PDF toolbox channel for AI (`folio_pdf_*` operations).
//! Runs non-destructive `folio_pdf::ops` operations on a background executor with
//! strict project-root boundary checks and file-tree refresh upon completion.

use super::super::Workspace;
use crate::{
    ai::{WorkspaceToolAction, WorkspaceToolRequest},
    files,
};
use folio_pdf::ops::{self, OpsFailure, PdfMetadata};
use gpui_kit::{Context, Window};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Debug, Deserialize)]
struct PdfOperation {
    operation: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InfoParams {
    path: String,
    password: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MetadataUpdateParams {
    path: String,
    output_path: Option<String>,
    password: Option<String>,
    title: Option<String>,
    author: Option<String>,
    subject: Option<String>,
    keywords: Option<String>,
    #[serde(default)]
    overwrite: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeParams {
    paths: Vec<String>,
    output_path: String,
    #[serde(default)]
    overwrite: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SplitParams {
    path: String,
    password: Option<String>,
    /// `"extract"` | `"every"` | `"ranges"`
    mode: String,
    /// For `"extract"`: e.g. `"1-3,5,end-1-end"`.
    range: Option<String>,
    /// For `"every"`: pages per output PDF.
    every: Option<usize>,
    /// For `"ranges"`: list of range expressions.
    ranges: Option<Vec<String>>,
    /// Output file path (for `"extract"`) or output directory (for `"every"` / `"ranges"`).
    output_path: Option<String>,
    #[serde(default)]
    overwrite: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EditPagesParams {
    path: String,
    output_path: Option<String>,
    password: Option<String>,
    /// `"rotate"` | `"delete"` | `"reorder"`
    action: String,
    range: Option<String>,
    degrees: Option<i32>,
    #[serde(default)]
    overwrite: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecurityParams {
    path: String,
    output_path: Option<String>,
    /// `"encrypt"` | `"decrypt"`
    action: String,
    open_password: Option<String>,
    user_password: Option<String>,
    owner_password: Option<String>,
    #[serde(default)]
    overwrite: bool,
}

fn err_result(code: &str, message: impl Into<String>) -> Value {
    json!({
        "status": "error",
        "error": {
            "code": code,
            "message": message.into(),
            "retryable": false
        }
    })
}

fn map_ops_err(err: OpsFailure) -> Value {
    let code = match &err {
        OpsFailure::Locked => "pdf_locked",
        OpsFailure::InvalidInput(_) => "invalid_request",
        OpsFailure::Unsupported(_) => "unsupported_pdf",
        OpsFailure::Failed(_) => "pdf_operation_failed",
    };
    err_result(code, err.to_string())
}

fn resolve_input_pdf(root: &Path, relative: &str) -> Result<PathBuf, Value> {
    let resolved = files::project_path(root, relative)
        .map_err(|e| err_result("invalid_path", e.to_string()))?;
    if !resolved.is_file() || !files::is_pdf(&resolved) {
        return Err(err_result(
            "not_a_pdf",
            format!("路径不是有效的 PDF 文件：{relative}"),
        ));
    }
    Ok(resolved)
}

/// Resolve a new or existing output file path strictly inside `root`.
fn resolve_output_path(root: &Path, relative: &str, overwrite: bool) -> Result<PathBuf, Value> {
    let rel_path = Path::new(relative);
    if relative.trim().is_empty()
        || rel_path.is_absolute()
        || rel_path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(err_result(
            "invalid_path",
            crate::i18n::workspace::ERR_OUTSIDE_PROJECT.get(),
        ));
    }
    let canonical_root = dunce::canonicalize(root)
        .map_err(|e| err_result("project_unavailable", e.to_string()))?;
    let mut target = canonical_root.join(rel_path);
    if target.extension().is_none() {
        target.set_extension("pdf");
    }
    if let Some(parent) = target.parent()
        && parent.exists()
    {
        let canon_parent = dunce::canonicalize(parent)
            .map_err(|e| err_result("invalid_path", e.to_string()))?;
        if !canon_parent.starts_with(&canonical_root) {
            return Err(err_result(
                "invalid_path",
                crate::i18n::workspace::ERR_OUTSIDE_PROJECT.get(),
            ));
        }
    }
    if target.exists() && !overwrite {
        return Err(err_result(
            "output_exists",
            format!("输出文件已存在（未启用 overwrite）：{relative}"),
        ));
    }
    Ok(target)
}

fn resolve_output_dir(root: &Path, relative: Option<&str>, fallback: &Path) -> Result<PathBuf, Value> {
    let Some(rel) = relative.map(str::trim).filter(|s| !s.is_empty() && *s != ".") else {
        return Ok(fallback.to_path_buf());
    };
    let rel_path = Path::new(rel);
    if rel_path.is_absolute()
        || rel_path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(err_result(
            "invalid_path",
            crate::i18n::workspace::ERR_OUTSIDE_PROJECT.get(),
        ));
    }
    let canonical_root = dunce::canonicalize(root)
        .map_err(|e| err_result("project_unavailable", e.to_string()))?;
    let target = canonical_root.join(rel_path);
    Ok(target)
}

fn rel_slash(root: &Path, full: &Path) -> String {
    let root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let full = dunce::canonicalize(full).unwrap_or_else(|_| full.to_path_buf());
    full.strip_prefix(&root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| full.to_string_lossy().replace('\\', "/"))
}

fn default_sibling_pdf(source: &Path, suffix: &str) -> Result<PathBuf, Value> {
    let dir = source.parent().unwrap_or_else(|| Path::new("."));
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("document");
    crate::workspace::pdf_tools::unique_pdf_output_path(dir, &format!("{stem}-{suffix}.pdf"), stem)
        .map_err(|e| err_result("output_path_failed", e))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), Value> {
    let parent = path
        .parent()
        .ok_or_else(|| err_result("write_failed", "无效输出目录"))?;
    fs::create_dir_all(parent).map_err(|e| err_result("write_failed", e.to_string()))?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| err_result("write_failed", e.to_string()))?;
    io::Write::write_all(&mut staged, bytes)
        .map_err(|e| err_result("write_failed", e.to_string()))?;
    staged
        .persist(path)
        .map_err(|e| err_result("write_failed", e.error.to_string()))?;
    Ok(())
}

fn execute_pdf_operation(
    root: &Path,
    op: PdfOperation,
    cancelled: &AtomicBool,
) -> (Value, bool) {
    if matches!(op.operation.as_str(), "info" | "metadata_update") {
        let items = match super::batch_items(&op.params) {
            Ok(Some(items)) => items,
            Ok(None) => return execute_one(root, op, cancelled, &[]),
            Err(message) => return (err_result("invalid_request", message), false),
        };
        let mut reserved = Vec::new();
        if op.operation == "metadata_update" {
            for item in items {
                if let Some(path) = item["path"].as_str()
                    && let Ok(input) = resolve_input_pdf(root, path)
                {
                    reserved.push(input);
                }
            }
        }
        let mut wrote = false;
        let mut remaining = 128 * 1024;
        let mut results = Vec::with_capacity(items.len());
        for params in items {
            if cancelled.load(Ordering::Relaxed) {
                return (json!({"status":"cancelled"}), wrote);
            }
            let one = PdfOperation { operation: op.operation.clone(), params: params.clone() };
            let (result, saved) = execute_one(root, one, cancelled, &reserved);
            if saved {
                wrote = true;
                let output = root.join(result["output_path"].as_str().unwrap());
                match dunce::canonicalize(output) {
                    Ok(path) => reserved.push(path),
                    Err(e) => return (err_result("output_path_failed", e.to_string()), true),
                }
                results.push(result);
            } else {
                results.push(super::bounded_read(result, &mut remaining));
            }
        }
        return (super::batch_result(results), wrote);
    }
    execute_one(root, op, cancelled, &[])
}

fn execute_one(
    root: &Path,
    op: PdfOperation,
    cancelled: &AtomicBool,
    reserved: &[PathBuf],
) -> (Value, bool) {
    if cancelled.load(Ordering::Relaxed) {
        return (json!({ "status": "cancelled" }), false);
    }

    match op.operation.as_str() {
        "info" => {
            let params: InfoParams = match serde_json::from_value(op.params) {
                Ok(p) => p,
                Err(e) => return (err_result("invalid_request", e.to_string()), false),
            };
            let source = match resolve_input_pdf(root, &params.path) {
                Ok(p) => p,
                Err(e) => return (e, false),
            };
            let bytes = match fs::read(&source) {
                Ok(b) => b,
                Err(e) => return (err_result("read_failed", e.to_string()), false),
            };
            match ops::inspect_info(&bytes, params.password.as_deref()) {
                Ok(info) => (
                    json!({
                        "status": "ok",
                        "path": rel_slash(root, &source),
                        "version": info.version,
                        "page_count": info.page_count,
                        "byte_len": info.byte_len,
                        "encrypted": info.encrypted,
                        "first_page_size_pt": info.first_page_size.map(|(w, h)| json!({ "width": w, "height": h })),
                        "metadata": {
                            "title": info.metadata.title,
                            "author": info.metadata.author,
                            "subject": info.metadata.subject,
                            "keywords": info.metadata.keywords,
                            "creator": info.metadata.creator,
                            "producer": info.metadata.producer,
                        }
                    }),
                    false,
                ),
                Err(e) => (map_ops_err(e), false),
            }
        }
        "metadata_update" => {
            let params: MetadataUpdateParams = match serde_json::from_value(op.params) {
                Ok(p) => p,
                Err(e) => return (err_result("invalid_request", e.to_string()), false),
            };
            let source = match resolve_input_pdf(root, &params.path) {
                Ok(p) => p,
                Err(e) => return (e, false),
            };
            let dest = match params.output_path.as_deref() {
                Some(out) => match resolve_output_path(root, out, params.overwrite) {
                    Ok(p) => p,
                    Err(e) => return (e, false),
                },
                None => match default_sibling_pdf(&source, "meta") {
                    Ok(p) => p,
                    Err(e) => return (e, false),
                },
            };
            if !reserved.is_empty() && dest.exists() {
                let canonical = match dunce::canonicalize(&dest) {
                    Ok(path) => path,
                    Err(e) => return (err_result("invalid_path", e.to_string()), false),
                };
                if reserved.contains(&canonical) {
                    return (err_result("output_conflict", "输出与本批输入或已写入的文件冲突"), false);
                }
            }
            let bytes = match fs::read(&source) {
                Ok(b) => b,
                Err(e) => return (err_result("read_failed", e.to_string()), false),
            };
            let current = match ops::inspect_info(&bytes, params.password.as_deref()) {
                Ok(info) => info.metadata,
                Err(e) => return (map_ops_err(e), false),
            };
            let patch = PdfMetadata {
                title: params.title.unwrap_or(current.title),
                author: params.author.unwrap_or(current.author),
                subject: params.subject.unwrap_or(current.subject),
                keywords: params.keywords.unwrap_or(current.keywords),
                ..Default::default()
            };
            let out = match ops::update_metadata(&bytes, params.password.as_deref(), &patch) {
                Ok(b) => b,
                Err(e) => return (map_ops_err(e), false),
            };
            if cancelled.load(Ordering::Relaxed) {
                return (json!({"status":"cancelled"}), false);
            }
            if let Err(e) = write_atomic(&dest, &out) {
                return (e, false);
            }
            (
                json!({
                    "status": "ok",
                    "output_path": rel_slash(root, &dest),
                    "byte_len": out.len(),
                }),
                true,
            )
        }
        "merge" => {
            let params: MergeParams = match serde_json::from_value(op.params) {
                Ok(p) => p,
                Err(e) => return (err_result("invalid_request", e.to_string()), false),
            };
            if params.paths.len() < 2 {
                return (err_result("invalid_request", "合并至少需要 2 个 PDF 路径"), false);
            }
            let dest = match resolve_output_path(root, &params.output_path, params.overwrite) {
                Ok(p) => p,
                Err(e) => return (e, false),
            };
            let mut raw_docs = Vec::with_capacity(params.paths.len());
            for rel in &params.paths {
                let source = match resolve_input_pdf(root, rel) {
                    Ok(p) => p,
                    Err(e) => return (e, false),
                };
                let bytes = match fs::read(&source) {
                    Ok(b) => b,
                    Err(e) => return (err_result("read_failed", e.to_string()), false),
                };
                raw_docs.push(bytes);
            }
            let inputs: Vec<(&[u8], Option<&str>)> =
                raw_docs.iter().map(|b| (b.as_slice(), None)).collect();
            let out = match ops::merge_pdfs(&inputs) {
                Ok(b) => b,
                Err(e) => return (map_ops_err(e), false),
            };
            if let Err(e) = write_atomic(&dest, &out) {
                return (e, false);
            }
            let page_count = ops::inspect_info(&out, None).map(|i| i.page_count).unwrap_or(0);
            (
                json!({
                    "status": "ok",
                    "output_path": rel_slash(root, &dest),
                    "page_count": page_count,
                    "byte_len": out.len(),
                }),
                true,
            )
        }
        "split" => {
            let params: SplitParams = match serde_json::from_value(op.params) {
                Ok(p) => p,
                Err(e) => return (err_result("invalid_request", e.to_string()), false),
            };
            let source = match resolve_input_pdf(root, &params.path) {
                Ok(p) => p,
                Err(e) => return (e, false),
            };
            let bytes = match fs::read(&source) {
                Ok(b) => b,
                Err(e) => return (err_result("read_failed", e.to_string()), false),
            };
            let source_dir = source.parent().unwrap_or(root);
            let stem = source
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("document");

            match params.mode.as_str() {
                "extract" => {
                    let Some(range) = params.range.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                        return (err_result("invalid_request", "mode=extract 必须提供 range 参数"), false);
                    };
                    let dest = match params.output_path.as_deref() {
                        Some(out) => match resolve_output_path(root, out, params.overwrite) {
                            Ok(p) => p,
                            Err(e) => return (e, false),
                        },
                        None => match default_sibling_pdf(&source, "extracted") {
                            Ok(p) => p,
                            Err(e) => return (e, false),
                        },
                    };
                    let out = match ops::extract_pages(&bytes, params.password.as_deref(), range) {
                        Ok(b) => b,
                        Err(e) => return (map_ops_err(e), false),
                    };
                    if let Err(e) = write_atomic(&dest, &out) {
                        return (e, false);
                    }
                    let page_count = ops::inspect_info(&out, None).map(|i| i.page_count).unwrap_or(0);
                    (
                        json!({
                            "status": "ok",
                            "outputs": [{
                                "path": rel_slash(root, &dest),
                                "page_count": page_count,
                                "byte_len": out.len(),
                            }]
                        }),
                        true,
                    )
                }
                "every" => {
                    let Some(every) = params.every.filter(|&n| n > 0) else {
                        return (err_result("invalid_request", "mode=every 必须提供大于 0 的 every 参数"), false);
                    };
                    let out_dir = match resolve_output_dir(root, params.output_path.as_deref(), source_dir) {
                        Ok(d) => d,
                        Err(e) => return (e, false),
                    };
                    let parts = match ops::split_every(&bytes, params.password.as_deref(), every) {
                        Ok(p) => p,
                        Err(e) => return (map_ops_err(e), false),
                    };
                    let mut outputs = Vec::with_capacity(parts.len());
                    for (label, data) in parts {
                        let dest = if params.overwrite {
                            out_dir.join(format!("{stem}-{label}.pdf"))
                        } else {
                            match crate::workspace::pdf_tools::unique_pdf_output_path(
                                &out_dir,
                                &format!("{stem}-{label}.pdf"),
                                stem,
                            ) {
                                Ok(p) => p,
                                Err(e) => return (err_result("output_path_failed", e), false),
                            }
                        };
                        if let Err(e) = write_atomic(&dest, &data) {
                            return (e, false);
                        }
                        outputs.push(json!({
                            "path": rel_slash(root, &dest),
                            "byte_len": data.len(),
                        }));
                    }
                    (json!({ "status": "ok", "outputs": outputs }), true)
                }
                "ranges" => {
                    let Some(ranges) = params.ranges.as_ref().filter(|r| !r.is_empty()) else {
                        return (err_result("invalid_request", "mode=ranges 必须提供非空 ranges 数组"), false);
                    };
                    let out_dir = match resolve_output_dir(root, params.output_path.as_deref(), source_dir) {
                        Ok(d) => d,
                        Err(e) => return (e, false),
                    };
                    let refs: Vec<&str> = ranges.iter().map(String::as_str).collect();
                    let parts = match ops::split_ranges(&bytes, params.password.as_deref(), &refs) {
                        Ok(p) => p,
                        Err(e) => return (map_ops_err(e), false),
                    };
                    let mut outputs = Vec::with_capacity(parts.len());
                    for (label, data) in parts {
                        let dest = if params.overwrite {
                            out_dir.join(format!("{stem}-{label}.pdf"))
                        } else {
                            match crate::workspace::pdf_tools::unique_pdf_output_path(
                                &out_dir,
                                &format!("{stem}-{label}.pdf"),
                                stem,
                            ) {
                                Ok(p) => p,
                                Err(e) => return (err_result("output_path_failed", e), false),
                            }
                        };
                        if let Err(e) = write_atomic(&dest, &data) {
                            return (e, false);
                        }
                        outputs.push(json!({
                            "path": rel_slash(root, &dest),
                            "byte_len": data.len(),
                        }));
                    }
                    (json!({ "status": "ok", "outputs": outputs }), true)
                }
                other => (
                    err_result("invalid_request", format!("不支持的拆分模式：{other}")),
                    false,
                ),
            }
        }
        "edit_pages" => {
            let params: EditPagesParams = match serde_json::from_value(op.params) {
                Ok(p) => p,
                Err(e) => return (err_result("invalid_request", e.to_string()), false),
            };
            let source = match resolve_input_pdf(root, &params.path) {
                Ok(p) => p,
                Err(e) => return (e, false),
            };
            let suffix = if params.action == "rotate" { "rotated" } else { "edited" };
            let dest = match params.output_path.as_deref() {
                Some(out) => match resolve_output_path(root, out, params.overwrite) {
                    Ok(p) => p,
                    Err(e) => return (e, false),
                },
                None => match default_sibling_pdf(&source, suffix) {
                    Ok(p) => p,
                    Err(e) => return (e, false),
                },
            };
            let bytes = match fs::read(&source) {
                Ok(b) => b,
                Err(e) => return (err_result("read_failed", e.to_string()), false),
            };
            let out = match params.action.as_str() {
                "rotate" => {
                    let degrees = params.degrees.unwrap_or(90);
                    ops::rotate_pages(
                        &bytes,
                        params.password.as_deref(),
                        params.range.as_deref(),
                        degrees,
                    )
                }
                "delete" => {
                    let Some(range) = params.range.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                        return (err_result("invalid_request", "action=delete 必须提供 range 参数"), false);
                    };
                    ops::delete_pages(&bytes, params.password.as_deref(), range)
                }
                "reorder" => {
                    let Some(range) = params.range.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                        return (err_result("invalid_request", "action=reorder 必须提供 range 参数"), false);
                    };
                    ops::reorder_pages(&bytes, params.password.as_deref(), range)
                }
                other => {
                    return (
                        err_result("invalid_request", format!("不支持的页面编辑动作：{other}")),
                        false,
                    );
                }
            };
            let out = match out {
                Ok(b) => b,
                Err(e) => return (map_ops_err(e), false),
            };
            if let Err(e) = write_atomic(&dest, &out) {
                return (e, false);
            }
            let page_count = ops::inspect_info(&out, None).map(|i| i.page_count).unwrap_or(0);
            (
                json!({
                    "status": "ok",
                    "output_path": rel_slash(root, &dest),
                    "page_count": page_count,
                    "byte_len": out.len(),
                }),
                true,
            )
        }
        "security" => {
            let params: SecurityParams = match serde_json::from_value(op.params) {
                Ok(p) => p,
                Err(e) => return (err_result("invalid_request", e.to_string()), false),
            };
            let source = match resolve_input_pdf(root, &params.path) {
                Ok(p) => p,
                Err(e) => return (e, false),
            };
            let suffix = if params.action == "decrypt" { "decrypted" } else { "encrypted" };
            let dest = match params.output_path.as_deref() {
                Some(out) => match resolve_output_path(root, out, params.overwrite) {
                    Ok(p) => p,
                    Err(e) => return (e, false),
                },
                None => match default_sibling_pdf(&source, suffix) {
                    Ok(p) => p,
                    Err(e) => return (e, false),
                },
            };
            let bytes = match fs::read(&source) {
                Ok(b) => b,
                Err(e) => return (err_result("read_failed", e.to_string()), false),
            };
            let out = match params.action.as_str() {
                "encrypt" => {
                    let user_pw = params.user_password.as_deref().unwrap_or("");
                    ops::encrypt_pdf(
                        &bytes,
                        params.open_password.as_deref(),
                        user_pw,
                        params.owner_password.as_deref(),
                    )
                }
                "decrypt" => {
                    let Some(pw) = params.open_password.as_deref() else {
                        return (err_result("invalid_request", "action=decrypt 必须提供 open_password"), false);
                    };
                    ops::decrypt_pdf(&bytes, pw)
                }
                other => {
                    return (
                        err_result("invalid_request", format!("不支持的安全操作：{other}")),
                        false,
                    );
                }
            };
            let out = match out {
                Ok(b) => b,
                Err(e) => return (map_ops_err(e), false),
            };
            if let Err(e) = write_atomic(&dest, &out) {
                return (e, false);
            }
            (
                json!({
                    "status": "ok",
                    "output_path": rel_slash(root, &dest),
                    "byte_len": out.len(),
                }),
                true,
            )
        }
        other => (
            err_result("invalid_request", format!("未知 PDF 工具操作：{other}")),
            false,
        ),
    }
}

impl Workspace {
    pub(super) fn pdf_request(
        &mut self,
        request: &WorkspaceToolRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if request.action == WorkspaceToolAction::Cancel {
            if let Some(cancelled) = self.tool_requests.pdf_requests.remove(&request.id) {
                cancelled.store(true, Ordering::Relaxed);
            }
            return;
        }

        let op: PdfOperation = match serde_json::from_value(request.arguments.clone()) {
            Ok(op) => op,
            Err(error) => {
                self.ai
                    .read(cx)
                    .respond_workspace_tool(request, err_result("invalid_request", error.to_string()));
                return;
            }
        };

        let active = match self.tool_project(request) {
            Ok(active) => active,
            Err(error) => {
                let (code, message) = error.details();
                self.ai
                    .read(cx)
                    .respond_workspace_tool(request, err_result(code, message));
                return;
            }
        };

        let root = active.root;
        let cancelled = Arc::new(AtomicBool::new(false));
        self.tool_requests
            .pdf_requests
            .insert(request.id.clone(), cancelled.clone());

        let worker_cancelled = cancelled.clone();
        let task = cx
            .background_executor()
            .spawn(async move { execute_pdf_operation(&root, op, &worker_cancelled) });

        let request = request.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (outcome, wrote_files) = task.await;
            let _ = this.update_in(cx, |app, window, cx| {
                if app.tool_requests.pdf_requests.remove(&request.id).is_none() {
                    return;
                }
                if wrote_files && app.tool_project(&request).is_ok() {
                    let _ = app.refresh_files(window, cx);
                }
                app.ai.read(cx).respond_workspace_tool(&request, outcome);
            });
        })
        .detach();
    }
}
