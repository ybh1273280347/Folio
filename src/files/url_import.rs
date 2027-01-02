//! Headless URL material download, Folio file-type validation, and atomic persistence.

use std::{
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use folio_scholar::http::{HttpRequest, HttpTransport};
use url::Url;

use super::{FileKind, ProjectFile, is_drawio_svg, is_relevant, project_path, unique_import_file_target};
use crate::i18n::workspace as i18n_ws;

const URL_IMPORT_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_URL_IMPORT_BYTES: usize = 120 * 1024 * 1024;
const MAX_FILENAME_CHARS: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImportedUrlFile {
    pub(crate) file: ProjectFile,
    pub(crate) full_path: PathBuf,
    pub(crate) bytes: usize,
    pub(crate) final_url: String,
}

/// Download a supported Folio file from an `http://` or `https://` URL directly into
/// `dest_folder` (relative to `project_root`, or project root when `None`/empty).
pub(crate) fn download_url_to_project(
    transport: &dyn HttpTransport,
    raw_url: &str,
    project_root: &Path,
    dest_folder: Option<&str>,
    custom_filename: Option<&str>,
) -> Result<ImportedUrlFile, String> {
    let trimmed_url = raw_url.trim();
    let parsed_url = Url::parse(trimmed_url)
        .map_err(|_| i18n_ws::ERR_IMPORT_URL_INVALID.get().to_owned())?;
    if !matches!(parsed_url.scheme(), "http" | "https") || parsed_url.host_str().is_none() {
        return Err(i18n_ws::ERR_IMPORT_URL_INVALID.get().to_owned());
    }

    let custom_name = custom_filename
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(name) = custom_name {
        validate_custom_filename(name)?;
    }

    let canonical_root = dunce::canonicalize(project_root)
        .map_err(|e| format!("{}: {e}", i18n_ws::ERR_SELECT_PROJECT_FOLDER.get()))?;
    let clean_folder = dest_folder
        .map(|s| s.trim().trim_matches(['/', '\\']).replace('\\', "/"))
        .unwrap_or_default();
    let dest_dir = project_path(
        &canonical_root,
        if clean_folder.is_empty() { "." } else { &clean_folder },
    )
    .map_err(|e| e.to_string())?;
    if !dest_dir.is_dir() {
        return Err(i18n_ws::ERR_SELECT_PROJECT_FOLDER.get().to_owned());
    }

    let resp = transport
        .send(&HttpRequest {
            method: "GET",
            url: parsed_url.as_str(),
            headers: &[(
                "Accept",
                "application/pdf,text/html,application/xhtml+xml,text/markdown,text/plain,image/*,*/*;q=0.8",
            )],
            body: None,
            timeout: URL_IMPORT_TIMEOUT,
            max_response_bytes: MAX_URL_IMPORT_BYTES,
        })
        .map_err(|e| i18n_ws::err_import_url_failed(&e.to_string()))?;

    if !(200..300).contains(&resp.status) {
        return Err(i18n_ws::err_import_url_http_status(resp.status));
    }
    if resp.body.is_empty() {
        return Err(i18n_ws::ERR_IMPORT_URL_EMPTY.get().to_owned());
    }

    let resolved_name = resolve_and_validate_filename(
        &parsed_url,
        &resp.final_url,
        &resp.content_type,
        resp.content_disposition.as_deref(),
        custom_name,
        &resp.body,
    )?;

    let target = unique_import_file_target(&dest_dir, &resolved_name)
        .map_err(|e| e.to_string())?;
    let mut staged = tempfile::NamedTempFile::new_in(&dest_dir)
        .map_err(|e| format!("{}: {e}", i18n_ws::ERR_IMPORT_URL_WRITE_FAILED.get()))?;
    staged
        .write_all(&resp.body)
        .map_err(|e| format!("{}: {e}", i18n_ws::ERR_IMPORT_URL_WRITE_FAILED.get()))?;
    staged
        .persist_noclobber(&target)
        .map_err(|e| format!("{}: {}", i18n_ws::ERR_IMPORT_URL_WRITE_FAILED.get(), e.error))?;

    let rel = target
        .strip_prefix(&canonical_root)
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .replace('\\', "/");
    let kind = FileKind::for_open_path(&target);
    Ok(ImportedUrlFile {
        file: ProjectFile { path: rel, kind },
        full_path: target,
        bytes: resp.body.len(),
        final_url: resp.final_url,
    })
}

fn validate_custom_filename(name: &str) -> Result<(), String> {
    if name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.chars().any(|c| "<>:\"|?*\0".contains(c) || c.is_control())
    {
        return Err(i18n_ws::ERR_INVALID_FILENAME_EXT.get().to_owned());
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BinaryMagic {
    Pdf,
    Png,
    Jpg,
    Gif,
    Webp,
    UnsupportedBinary,
}

fn detect_binary_magic(bytes: &[u8]) -> Option<BinaryMagic> {
    let head = &bytes[..bytes.len().min(1024)];
    if head.windows(5).any(|w| w == b"%PDF-") {
        return Some(BinaryMagic::Pdf);
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(BinaryMagic::Png);
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(BinaryMagic::Jpg);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(BinaryMagic::Gif);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(BinaryMagic::Webp);
    }
    // Common archive / executable / media signatures that Folio does not support.
    if bytes.starts_with(&[0x50, 0x4B, 0x03, 0x04]) // ZIP / DOCX / XLSX / EPUB
        || bytes.starts_with(&[0x50, 0x4B, 0x05, 0x06])
        || bytes.starts_with(&[0x1F, 0x8B]) // gzip
        || bytes.starts_with(b"MZ") // PE executable
        || bytes.starts_with(&[0x7F, b'E', b'L', b'F']) // ELF
        || bytes.starts_with(b"Rar!") // RAR
        || bytes.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) // 7z
        || (bytes.len() >= 8 && &bytes[4..8] == b"ftyp") // MP4 / MOV / AVIF
    {
        return Some(BinaryMagic::UnsupportedBinary);
    }
    None
}

impl BinaryMagic {
    fn canonical_ext(self) -> Option<&'static str> {
        match self {
            Self::Pdf => Some("pdf"),
            Self::Png => Some("png"),
            Self::Jpg => Some("jpg"),
            Self::Gif => Some("gif"),
            Self::Webp => Some("webp"),
            Self::UnsupportedBinary => None,
        }
    }

    fn matches_ext(self, ext: &str) -> bool {
        match self {
            Self::Pdf => ext.eq_ignore_ascii_case("pdf"),
            Self::Png => ext.eq_ignore_ascii_case("png"),
            Self::Jpg => ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg"),
            Self::Gif => ext.eq_ignore_ascii_case("gif"),
            Self::Webp => ext.eq_ignore_ascii_case("webp"),
            Self::UnsupportedBinary => false,
        }
    }
}

fn mime_essence(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MimeSupport {
    Exact(&'static str),
    /// Generic text/xml/json/octet-stream: allowed only when paired with a compatible Folio
    /// extension or recognized content signature.
    Ambiguous(&'static str),
    Unsupported,
}

fn classify_mime(essence: &str) -> MimeSupport {
    match essence {
        "application/pdf" => MimeSupport::Exact("pdf"),
        "text/html" | "application/xhtml+xml" => MimeSupport::Exact("html"),
        "text/markdown" | "text/x-markdown" => MimeSupport::Exact("md"),
        "image/png" => MimeSupport::Exact("png"),
        "image/jpeg" | "image/jpg" => MimeSupport::Exact("jpg"),
        "image/webp" => MimeSupport::Exact("webp"),
        "image/gif" => MimeSupport::Exact("gif"),
        "image/svg+xml" => MimeSupport::Exact("svg"),
        "application/x-tex" | "text/x-tex" | "application/x-latex" => MimeSupport::Exact("tex"),
        "application/x-bibtex" | "text/x-bibtex" => MimeSupport::Exact("bib"),
        "text/plain" => MimeSupport::Ambiguous("text/plain"),
        "application/json" | "text/json" => MimeSupport::Ambiguous("application/json"),
        "application/xml" | "text/xml" => MimeSupport::Ambiguous("application/xml"),
        "application/octet-stream" | "binary/octet-stream" | "" => {
            MimeSupport::Ambiguous("application/octet-stream")
        }
        _ => MimeSupport::Unsupported,
    }
}

fn looks_like_html(bytes: &[u8]) -> bool {
    let prefix = std::str::from_utf8(&bytes[..bytes.len().min(1024)])
        .unwrap_or("")
        .trim_start_matches('\u{feff}')
        .trim_start()
        .to_ascii_lowercase();
    prefix.starts_with("<!doctype html")
        || prefix.starts_with("<html")
        || prefix.starts_with("<head")
        || prefix.starts_with("<body")
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let prefix = std::str::from_utf8(&bytes[..bytes.len().min(2048)])
        .unwrap_or("")
        .trim_start_matches('\u{feff}')
        .to_ascii_lowercase();
    prefix.contains("<svg")
}

fn looks_like_drawio_xml(bytes: &[u8]) -> bool {
    let prefix = std::str::from_utf8(&bytes[..bytes.len().min(2048)])
        .unwrap_or("")
        .trim_start_matches('\u{feff}')
        .to_ascii_lowercase();
    prefix.contains("<mxfile") || prefix.contains("<mxgraphmodel")
}

fn is_valid_utf8_text(bytes: &[u8]) -> bool {
    !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok()
}

fn relevant_extension(name: &str) -> Option<String> {
    let path = Path::new(name);
    if !is_relevant(path) {
        return None;
    }
    if is_drawio_svg(path) {
        return Some("drawio.svg".to_owned());
    }
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

fn resolve_and_validate_filename(
    original_url: &Url,
    final_url: &str,
    content_type: &str,
    content_disposition: Option<&str>,
    custom_filename: Option<&str>,
    body: &[u8],
) -> Result<String, String> {
    let essence = mime_essence(content_type);
    let mime = classify_mime(&essence);
    let magic = detect_binary_magic(body);

    if magic == Some(BinaryMagic::UnsupportedBinary) {
        return Err(i18n_ws::err_import_url_unsupported_type(&essence));
    }

    let source_candidate = custom_filename
        .map(ToOwned::to_owned)
        .or_else(|| content_disposition.and_then(parse_content_disposition_filename))
        .or_else(|| extract_url_filename(final_url))
        .or_else(|| extract_url_filename(original_url.as_str()));

    let sanitized_candidate = source_candidate
        .as_deref()
        .map(sanitize_filename)
        .filter(|s| !s.is_empty());

    let candidate_ext = sanitized_candidate
        .as_deref()
        .and_then(relevant_extension);

    let fallback_stem = sanitized_candidate
        .clone()
        .or_else(|| {
            Url::parse(final_url)
                .ok()
                .and_then(|u| u.host_str().map(sanitize_filename))
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            original_url
                .host_str()
                .map(sanitize_filename)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "download".to_owned());

    // 1. Verified binary magic (PDF / PNG / JPG / GIF / WebP).
    if let Some(m) = magic {
        let canonical_ext = m.canonical_ext().expect("unsupported binary handled above");
        if let Some(custom) = custom_filename
            && let Some(ext) = relevant_extension(custom)
            && !m.matches_ext(&ext)
        {
            return Err(i18n_ws::err_import_url_content_mismatch(&ext, canonical_ext));
        }
        return Ok(ensure_filename_with_ext(
            sanitized_candidate.as_deref(),
            &fallback_stem,
            canonical_ext,
            |ext| m.matches_ext(ext),
        ));
    }

    // 2. Binary MIME claimed, but body failed magic check (e.g., login HTML returned for a .pdf link).
    if let MimeSupport::Exact(expected @ ("pdf" | "png" | "jpg" | "gif" | "webp")) = mime {
        let actual = if looks_like_html(body) {
            "html"
        } else {
            &essence
        };
        return Err(i18n_ws::err_import_url_content_mismatch(expected, actual));
    }

    // 3. Explicit unsupported MIME type (zip, video, audio, js, office, etc.).
    if mime == MimeSupport::Unsupported {
        return Err(i18n_ws::err_import_url_unsupported_type(&essence));
    }

    // 4. HTML response: guard against saving an error/paywall HTML page when the URL or custom
    //    name specifically requested a non-HTML supported file (such as `.pdf` or `.png`).
    if mime == MimeSupport::Exact("html") {
        if let Some(ref ext) = candidate_ext
            && ext != "html"
            && ext != "htm"
        {
            return Err(i18n_ws::err_import_url_content_mismatch(ext, "html"));
        }
        if !is_valid_utf8_text(body) {
            return Err(i18n_ws::err_import_url_unsupported_type(&essence));
        }
        return Ok(ensure_filename_with_ext(
            sanitized_candidate.as_deref(),
            &fallback_stem,
            "html",
            |ext| ext == "html" || ext == "htm",
        ));
    }

    // 5. SVG response.
    if mime == MimeSupport::Exact("svg") {
        if !is_valid_utf8_text(body) || !looks_like_svg(body) {
            return Err(i18n_ws::err_import_url_content_mismatch("svg", &essence));
        }
        return Ok(ensure_filename_with_ext(
            sanitized_candidate.as_deref(),
            &fallback_stem,
            "svg",
            |ext| ext == "svg" || ext == "drawio.svg",
        ));
    }

    // 6. Other exact text-based Folio MIME types (`md`, `tex`, `bib`).
    if let MimeSupport::Exact(ext) = mime {
        if !is_valid_utf8_text(body) {
            return Err(i18n_ws::err_import_url_unsupported_type(&essence));
        }
        return Ok(ensure_filename_with_ext(
            sanitized_candidate.as_deref(),
            &fallback_stem,
            ext,
            |existing| existing == ext,
        ));
    }

    // 7. Ambiguous MIME (`text/plain`, `application/json`, `application/xml`, `application/octet-stream`, empty).
    if let Some(ref ext) = candidate_ext {
        // Reject disguised binary when saving a text/HTML/SVG/Draw.io file, and reject HTML pages
        // returned for binary file URLs (e.g., a `.pdf` URL returning 200 HTML with octet-stream).
        if matches!(ext.as_str(), "pdf" | "png" | "jpg" | "jpeg" | "gif" | "webp") {
            let actual = if looks_like_html(body) { "html" } else { &essence };
            return Err(i18n_ws::err_import_url_content_mismatch(ext, actual));
        }
        if !is_valid_utf8_text(body) {
            return Err(i18n_ws::err_import_url_unsupported_type(&essence));
        }
        if (ext == "svg" || ext == "drawio.svg") && !looks_like_svg(body) {
            return Err(i18n_ws::err_import_url_content_mismatch(ext, &essence));
        }
        if ext == "drawio" && !looks_like_drawio_xml(body) {
            return Err(i18n_ws::err_import_url_content_mismatch(ext, &essence));
        }
        if matches!(ext.as_str(), "canvas" | "base")
            && serde_json::from_slice::<serde_json::Value>(body).is_err()
        {
            return Err(i18n_ws::err_import_url_content_mismatch(ext, &essence));
        }
        if !matches!(ext.as_str(), "html" | "htm") && looks_like_html(body) {
            return Err(i18n_ws::err_import_url_content_mismatch(ext, "html"));
        }
        if let Some(final_name) = sanitized_candidate.as_deref()
            && is_relevant(Path::new(final_name))
        {
            return Ok(final_name.to_owned());
        }
    }

    // No supported extension on URL/custom name: infer only for clear Folio content.
    match mime {
        MimeSupport::Ambiguous("text/plain") if is_valid_utf8_text(body) => Ok(
            ensure_filename_with_ext(sanitized_candidate.as_deref(), &fallback_stem, "txt", |e| e == "txt"),
        ),
        MimeSupport::Ambiguous("application/xml") if is_valid_utf8_text(body) => {
            if looks_like_svg(body) {
                Ok(ensure_filename_with_ext(
                    sanitized_candidate.as_deref(),
                    &fallback_stem,
                    "svg",
                    |e| e == "svg" || e == "drawio.svg",
                ))
            } else if looks_like_drawio_xml(body) {
                Ok(ensure_filename_with_ext(
                    sanitized_candidate.as_deref(),
                    &fallback_stem,
                    "drawio",
                    |e| e == "drawio",
                ))
            } else {
                Err(i18n_ws::err_import_url_unsupported_type(&essence))
            }
        }
        MimeSupport::Ambiguous("application/octet-stream") if is_valid_utf8_text(body) && looks_like_html(body) => {
            Ok(ensure_filename_with_ext(
                sanitized_candidate.as_deref(),
                &fallback_stem,
                "html",
                |e| e == "html" || e == "htm",
            ))
        }
        _ => Err(i18n_ws::err_import_url_unsupported_type(&essence)),
    }
}

fn ensure_filename_with_ext(
    candidate: Option<&str>,
    fallback_stem: &str,
    default_ext: &str,
    accept_existing: impl Fn(&str) -> bool,
) -> String {
    if let Some(name) = candidate {
        if let Some(ext) = relevant_extension(name) {
            if accept_existing(&ext) {
                return name.to_owned();
            }
            let suffix_len = ext.len() + 1;
            if name.len() > suffix_len {
                let stem = name[..name.len() - suffix_len].trim_end_matches('.');
                if !stem.is_empty() {
                    return format!("{stem}.{default_ext}");
                }
            }
        }
        let stem = name.trim_end_matches('.');
        if !stem.is_empty() {
            return format!("{stem}.{default_ext}");
        }
    }
    let stem = fallback_stem.trim_end_matches('.');
    let stem = if stem.is_empty() { "download" } else { stem };
    format!("{stem}.{default_ext}")
}

fn parse_content_disposition_filename(header: &str) -> Option<String> {
    let mut fallback_plain: Option<String> = None;
    for part in header.split(';').skip(1) {
        let trimmed = part.trim();
        let Some((raw_key, raw_val)) = trimmed.split_once('=') else {
            continue;
        };
        let key = raw_key.trim().to_ascii_lowercase();
        let val = raw_val.trim();
        if key == "filename*" {
            // RFC 5987: charset'lang'percent-encoded-value
            let encoded = val
                .trim_matches('"')
                .splitn(3, '\'')
                .nth(2)
                .unwrap_or(val.trim_matches('"'));
            let decoded = percent_decode(encoded);
            if !decoded.trim().is_empty() {
                return Some(decoded);
            }
        } else if key == "filename" {
            let unquoted = val.trim_matches('"').trim();
            if !unquoted.is_empty() {
                fallback_plain = Some(percent_decode(unquoted));
            }
        }
    }
    fallback_plain
}

fn extract_url_filename(raw_url: &str) -> Option<String> {
    let parsed = Url::parse(raw_url).ok()?;
    let last = parsed
        .path_segments()?
        .rev()
        .find(|seg| !seg.is_empty())?;
    let decoded = percent_decode(last);
    let trimmed = decoded.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn sanitize_filename(raw: &str) -> String {
    // Strip any directory prefix if a header included a path.
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw)
        .trim();
    let mut out = String::with_capacity(base.len());
    for ch in base.chars() {
        if ch.is_control() || "<>:\"|?*".contains(ch) {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim().trim_matches('.');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return String::new();
    }
    if trimmed.chars().count() <= MAX_FILENAME_CHARS {
        return trimmed.to_owned();
    }
    // Truncate stem while preserving any supported extension.
    if let Some(ext) = relevant_extension(trimmed) {
        let ext_chars = ext.chars().count() + 1;
        let max_stem = MAX_FILENAME_CHARS.saturating_sub(ext_chars).max(8);
        let stem: String = trimmed.chars().take(max_stem).collect();
        return format!("{}.{ext}", stem.trim_end_matches('.'));
    }
    trimmed.chars().take(MAX_FILENAME_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use folio_scholar::http::{HttpError, HttpResponse};
    use std::fs;
    use tempfile::tempdir;

    struct StubTransport {
        status: u16,
        final_url: Option<String>,
        content_type: String,
        content_disposition: Option<String>,
        body: Vec<u8>,
    }

    impl HttpTransport for StubTransport {
        fn send(&self, req: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
            Ok(HttpResponse {
                status: self.status,
                final_url: self.final_url.clone().unwrap_or_else(|| req.url.to_owned()),
                content_type: self.content_type.clone(),
                content_disposition: self.content_disposition.clone(),
                body: self.body.clone(),
            })
        }
    }

    #[test]
    fn downloads_arxiv_pdf_without_extension_and_avoids_overwriting() {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join("papers")).unwrap();
        let transport = StubTransport {
            status: 200,
            final_url: None,
            content_type: "application/pdf".into(),
            content_disposition: None,
            body: b"%PDF-1.7\n%body".to_vec(),
        };

        let first = download_url_to_project(
            &transport,
            "https://arxiv.org/pdf/1706.03762",
            dir.path(),
            Some("papers"),
            None,
        )
        .unwrap();
        assert_eq!(first.file.path, "papers/1706.03762.pdf");
        assert_eq!(first.file.kind, FileKind::Pdf);
        assert_eq!(fs::read(&first.full_path).unwrap(), transport.body);

        let second = download_url_to_project(
            &transport,
            "https://arxiv.org/pdf/1706.03762",
            dir.path(),
            Some("papers"),
            None,
        )
        .unwrap();
        assert_eq!(second.file.path, "papers/1706.03762 2.pdf");
    }

    #[test]
    fn downloads_html_page_and_respects_content_disposition() {
        let dir = tempdir().unwrap();
        let transport = StubTransport {
            status: 200,
            final_url: None,
            content_type: "text/html; charset=utf-8".into(),
            content_disposition: Some("attachment; filename*=UTF-8''%E8%AE%BA%E6%96%87%E9%A1%B5.html".into()),
            body: b"<!DOCTYPE html><html><body>Hello</body></html>".to_vec(),
        };

        let imported = download_url_to_project(
            &transport,
            "https://example.com/export?id=42",
            dir.path(),
            None,
            None,
        )
        .unwrap();
        assert_eq!(imported.file.path, "论文页.html");
        assert_eq!(imported.file.kind, FileKind::Html);
    }

    #[test]
    fn rejects_html_paywall_returned_for_pdf_url() {
        let dir = tempdir().unwrap();
        let transport = StubTransport {
            status: 200,
            final_url: None,
            content_type: "text/html; charset=utf-8".into(),
            content_disposition: None,
            body: b"<!DOCTYPE html><html><body>Please sign in</body></html>".to_vec(),
        };

        let err = download_url_to_project(
            &transport,
            "https://publisher.example.com/paper.pdf",
            dir.path(),
            None,
            None,
        )
        .unwrap_err();
        assert!(!err.is_empty());
        assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    #[test]
    fn rejects_unsupported_zip_or_json_api() {
        let dir = tempdir().unwrap();
        let zip_transport = StubTransport {
            status: 200,
            final_url: None,
            content_type: "application/zip".into(),
            content_disposition: None,
            body: vec![0x50, 0x4B, 0x03, 0x04, 0x00, 0x00],
        };
        assert!(download_url_to_project(
            &zip_transport,
            "https://example.com/archive.zip",
            dir.path(),
            None,
            None,
        )
        .is_err());

        let json_transport = StubTransport {
            status: 200,
            final_url: None,
            content_type: "application/json".into(),
            content_disposition: None,
            body: br#"{"hello":"world"}"#.to_vec(),
        };
        assert!(download_url_to_project(
            &json_transport,
            "https://api.example.com/data",
            dir.path(),
            None,
            None,
        )
        .is_err());
    }

    #[test]
    fn allows_github_raw_markdown_served_as_text_plain_and_custom_filename() {
        let dir = tempdir().unwrap();
        let transport = StubTransport {
            status: 200,
            final_url: None,
            content_type: "text/plain; charset=utf-8".into(),
            content_disposition: None,
            body: b"# Notes\n\nContent".to_vec(),
        };
        let imported = download_url_to_project(
            &transport,
            "https://raw.githubusercontent.com/user/repo/main/README.md",
            dir.path(),
            None,
            None,
        )
        .unwrap();
        assert_eq!(imported.file.path, "README.md");
        assert_eq!(imported.file.kind, FileKind::Markdown);

        let renamed = download_url_to_project(
            &transport,
            "https://raw.githubusercontent.com/user/repo/main/README.md",
            dir.path(),
            None,
            Some("guide.md"),
        )
        .unwrap();
        assert_eq!(renamed.file.path, "guide.md");
    }

    #[test]
    fn rejects_invalid_scheme_and_path_traversal_custom_name() {
        let dir = tempdir().unwrap();
        let transport = StubTransport {
            status: 200,
            final_url: None,
            content_type: "application/pdf".into(),
            content_disposition: None,
            body: b"%PDF-1.5\n".to_vec(),
        };
        assert!(download_url_to_project(&transport, "file:///C:/secret.pdf", dir.path(), None, None).is_err());
        assert!(download_url_to_project(
            &transport,
            "https://example.com/a.pdf",
            dir.path(),
            None,
            Some("../escape.pdf"),
        )
        .is_err());
    }
}
