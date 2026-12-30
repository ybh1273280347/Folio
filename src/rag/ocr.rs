//! PaddleOCR-VL async Jobs API (`paddleocr.aistudio-app.com`) and `.folio/pdf-cache/<sha256>/` persistence.

mod document;

pub use document::parse_document;

use super::{
    AccuratePdfMode, PdfPageMarkdown, PdfReadResult, RagConfig, RagError,
    extract::extract_pdf_pages,
    client::Endpoint,
};
use folio_rag::store::{PdfLibraryItem, RagStore};
use crate::export_provenance::record_derived_markdown;
use crate::files::sha256_hex;
use crate::http::{self, RequestOptions};
use folio_rag::chunker::{ExtractedDocument, chunk_pdf_pages, chunk_text_document};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const PADDLEOCR_HOST: &str = "paddleocr.aistudio-app.com";
const PADDLEOCR_JOBS_PATH: &str = "/api/v2/ocr/jobs";
const PADDLEOCR_MODEL: &str = "PaddleOCR-VL-1.8";
const OPTIONAL_PAYLOAD: &str = r#"{"useDocOrientationClassify":false,"useDocUnwarping":false,"useChartRecognition":false}"#;
const POLL_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Clone, Debug)]
pub enum OcrProgressEvent {
    Started {
        rel_path: String,
        total_pages: Option<usize>,
    },
    PageProgress {
        rel_path: String,
        extracted_pages: usize,
        total_pages: Option<usize>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PageAnchor {
    pub page_num: usize,
    pub snippet: String,
}

#[derive(Default)]
pub struct AccurateUpgradeStats {
    pub upgraded_pdfs: usize,
    pub failed_pdfs: Vec<String>,
}

pub fn cache_dir(root: &Path, content_hash: &str) -> PathBuf {
    root.join(".folio").join("pdf-cache").join(content_hash)
}

/// Unchanged index rows and rolled-back sync batches still reference the old directory.
/// Link immutable files into a staged directory. All subsequent writes replace the link.
pub(crate) fn migrate_legacy_cache_if_needed(
    root: &Path,
    content_hash: &str,
    pdf_bytes: &[u8],
) -> Result<(), RagError> {
    let target = cache_dir(root, content_hash);
    let io_error = |err: std::io::Error| RagError::new("io_error", format!("迁移 PDF 缓存失败：{err}"));
    if target.try_exists().map_err(io_error)? {
        return Ok(());
    }
    let legacy = sha256_hex(pdf_bytes);
    let legacy_dir = cache_dir(root, &legacy);
    if legacy == content_hash || !legacy_dir.try_exists().map_err(io_error)? {
        return Ok(());
    }
    let staged = tempfile::tempdir_in(target.parent().expect("PDF cache root")).map_err(io_error)?;
    for name in ["pages_text.json", "pages.json", "full.md", "summary.json"] {
        let source = legacy_dir.join(name);
        let dest = staged.path().join(name);
        match fs::hard_link(&source, &dest) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => {
                let unsupported = err.kind() == io::ErrorKind::Unsupported;
                #[cfg(windows)]
                let unsupported = {
                    use windows::Win32::Foundation::{ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED};
                    unsupported || err.raw_os_error().is_some_and(|code| {
                        [ERROR_INVALID_FUNCTION.0, ERROR_NOT_SUPPORTED.0].contains(&(code as u32))
                    })
                };
                if !unsupported {
                    return Err(io_error(err));
                }
                fs::copy(&source, &dest).map_err(io_error)?;
            }
        }
    }
    match fs::rename(staged.path(), &target) {
        Ok(()) => Ok(()),
        Err(_) if target.is_dir() => Ok(()), // A concurrent reader published first.
        Err(err) => Err(io_error(err)),
    }
}

pub fn resolve_ocr_token(config: &RagConfig) -> String {
    let trimmed = config.paddleocr_token.trim();
    if !trimmed.is_empty() {
        return trimmed.to_owned();
    }
    for env_key in [
        "PADDLEOCR_ACCESS_TOKEN",
        "PADDLEOCR_MCP_AISTUDIO_ACCESS_TOKEN",
    ] {
        if let Ok(val) = std::env::var(env_key) {
            let val = val.trim();
            if !val.is_empty() {
                return val.to_owned();
            }
        }
    }
    String::new()
}

#[derive(Debug)]
struct CacheSummary {
    total_pages: usize,
    missing_pages: Vec<usize>,
    is_complete: bool,
    parse_tier: &'static str,
}

fn summarize_pages(pages: &[PdfPageMarkdown]) -> CacheSummary {
    let mut missing_pages: Vec<usize> = pages
        .iter()
        .filter(|p| p.needs_ocr)
        .map(|p| p.page)
        .collect();
    missing_pages.sort_unstable();
    missing_pages.dedup();

    let total_pages = pages.iter().map(|p| p.page).max().unwrap_or(pages.len());
    let is_complete = !pages.is_empty() && missing_pages.is_empty();
    let has_fast = pages
        .iter()
        .any(|p| !p.needs_ocr && p.source.as_deref() == Some("fast"));
    let has_ocr = pages
        .iter()
        .any(|p| !p.needs_ocr && p.source.as_deref() != Some("fast"));

    let parse_tier = if !is_complete {
        "fast_pdf"
    } else if has_fast && has_ocr {
        "hybrid"
    } else if has_ocr {
        "accurate"
    } else {
        "fast_pdf"
    };

    CacheSummary {
        total_pages,
        missing_pages,
        is_complete,
        parse_tier,
    }
}

fn join_pages_markdown(pages: &[PdfPageMarkdown]) -> String {
    let mut out = String::new();
    for p in pages {
        if p.needs_ocr {
            continue;
        }
        let trimmed = p.markdown.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(trimmed);
    }
    out
}

pub fn format_page_ranges(pages: &[usize]) -> String {
    let mut sorted: Vec<usize> = pages.iter().copied().filter(|p| *p > 0).collect();
    sorted.sort_unstable();
    sorted.dedup();
    if sorted.is_empty() {
        return String::new();
    }
    let mut parts = Vec::new();
    let mut start = sorted[0];
    let mut prev = sorted[0];
    for &p in &sorted[1..] {
        if p == prev + 1 {
            prev = p;
        } else {
            parts.push(if start == prev {
                start.to_string()
            } else {
                format!("{start}-{prev}")
            });
            start = p;
            prev = p;
        }
    }
    parts.push(if start == prev {
        start.to_string()
    } else {
        format!("{start}-{prev}")
    });
    parts.join(",")
}

fn build_anchors(pages: &[PdfPageMarkdown]) -> Vec<PageAnchor> {
    let mut anchors = Vec::new();
    for p in pages {
        if p.needs_ocr {
            continue;
        }
        for line in p.markdown.lines() {
            let norm = normalize_anchor(line);
            if norm.chars().count() >= 8 {
                anchors.push(PageAnchor {
                    page_num: p.page,
                    snippet: norm,
                });
            }
        }
    }
    anchors
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PersistedPdfSummary {
    total_pages: usize,
    missing_pages: usize,
    is_complete: bool,
    parse_tier: String,
}

/// Never truncate a cache file in place: another hash may still link to its contents.
fn publish_cache_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let mut staged = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    staged.write_all(bytes).map_err(|e| e.to_string())?;
    staged.persist(dir.join(name)).map_err(|e| e.to_string())?;
    Ok(())
}

fn write_summary_cache(out_dir: &Path, summary: &CacheSummary) -> Result<(), String> {
    let persisted = PersistedPdfSummary {
        total_pages: summary.total_pages,
        missing_pages: summary.missing_pages.len(),
        is_complete: summary.is_complete,
        parse_tier: summary.parse_tier.to_owned(),
    };
    let bytes = serde_json::to_vec(&persisted).map_err(|e| e.to_string())?;
    publish_cache_file(out_dir, "summary.json", &bytes)
}

fn read_cached_summary(dir: &Path) -> Option<PersistedPdfSummary> {
    let raw = fs::read(dir.join("summary.json")).ok()?;
    serde_json::from_slice::<PersistedPdfSummary>(&raw).ok()
}

pub fn write_pages_cache(
    out_dir: &Path,
    pages: &[PdfPageMarkdown],
    anchors: Option<&[PageAnchor]>,
) -> Result<(), String> {
    fs::create_dir_all(out_dir).map_err(|e| format!("创建缓存目录失败: {e}"))?;
    let pages_bytes = serde_json::to_vec(pages).map_err(|e| e.to_string())?;
    publish_cache_file(out_dir, "pages_text.json", &pages_bytes)?;

    let summary = summarize_pages(pages);
    if summary.is_complete {
        let full_md = join_pages_markdown(pages);
        if !full_md.trim().is_empty() {
            publish_cache_file(out_dir, "full.md", full_md.as_bytes())?;
        }
    } else if let Err(err) = fs::remove_file(out_dir.join("full.md"))
        && err.kind() != io::ErrorKind::NotFound
    {
        return Err(err.to_string());
    }

    if let Some(anchors) = anchors
        && !anchors.is_empty()
    {
        let json_bytes = serde_json::to_vec(anchors).map_err(|e| e.to_string())?;
        publish_cache_file(out_dir, "pages.json", &json_bytes)?;
    }
    write_summary_cache(out_dir, &summary)
}

fn read_cached_pages_file(dir: &Path) -> Option<Vec<PdfPageMarkdown>> {
    let raw = fs::read(dir.join("pages_text.json")).ok()?;
    let pages = serde_json::from_slice::<Vec<PdfPageMarkdown>>(&raw).ok()?;
    (!pages.is_empty()).then_some(pages)
}

fn ensure_fast_pages_cached(
    root: &Path,
    rel_path: &str,
    content_hash: &str,
    snapshot: Option<&[u8]>,
) -> Result<Vec<PdfPageMarkdown>, String> {
    let dir = cache_dir(root, content_hash);
    if let Some(pages) = read_cached_pages_file(&dir) {
        return Ok(pages);
    }
    let full_md_path = dir.join("full.md");
    if let Ok(full_md) = fs::read_to_string(&full_md_path)
        && !full_md.trim().is_empty()
    {
        return Ok(vec![PdfPageMarkdown {
            page: 1,
            markdown: full_md,
            source: Some("ocr".to_owned()),
            needs_ocr: false,
        }]);
    }
    // Callers with a verified snapshot can parse those exact bytes on a cache miss.
    let from_disk;
    let bytes = match snapshot {
        Some(bytes) => bytes,
        None => {
            let path = crate::files::project_path(root, rel_path).map_err(|e| e.to_string())?;
            from_disk = fs::read(path).map_err(|e| format!("读取 PDF 失败 ({rel_path}): {e}"))?;
            if folio_pdf::ops::content_hash_hex(&from_disk) != content_hash
                && sha256_hex(&from_disk) != content_hash
            {
                return Err(format!("PDF 已更改，请同步知识库后重试 ({rel_path})"));
            }
            &from_disk
        }
    };
    let pages = extract_pdf_pages(rel_path, bytes)?;
    write_pages_cache(&dir, &pages, None)?;
    Ok(pages)
}

/// Populate per-page completeness and page counts on `PdfLibraryItem` when not already
/// persisted in SQLite `contents`. Prefers tiny `summary.json` over full `pages_text.json`.
pub fn hydrate_pdf_library_items(root: &Path, items: &mut [PdfLibraryItem]) {
    for item in items {
        if item.total_pages.is_some() {
            continue;
        }
        let dir = cache_dir(root, &item.content_hash);
        if let Some(summary) = read_cached_summary(&dir) {
            item.total_pages = Some(summary.total_pages);
            item.missing_pages = summary.missing_pages;
            item.is_complete = summary.is_complete;
            if summary.parse_tier != "fast_pdf" || item.parse_tier == "fast_pdf" {
                item.parse_tier = summary.parse_tier;
            }
            item.status = if summary.is_complete {
                "indexed".to_owned()
            } else {
                "needs_ocr".to_owned()
            };
        } else if let Some(pages) = read_cached_pages_file(&dir) {
            let summary = summarize_pages(&pages);
            if let Err(err) = write_summary_cache(&dir, &summary) {
                log::warn!("补写 PDF 缓存摘要失败 ({}): {err}", dir.display());
            }
            item.total_pages = Some(summary.total_pages);
            item.missing_pages = summary.missing_pages.len();
            item.is_complete = summary.is_complete;
            if summary.parse_tier != "fast_pdf" || item.parse_tier == "fast_pdf" {
                item.parse_tier = summary.parse_tier.to_owned();
            }
            item.status = if summary.is_complete {
                "indexed".to_owned()
            } else {
                "needs_ocr".to_owned()
            };
        } else if dir.join("full.md").exists() {
            item.missing_pages = 0;
            item.is_complete = true;
            item.status = "indexed".to_owned();
        } else if let Ok(pages) =
            ensure_fast_pages_cached(root, &item.rel_path, &item.content_hash, None)
        {
            let summary = summarize_pages(&pages);
            item.total_pages = Some(summary.total_pages);
            item.missing_pages = summary.missing_pages.len();
            item.is_complete = summary.is_complete;
            item.status = if summary.is_complete {
                "indexed".to_owned()
            } else {
                "needs_ocr".to_owned()
            };
        }
    }
}

pub fn load_cached_pdf(
    root: &Path,
    rel_path: &str,
    content_hash: &str,
) -> Option<ExtractedDocument> {
    let dir = cache_dir(root, content_hash);
    if let Some(pages) = read_cached_pages_file(&dir) {
        let summary = summarize_pages(&pages);
        return Some(chunk_pdf_pages(rel_path, &pages, summary.parse_tier));
    }

    let md_path = dir.join("full.md");
    let md = fs::read_to_string(&md_path).ok()?;
    if md.trim().is_empty() {
        return None;
    }

    let mut extracted = chunk_text_document(rel_path, "md", &md);
    extracted.parse_tier = "accurate";

    let anchors_path = dir.join("pages.json");
    if let Ok(bytes) = fs::read(&anchors_path)
        && let Ok(anchors) = serde_json::from_slice::<Vec<PageAnchor>>(&bytes)
        && !anchors.is_empty()
    {
        let mut last_page = 1usize;
        for chunk in &mut extracted.chunks {
            if let Some(p) = match_chunk_page(&chunk.chunk_text, &anchors, last_page) {
                last_page = p;
            }
            chunk.page_num = Some(last_page);
            chunk.line_start = None;
            chunk.line_end = None;
        }
    }

    Some(extracted)
}

pub fn upgrade_pdfs(
    root: &Path,
    store: &mut RagStore,
    config: &RagConfig,
    mode: AccuratePdfMode,
    paths: &[String],
    cancelled: &AtomicBool,
) -> Result<AccurateUpgradeStats, RagError> {
    let candidates = store
        .pdf_upgrade_candidates(mode, paths)
        .map_err(|e| RagError::new("store_error", e))?;
    if candidates.is_empty() {
        return Ok(AccurateUpgradeStats::default());
    }

    let mut stats = AccurateUpgradeStats::default();
    let mut to_upload: Vec<(String, String)> = Vec::new();

    for (rel_path, hash) in candidates {
        if cancelled.load(Ordering::Relaxed) {
            return Err(RagError::cancelled());
        }
        if let Some(cached) = load_cached_pdf(root, &rel_path, &hash)
            && !cached.needs_ocr
            && matches!(cached.parse_tier, "accurate" | "hybrid")
        {
            store
                .upgrade_pdf_content_with_pages(
                    &hash,
                    cached.byte_len,
                    cached.parse_tier,
                    "indexed",
                    cached.total_pages.zip(cached.missing_pages),
                    &cached.chunks,
                )
                .map_err(|e| RagError::new("store_error", e))?;
            stats.upgraded_pdfs += 1;
        } else {
            to_upload.push((rel_path, hash));
        }
    }

    if to_upload.is_empty() {
        return Ok(stats);
    }

    let token = resolve_ocr_token(config);
    if token.is_empty() {
        return Err(RagError::new(
            "accurate_pdf_unconfigured",
            "尚未配置 PaddleOCR Token，请在「设置 → API 服务」填写后重试。",
        ));
    }

    let fill_missing_only = matches!(mode, AccuratePdfMode::OnlyOcr);
    for (rel_path, hash) in to_upload {
        if cancelled.load(Ordering::Relaxed) {
            return Err(RagError::cancelled());
        }
        match process_single_pdf(
            root,
            store,
            &token,
            &rel_path,
            &hash,
            fill_missing_only,
            cancelled,
            &mut |_| {},
        ) {
            Ok(()) => stats.upgraded_pdfs += 1,
            Err(err) if err.code == "cancelled" => return Err(err),
            Err(err) if err.code == "file_not_found" => {}
            Err(err) if err.code == "stale_pdf" => {
                stats.failed_pdfs.push(format!("{rel_path}: {}", err.message));
            }
            Err(err) => {
                let _ = store.upsert_ocr_job(&hash, &rel_path, None, "failed", Some(&err.message));
                stats.failed_pdfs.push(format!("{rel_path}: {}", err.message));
            }
        }
    }

    Ok(stats)
}

pub fn process_single_pdf_with_progress(
    root: &Path,
    store: &mut RagStore,
    config: &RagConfig,
    rel_path: &str,
    hash: &str,
    fill_missing_only: bool,
    cancelled: &AtomicBool,
    on_progress: &mut dyn FnMut(OcrProgressEvent),
) -> Result<(), RagError> {
    let token = resolve_ocr_token(config);
    if token.is_empty() {
        return Err(RagError::new(
            "accurate_pdf_unconfigured",
            "尚未配置 PaddleOCR Token，请在「设置 → API 服务」填写后重试。",
        ));
    }
    match process_single_pdf(
        root,
        store,
        &token,
        rel_path,
        hash,
        fill_missing_only,
        cancelled,
        on_progress,
    ) {
        Ok(()) => Ok(()),
        Err(err) if matches!(err.code, "cancelled" | "file_not_found" | "stale_pdf") => Err(err),
        Err(err) => {
            let _ = store.upsert_ocr_job(hash, rel_path, None, "failed", Some(&err.message));
            Err(err)
        }
    }
}

fn pdf_total_pages(bytes: Arc<Vec<u8>>) -> Option<usize> {
    folio_pdf::parse(bytes)
        .ok()
        .map(|doc| doc.pages().len())
}

fn process_single_pdf(
    root: &Path,
    store: &mut RagStore,
    token: &str,
    rel_path: &str,
    hash: &str,
    fill_missing_only: bool,
    cancelled: &AtomicBool,
    on_progress: &mut dyn FnMut(OcrProgressEvent),
) -> Result<(), RagError> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(RagError::cancelled());
    }
    let bytes = crate::files::project_path(root, rel_path)
        .and_then(fs::read)
        .map_err(|e| {
            let code = if e.kind() == std::io::ErrorKind::NotFound {
                "file_not_found"
            } else {
                "io_error"
            };
            RagError::new(code, format!("读取 PDF 失败 ({rel_path}): {e}"))
        })?;
    // The hash owns both the per-page cache and the indexed chunks. A queued job may start
    // after the source file has been replaced at the same path.
    if folio_pdf::ops::content_hash_hex(&bytes) != hash && sha256_hex(&bytes) != hash {
        return Err(RagError::new(
            "stale_pdf",
            format!("PDF 已更改，请同步知识库后重试 ({rel_path})"),
        ));
    }
    migrate_legacy_cache_if_needed(root, hash, &bytes)?;
    // Share the same verified bytes with the PDF parser and multipart sender.
    let bytes = Arc::new(bytes);

    let mut base_pages: Option<Vec<PdfPageMarkdown>> = None;
    let mut target_pages: Option<Vec<usize>> = None;
    let mut page_ranges_arg: Option<String> = None;

    if fill_missing_only {
        if let Ok(existing_pages) = ensure_fast_pages_cached(root, rel_path, hash, Some(&bytes)) {
            let summary = summarize_pages(&existing_pages);
            if summary.is_complete {
                let extracted = chunk_pdf_pages(rel_path, &existing_pages, summary.parse_tier);
                store
                    .upgrade_pdf_content_with_pages(
                        hash,
                        extracted.byte_len,
                        extracted.parse_tier,
                        "indexed",
                        extracted.total_pages.zip(extracted.missing_pages),
                        &extracted.chunks,
                    )
                    .map_err(|e| RagError::new("store_error", e))?;
                store
                    .upsert_ocr_job(hash, rel_path, None, "done", None)
                    .map_err(|e| RagError::new("store_error", e))?;
                return Ok(());
            }
            if !summary.missing_pages.is_empty() && summary.missing_pages.len() < summary.total_pages
            {
                page_ranges_arg = Some(format_page_ranges(&summary.missing_pages));
                target_pages = Some(summary.missing_pages);
                base_pages = Some(existing_pages);
            }
        }
    }

    let expected_pages = target_pages
        .as_ref()
        .map(|p| p.len())
        .or_else(|| pdf_total_pages(bytes.clone()));
    on_progress(OcrProgressEvent::Started {
        rel_path: rel_path.to_owned(),
        total_pages: expected_pages,
    });

    let (upload_payload, effective_page_ranges) =
        prepare_ocr_upload_payload(bytes, target_pages.as_deref(), page_ranges_arg);

    let file_name = Path::new(rel_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("{}.pdf", &hash[..8.min(hash.len())]));

    let boundary = format!("----FolioPaddleOcr{}", &hash[..12.min(hash.len())]);
    let (prefix, suffix) = multipart_envelope(
        &boundary,
        effective_page_ranges.as_deref(),
        &file_name,
        "application/pdf",
    );
    let content_type = format!("multipart/form-data; boundary={boundary}");
    let auth = format!("bearer {token}");
    let job_id = submit_job(
        &auth,
        &content_type,
        &[prefix.as_bytes(), upload_payload.as_slice(), suffix.as_bytes()],
    )?;
    drop(upload_payload);

    store
        .upsert_ocr_job(hash, rel_path, Some(&job_id), "polling", None)
        .map_err(|e| RagError::new("store_error", e))?;

    let jsonl_url = poll_job_until_done(&auth, &job_id, rel_path, expected_pages, cancelled, on_progress)?;
    let page_texts = download_ocr_pages(&jsonl_url)?;
    if cancelled.load(Ordering::Relaxed) {
        return Err(RagError::cancelled());
    }
    let out_dir = cache_dir(root, hash);
    match (base_pages, target_pages.as_deref()) {
        (Some(existing), Some(targets)) => {
            merge_ocr_pages_into_cache(page_texts, existing, targets, &out_dir)
                .map_err(|e| RagError::new("ocr_parse", e))?;
        }
        _ => {
            write_ocr_pages_to_cache(page_texts, expected_pages, &out_dir)
                .map_err(|e| RagError::new("ocr_parse", e))?;
        }
    }

    if let Some(extracted) = load_cached_pdf(root, rel_path, hash) {
        let status = if extracted.needs_ocr {
            "needs_ocr"
        } else {
            "indexed"
        };
        store
            .upgrade_pdf_content_with_pages(
                hash,
                extracted.byte_len,
                extracted.parse_tier,
                status,
                extracted.total_pages.zip(extracted.missing_pages),
                &extracted.chunks,
            )
            .map_err(|e| RagError::new("store_error", e))?;
    }
    store
        .upsert_ocr_job(hash, rel_path, Some(&job_id), "done", None)
        .map_err(|e| RagError::new("store_error", e))?;

    Ok(())
}

enum OcrUploadPayload {
    Full(Arc<Vec<u8>>),
    Subset(Vec<u8>),
}

impl OcrUploadPayload {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Full(bytes) => bytes.as_slice(),
            Self::Subset(bytes) => bytes.as_slice(),
        }
    }
}

/// When only a subset of pages needs OCR, try extracting those exact pages locally so we
/// upload a much smaller PDF without `pageRanges`. Falls back transparently to the full
/// PDF + `pageRanges` if extraction fails or does not shrink the payload.
fn prepare_ocr_upload_payload(
    full_bytes: Arc<Vec<u8>>,
    target_pages: Option<&[usize]>,
    fallback_page_ranges: Option<String>,
) -> (OcrUploadPayload, Option<String>) {
    if let Some(pages) = target_pages.filter(|p| !p.is_empty())
        && let Ok(subset) = folio_pdf::ops::extract_page_indices(&full_bytes, None, pages)
        && subset.len() < full_bytes.len()
    {
        return (OcrUploadPayload::Subset(subset), None);
    }
    (OcrUploadPayload::Full(full_bytes), fallback_page_ranges)
}

fn multipart_envelope(
    boundary: &str,
    page_ranges: Option<&str>,
    file_name: &str,
    file_content_type: &str,
) -> (String, String) {
    use std::fmt::Write as _;
    let safe_name = file_name.replace(['"', '\r', '\n'], "_");
    let mut prefix = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{PADDLEOCR_MODEL}\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"optionalPayload\"\r\n\r\n{OPTIONAL_PAYLOAD}\r\n"
    );
    if let Some(ranges) = page_ranges.filter(|r| !r.is_empty()) {
        write!(
            prefix,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"pageRanges\"\r\n\r\n{ranges}\r\n"
        )
        .expect("writing to a String");
    }
    write!(
        prefix,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{safe_name}\"\r\nContent-Type: {file_content_type}\r\n\r\n"
    )
    .expect("writing to a String");
    (prefix, format!("\r\n--{boundary}--\r\n"))
}

/// Both upload modes return the same job ID and use the same polling endpoint.
fn submit_job(auth: &str, content_type: &str, body: &[&[u8]]) -> Result<String, RagError> {
    let resp = http::send(RequestOptions {
        https: true,
        host: PADDLEOCR_HOST,
        port: 443,
        method: "POST",
        path: PADDLEOCR_JOBS_PATH,
        headers: &[("Authorization", auth), ("Content-Type", content_type)],
        body,
        connect_timeout_ms: 10_000,
        receive_timeout_ms: 180_000,
        use_system_proxy: true,
        use_env_proxy: true,
        max_response_bytes: 4 * 1024 * 1024,
        label: "PaddleOCR",
    })
    .map_err(|e| RagError::new("ocr_network", e))?;
    if !(200..300).contains(&resp.status) {
        let preview = String::from_utf8_lossy(&resp.body);
        let snippet: String = preview.chars().take(200).collect();
        return Err(RagError::new(
            "ocr_http",
            format!("提交 OCR 任务失败 (HTTP {}): {snippet}", resp.status),
        ));
    }
    let parsed: SubmitJobResponse = serde_json::from_slice(&resp.body)
        .map_err(|e| RagError::new("ocr_parse", format!("解析 OCR 响应失败: {e}")))?;
    parsed.data.map(|data| data.job_id).filter(|id| !id.is_empty()).ok_or_else(|| {
        RagError::new("ocr_api", parsed.msg.unwrap_or_else(|| "OCR 响应缺少 jobId".to_owned()))
    })
}

fn poll_job_until_done(
    auth: &str,
    job_id: &str,
    rel_path: &str,
    expected_pages: Option<usize>,
    cancelled: &AtomicBool,
    on_progress: &mut dyn FnMut(OcrProgressEvent),
) -> Result<String, RagError> {
    let deadline = Instant::now() + POLL_TIMEOUT;
    let poll_path = format!("{PADDLEOCR_JOBS_PATH}/{job_id}");

    while Instant::now() < deadline {
        sleep_cancellable(Duration::from_secs(5), cancelled)?;

        let resp = http::send(RequestOptions {
            https: true,
            host: PADDLEOCR_HOST,
            port: 443,
            method: "GET",
            path: &poll_path,
            headers: &[("Authorization", auth)],
            body: &[],
            connect_timeout_ms: 5_000,
            receive_timeout_ms: 30_000,
            use_system_proxy: true,
            use_env_proxy: true,
            max_response_bytes: 4 * 1024 * 1024,
            label: "PaddleOCR",
        })
        .map_err(|e| RagError::new("ocr_network", e))?;

        if !(200..300).contains(&resp.status) {
            continue;
        }
        let Ok(poll) = serde_json::from_slice::<PollJobResponse>(&resp.body) else {
            continue;
        };
        let Some(data) = poll.data else {
            continue;
        };

        match data.state.as_str() {
            "running" => {
                if let Some(progress) = data.extract_progress {
                    on_progress(OcrProgressEvent::PageProgress {
                        rel_path: rel_path.to_owned(),
                        extracted_pages: progress.extracted_pages.unwrap_or(0),
                        total_pages: progress.total_pages.or(expected_pages),
                    });
                }
            }
            "done" => {
                let json_url = data
                    .result_url
                    .and_then(|r| r.json_url)
                    .filter(|u| !u.is_empty())
                    .ok_or_else(|| RagError::new("ocr_parse", "OCR 任务已完成但缺少结果 URL"))?;
                return Ok(json_url);
            }
            "failed" => {
                let reason = data.error_msg.unwrap_or_else(|| "OCR 任务失败".to_owned());
                return Err(RagError::new("ocr_failed", reason));
            }
            _ => {}
        }
    }

    Err(RagError::new("ocr_timeout", "OCR 解析轮询超时。"))
}

fn download_ocr_pages(url: &str) -> Result<Vec<String>, RagError> {
    with_ocr_download(url, |body| extract_jsonl_page_markdowns(body).map_err(jsonl_error))
}

/// The service supplies download URLs separately. Only submission and polling use its bearer token.
fn with_ocr_download<T>(url: &str, consume: impl FnOnce(&mut dyn Read) -> Result<T, RagError>) -> Result<T, RagError> {
    let ep = Endpoint::parse(url).map_err(|e| RagError::new("ocr_url", e))?;
    let parsed = url::Url::parse(url).map_err(|e| RagError::new("ocr_url", e.to_string()))?;
    let path_and_query = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_owned(),
    };
    let (status, mut body) = http::open(RequestOptions {
        https: ep.https,
        host: &ep.host,
        port: ep.port,
        method: "GET",
        path: &path_and_query,
        headers: &[],
        body: &[],
        connect_timeout_ms: 10_000,
        receive_timeout_ms: 180_000,
        use_system_proxy: true,
        use_env_proxy: true,
        max_response_bytes: 128 * 1024 * 1024,
        label: "PaddleOCR-Result",
    })
    .map_err(|e| RagError::new("ocr_download", e))?;

    if !(200..300).contains(&status) {
        return Err(RagError::new(
            "ocr_download",
            format!("下载 OCR 结果失败 (HTTP {status})"),
        ));
    }
    consume(&mut body)
}

fn jsonl_error(error: serde_json::Error) -> RagError {
    if error.is_io() {
        RagError::new("ocr_download", error.to_string())
    } else {
        RagError::new("ocr_parse", format!("解析 OCR JSONL 失败: {error}"))
    }
}

#[derive(Deserialize)]
struct OcrRecord<Page> {
    result: Option<OcrLayoutResult<Page>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OcrLayoutResult<Page> {
    layout_parsing_results: Option<Vec<Page>>,
}

#[derive(Deserialize)]
struct OcrLayoutPage {
    markdown: Option<OcrMarkdown>,
}

#[derive(Deserialize)]
struct OcrMarkdown {
    text: Option<String>,
}

fn extract_jsonl_page_markdowns(body: impl Read) -> serde_json::Result<Vec<String>> {
    // Deserialize only the fields that enter the page cache. The decoder skips
    // other response fields in place and never allocates a complete JSONL record.
    let records = serde_json::Deserializer::from_reader(BufReader::new(body))
        .into_iter::<OcrRecord<OcrLayoutPage>>();
    let mut page_texts = Vec::new();
    for record in records {
        let Some(pages) = record?
            .result
            .and_then(|result| result.layout_parsing_results)
        else {
            continue;
        };

        for page in pages {
            let text = page
                .markdown
                .and_then(|markdown| markdown.text)
                .unwrap_or_default();
            page_texts.push(text.trim().to_owned());
        }
    }
    Ok(page_texts)
}

fn write_ocr_pages_to_cache(
    raw_pages: Vec<String>,
    expected_total_pages: Option<usize>,
    out_dir: &Path,
) -> Result<(), String> {
    let page_idx = raw_pages.len();

    if let Some(expected) = expected_total_pages
        && page_idx != expected
    {
        return Err(format!(
            "OCR 返回页数与原文不一致 ({page_idx}/{expected})，保留原快速索引状态"
        ));
    }

    let page_texts: Vec<PdfPageMarkdown> = raw_pages
        .into_iter()
        .enumerate()
        .map(|(idx, markdown)| PdfPageMarkdown {
            page: idx + 1,
            markdown,
            source: Some("ocr".to_owned()),
            needs_ocr: false,
        })
        .collect();

    if page_texts.iter().all(|page| page.markdown.is_empty()) {
        return Err("OCR 结果中未提取到有效文本".to_owned());
    }

    let anchors = build_anchors(&page_texts);
    write_pages_cache(out_dir, &page_texts, Some(&anchors))
}

fn merge_ocr_pages_into_cache(
    ocr_pages: Vec<String>,
    mut merged: Vec<PdfPageMarkdown>,
    target_pages: &[usize],
    out_dir: &Path,
) -> Result<(), String> {
    // OCR rows are positional. Extra rows are as ambiguous as missing rows.
    if ocr_pages.len() != target_pages.len() {
        return Err(format!(
            "OCR 返回页数与请求范围不一致 ({}/{})，保留当前索引状态",
            ocr_pages.len(),
            target_pages.len()
        ));
    }

    for (&page_num, md_text) in target_pages.iter().zip(ocr_pages) {
        if let Some(slot) = merged.iter_mut().find(|p| p.page == page_num) {
            slot.markdown = md_text;
            slot.source = Some("ocr".to_owned());
            slot.needs_ocr = false;
        } else {
            merged.push(PdfPageMarkdown {
                page: page_num,
                markdown: md_text,
                source: Some("ocr".to_owned()),
                needs_ocr: false,
            });
        }
    }
    merged.sort_by_key(|p| p.page);

    if merged
        .iter()
        .all(|page| page.needs_ocr || page.markdown.trim().is_empty())
    {
        return Err("OCR 结果中未提取到有效文本".to_owned());
    }

    let anchors = build_anchors(&merged);
    write_pages_cache(out_dir, &merged, Some(&anchors))
}

pub fn export_pdf_markdown_to_sibling(
    root: &Path,
    rel_path: &str,
    content_hash: &str,
) -> Result<String, String> {
    let dir = cache_dir(root, content_hash);
    let pages = ensure_fast_pages_cached(root, rel_path, content_hash, None)?;
    let summary = summarize_pages(&pages);
    if !summary.is_complete {
        return Err(format!(
            "文档尚有 {} 页未完成 OCR 补全 ({rel_path})，请先补全后再导出",
            summary.missing_pages.len()
        ));
    }

    let markdown = match fs::read_to_string(dir.join("full.md")) {
        Ok(md) if !md.trim().is_empty() => md,
        _ => join_pages_markdown(&pages),
    };
    if markdown.trim().is_empty() {
        return Err(format!("解析缓存为空 ({rel_path})"));
    }
    let normalized = rel_path.replace('\\', "/");
    let target_rel = match normalized.rsplit_once('/') {
        Some((dir, file_name)) => {
            let stem = file_name
                .strip_suffix(".pdf")
                .or_else(|| file_name.strip_suffix(".PDF"))
                .unwrap_or(file_name);
            format!("{dir}/{stem}_folio-parse.md")
        }
        None => {
            let stem = normalized
                .strip_suffix(".pdf")
                .or_else(|| normalized.strip_suffix(".PDF"))
                .unwrap_or(&normalized);
            format!("{stem}_folio-parse.md")
        }
    };
    let dest = root.join(target_rel.replace('/', "\\"));
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建导出目录失败: {e}"))?;
    }
    fs::write(&dest, &markdown).map_err(|e| format!("写入 Markdown 失败: {e}"))?;
    let source_path = crate::files::project_path(root, rel_path)
        .map_err(|err| format!("解析 PDF 路径失败: {err}"))?;
    record_derived_markdown(root, &dest, &source_path, content_hash, &markdown)
        .map_err(|e| format!("记录 PDF 导出来源失败: {e}"))?;
    Ok(target_rel)
}

#[cfg(test)]
fn read_pdf_markdown(
    root: &Path,
    rel_path: &str,
    start_page: Option<usize>,
    end_page: Option<usize>,
) -> Result<PdfReadResult, RagError> {
    load_pdf_markdown(root, rel_path)?.select_pages(start_page, end_page, None)
}

impl PdfReadResult {
    pub fn select_pages(&self, start_page: Option<usize>, end_page: Option<usize>, pages: Option<&str>) -> Result<Self, RagError> {
        let invalid = || RagError::new("invalid_pages", "Use pages like 1,3-5 (up to 20 existing pages) or start_page/end_page.");
        let mut selected = std::collections::BTreeSet::new();
        if let Some(expr) = pages {
            if start_page.is_some() || end_page.is_some() { return Err(invalid()); }
            for part in expr.split(',') {
                let (a, b) = part.split_once('-').unwrap_or((part, part));
                let a: usize = a.trim().parse().map_err(|_| invalid())?;
                let b: usize = b.trim().parse().map_err(|_| invalid())?;
                if a == 0 || b < a || b > self.total_pages || b - a >= 20 { return Err(invalid()); }
                selected.extend(a..=b);
                if selected.len() > 20 { return Err(invalid()); }
            }
        } else {
            let start = start_page.unwrap_or(1).clamp(1, self.total_pages);
            let end = end_page.unwrap_or_else(|| start.saturating_add(4))
                .clamp(start, start.saturating_add(19).min(self.total_pages));
            selected.extend(start..=end);
        }
        // Older OCR exports contain only full.md without any page boundaries.
        if self.pages.len() == 1 && self.total_pages > 1 && self.source == "paddleocr_cache" {
            if pages.is_some() { return Err(RagError::new("unpaged_cache", "OCR cache only contains full.md")); }
            return Ok(self.clone());
        }
        let mut result = Self {
            start_page: *selected.first().unwrap(),
            end_page: *selected.last().unwrap(),
            pages: self.pages.iter().filter(|p| selected.contains(&p.page)).cloned().collect(),
            path: self.path.clone(), source: self.source, parse_tier: self.parse_tier,
            markdown_cache: self.markdown_cache.clone(), total_pages: self.total_pages, needs_ocr: self.needs_ocr,
        };
        for p in &mut result.pages {
            if p.needs_ocr {
                p.markdown = if p.markdown.trim().is_empty() {
                    format!("[第 {} 页尚未 OCR 补全]", p.page)
                } else {
                    format!("[第 {} 页存在异常或扫描内容，尚未 OCR 补全]\n{}", p.page, p.markdown)
                };
            }
        }
        Ok(result)
    }
}

pub fn load_pdf_markdown(root: &Path, rel_path: &str) -> Result<PdfReadResult, RagError> {
    let abs = crate::files::project_path(root, rel_path)
        .map_err(|e| RagError::new("invalid_path", e.to_string()))?;
    let bytes = fs::read(&abs)
        .map_err(|e| RagError::new("io_error", format!("读取 PDF 失败 ({rel_path}): {e}")))?;
    let norm_rel = rel_path.trim().replace('\\', "/");
    let content_hash = folio_pdf::ops::content_hash_hex(&bytes);
    migrate_legacy_cache_if_needed(root, &content_hash, &bytes)?;
    let cache = cache_dir(root, &content_hash);
    let full_md_path = cache.join("full.md");

    if read_cached_pages_file(&cache).is_none()
        && full_md_path.exists()
        && let Ok(full_md) = fs::read_to_string(&full_md_path)
        && !full_md.trim().is_empty()
    {
        let total_pages = pdf_total_pages(Arc::new(bytes)).unwrap_or(1).max(1);
        return Ok(PdfReadResult {
            path: norm_rel,
            source: "paddleocr_cache",
            parse_tier: "accurate",
            markdown_cache: Some(format!(".folio/pdf-cache/{content_hash}/full.md")),
            total_pages,
            start_page: 1,
            end_page: total_pages,
            needs_ocr: false,
            pages: vec![PdfPageMarkdown {
                page: 1,
                markdown: full_md,
                source: Some("ocr".to_owned()),
                needs_ocr: false,
            }],
        });
    }

    let cached_pages = ensure_fast_pages_cached(root, &norm_rel, &content_hash, Some(&bytes))
        .map_err(|e| RagError::new("pdf_parse", e))?;
    let summary = summarize_pages(&cached_pages);
    let total_pages = summary.total_pages.max(1);
    let source = match summary.parse_tier {
        "accurate" => "paddleocr_cache",
        "hybrid" => "hybrid_cache",
        _ => "pdf_inspector",
    };

    Ok(PdfReadResult {
        path: norm_rel,
        source,
        parse_tier: summary.parse_tier,
        markdown_cache: full_md_path
            .exists()
            .then(|| format!(".folio/pdf-cache/{content_hash}/full.md")),
        total_pages,
        start_page: 1,
        end_page: total_pages,
        needs_ocr: !summary.is_complete,
        pages: cached_pages,
    })
}

fn normalize_anchor(s: &str) -> String {
    s.trim()
        .trim_start_matches('#')
        .split_whitespace()
        .take(12)
        .collect::<Vec<_>>()
        .join(" ")
}

fn match_chunk_page(chunk_text: &str, anchors: &[PageAnchor], min_page: usize) -> Option<usize> {
    let body = chunk_text
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("]\n").map(|(_, after)| after))
        .unwrap_or(chunk_text);
    let compact = body.split_whitespace().collect::<Vec<_>>().join(" ");
    anchors
        .iter()
        .filter(|a| a.page_num >= min_page)
        .find(|a| compact.contains(&a.snippet))
        .or_else(|| anchors.iter().find(|a| compact.contains(&a.snippet)))
        .map(|a| a.page_num)
}

fn sleep_cancellable(total: Duration, cancelled: &AtomicBool) -> Result<(), RagError> {
    let start = Instant::now();
    while start.elapsed() < total {
        if cancelled.load(Ordering::Relaxed) {
            return Err(RagError::cancelled());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

#[derive(Deserialize)]
struct SubmitJobResponse {
    #[serde(default)]
    msg: Option<String>,
    #[serde(default)]
    data: Option<SubmitJobData>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubmitJobData {
    #[serde(default)]
    job_id: String,
}

#[derive(Deserialize)]
struct PollJobResponse {
    #[serde(default)]
    data: Option<PollJobData>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PollJobData {
    state: String,
    #[serde(default)]
    extract_progress: Option<PollExtractProgress>,
    #[serde(default)]
    result_url: Option<PollResultUrl>,
    #[serde(default)]
    error_msg: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PollExtractProgress {
    #[serde(default)]
    total_pages: Option<usize>,
    #[serde(default)]
    extracted_pages: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PollResultUrl {
    #[serde(default)]
    json_url: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn parse_paddleocr_jsonl_caches_markdown_and_maps_page_numbers() {
        let p1 = json!({
            "result": {
                "layoutParsingResults": [{
                    "markdown": { "text": "# Introduction\n\nGradient descent converges linearly under strong convexity." }
                }]
            }
        });
        let p2 = json!({
            "result": {
                "layoutParsingResults": [{
                    "markdown": { "text": "## KKT Conditions\n\n$$\\nabla f(x^*) + \\lambda \\nabla g(x^*) = 0$$" }
                }]
            }
        });
        let jsonl = format!("{p1}\n{p2}\n");

        let dir = tempdir().unwrap();
        let hash = "deadbeef12345678";
        let out_dir = cache_dir(dir.path(), hash);
        let pages = extract_jsonl_page_markdowns(jsonl.as_bytes()).unwrap();
        write_ocr_pages_to_cache(pages.clone(), None, &out_dir).unwrap();

        let extracted = load_cached_pdf(dir.path(), "papers/opt.pdf", hash).unwrap();
        assert_eq!(extracted.parse_tier, "accurate");
        assert_eq!(extracted.chunks.len(), 2);
        assert_eq!(extracted.chunks[0].page_num, Some(1));
        assert_eq!(extracted.chunks[1].page_num, Some(2));

        assert!(
            write_ocr_pages_to_cache(pages.clone(), Some(3), &cache_dir(dir.path(), "incomplete"))
                .is_err()
        );

        let pdf_dir = dir.path().join("papers");
        fs::create_dir_all(&pdf_dir).unwrap();
        let dummy_pdf = b"%PDF-1.4\n% page1 page2";
        fs::write(pdf_dir.join("opt.pdf"), dummy_pdf).unwrap();
        let real_hash = sha256_hex(dummy_pdf);
        write_ocr_pages_to_cache(pages, Some(2), &cache_dir(dir.path(), &real_hash)).unwrap();

        let exported_rel = export_pdf_markdown_to_sibling(dir.path(), "papers/opt.pdf", &real_hash).unwrap();
        assert_eq!(exported_rel, "papers/opt_folio-parse.md");
        let exported = fs::read_to_string(dir.path().join("papers/opt_folio-parse.md")).unwrap();
        assert!(exported.contains("Gradient descent"));

        let read_res = read_pdf_markdown(dir.path(), "papers/opt.pdf", Some(2), Some(2)).unwrap();
        assert_eq!(read_res.source, "paddleocr_cache");
        assert_eq!(read_res.total_pages, 2);
        assert_eq!(read_res.pages.len(), 1);
        assert_eq!(read_res.pages[0].page, 2);
        assert!(read_res.pages[0].markdown.contains("KKT Conditions"));
    }

    #[test]
    fn multipart_body_contains_model_payload_and_pdf_bytes() {
        let (prefix, suffix) = multipart_envelope(
            "B123",
            Some("2,4-6"),
            "scan.pdf",
            "application/pdf",
        );
        let body = [prefix.as_bytes(), b"%PDF-1.4", suffix.as_bytes()].concat();
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"model\"\r\n\r\nPaddleOCR-VL-1.8"));
        assert!(text.contains(concat!("name=\"optionalPayload\"\r\n\r\n", r#"{"useDocOrientationClassify":false,"useDocUnwarping":false,"useChartRecognition":false}"#)));
        assert!(text.contains("name=\"pageRanges\"\r\n\r\n2,4-6"));
        assert!(text.contains("filename=\"scan.pdf\""));
        assert!(text.ends_with("\r\n\r\n%PDF-1.4\r\n--B123--\r\n"));
    }

    #[test]
    fn format_page_ranges_merges_contiguous_runs() {
        assert_eq!(format_page_ranges(&[]), "");
        assert_eq!(format_page_ranges(&[5, 2, 4, 3, 2, 9]), "2-5,9");
        assert_eq!(format_page_ranges(&[1, 3, 5]), "1,3,5");
    }

    #[test]
    fn fast_and_hybrid_caches_support_export_and_partial_ai_read() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("papers")).unwrap();
        let pdf_bytes = b"%PDF-1.4 dummy";
        fs::write(root.join("papers/notes.pdf"), pdf_bytes).unwrap();
        let hash = sha256_hex(pdf_bytes);
        let out_dir = cache_dir(root, &hash);

        // 1. Complete Fast cache -> exportable & readable without OCR.
        let fast_complete = vec![
            PdfPageMarkdown {
                page: 1,
                markdown: "# Chapter 1\n\nDigital text.".to_owned(),
                source: Some("fast".to_owned()),
                needs_ocr: false,
            },
            PdfPageMarkdown {
                page: 2,
                markdown: "Second page.".to_owned(),
                source: Some("fast".to_owned()),
                needs_ocr: false,
            },
        ];
        write_pages_cache(&out_dir, &fast_complete, None).unwrap();
        let exported_rel = export_pdf_markdown_to_sibling(root, "papers/notes.pdf", &hash).unwrap();
        assert_eq!(exported_rel, "papers/notes_folio-parse.md");
        let read_fast = read_pdf_markdown(root, "papers/notes.pdf", Some(1), Some(2)).unwrap();
        assert_eq!(read_fast.parse_tier, "fast_pdf");
        assert!(!read_fast.needs_ocr);

        // 2. Partial Fast cache (page 2 needs OCR) -> export blocked, partial AI read marks page 2.
        let partial = vec![
            PdfPageMarkdown {
                page: 1,
                markdown: "Page one ok.".to_owned(),
                source: Some("fast".to_owned()),
                needs_ocr: false,
            },
            PdfPageMarkdown {
                page: 2,
                markdown: String::new(),
                source: None,
                needs_ocr: true,
            },
        ];
        write_pages_cache(&out_dir, &partial, None).unwrap();
        assert!(export_pdf_markdown_to_sibling(root, "papers/notes.pdf", &hash).is_err());
        let read_partial = read_pdf_markdown(root, "papers/notes.pdf", Some(1), Some(2)).unwrap();
        assert!(read_partial.needs_ocr);
        assert!(read_partial.pages[1].needs_ocr);
        assert!(read_partial.pages[1].markdown.contains("尚未 OCR 补全"));

        // 3. Merge missing page 2 from PaddleOCR JSONL -> hybrid tier, complete & exportable.
        let p2 = json!({
            "result": {
                "layoutParsingResults": [{
                    "markdown": { "text": "Scanned page two recovered." }
                }]
            }
        });
        let duplicate = extract_jsonl_page_markdowns(format!("{p2}\n{p2}").as_bytes()).unwrap();
        assert!(merge_ocr_pages_into_cache(duplicate, partial.clone(), &[2], &out_dir).is_err());
        assert!(
            read_pdf_markdown(root, "papers/notes.pdf", Some(2), Some(2)).unwrap().needs_ocr
        );
        let pages = extract_jsonl_page_markdowns(p2.to_string().as_bytes()).unwrap();
        merge_ocr_pages_into_cache(pages, partial, &[2], &out_dir).unwrap();
        let read_hybrid = read_pdf_markdown(root, "papers/notes.pdf", Some(1), Some(2)).unwrap();
        assert_eq!(read_hybrid.parse_tier, "hybrid");
        assert!(!read_hybrid.needs_ocr);
        assert_eq!(read_hybrid.pages[1].source.as_deref(), Some("ocr"));
        assert!(export_pdf_markdown_to_sibling(root, "papers/notes.pdf", &hash).is_ok());
    }

    #[test]
    fn ocr_subset_upload_shrinks_missing_pages_and_falls_back_on_invalid_input() {
        // Invalid PDF bytes must gracefully fall back to full upload + pageRanges.
        let invalid = Arc::new(b"not a pdf".to_vec());
        let (payload, ranges) =
            prepare_ocr_upload_payload(invalid.clone(), Some(&[2]), Some("2".to_owned()));
        assert_eq!(payload.as_slice(), invalid.as_slice());
        assert_eq!(ranges.as_deref(), Some("2"));

        // Valid multi-page PDF with heavy unused pages shrinks when extracting a single page.
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/annotations.pdf");
        if let Ok(bytes) = fs::read(&fixture) {
            let repeated = folio_pdf::ops::merge_pdfs(&[
                (bytes.as_slice(), None),
                (bytes.as_slice(), None),
                (bytes.as_slice(), None),
                (bytes.as_slice(), None),
            ])
            .unwrap();
            let full_len = repeated.len();
            let (payload, ranges) =
                prepare_ocr_upload_payload(Arc::new(repeated), Some(&[2]), Some("2".to_owned()));
            assert!(payload.as_slice().len() < full_len);
            assert!(ranges.is_none());
            assert_eq!(
                folio_pdf::ops::inspect_info(payload.as_slice(), None)
                    .unwrap()
                    .page_count,
                1
            );
        }
    }

    #[test]
    fn migrated_cache_shares_files_until_replaced_and_retries_keep_new_ocr() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let bytes = b"legacy PDF";
        let old = cache_dir(root, &sha256_hex(bytes));
        let new = cache_dir(root, "page-content");
        write_ocr_pages_to_cache(vec!["Original page.".into()], Some(1), &old).unwrap();
        let anchors = fs::read(old.join("pages.json")).unwrap();
        migrate_legacy_cache_if_needed(root, "page-content", bytes).unwrap();

        // A timestamp changed through one name is visible through the other hard link.
        let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(3600);
        fs::File::options().write(true).open(old.join("full.md")).unwrap()
            .set_modified(stamp).unwrap();
        assert_eq!(fs::metadata(new.join("full.md")).unwrap().modified().unwrap(), stamp);

        write_ocr_pages_to_cache(vec!["Revised page.".into(), "Second page.".into()], Some(2), &new).unwrap();
        migrate_legacy_cache_if_needed(root, "page-content", bytes).unwrap();
        assert_eq!(read_cached_summary(&old).unwrap().total_pages, 1);
        assert_eq!(read_cached_pages_file(&old).unwrap()[0].markdown, "Original page.");
        assert_eq!(fs::read(old.join("pages.json")).unwrap(), anchors);
        assert!(fs::read_to_string(old.join("full.md")).unwrap().contains("Original page."));
        assert_eq!(read_cached_summary(&new).unwrap().total_pages, 2);
        assert!(fs::read_to_string(new.join("full.md")).unwrap().contains("Second page."));
    }

    #[test]
    fn metadata_edit_preserves_pdf_ocr_cache_via_content_hash() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/annotations.pdf");
        let original = fs::read(&fixture).unwrap();
        let pdf_path = root.join("paper.pdf");
        fs::write(&pdf_path, &original).unwrap();

        let original_hash = sha256_hex(&original);
        let out_dir = cache_dir(root, &original_hash);
        write_ocr_pages_to_cache(
            vec!["Cached OCR page body.".to_owned()],
            Some(1),
            &out_dir,
        )
        .unwrap();

        read_pdf_markdown(root, "paper.pdf", Some(1), Some(1)).unwrap();
        assert!(out_dir.join("full.md").is_file());

        // Update PDF metadata in place (raw file bytes & whole-file SHA-256 change).
        let updated = folio_pdf::ops::update_metadata(
            &original,
            None,
            &folio_pdf::ops::PdfMetadata {
                title: "Renamed Title".to_owned(),
                author: "Author A".to_owned(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_ne!(sha256_hex(&original), sha256_hex(&updated));
        fs::write(&pdf_path, &updated).unwrap();

        // OCR cache lookup still hits the exact same page-content hash!
        let read_res = read_pdf_markdown(root, "paper.pdf", Some(1), Some(1)).unwrap();
        assert_eq!(read_res.source, "paddleocr_cache");
        assert!(read_res.pages[0].markdown.contains("Cached OCR page body."));
    }
}
