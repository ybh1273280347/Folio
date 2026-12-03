//! Cloud OCR artifacts for a chat request. Only knowledge-base OCR updates the PDF index.

use super::{
    BufReader, OPTIONAL_PAYLOAD, OcrRecord, PADDLEOCR_MODEL, RagConfig, RagError, jsonl_error,
    multipart_envelope, poll_job_until_done, resolve_ocr_token, submit_job, with_ocr_download,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportPage {
    markdown: ExportMarkdown,
    output_images: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
struct ExportMarkdown {
    text: String,
    images: Option<BTreeMap<String, String>>,
}

/// Parse a project file, a PDF saved by web_fetch, or a public HTTP(S) URL. Each page has its
/// own directory so PaddleOCR's relative Markdown image references stay valid across pages.
pub fn parse_document(
    root: &Path,
    config: &RagConfig,
    source: &str,
    cancelled: &AtomicBool,
) -> Result<Value, RagError> {
    let token = resolve_ocr_token(config);
    if token.is_empty() {
        return Err(RagError::new(
            "accurate_pdf_unconfigured",
            "尚未配置 PaddleOCR Token，请在「设置 → API 服务」填写后重试。",
        ));
    }
    let artifact_root = crate::storage::data_directory()
        .map_err(io_error)?
        .join("ai-artifacts");
    let auth = format!("bearer {token}");
    if cancelled.load(Ordering::Relaxed) {
        return Err(RagError::cancelled());
    }
    let job_id = if source.starts_with("https://") || source.starts_with("http://") {
        let url = url::Url::parse(source)
            .map_err(|error| RagError::new("invalid_request", error.to_string()))?;
        let payload = json!({
            "fileUrl": url.as_str(),
            "model": PADDLEOCR_MODEL,
            "optionalPayload": serde_json::from_str::<Value>(OPTIONAL_PAYLOAD).expect("OCR options are JSON"),
        });
        submit_job(&auth, "application/json", &[payload.to_string().as_bytes()])?
    } else {
        let path = upload_path(root, &artifact_root, source)?;
        let content_type = match path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("pdf") => "application/pdf",
            Some("png") => "image/png",
            Some("jpg" | "jpeg") => "image/jpeg",
            Some("tif" | "tiff") => "image/tiff",
            Some("webp") => "image/webp",
            Some("bmp") => "image/bmp",
            _ => {
                return Err(RagError::new(
                    "invalid_request",
                    "OCR 输入必须为 PDF、PNG、JPEG、TIFF、WebP 或 BMP。",
                ));
            }
        };
        let file_name = path
            .file_name()
            .expect("path with an extension has a file name")
            .to_string_lossy();
        let bytes = fs::read(&path).map_err(io_error)?;
        if cancelled.load(Ordering::Relaxed) {
            return Err(RagError::cancelled());
        }
        let boundary = format!("----FolioPaddleOcr{}", uuid::Uuid::new_v4().simple());
        let (prefix, suffix) = multipart_envelope(&boundary, None, &file_name, content_type);
        submit_job(
            &auth,
            &format!("multipart/form-data; boundary={boundary}"),
            &[prefix.as_bytes(), &bytes, suffix.as_bytes()],
        )?
    };

    let result_url = poll_job_until_done(&auth, &job_id, source, None, cancelled, &mut |_| {})?;
    fs::create_dir_all(&artifact_root).map_err(io_error)?;
    // A failed or cancelled export must not expose a directory of incomplete Markdown and assets.
    let output = tempfile::Builder::new()
        .prefix("ocr-")
        .tempdir_in(artifact_root)
        .map_err(io_error)?;
    let page_paths = with_ocr_download(&result_url, |body| {
        let records = serde_json::Deserializer::from_reader(BufReader::new(body))
            .into_iter::<OcrRecord<ExportPage>>();
        let mut page_paths = Vec::new();
        for record in records {
            let Some(pages) = record
                .map_err(jsonl_error)?
                .result
                .and_then(|result| result.layout_parsing_results)
            else {
                continue;
            };
            for page in pages {
                if cancelled.load(Ordering::Relaxed) {
                    return Err(RagError::cancelled());
                }
                let directory = output.path().join(format!("page-{}", page_paths.len() + 1));
                fs::create_dir(&directory).map_err(io_error)?;
                let markdown = directory.join("content.md");
                fs::write(&markdown, page.markdown.text).map_err(io_error)?;
                for (path, url) in page.markdown.images.into_iter().flatten() {
                    save_image(&directory, &path, &url, cancelled)?;
                }
                for (name, url) in page.output_images.into_iter().flatten() {
                    save_image(
                        &directory.join("visualizations"),
                        &format!("{name}.jpg"),
                        &url,
                        cancelled,
                    )?;
                }
                page_paths.push(markdown);
            }
        }
        Ok(page_paths)
    })?;
    if cancelled.load(Ordering::Relaxed) {
        return Err(RagError::cancelled());
    }
    if page_paths.is_empty() {
        return Err(RagError::new("ocr_parse", "OCR 返回结果中没有页面。"));
    }
    let directory = output.keep();
    Ok(
        json!({"status": "ok", "model": PADDLEOCR_MODEL, "directory": directory, "markdown_paths": page_paths}),
    )
}

fn upload_path(root: &Path, artifacts: &Path, source: &str) -> Result<PathBuf, RagError> {
    if !Path::new(source).is_absolute() {
        return crate::files::project_path(root, source).map_err(io_error);
    }
    let path = dunce::canonicalize(source).map_err(io_error)?;
    if path.starts_with(dunce::canonicalize(root).map_err(io_error)?) {
        return Ok(path);
    }
    // Only the original PDF generated by web_fetch is an uploadable application artifact.
    if path.file_name().is_some_and(|name| name == "source.pdf")
        && let Some(parent) = path.parent()
        && let Some(run) = parent.file_name().and_then(|name| name.to_str())
        && uuid::Uuid::parse_str(run).is_ok()
        && let Ok(artifacts) = dunce::canonicalize(artifacts)
        && parent.parent() == Some(artifacts.as_path())
    {
        return Ok(path);
    }
    Err(RagError::new(
        "outside_project",
        "OCR 文件必须在当前项目内，或来自 web_fetch 的 PDF 产物。",
    ))
}

fn save_image(
    directory: &Path,
    path: &str,
    url: &str,
    cancelled: &AtomicBool,
) -> Result<(), RagError> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(RagError::cancelled());
    }
    // Asset names come from the service, including directories referenced by the Markdown.
    let relative = Path::new(path);
    if relative.file_name().is_none()
        || path.contains(':')
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err(RagError::new(
            "ocr_parse",
            format!("OCR 图片路径无效：{path}"),
        ));
    }
    let target = directory.join(relative);
    fs::create_dir_all(target.parent().expect("asset path has a parent")).map_err(io_error)?;
    with_ocr_download(url, |body| {
        let mut file = File::create_new(target).map_err(io_error)?;
        io::copy(body, &mut file).map_err(io_error)?;
        Ok(())
    })
}

fn io_error(error: io::Error) -> RagError {
    RagError::new("io_error", error.to_string())
}
