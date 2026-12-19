//! Web bookmark cards (`bookmark` fenced code blocks): metadata parsing,
//! WinHTTP fetching, optional local Chrome CDP background rendering fallback,
//! local disk image/metadata cache, and GPUI card rendering.

use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use base64::Engine as _;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ObjectFit, ParentElement, Styled, StyledImage,
    assets::IconName,
    base::text::editor_host::CodeBlock,
    component::{
        button::{Button, ButtonVariants},
        Icon,
    },
    div, img, prelude::FluentBuilder, px, relative,
};
use markdown_editor::{BlockEditorState, BlockId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::http::{self, RequestOptions};
use crate::tweet::{TweetData, parse_tweet_url};
use crate::theme::color as rgb;
use crate::ui::{RADIUS, SPACING};

const MAX_HTML_BYTES: usize = 256 * 1024;
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_SILENT_HYDRATIONS_PER_DOC: usize = 4;
const DEFAULT_CHROME_CDP_URL: &str = "http://127.0.0.1:9222";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookmarkData {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favicon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

impl BookmarkData {
    pub fn parse(source: &str) -> Self {
        let mut data = Self::default();
        for raw_line in source.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((key, value)) = line.split_once(':') {
                let key_l = key.trim().to_ascii_lowercase();
                let val = unquote_yaml_value(value.trim());
                if val.is_empty() {
                    continue;
                }
                match key_l.as_str() {
                    "url" => data.url = val,
                    "title" => data.title = Some(val),
                    "description" | "desc" => data.description = Some(val),
                    "favicon" | "icon" => data.favicon = Some(val),
                    "image" | "cover" => data.image = Some(val),
                    _ => {
                        if data.url.is_empty()
                            && let Some(normalized) = normalize_bookmark_url(line)
                        {
                            data.url = normalized;
                        }
                    }
                }
            } else if data.url.is_empty()
                && let Some(normalized) = normalize_bookmark_url(line)
            {
                data.url = normalized;
            }
        }
        data
    }

    pub fn serialize(&self) -> String {
        let mut lines = Vec::with_capacity(5);
        if !self.url.trim().is_empty() {
            lines.push(format!("url: {}", sanitize_single_line(&self.url)));
        }
        if let Some(title) = self.title.as_deref().map(sanitize_single_line).filter(|s| !s.is_empty()) {
            lines.push(format!("title: {title}"));
        }
        if let Some(desc) = self
            .description
            .as_deref()
            .map(sanitize_single_line)
            .filter(|s| !s.is_empty())
        {
            lines.push(format!("description: {desc}"));
        }
        if let Some(favicon) = self
            .favicon
            .as_deref()
            .map(sanitize_single_line)
            .filter(|s| !s.is_empty())
        {
            lines.push(format!("favicon: {favicon}"));
        }
        if let Some(image) = self
            .image
            .as_deref()
            .map(sanitize_single_line)
            .filter(|s| !s.is_empty())
        {
            lines.push(format!("image: {image}"));
        }
        lines.join("\n")
    }

    pub fn host(&self) -> String {
        url::Url::parse(&self.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_else(|| self.url.clone())
    }

    pub fn is_degraded(&self) -> bool {
        let host = self.host();
        let has_real_title = self.title.as_deref().is_some_and(|t| {
            let trimmed = t.trim();
            !trimmed.is_empty() && trimmed != self.url.trim() && !trimmed.eq_ignore_ascii_case(&host)
        });
        !has_real_title && self.description.is_none() && self.image.is_none()
    }

    pub fn needs_hydration(&self) -> bool {
        !self.url.trim().is_empty() && (self.is_degraded()
            || ((self.favicon.is_none() || self.title.as_deref().is_none_or(|t| matches!(t, "X" | "Twitter")))
                && parse_tweet_url(&self.url).is_some()))
    }

    pub fn merge_missing_from(&self, fallback: &Self) -> Self {
        Self {
            url: if self.url.is_empty() {
                fallback.url.clone()
            } else {
                self.url.clone()
            },
            title: self.title.clone().or_else(|| fallback.title.clone()),
            description: self
                .description
                .clone()
                .or_else(|| fallback.description.clone()),
            favicon: self.favicon.clone().or_else(|| fallback.favicon.clone()),
            image: self.image.clone().or_else(|| fallback.image.clone()),
        }
    }
}

pub fn normalize_bookmark_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) {
        return None;
    }
    let candidate = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else if trimmed.contains('.') && !trimmed.contains("://") {
        format!("https://{trimmed}")
    } else {
        return None;
    };
    let parsed = url::Url::parse(&candidate).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return None;
    }
    Some(parsed.to_string())
}

fn sanitize_single_line(input: &str) -> String {
    input
        .chars()
        .map(|ch| if matches!(ch, '\r' | '\n' | '\t') { ' ' } else { ch })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn unquote_yaml_value(raw: &str) -> String {
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        raw[1..raw.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
            .trim()
            .to_owned()
    } else {
        raw.trim().to_owned()
    }
}

fn cache_root() -> Option<PathBuf> {
    let dir = crate::storage::data_directory()
        .ok()?
        .join("cache")
        .join("bookmarks");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn url_hash(url: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(url.as_bytes());
    let digest = hasher.finalize();
    digest.iter().take(12).map(|b| format!("{b:02x}")).collect()
}

fn load_cached_metadata(url: &str) -> Option<BookmarkData> {
    let path = cache_root()?.join(format!("{}.json", url_hash(url)));
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn save_cached_metadata(url: &str, data: &BookmarkData) {
    let Some(root) = cache_root() else {
        return;
    };
    let path = root.join(format!("{}.json", url_hash(url)));
    if let Ok(json) = serde_json::to_vec(data) {
        let _ = std::fs::write(path, json);
    }
}

fn existing_cached_image(url: &str) -> Option<PathBuf> {
    let root = cache_root()?;
    let prefix = format!("{}-img.", url_hash(url));
    for ext in ["png", "jpg", "webp", "gif", "svg"] {
        let candidate = root.join(format!("{prefix}{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn detect_image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        let head = std::str::from_utf8(&bytes[..bytes.len().min(256)]).ok()?;
        let trimmed = head.trim_start();
        if trimmed.starts_with("<svg") || (trimmed.starts_with("<?xml") && head.contains("<svg")) {
            Some("svg")
        } else {
            None
        }
    }
}

fn http_get_url(url_str: &str, max_bytes: usize, timeout_ms: i32) -> Result<(u16, Vec<u8>), String> {
    let parsed = url::Url::parse(url_str).map_err(|e| e.to_string())?;
    let https = match parsed.scheme() {
        "https" => true,
        "http" => false,
        other => return Err(format!("unsupported scheme: {other}")),
    };
    let host = parsed.host_str().ok_or_else(|| "missing host".to_owned())?;
    let port = parsed.port_or_known_default().unwrap_or(if https { 443 } else { 80 });
    let mut path = parsed.path().to_owned();
    if path.is_empty() {
        path.push('/');
    }
    if let Some(query) = parsed.query() {
        path.push('?');
        path.push_str(query);
    }
    let headers = [
        (
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,image/*;q=0.8,*/*;q=0.5",
        ),
        ("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8"),
    ];
    let resp = http::send(RequestOptions {
        https,
        host,
        port,
        method: "GET",
        path: &path,
        headers: &headers,
        body: &[],
        connect_timeout_ms: timeout_ms.min(6000),
        receive_timeout_ms: timeout_ms,
        use_system_proxy: true,
        use_env_proxy: true,
        max_response_bytes: max_bytes,
        label: "bookmark",
    })?;
    Ok((resp.status, resp.body))
}

fn read_html_head_prefix(reader: &mut impl Read, max_bytes: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(max_bytes.min(32 * 1024));
    let mut chunk = [0u8; 8192];
    while out.len() < max_bytes {
        let to_read = chunk.len().min(max_bytes - out.len());
        match reader.read(&mut chunk[..to_read]) {
            Ok(0) => break,
            Ok(n) => {
                out.extend_from_slice(&chunk[..n]);
                // Check recent window for `</head>` so we don't download large bodies unnecessarily.
                let scan_from = out.len().saturating_sub(n + 16);
                if contains_ascii_case_insensitive(&out[scan_from..], b"</head>") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    out
}

fn contains_ascii_case_insensitive(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn http_get_html_prefix(url_str: &str, max_bytes: usize, timeout_ms: i32) -> Result<(u16, Vec<u8>), String> {
    let parsed = url::Url::parse(url_str).map_err(|e| e.to_string())?;
    let https = match parsed.scheme() {
        "https" => true,
        "http" => false,
        other => return Err(format!("unsupported scheme: {other}")),
    };
    let host = parsed.host_str().ok_or_else(|| "missing host".to_owned())?;
    let port = parsed.port_or_known_default().unwrap_or(if https { 443 } else { 80 });
    let mut path = parsed.path().to_owned();
    if path.is_empty() {
        path.push('/');
    }
    if let Some(query) = parsed.query() {
        path.push('?');
        path.push_str(query);
    }
    let headers = [
        (
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.5",
        ),
        ("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8"),
    ];
    let (status, mut reader) = http::open(RequestOptions {
        https,
        host,
        port,
        method: "GET",
        path: &path,
        headers: &headers,
        body: &[],
        connect_timeout_ms: timeout_ms.min(6000),
        receive_timeout_ms: timeout_ms,
        use_system_proxy: true,
        use_env_proxy: true,
        // Allow streaming past MAX_HTML_BYTES without ResponseBody aborting with http_too_large;
        // read_html_head_prefix caps the actual bytes read to `max_bytes`.
        max_response_bytes: 2 * 1024 * 1024,
        label: "bookmark",
    })?;
    let body = read_html_head_prefix(&mut reader, max_bytes);
    Ok((status, body))
}

fn download_cached_image(image_url: &str) -> Option<PathBuf> {
    if let Some(existing) = existing_cached_image(image_url) {
        return Some(existing);
    }
    let (status, bytes) = http_get_url(image_url, MAX_IMAGE_BYTES, 7000).ok()?;
    if !(200..300).contains(&status) || bytes.is_empty() {
        return None;
    }
    let ext = detect_image_ext(&bytes)?;
    let root = cache_root()?;
    let path = root.join(format!("{}-img.{ext}", url_hash(image_url)));
    std::fs::write(&path, &bytes).ok()?;
    Some(path)
}

#[derive(Clone, Debug)]
pub struct FetchedBookmark {
    pub data: BookmarkData,
    pub favicon_path: Option<PathBuf>,
    pub image_path: Option<PathBuf>,
    pub degraded: bool,
}

fn fetch_bookmark_blocking(url: &str) -> FetchedBookmark {
    let tweet = parse_tweet_url(url);
    let mut best = if let Some((canonical, id, _)) = &tweet {
        let metadata = crate::tweet::fetch_tweet_metadata(canonical, id)
            .or_else(|| crate::tweet::fetch_via_official_oembed(canonical));
        metadata.map(|post| {
            let title = match (post.author, post.handle) {
                (Some(name), Some(handle)) => Some(format!("{name} (@{handle})")),
                (name, handle) => name.or(handle),
            };
            BookmarkData {
                url: url.to_owned(),
                title,
                description: post.text.map(|s| sanitize_single_line(&s)),
                favicon: post.avatar,
                image: post.media,
            }
        })
    } else {
        fetch_via_http(url)
    }.unwrap_or_else(|| BookmarkData {
        url: url.to_owned(),
        ..Default::default()
    });

    if tweet.is_none() && looks_incomplete_or_blocked(&best)
        && let Some(Preview::Bookmark(cdp_data)) = fetch_via_chrome_cdp(url)
    {
        best = cdp_data.merge_missing_from(&best);
    }

    let degraded = best.is_degraded();
    if !degraded {
        save_cached_metadata(url, &best);
    }

    let favicon_path = best
        .favicon
        .as_deref()
        .and_then(download_cached_image);
    let image_path = best
        .image
        .as_deref()
        .and_then(download_cached_image);

    FetchedBookmark {
        data: best,
        favicon_path,
        image_path,
        degraded,
    }
}

fn looks_incomplete_or_blocked(data: &BookmarkData) -> bool {
    if data.is_degraded() {
        return true;
    }
    let title_l = data.title.as_deref().unwrap_or("").trim().to_ascii_lowercase();
    let blocked_title = title_l.contains("just a moment")
        || title_l.contains("attention required")
        || title_l.contains("javascript is not available")
        || title_l == "x"
        || title_l == "twitter"
        || title_l == "login"
        || title_l.contains("access denied");
    if blocked_title {
        return true;
    }
    data.description.is_none() && data.image.is_none()
}

fn fetch_via_http(url_str: &str) -> Option<BookmarkData> {
    let (status, body) = http_get_html_prefix(url_str, MAX_HTML_BYTES, 8000).ok()?;
    if !(200..400).contains(&status) || body.is_empty() {
        return None;
    }
    let html = String::from_utf8_lossy(&body);
    Some(parse_html_metadata(url_str, &html))
}

/// Extract OpenGraph, Twitter Card, `<title>`, meta description, and favicon from HTML.
pub fn parse_html_metadata(base_url: &str, html: &str) -> BookmarkData {
    let base = url::Url::parse(base_url).ok();
    let mut og_title: Option<String> = None;
    let mut tw_title: Option<String> = None;
    let mut og_desc: Option<String> = None;
    let mut tw_desc: Option<String> = None;
    let mut meta_desc: Option<String> = None;
    let mut og_image: Option<String> = None;
    let mut tw_image: Option<String> = None;
    let mut icon_href: Option<String> = None;

    let title_tag = extract_title_tag(html);

    // Scan `<meta ...>` and `<link ...>` tags inside the document head/prefix.
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let Some(rel_lt) = html[i..].find('<') else {
            break;
        };
        i += rel_lt;
        let rest = &html[i + 1..];
        let Some(rel_gt) = rest.find('>') else {
            break;
        };
        let tag_raw = &rest[..rel_gt];
        i += 1 + rel_gt + 1;

        let tag_trimmed = tag_raw.trim_start();
        let tag_name_end = tag_trimmed
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(tag_trimmed.len());
        let tag_name = &tag_trimmed[..tag_name_end];
        if tag_name.eq_ignore_ascii_case("meta") {
            let attrs = parse_html_attrs(&tag_trimmed[tag_name_end..]);
            let key = attrs
                .get("property")
                .or_else(|| attrs.get("name"))
                .map(|s| s.to_ascii_lowercase());
            let content = attrs
                .get("content")
                .map(|s| decode_html_entities(s))
                .map(|s| sanitize_single_line(&s))
                .filter(|s| !s.is_empty());
            if let (Some(key), Some(content)) = (key, content) {
                match key.as_str() {
                    "og:title" if og_title.is_none() => og_title = Some(content),
                    "twitter:title" if tw_title.is_none() => tw_title = Some(content),
                    "og:description" if og_desc.is_none() => og_desc = Some(content),
                    "twitter:description" if tw_desc.is_none() => tw_desc = Some(content),
                    "description" if meta_desc.is_none() => meta_desc = Some(content),
                    "og:image" | "og:image:secure_url" if og_image.is_none() => {
                        og_image = resolve_relative_url(base.as_ref(), &content);
                    }
                    "twitter:image" | "twitter:image:src" if tw_image.is_none() => {
                        tw_image = resolve_relative_url(base.as_ref(), &content);
                    }
                    _ => {}
                }
            }
        } else if tag_name.eq_ignore_ascii_case("link") {
            let attrs = parse_html_attrs(&tag_trimmed[tag_name_end..]);
            let rel = attrs
                .get("rel")
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if rel.split_whitespace().any(|tok| tok == "icon")
                || rel.contains("apple-touch-icon")
            {
                if let Some(href) = attrs.get("href")
                    && icon_href.is_none()
                {
                    let decoded = decode_html_entities(href);
                    icon_href = resolve_relative_url(base.as_ref(), decoded.trim());
                }
            }
        } else if tag_name.eq_ignore_ascii_case("/head") {
            break;
        }
    }

    let fallback_favicon = base
        .as_ref()
        .and_then(|u| u.join("/favicon.ico").ok())
        .map(|u| u.to_string());

    BookmarkData {
        url: base_url.to_owned(),
        title: og_title.or(tw_title).or(title_tag),
        description: og_desc.or(tw_desc).or(meta_desc),
        favicon: icon_href.or(fallback_favicon),
        image: og_image.or(tw_image),
    }
}

fn extract_title_tag(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start_tag = lower.find("<title")?;
    let open_end = start_tag + lower[start_tag..].find('>')? + 1;
    let close_rel = lower[open_end..].find("</title>")?;
    let raw = &html[open_end..open_end + close_rel];
    let decoded = sanitize_single_line(&decode_html_entities(raw));
    (!decoded.is_empty()).then_some(decoded)
}

fn parse_html_attrs(input: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = input[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            out.insert(name, String::new());
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let value = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let v = input[val_start..i].to_owned();
            if i < bytes.len() {
                i += 1;
            }
            v
        } else {
            let val_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            input[val_start..i].to_owned()
        };
        out.insert(name, value);
    }
    out
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp + 1..];
        if let Some(semi) = rest.find(';')
            && semi <= 12
        {
            let entity = &rest[..semi];
            let decoded = match entity {
                "amp" => Some("&".to_owned()),
                "lt" => Some("<".to_owned()),
                "gt" => Some(">".to_owned()),
                "quot" => Some("\"".to_owned()),
                "apos" | "#39" | "#x27" => Some("'".to_owned()),
                "nbsp" => Some(" ".to_owned()),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                }
                _ if entity.starts_with('#') => entity[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                _ => None,
            };
            if let Some(s) = decoded {
                out.push_str(&s);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
    }
    out.push_str(rest);
    out
}

fn resolve_relative_url(base: Option<&url::Url>, href: &str) -> Option<String> {
    let trimmed = href.trim();
    if trimmed.is_empty() || trimmed.starts_with("data:") {
        return None;
    }
    if let Ok(abs) = url::Url::parse(trimmed)
        && matches!(abs.scheme(), "http" | "https")
    {
        return Some(abs.to_string());
    }
    let joined = base?.join(trimmed).ok()?;
    matches!(joined.scheme(), "http" | "https").then(|| joined.to_string())
}

// ---------------------------------------------------------------------------
// Optional local Chrome CDP background rendering fallback (127.0.0.1 only)
// ---------------------------------------------------------------------------

struct CdpSession {
    ws_url: String,
    ws: LoopbackWs,
    next_id: u64,
}

static CDP_SESSION: OnceLock<Mutex<Option<CdpSession>>> = OnceLock::new();

fn chrome_cdp_env_url() -> Option<String> {
    std::env::var("FOLIO_CHROME_CDP_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_owned())
        .filter(|s| !s.is_empty())
}

fn parse_devtools_active_port(content: &str) -> Option<(u16, String)> {
    let mut lines = content.lines().map(str::trim).filter(|l| !l.is_empty());
    let port: u16 = lines.next()?.parse().ok()?;
    let ws_path = lines.next()?;
    if port == 0 || !ws_path.starts_with('/') {
        return None;
    }
    Some((port, ws_path.to_owned()))
}

fn devtools_active_port_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    #[cfg(windows)]
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let base = PathBuf::from(local_app_data);
        for rel in [
            "Google\\Chrome\\User Data\\DevToolsActivePort",
            "Google\\Chrome Beta\\User Data\\DevToolsActivePort",
            "Google\\Chrome SxS\\User Data\\DevToolsActivePort",
            "Chromium\\User Data\\DevToolsActivePort",
            "Microsoft\\Edge\\User Data\\DevToolsActivePort",
        ] {
            paths.push(base.join(rel));
        }
    }
    paths
}

fn find_devtools_active_port_ws_url(required_port: Option<u16>) -> Option<String> {
    for path in devtools_active_port_candidates() {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Some((port, ws_path)) = parse_devtools_active_port(&content) else {
            continue;
        };
        if let Some(expected) = required_port
            && port != expected
        {
            continue;
        }
        return Some(format!("ws://127.0.0.1:{port}{ws_path}"));
    }
    None
}

fn resolve_chrome_cdp_ws_url() -> Option<(String, Duration)> {
    let env_url = chrome_cdp_env_url();
    if let Some(ref raw) = env_url
        && raw.starts_with("ws://")
    {
        let parsed = url::Url::parse(raw).ok()?;
        let host = parsed.host_str()?;
        if !matches!(host, "127.0.0.1" | "localhost") {
            return None;
        }
        return Some((raw.clone(), Duration::from_secs(15)));
    }

    let base = env_url
        .as_deref()
        .unwrap_or(DEFAULT_CHROME_CDP_URL);
    let parsed_base = url::Url::parse(base).ok()?;
    let host = parsed_base.host_str()?;
    // Only ever talk to loopback CDP endpoints.
    if !matches!(host, "127.0.0.1" | "localhost") {
        return None;
    }
    let port = parsed_base.port().unwrap_or(9222);

    // 1. Standard `--remote-debugging-port` HTTP discovery endpoint.
    if let Ok(resp) = http::send(RequestOptions {
        https: false,
        host,
        port,
        method: "GET",
        path: "/json/version",
        headers: &[],
        body: &[],
        connect_timeout_ms: 300,
        receive_timeout_ms: 600,
        use_system_proxy: false,
        use_env_proxy: false,
        max_response_bytes: 32 * 1024,
        label: "chrome-cdp-probe",
    }) && resp.status == 200
        && let Ok(version) = serde_json::from_slice::<serde_json::Value>(&resp.body)
        && let Some(ws_url) = version.get("webSocketDebuggerUrl").and_then(|v| v.as_str())
    {
        return Some((ws_url.to_owned(), Duration::from_secs(6)));
    }

    // 2. Chrome 136+ `chrome://inspect/#remote-debugging` disables `/json/version` (404)
    //    and publishes the browser WebSocket path in `DevToolsActivePort`.
    let required_port = env_url.is_some().then_some(port);
    let ws_url = find_devtools_active_port_ws_url(required_port)?;
    Some((ws_url, Duration::from_secs(15)))
}

pub(crate) enum Preview {
    Bookmark(BookmarkData),
    Tweet(TweetData),
}

pub(crate) fn fetch_via_chrome_cdp(target_url: &str) -> Option<Preview> {
    let (ws_url, handshake_timeout) = resolve_chrome_cdp_ws_url()?;
    let mut slot = CDP_SESSION
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    // Reuse an already-approved browser WebSocket session when possible.
    if let Some(session) = slot.as_mut()
        && session.ws_url == ws_url
    {
        match fetch_bookmark_with_session(session, target_url) {
            Ok(data) => return data,
            Err(_) => {
                *slot = None;
            }
        }
    }

    let ws = LoopbackWs::connect(&ws_url, handshake_timeout).ok()?;
    let mut session = CdpSession {
        ws_url,
        ws,
        next_id: 1,
    };
    match fetch_bookmark_with_session(&mut session, target_url) {
        Ok(data) => {
            *slot = Some(session);
            data
        }
        Err(_) => None,
    }
}

fn fetch_bookmark_with_session(
    session: &mut CdpSession,
    target_url: &str,
) -> Result<Option<Preview>, String> {
    let created = session.ws.cdp_call(
        &mut session.next_id,
        None,
        "Target.createTarget",
        serde_json::json!({ "url": "about:blank", "background": true }),
    )?;
    let Some(target_id) = created.get("targetId").and_then(|v| v.as_str()).map(str::to_owned) else {
        return Ok(None);
    };

    struct CloseGuard<'a> {
        ws: &'a mut LoopbackWs,
        next_id: &'a mut u64,
        target_id: String,
    }
    impl Drop for CloseGuard<'_> {
        fn drop(&mut self) {
            let _ = self.ws.cdp_call(
                self.next_id,
                None,
                "Target.closeTarget",
                serde_json::json!({ "targetId": self.target_id }),
            );
        }
    }

    let guard = CloseGuard {
        ws: &mut session.ws,
        next_id: &mut session.next_id,
        target_id: target_id.clone(),
    };

    let attached = guard.ws.cdp_call(
        guard.next_id,
        None,
        "Target.attachToTarget",
        serde_json::json!({ "targetId": target_id, "flatten": true }),
    )?;
    let Some(session_id) = attached.get("sessionId").and_then(|v| v.as_str()).map(str::to_owned) else {
        return Ok(None);
    };

    let tweet = parse_tweet_url(target_url);
    if tweet.is_some() {
        // X defers off-screen media in background tabs.
        guard.ws.cdp_call(
            guard.next_id, Some(&session_id), "Emulation.setFocusEmulationEnabled",
            serde_json::json!({"enabled": true}),
        )?;
        guard.ws.cdp_call(
            guard.next_id, Some(&session_id), "Emulation.setDeviceMetricsOverride",
            serde_json::json!({"width": 1280, "height": 2400, "deviceScaleFactor": 1, "mobile": false}),
        )?;
    }
    let _ = guard
        .ws
        .cdp_call(guard.next_id, Some(&session_id), "Page.enable", serde_json::json!({}));
    guard.ws.cdp_call(
        guard.next_id,
        Some(&session_id),
        "Page.navigate",
        serde_json::json!({ "url": target_url }),
    )?;

    // Wait briefly for loadEventFired (capped at 5s), then allow bounded SPA hydration.
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match guard.ws.read_json_timeout(Duration::from_millis(300)) {
            Ok(Some(msg)) => {
                if msg.get("method").and_then(|v| v.as_str()) == Some("Page.loadEventFired")
                    && msg.get("sessionId").and_then(|v| v.as_str()) == Some(session_id.as_str())
                {
                    break;
                }
            }
            Ok(None) => {}
            Err(_) => break,
        }
    }

    if let Some((url, id, _)) = tweet {
        let js = crate::tweet::TWEET_DOM.replace("$STATUS_ID", &id);
        let eval = guard.ws.cdp_call(
            guard.next_id, Some(&session_id), "Runtime.evaluate",
            serde_json::json!({"expression": js, "returnByValue": true, "awaitPromise": true}),
        )?;
        let Some(value) = eval.pointer("/result/value").filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let mut post: TweetData = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        post.url = url;
        return Ok(Some(Preview::Tweet(post)));
    }

    let js = r#"(() => {
        const pick = (sel, attr='content') => {
            const el = document.querySelector(sel);
            return el ? (el.getAttribute(attr) || '').trim() : '';
        };
        const title = pick('meta[property="og:title"]')
            || pick('meta[name="twitter:title"]')
            || (document.title || '').trim();
        let desc = pick('meta[property="og:description"]')
            || pick('meta[name="twitter:description"]')
            || pick('meta[name="description"]');
        if (!desc) {
            const p = document.querySelector('[data-testid="tweetText"], article p, main p');
            if (p && p.innerText) desc = p.innerText.trim().slice(0, 220);
        }
        let image = pick('meta[property="og:image"]')
            || pick('meta[name="twitter:image"]');
        if (!image) {
            const imgs = Array.from(document.querySelectorAll('article img, main img'));
            const big = imgs.find(im => im.naturalWidth >= 200 && im.naturalHeight >= 100 && im.src);
            if (big) image = big.src;
        }
        const iconEl = document.querySelector('link[rel*="icon"]');
        const favicon = iconEl && iconEl.href ? iconEl.href : (location.origin + '/favicon.ico');
        return { title, description: desc, image, favicon };
    })()"#;

    let base = url::Url::parse(target_url).ok();
    let mut best: Option<BookmarkData> = None;

    for attempt in 0..5 {
        std::thread::sleep(Duration::from_millis(if attempt == 0 { 500 } else { 450 }));
        let eval = guard.ws.cdp_call(
            guard.next_id,
            Some(&session_id),
            "Runtime.evaluate",
            serde_json::json!({
                "expression": js,
                "returnByValue": true,
            }),
        )?;
        let Some(val) = eval.pointer("/result/value") else {
            continue;
        };
        let str_opt = |k: &str| {
            val.get(k)
                .and_then(|v| v.as_str())
                .map(sanitize_single_line)
                .filter(|s| !s.is_empty())
        };
        let title = str_opt("title");
        let description = str_opt("description");
        let image = str_opt("image").and_then(|s| resolve_relative_url(base.as_ref(), &s));
        let favicon = str_opt("favicon").and_then(|s| resolve_relative_url(base.as_ref(), &s));

        // Never accept an anti-bot challenge page as valid metadata.
        if title.as_deref().is_some_and(|t| {
            let l = t.to_ascii_lowercase();
            l.contains("just a moment") || l.contains("verify you are human") || l.contains("captcha")
        }) {
            return Ok(None);
        }

        let candidate = BookmarkData {
            url: target_url.to_owned(),
            title,
            description,
            favicon,
            image,
        };
        let ready = !looks_incomplete_or_blocked(&candidate);
        best = Some(candidate);
        if ready {
            break;
        }
    }

    Ok(best.map(Preview::Bookmark))
}

/// Minimal RFC 6455 text WebSocket client restricted to local `ws://127.0.0.1` CDP sockets.
struct LoopbackWs {
    stream: TcpStream,
}

impl LoopbackWs {
    fn connect(ws_url: &str, timeout: Duration) -> Result<Self, String> {
        let parsed = url::Url::parse(ws_url).map_err(|e| e.to_string())?;
        if parsed.scheme() != "ws" {
            return Err("only ws:// loopback supported".to_owned());
        }
        let host = parsed.host_str().ok_or("missing host")?;
        if !matches!(host, "127.0.0.1" | "localhost") {
            return Err("non-loopback cdp refused".to_owned());
        }
        let port = parsed.port().unwrap_or(9222);
        let addr = format!("{host}:{port}");
        let sock_addr: SocketAddr = addr
            .to_socket_addrs()
            .map_err(|e| e.to_string())?
            .next()
            .ok_or_else(|| "cannot resolve loopback address".to_owned())?;
        let mut stream =
            TcpStream::connect_timeout(&sock_addr, Duration::from_millis(500)).map_err(|e| e.to_string())?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));

        let key = base64::engine::general_purpose::STANDARD.encode(b"folio-cdp-16byte");
        let path = match parsed.query() {
            Some(q) => format!("{}?{q}", parsed.path()),
            None => parsed.path().to_owned(),
        };
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;

        // Read HTTP upgrade headers byte-by-byte until `\r\n\r\n`.
        let mut header_buf = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        while header_buf.len() < 8192 {
            stream.read_exact(&mut byte).map_err(|e| e.to_string())?;
            header_buf.push(byte[0]);
            if header_buf.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let header_str = String::from_utf8_lossy(&header_buf);
        if !header_str.starts_with("HTTP/1.1 101") {
            return Err("websocket upgrade rejected".to_owned());
        }
        Ok(Self { stream })
    }

    fn send_text(&mut self, text: &str) -> Result<(), String> {
        let payload = text.as_bytes();
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x81); // FIN + text frame
        let mask_bit = 0x80u8;
        if payload.len() < 126 {
            frame.push(mask_bit | (payload.len() as u8));
        } else if payload.len() <= u16::MAX as usize {
            frame.push(mask_bit | 126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            frame.push(mask_bit | 127);
            frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        let mask = [0x37u8, 0xFA, 0x21, 0x3D];
        frame.extend_from_slice(&mask);
        for (i, b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        self.stream.write_all(&frame).map_err(|e| e.to_string())
    }

    fn read_text(&mut self) -> Result<Option<String>, String> {
        let mut full = Vec::new();
        loop {
            let mut hdr = [0u8; 2];
            match self.stream.read_exact(&mut hdr) {
                Ok(()) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(e.to_string()),
            }
            let fin = (hdr[0] & 0x80) != 0;
            let opcode = hdr[0] & 0x0F;
            let masked = (hdr[1] & 0x80) != 0;
            let len_code = hdr[1] & 0x7F;
            let payload_len: usize = if len_code < 126 {
                len_code as usize
            } else if len_code == 126 {
                let mut b = [0u8; 2];
                self.stream.read_exact(&mut b).map_err(|e| e.to_string())?;
                u16::from_be_bytes(b) as usize
            } else {
                let mut b = [0u8; 8];
                self.stream.read_exact(&mut b).map_err(|e| e.to_string())?;
                u64::from_be_bytes(b) as usize
            };
            if payload_len > 8 * 1024 * 1024 {
                return Err("ws frame too large".to_owned());
            }
            let mut mask_key = [0u8; 4];
            if masked {
                self.stream
                    .read_exact(&mut mask_key)
                    .map_err(|e| e.to_string())?;
            }
            let mut buf = vec![0u8; payload_len];
            self.stream.read_exact(&mut buf).map_err(|e| e.to_string())?;
            if masked {
                for (i, b) in buf.iter_mut().enumerate() {
                    *b ^= mask_key[i % 4];
                }
            }
            match opcode {
                0x8 => return Err("ws closed".to_owned()),
                0x9 => {
                    // Ping -> send masked Pong
                    let mut pong = vec![0x8A, 0x80, 0, 0, 0, 0];
                    let _ = self.stream.write_all(&pong);
                    pong.clear();
                    continue;
                }
                0xA => continue, // Pong
                0x1 | 0x0 => {
                    full.extend_from_slice(&buf);
                    if fin {
                        return Ok(Some(String::from_utf8_lossy(&full).into_owned()));
                    }
                }
                _ => continue,
            }
        }
    }

    fn read_json_timeout(&mut self, timeout: Duration) -> Result<Option<serde_json::Value>, String> {
        let _ = self.stream.set_read_timeout(Some(timeout));
        match self.read_text()? {
            Some(txt) => serde_json::from_str(&txt).map(Some).map_err(|e| e.to_string()),
            None => Ok(None),
        }
    }

    fn cdp_call(
        &mut self,
        next_id: &mut u64,
        session_id: Option<&str>,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let id = *next_id;
        *next_id += 1;
        let mut req = serde_json::json!({
            "id": id,
            "method": method,
            "params": params,
        });
        if let Some(sid) = session_id {
            req["sessionId"] = serde_json::Value::String(sid.to_owned());
        }
        self.send_text(&req.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(msg) = self.read_json_timeout(Duration::from_millis(500))?
                && msg.get("id").and_then(|v| v.as_u64()) == Some(id)
            {
                if let Some(err) = msg.get("error") {
                    return Err(err.to_string());
                }
                return Ok(msg.get("result").cloned().unwrap_or(serde_json::Value::Null));
            }
        }
        Err("cdp call timed out".to_owned())
    }
}

// ---------------------------------------------------------------------------
// GPUI BookmarkRenderer entity & Card UI
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum BookmarkEvent {
    Updated,
    WriteBack { block: BlockId, url: String, body: String },
}

#[derive(Clone, Debug)]
struct CacheEntry {
    data: BookmarkData,
    favicon_path: Option<PathBuf>,
    image_path: Option<PathBuf>,
    loading: bool,
}

pub struct BookmarkRenderer {
    entries: HashMap<String, CacheEntry>,
    in_flight: HashSet<String>,
    session_failed: HashSet<String>,
    silent_hydrated_blocks: HashSet<BlockId>,
    silent_hydration_count: usize,
}

impl EventEmitter<BookmarkEvent> for BookmarkRenderer {}

impl BookmarkRenderer {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            in_flight: HashSet::new(),
            session_failed: HashSet::new(),
            silent_hydrated_blocks: HashSet::new(),
            silent_hydration_count: 0,
        }
    }

    pub fn is_idle(&self) -> bool {
        self.in_flight.is_empty()
    }

    pub fn reset_document_hydration(&mut self) {
        self.silent_hydrated_blocks.clear();
        self.silent_hydration_count = 0;
    }

    /// Explicitly fetch (or refresh) metadata for a bookmark block and write it back to Markdown.
    pub fn fetch_and_writeback(
        &mut self,
        block: BlockId,
        url: String,
        cx: &mut Context<Self>,
    ) {
        let Some(normalized) = normalize_bookmark_url(&url) else {
            return;
        };
        self.session_failed.remove(&normalized);
        self.start_fetch(normalized, Some(block), cx);
    }

    /// Bounded silent hydration on first document open (never dirties the `.md` buffer).
    pub fn maybe_silent_hydrate(
        &mut self,
        block: BlockId,
        parsed: &BookmarkData,
        cx: &mut Context<Self>,
    ) {
        if !parsed.needs_hydration()
            || self.silent_hydrated_blocks.contains(&block)
            || self.silent_hydration_count >= MAX_SILENT_HYDRATIONS_PER_DOC
        {
            return;
        }
        let Some(normalized) = normalize_bookmark_url(&parsed.url) else {
            return;
        };
        self.silent_hydrated_blocks.insert(block);
        if self.session_failed.contains(&normalized) || self.in_flight.contains(&normalized) {
            return;
        }
        // Check disk cache first for instant hydration without hitting the network.
        if let Some(cached) = load_cached_metadata(&normalized)
            && !cached.needs_hydration()
        {
            self.ensure_images_cached(&cached, cx);
            cx.emit(BookmarkEvent::Updated);
            return;
        }
        self.silent_hydration_count += 1;
        self.start_fetch(normalized, None, cx);
    }

    fn ensure_images_cached(&mut self, parsed: &BookmarkData, cx: &mut Context<Self>) {
        let Some(normalized) = normalize_bookmark_url(&parsed.url) else {
            return;
        };
        if self.entries.contains_key(&normalized) || self.in_flight.contains(&normalized) {
            return;
        }
        let favicon_local = parsed.favicon.as_deref().and_then(existing_cached_image);
        let image_local = parsed.image.as_deref().and_then(existing_cached_image);
        let need_favicon = parsed.favicon.is_some() && favicon_local.is_none();
        let need_image = parsed.image.is_some() && image_local.is_none();

        self.entries.insert(
            normalized.clone(),
            CacheEntry {
                data: parsed.clone(),
                favicon_path: favicon_local,
                image_path: image_local,
                loading: false,
            },
        );
        if !need_favicon && !need_image {
            return;
        }
        self.in_flight.insert(normalized.clone());
        let fav_url = parsed.favicon.clone();
        let img_url = parsed.image.clone();
        cx.spawn(async move |this, cx| {
            let (fav_path, img_path) = cx
                .background_executor()
                .spawn(async move {
                    let f = fav_url.as_deref().and_then(download_cached_image);
                    let i = img_url.as_deref().and_then(download_cached_image);
                    (f, i)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.in_flight.remove(&normalized);
                if let Some(entry) = this.entries.get_mut(&normalized) {
                    if fav_path.is_some() {
                        entry.favicon_path = fav_path;
                    }
                    if img_path.is_some() {
                        entry.image_path = img_path;
                    }
                }
                cx.emit(BookmarkEvent::Updated);
                cx.notify();
            });
        })
        .detach();
    }

    fn start_fetch(
        &mut self,
        normalized_url: String,
        writeback_block: Option<BlockId>,
        cx: &mut Context<Self>,
    ) {
        if self.in_flight.contains(&normalized_url) {
            return;
        }
        self.in_flight.insert(normalized_url.clone());
        self.entries
            .entry(normalized_url.clone())
            .and_modify(|e| e.loading = true)
            .or_insert_with(|| CacheEntry {
                data: BookmarkData {
                    url: normalized_url.clone(),
                    ..Default::default()
                },
                favicon_path: None,
                image_path: None,
                loading: true,
            });
        cx.emit(BookmarkEvent::Updated);
        cx.notify();

        let fetch_url = normalized_url.clone();
        cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move { fetch_bookmark_blocking(&fetch_url) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.in_flight.remove(&normalized_url);
                if fetched.degraded {
                    this.session_failed.insert(normalized_url.clone());
                } else {
                    this.session_failed.remove(&normalized_url);
                }
                this.entries.insert(
                    normalized_url.clone(),
                    CacheEntry {
                        data: fetched.data.clone(),
                        favicon_path: fetched.favicon_path,
                        image_path: fetched.image_path,
                        loading: false,
                    },
                );
                if let Some(block) = writeback_block
                    && !fetched.degraded
                {
                    cx.emit(BookmarkEvent::WriteBack {
                        block,
                        url: normalized_url.clone(),
                        body: fetched.data.serialize(),
                    });
                }
                cx.emit(BookmarkEvent::Updated);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn render_block(
        renderer: &Entity<Self>,
        editor: &Entity<BlockEditorState>,
        body_size: gpui_kit::Pixels,
        block: BlockId,
        code: &CodeBlock,
        interactive: bool,
        cx: &mut App,
    ) -> AnyElement {
        let parsed = BookmarkData::parse(&code.code());
        let normalized = normalize_bookmark_url(&parsed.url);

        if interactive && let Some(norm) = normalized.as_ref() {
            let needs_silent = parsed.needs_hydration();
            renderer.update(cx, |state, cx| {
                if needs_silent {
                    state.maybe_silent_hydrate(block, &parsed, cx);
                } else {
                    state.ensure_images_cached(&parsed, cx);
                }
            });
            let _ = norm;
        }

        let (display, favicon_path, image_path, loading, degraded) = {
            let state = renderer.read(cx);
            if let Some(entry) = normalized.as_deref().and_then(|u| state.entries.get(u)) {
                let merged = if parsed.needs_hydration() && !parsed.is_degraded() && !entry.data.is_degraded() {
                    entry.data.merge_missing_from(&parsed)
                } else {
                    parsed.merge_missing_from(&entry.data)
                };
                let is_degraded = !entry.loading && merged.is_degraded();
                (
                    merged,
                    entry.favicon_path.clone(),
                    entry.image_path.clone(),
                    entry.loading,
                    is_degraded,
                )
            } else {
                let fav = parsed.favicon.as_deref().and_then(existing_cached_image);
                let img_p = parsed.image.as_deref().and_then(existing_cached_image);
                let is_degraded = parsed.is_degraded();
                (parsed.clone(), fav, img_p, false, is_degraded)
            }
        };

        let palette = crate::theme::palette();
        let url_for_open = display.url.clone();
        let url_for_copy = display.url.clone();
        let url_for_refresh = display.url.clone();
        let url_display = display.url.clone();
        let host_display = display.host();
        let narrow_container = editor
            .read(cx)
            .block_container_width(block)
            .is_some_and(|w| w < px(420.));

        let title_text = if loading {
            format!("正在获取网页书签…  {host_display}")
        } else {
            display
                .title
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| host_display.clone())
        };

        let description_text = if loading {
            None
        } else if degraded {
            Some("未能获取网页预览，可打开 Chrome 登录后点击右侧刷新图标重试。".to_owned())
        } else {
            display.description.clone().filter(|s| !s.trim().is_empty())
        };

        let favicon_el: AnyElement = if let Some(path) = favicon_path {
            img(path)
                .w(px(16.))
                .h(px(16.))
                .rounded(RADIUS.chip)
                .object_fit(ObjectFit::Contain)
                .flex_shrink_0()
                .into_any_element()
        } else {
            Icon::new(IconName::Globe)
                .w(px(14.))
                .h(px(14.))
                .text_color(rgb(palette.muted))
                .flex_shrink_0()
                .into_any_element()
        };

        let effective_image = (!narrow_container).then_some(image_path).flatten();
        let card_height = if effective_image.is_none() && (degraded || description_text.is_none()) {
            px(34.) + body_size * 3.
        } else {
            px(38.) + body_size * 5.
        };

        let left_col = div()
            .flex_1()
            .min_w_0()
            .px(SPACING.inset_surface)
            .py(SPACING.stack)
            .flex()
            .flex_col()
            .justify_between()
            .gap(SPACING.inline)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(body_size * 0.9)
                            .line_height(relative(1.4))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(palette.text))
                            .child(title_text),
                    )
                    .when_some(description_text, |el, desc| {
                        el.child(
                            div()
                                .w_full()
                                .text_ellipsis()
                                .line_clamp(2)
                                .text_size(body_size * 0.8)
                                .line_height(relative(1.45))
                                .text_color(rgb(palette.muted))
                                .child(desc),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(favicon_el)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(body_size * 0.75)
                            .line_height(relative(1.4))
                            .text_color(rgb(palette.muted))
                            .child(url_display),
                    ),
            );

        let cover_el = effective_image.map(|path| {
            let cover_w = image::image_dimensions(&path)
                .ok()
                .filter(|&(w, h)| w > 0 && h > 0)
                .map(|(w, h)| {
                    let aspect = w as f32 / h as f32;
                    px((108.0 * aspect).clamp(108.0, 204.0))
                })
                .unwrap_or(px(160.));
            div()
                .w(cover_w)
                .h_full()
                .p(SPACING.inline_tight)
                .flex_shrink_0()
                .overflow_hidden()
                .bg(rgb(palette.hover).opacity(0.28))
                .border_l_1()
                .border_color(gpui_kit::rgb(palette.divider))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(path)
                        .w_full()
                        .h_full()
                        .rounded(RADIUS.chip)
                        .object_fit(ObjectFit::Contain),
                )
        });

        let refresh_renderer = renderer.clone();
        let open_url_btn = url_for_open.clone();

        let actions = interactive.then(|| {
            div()
                .absolute()
                .top(px(6.))
                .right(px(6.))
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .px(SPACING.inline_tight)
                .py(SPACING.inline_tight)
                .rounded(RADIUS.chip)
                .bg(rgb(palette.surface).opacity(0.92))
                .border_1()
                .border_color(palette.card_border())
                .when(!degraded, |el| el.opacity(0.0).group_hover("bookmark-card", |s| s.opacity(1.0)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(!url_for_refresh.is_empty(), |el| {
                    el.child(
                        Button::new(("bookmark-refresh", block.as_u64() as usize))
                            .ghost()
                            .compact()
                            .w(px(24.))
                            .h(px(24.))
                            .icon(Icon::new(IconName::RefreshCw).w(px(13.)).h(px(13.)))
                            .tooltip(if loading { "正在刷新…" } else { "刷新网页书签" })
                            .on_click(move |_, _, cx| {
                                refresh_renderer.update(cx, |r, cx| {
                                    r.fetch_and_writeback(block, url_for_refresh.clone(), cx);
                                });
                            }),
                    )
                })
                .when(!open_url_btn.is_empty(), |el| {
                    el.child(
                        Button::new(("bookmark-open", block.as_u64() as usize))
                            .ghost()
                            .compact()
                            .w(px(24.))
                            .h(px(24.))
                            .icon(Icon::new(IconName::ExternalLink).w(px(13.)).h(px(13.)))
                            .tooltip("在浏览器中打开 (Ctrl+左键)")
                            .on_click(move |_, _, cx| {
                                cx.open_url(&open_url_btn);
                            }),
                    )
                })
                .when(!url_for_copy.is_empty(), |el| {
                    el.child(
                        Button::new(("bookmark-copy", block.as_u64() as usize))
                            .ghost()
                            .compact()
                            .w(px(24.))
                            .h(px(24.))
                            .icon(Icon::new(IconName::Copy).w(px(13.)).h(px(13.)))
                            .tooltip("复制链接")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(url_for_copy.clone()));
                            }),
                    )
                })
        });

        div()
            .id(("bookmark-card", block.as_u64() as usize))
            .group("bookmark-card")
            .relative()
            .w_full()
            .min_h(card_height)
            .max_h(px(40.) + body_size * 6.)
            .rounded(RADIUS.card)
            .border_1()
            .border_color(palette.card_border())
            .bg(rgb(palette.surface))
            .overflow_hidden()
            .flex()
            .items_stretch()
            .when(interactive, |el| {
                el.cursor_pointer()
                    .hover(|s| s.bg(rgb(palette.hover).opacity(0.45)))
                    .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                        if (event.modifiers.control || event.modifiers.platform)
                            && !url_for_open.is_empty()
                        {
                            cx.open_url(&url_for_open);
                            cx.stop_propagation();
                        }
                    })
            })
            .child(left_col)
            .children(cover_el)
            .children(actions)
            .into_any_element()
    }
}

pub fn bookmark_fence(url: &str) -> String {
    format!("```bookmark\nurl: {}\n```", sanitize_single_line(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmark_data_round_trips_and_handles_bare_url() {
        let bare = BookmarkData::parse("https://example.com/post");
        assert_eq!(bare.url, "https://example.com/post");
        assert!(bare.is_degraded());
        assert!(bare.needs_hydration());

        let full = BookmarkData {
            url: "https://example.com/post".into(),
            title: Some("Hello\nWorld".into()),
            description: Some("Line 1\nLine 2".into()),
            favicon: Some("https://example.com/favicon.ico".into()),
            image: Some("https://example.com/og.png".into()),
        };
        let serialized = full.serialize();
        let reparsed = BookmarkData::parse(&serialized);
        assert_eq!(reparsed.url, "https://example.com/post");
        assert_eq!(reparsed.title.as_deref(), Some("Hello World"));
        assert_eq!(reparsed.description.as_deref(), Some("Line 1 Line 2"));
        assert!(!reparsed.is_degraded());
    }

    #[test]
    fn normalize_url_adds_https_and_rejects_invalid() {
        assert_eq!(
            normalize_bookmark_url("example.com/a/b").as_deref(),
            Some("https://example.com/a/b")
        );
        assert_eq!(
            normalize_bookmark_url("  https://x.com/user/status/1  ").as_deref(),
            Some("https://x.com/user/status/1")
        );
        assert_eq!(normalize_bookmark_url("not a url"), None);
        assert_eq!(normalize_bookmark_url("javascript:alert(1)"), None);
    }

    #[test]
    fn parse_html_metadata_extracts_og_twitter_title_and_relative_urls() {
        let html = r#"
        <html><head>
            <title>Fallback &amp; Title</title>
            <meta property="og:title" content="OG &quot;Best&quot; Title" />
            <meta name="description" content="Meta desc &lt;here&gt;" />
            <meta property="og:image" content="/assets/cover.png" />
            <link rel="shortcut icon" href="/icons/fav.png" />
        </head><body></body></html>
        "#;
        let data = parse_html_metadata("https://docs.example.org/guide/start", html);
        assert_eq!(data.title.as_deref(), Some("OG \"Best\" Title"));
        assert_eq!(data.description.as_deref(), Some("Meta desc <here>"));
        assert_eq!(
            data.image.as_deref(),
            Some("https://docs.example.org/assets/cover.png")
        );
        assert_eq!(
            data.favicon.as_deref(),
            Some("https://docs.example.org/icons/fav.png")
        );
    }

    #[test]
    fn parse_devtools_active_port_extracts_port_and_ws_path() {
        let content = "9222\r\n/devtools/browser/79de8030-023b-455d-a1d8-1358fad16b8a\r\n";
        assert_eq!(
            parse_devtools_active_port(content),
            Some((
                9222,
                "/devtools/browser/79de8030-023b-455d-a1d8-1358fad16b8a".to_owned()
            ))
        );
        assert_eq!(parse_devtools_active_port("0\n/devtools/browser/x"), None);
        assert_eq!(parse_devtools_active_port("9222\nrelative"), None);
        assert_eq!(parse_devtools_active_port("not-a-port\n/devtools/browser/x"), None);
    }

    #[test]
    fn read_html_head_prefix_stops_at_head_close_or_limit() {
        let mut html = b"<html><head><title>Repo</title></head><body>".to_vec();
        html.extend(vec![b'x'; 400_000]);
        let mut cursor = std::io::Cursor::new(html);
        let prefix = read_html_head_prefix(&mut cursor, MAX_HTML_BYTES);
        assert!(prefix.len() <= 8192);
        let data = parse_html_metadata("https://github.com/pingdotgg/t3code", &String::from_utf8_lossy(&prefix));
        assert_eq!(data.title.as_deref(), Some("Repo"));

        // Without </head>, stops cleanly at max_bytes instead of failing.
        let oversized = vec![b'a'; 32_768];
        let mut cursor2 = std::io::Cursor::new(oversized);
        let capped = read_html_head_prefix(&mut cursor2, 1024);
        assert_eq!(capped.len(), 1024);
    }
}
