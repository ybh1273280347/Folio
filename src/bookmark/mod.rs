//! Web bookmark cards (ookmark fenced code blocks): metadata model, disk cache,
//! HTTP/HTML fetching, Chrome CDP fallback, and GPUI card rendering.

mod cdp;
mod fetch;
mod renderer;

pub(crate) use cdp::{Preview, fetch_via_chrome_cdp};
pub use renderer::{BookmarkEvent, BookmarkRenderer};

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::tweet::parse_tweet_url;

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

pub fn bookmark_fence(url: &str) -> String {
    format!("```bookmark\nurl: {}\n```", sanitize_single_line(url))
}

#[cfg(test)]
mod tests {
    use super::cdp::parse_devtools_active_port;
    use super::fetch::{parse_html_metadata, read_html_head_prefix};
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