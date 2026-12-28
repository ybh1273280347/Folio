//! WinHTTP bookmark fetching, HTML metadata extraction, and image caching.

use std::{collections::HashMap, io::Read, path::PathBuf, time::Duration};

use super::super::{cdp, tweet};

use super::{
    BookmarkData, MAX_HTML_BYTES, MAX_IMAGE_BYTES, cache_root, detect_image_ext,
    existing_cached_image, sanitize_single_line, save_cached_metadata, url_hash,
};
use crate::http::{self, RequestOptions};

pub(super) fn http_get_url(url_str: &str, max_bytes: usize, timeout_ms: i32) -> Result<(u16, Vec<u8>), String> {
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

pub(super) fn read_html_head_prefix(reader: &mut impl Read, max_bytes: usize) -> Vec<u8> {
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

pub(super) fn download_cached_image(image_url: &str) -> Option<PathBuf> {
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

pub(crate) fn fetch_bookmark_blocking(url: &str) -> FetchedBookmark {
    let tweet = tweet::parse_tweet_url(url);
    let mut best = if let Some((canonical, id, _)) = &tweet {
        let metadata = tweet::fetch_tweet_metadata(canonical, id)
            .or_else(|| tweet::fetch_via_official_oembed(canonical));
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
        && let Some(cdp_data) = cdp::with_page(url, false, |page| extract_bookmark(page, url))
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

fn extract_bookmark(page: &mut cdp::Page<'_>, target_url: &str) -> Result<Option<BookmarkData>, String> {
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
        let eval = page.evaluate(js, false)?;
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

    Ok(best)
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
