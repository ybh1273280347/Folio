//! Official X (Twitter) oEmbed / Syndication tweet cards (`tweet` fenced blocks):
//! metadata parsing, official oEmbed + Syndication fetching, local disk cache,
//! and native GPUI card rendering.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ObjectFit, ParentElement, StatefulInteractiveElement, Styled,
    StyledImage,
    assets::IconName,
    base::text::editor_host::CodeBlock,
    component::{
        button::{Button, ButtonVariants},
        Icon,
    },
    div, img, prelude::FluentBuilder, px, relative, svg,
};
use markdown_editor::{BlockEditorState, BlockId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::http::{self, RequestOptions};
use crate::theme::color as rgb;
use crate::ui::{RADIUS, SPACING};

const MAX_JSON_BYTES: usize = 256 * 1024;
const MAX_IMAGE_BYTES: usize = 6 * 1024 * 1024;
const MAX_SILENT_HYDRATIONS_PER_DOC: usize = 4;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TweetData {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    #[serde(default)]
    pub verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub likes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replies: Option<u64>,
}

impl TweetData {
    pub fn parse(source: &str) -> Self {
        let mut data = Self::default();
        let mut in_text_block = false;
        let mut text_lines: Vec<String> = Vec::new();

        for raw_line in source.lines() {
            if in_text_block {
                if let Some(stripped) = raw_line.strip_prefix("  ") {
                    text_lines.push(stripped.to_owned());
                    continue;
                } else if raw_line.trim().is_empty() {
                    text_lines.push(String::new());
                    continue;
                } else {
                    in_text_block = false;
                }
            }
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((key, value)) = line.split_once(':') {
                let key_l = key.trim().to_ascii_lowercase();
                let val = value.trim();
                if key_l == "text" && val == "|" {
                    in_text_block = true;
                    text_lines.clear();
                    continue;
                }
                let val = unquote_value(val);
                if val.is_empty() {
                    continue;
                }
                match key_l.as_str() {
                    "url" => data.url = val,
                    "author" | "name" => data.author = Some(val),
                    "handle" | "username" => {
                        data.handle = Some(val.trim_start_matches('@').to_owned());
                    }
                    "verified" => data.verified = matches!(val.to_ascii_lowercase().as_str(), "true" | "1" | "yes"),
                    "avatar" => data.avatar = Some(val),
                    "text" => data.text = Some(val.replace("\\n", "\n")),
                    "media" | "image" => data.media = Some(val),
                    "date" | "created_at" => data.date = Some(val),
                    "likes" => data.likes = val.parse().ok(),
                    "replies" => data.replies = val.parse().ok(),
                    _ => {
                        if data.url.is_empty()
                            && let Some((canonical, _, _)) = parse_tweet_url(line)
                        {
                            data.url = canonical;
                        }
                    }
                }
            } else if data.url.is_empty()
                && let Some((canonical, _, _)) = parse_tweet_url(line)
            {
                data.url = canonical;
            }
        }
        if !text_lines.is_empty() {
            let joined = text_lines.join("\n").trim().to_owned();
            if !joined.is_empty() {
                data.text = Some(joined);
            }
        }
        if data.handle.is_none()
            && let Some((_, _, Some(h))) = parse_tweet_url(&data.url)
        {
            data.handle = Some(h);
        }
        data
    }

    pub fn serialize(&self) -> String {
        let mut lines = Vec::with_capacity(10);
        if !self.url.trim().is_empty() {
            lines.push(format!("url: {}", sanitize_line(&self.url)));
        }
        if let Some(author) = self.author.as_deref().map(sanitize_line).filter(|s| !s.is_empty()) {
            lines.push(format!("author: {author}"));
        }
        if let Some(handle) = self
            .handle
            .as_deref()
            .map(|h| sanitize_line(h.trim_start_matches('@')))
            .filter(|s| !s.is_empty())
        {
            lines.push(format!("handle: {handle}"));
        }
        if self.verified {
            lines.push("verified: true".to_owned());
        }
        if let Some(avatar) = self.avatar.as_deref().map(sanitize_line).filter(|s| !s.is_empty()) {
            lines.push(format!("avatar: {avatar}"));
        }
        if let Some(text) = self.text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if text.contains('\n') {
                lines.push("text: |".to_owned());
                for tline in text.lines() {
                    lines.push(format!("  {tline}"));
                }
            } else {
                lines.push(format!("text: {text}"));
            }
        }
        if let Some(media) = self.media.as_deref().map(sanitize_line).filter(|s| !s.is_empty()) {
            lines.push(format!("media: {media}"));
        }
        if let Some(date) = self.date.as_deref().map(sanitize_line).filter(|s| !s.is_empty()) {
            lines.push(format!("date: {date}"));
        }
        if let Some(likes) = self.likes {
            lines.push(format!("likes: {likes}"));
        }
        if let Some(replies) = self.replies {
            lines.push(format!("replies: {replies}"));
        }
        lines.join("\n")
    }

    pub fn is_degraded(&self) -> bool {
        self.media.is_none() && self.text.as_deref().is_none_or(|t| t.trim().is_empty())
    }

    pub fn needs_hydration(&self) -> bool {
        !self.url.trim().is_empty() && (self.is_degraded() || self.avatar.is_none()
            || (self.media.is_none() && self.text.as_deref().is_some_and(|s| s.contains("pic.twitter.com/"))))
    }

    pub fn merge_missing_from(&self, fallback: &Self) -> Self {
        Self {
            url: if self.url.is_empty() {
                fallback.url.clone()
            } else {
                self.url.clone()
            },
            author: self.author.clone().or_else(|| fallback.author.clone()),
            handle: self.handle.clone().or_else(|| fallback.handle.clone()),
            verified: self.verified || fallback.verified,
            avatar: self.avatar.clone().or_else(|| fallback.avatar.clone()),
            text: self.text.clone().or_else(|| fallback.text.clone()),
            media: self.media.clone().or_else(|| fallback.media.clone()),
            date: self.date.clone().or_else(|| fallback.date.clone()),
            likes: self.likes.or(fallback.likes),
            replies: self.replies.or(fallback.replies),
        }
    }
}

/// Parses an X / Twitter status URL into `(canonical_url, tweet_id, optional_handle)`.
pub fn parse_tweet_url(raw: &str) -> Option<(String, String, Option<String>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) {
        return None;
    }
    let candidate = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else if trimmed.starts_with("x.com/")
        || trimmed.starts_with("twitter.com/")
        || trimmed.starts_with("www.x.com/")
        || trimmed.starts_with("www.twitter.com/")
        || trimmed.starts_with("mobile.twitter.com/")
    {
        format!("https://{trimmed}")
    } else {
        return None;
    };
    let parsed = url::Url::parse(&candidate).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if !matches!(
        host.as_str(),
        "x.com" | "www.x.com" | "twitter.com" | "www.twitter.com" | "mobile.twitter.com" | "mobile.x.com"
    ) {
        return None;
    }
    let segments: Vec<&str> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
    // Patterns: `/<handle>/status/<id>` or `/i/web/status/<id>` or `/i/status/<id>`
    let status_idx = segments
        .iter()
        .position(|s| s.eq_ignore_ascii_case("status") || s.eq_ignore_ascii_case("statuses"))?;
    let id = *segments.get(status_idx + 1)?;
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let handle = if status_idx >= 1 && !segments[0].eq_ignore_ascii_case("i") {
        Some(segments[0].to_owned())
    } else {
        None
    };
    let canonical = match &handle {
        Some(h) => format!("https://x.com/{h}/status/{id}"),
        None => format!("https://x.com/i/status/{id}"),
    };
    Some((canonical, id.to_owned(), handle))
}

fn sanitize_line(s: &str) -> String {
    s.chars()
        .map(|ch| if matches!(ch, '\r' | '\n' | '\t') { ' ' } else { ch })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn unquote_value(raw: &str) -> String {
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
        .join("tweets");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn hash_key(s: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(s.as_bytes());
    hasher
        .finalize()
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn load_cached_tweet(url: &str) -> Option<TweetData> {
    let path = cache_root()?.join(format!("{}.json", hash_key(url)));
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn save_cached_tweet(url: &str, data: &TweetData) {
    let Some(root) = cache_root() else {
        return;
    };
    let path = root.join(format!("{}.json", hash_key(url)));
    if let Ok(json) = serde_json::to_vec(data) {
        let _ = std::fs::write(path, json);
    }
}

fn existing_cached_image(url: &str) -> Option<PathBuf> {
    let root = cache_root()?;
    let prefix = format!("{}-img.", hash_key(url));
    for ext in ["png", "jpg", "webp", "gif"] {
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
        None
    }
}

fn http_get(url_str: &str, max_bytes: usize, timeout_ms: i32) -> Result<(u16, Vec<u8>), String> {
    let parsed = url::Url::parse(url_str).map_err(|e| e.to_string())?;
    let https = parsed.scheme() == "https";
    let host = parsed.host_str().ok_or("missing host")?;
    let port = parsed.port_or_known_default().unwrap_or(if https { 443 } else { 80 });
    let mut path = parsed.path().to_owned();
    if path.is_empty() {
        path.push('/');
    }
    if let Some(q) = parsed.query() {
        path.push('?');
        path.push_str(q);
    }
    let headers = [
        ("Accept", "application/json,text/html,*/*;q=0.8"),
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
        label: "x-tweet",
    })?;
    Ok((resp.status, resp.body))
}

fn download_cached_image(image_url: &str) -> Option<PathBuf> {
    if let Some(existing) = existing_cached_image(image_url) {
        return Some(existing);
    }
    let (status, bytes) = http_get(image_url, MAX_IMAGE_BYTES, 8000).ok()?;
    if !(200..300).contains(&status) || bytes.is_empty() {
        return None;
    }
    let ext = detect_image_ext(&bytes)?;
    let root = cache_root()?;
    let path = root.join(format!("{}-img.{ext}", hash_key(image_url)));
    std::fs::write(&path, &bytes).ok()?;
    Some(path)
}

/// Official Twitter/X syndication widget token formula:
/// `((Number(id) / 1e15) * Math.PI).toString(36).replace(/(0+|\.)/g, '')`
pub fn syndication_token(tweet_id: &str) -> String {
    let Ok(id_num) = tweet_id.parse::<f64>() else {
        return "1".to_owned();
    };
    let val = (id_num / 1e15) * std::f64::consts::PI;
    let int_part = val.trunc() as u64;
    let mut frac = val.fract().abs();
    let mut out = String::new();
    // Base-36 integer part
    if int_part > 0 {
        let mut n = int_part;
        let mut digits = Vec::new();
        while n > 0 {
            let d = (n % 36) as u32;
            digits.push(char::from_digit(d, 36).unwrap_or('0'));
            n /= 36;
        }
        for ch in digits.into_iter().rev() {
            if ch != '0' {
                out.push(ch);
            }
        }
    }
    // Base-36 fractional part (10 digits is plenty for syndication)
    for _ in 0..10 {
        frac *= 36.0;
        let d = frac.trunc() as u32;
        frac = frac.fract();
        let ch = char::from_digit(d.min(35), 36).unwrap_or('0');
        if ch != '0' {
            out.push(ch);
        }
    }
    if out.is_empty() {
        "1".to_owned()
    } else {
        out
    }
}

// Read the permalink article only. X inserts the image URL before the image decodes.
pub(crate) const TWEET_DOM: &str = r#"new Promise(resolve => {
    const read = () => {
        const article = Array.from(document.querySelectorAll('article[data-testid="tweet"]'))
            .find(a => Array.from(a.querySelectorAll('a[href]')).some(link =>
                link.querySelector('time') && link.pathname.replace(/\/history$/, '').endsWith('/status/$STATUS_ID')));
        if (!article) return null;
        const user = article.querySelector('[data-testid="User-Name"]');
        const text = article.querySelector('[data-testid="tweetText"]')?.textContent.trim();
        const photo = article.querySelector('[data-testid="tweetPhoto"] img[src*="pbs.twimg.com/media/"]');
        const media = photo?.src || article.querySelector('video[poster]')?.poster
            || article.querySelector('img[src*="pbs.twimg.com/card_img/"]')?.src;
        if (!user || (!text && !media)) return null;
        const lines = user.innerText.split('\n');
        return {
            url: location.href, author: lines[0], handle: lines.find(s => s.startsWith('@'))?.slice(1),
            verified: !!user.querySelector('[data-testid="icon-verified"]'),
            avatar: article.querySelector('[data-testid="Tweet-User-Avatar"] img[src*="pbs.twimg.com/"]')?.src,
            text, media, date: article.querySelector('time')?.dateTime
        };
    };
    const finish = post => {
        observer.disconnect();
        clearTimeout(timer);
        resolve(post);
    };
    const check = () => {
        const post = read();
        if (post?.avatar && post.media) finish(post);
    };
    const observer = new MutationObserver(check);
    const timer = setTimeout(() => finish(read()), 3500);
    observer.observe(document, {childList: true, subtree: true, attributes: true, attributeFilter: ['src','poster']});
    check();
})"#;

pub(crate) fn fetch_tweet_metadata(canonical: &str, tweet_id: &str) -> Option<TweetData> {
    let synd = fetch_via_syndication(canonical, tweet_id);
    if synd.as_ref().is_none_or(|post| post.avatar.is_none() || post.media.is_none())
        && let Some(crate::bookmark::Preview::Tweet(mut post)) = crate::bookmark::fetch_via_chrome_cdp(canonical)
    {
        post.date = post.date.as_deref().map(format_iso_tweet_date);
        return Some(match synd {
            Some(data) => data.merge_missing_from(&post),
            None => post,
        });
    }
    synd
}

fn fetch_via_syndication(canonical_url: &str, tweet_id: &str) -> Option<TweetData> {
    let token = syndication_token(tweet_id);
    let api_url = format!(
        "https://cdn.syndication.twimg.com/tweet-result?id={tweet_id}&lang=zh-cn&token={token}"
    );
    let (status, body) = http_get(&api_url, MAX_JSON_BYTES, 8000).ok()?;
    if status != 200 || body.is_empty() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&body).ok()?;
    let text = json
        .get("text")
        .and_then(|v| v.as_str())
        .map(|s| decode_basic_entities(s).trim().to_owned())
        .filter(|s| !s.is_empty())?;
    let user = json.get("user");
    let author = user
        .and_then(|u| u.get("name"))
        .and_then(|v| v.as_str())
        .map(sanitize_line)
        .filter(|s| !s.is_empty());
    let handle = user
        .and_then(|u| u.get("screen_name"))
        .and_then(|v| v.as_str())
        .map(sanitize_line)
        .filter(|s| !s.is_empty());
    let verified = user
        .and_then(|u| {
            u.get("is_blue_verified")
                .and_then(|v| v.as_bool())
                .or_else(|| u.get("verified").and_then(|v| v.as_bool()))
        })
        .unwrap_or(false);
    let avatar = user
        .and_then(|u| u.get("profile_image_url_https"))
        .and_then(|v| v.as_str())
        .map(|s| s.replace("_normal.", "_400x400."));
    let media = json
        .pointer("/mediaDetails/0/media_url_https")
        .or_else(|| json.pointer("/photos/0/url"))
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let date = json
        .get("created_at")
        .and_then(|v| v.as_str())
        .map(format_iso_tweet_date);
    let likes = json.get("favorite_count").and_then(|v| v.as_u64());
    let replies = json.get("conversation_count").and_then(|v| v.as_u64());

    Some(TweetData {
        url: canonical_url.to_owned(),
        author,
        handle,
        verified,
        avatar,
        text: Some(text),
        media,
        date,
        likes,
        replies,
    })
}

pub(crate) fn fetch_via_official_oembed(canonical_url: &str) -> Option<TweetData> {
    let encoded: String = url::form_urlencoded::byte_serialize(canonical_url.as_bytes()).collect();
    let api_url = format!("https://publish.twitter.com/oembed?url={encoded}&omit_script=true");
    let (status, body) = http_get(&api_url, MAX_JSON_BYTES, 8000).ok()?;
    if status != 200 || body.is_empty() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&body).ok()?;
    let author = json
        .get("author_name")
        .and_then(|v| v.as_str())
        .map(sanitize_line)
        .filter(|s| !s.is_empty());
    let handle = json
        .get("author_url")
        .and_then(|v| v.as_str())
        .and_then(|u| url::Url::parse(u).ok())
        .and_then(|u| u.path_segments()?.next().map(str::to_owned))
        .filter(|s| !s.is_empty());
    let html = json.get("html").and_then(|v| v.as_str()).unwrap_or("");
    let (text, date) = parse_oembed_blockquote(html);
    if text.is_none() && author.is_none() {
        return None;
    }
    Some(TweetData {
        url: canonical_url.to_owned(),
        author,
        handle,
        verified: false,
        avatar: None,
        text,
        media: None,
        date,
        likes: None,
        replies: None,
    })
}

/// Extracts `(tweet_text, date_label)` from official Twitter oEmbed `<blockquote>` HTML.
pub fn parse_oembed_blockquote(html: &str) -> (Option<String>, Option<String>) {
    let lower = html.to_ascii_lowercase();
    let text = if let Some(p_start) = lower.find("<p")
        && let Some(p_gt) = lower[p_start..].find('>')
        && let Some(p_end) = lower[p_start + p_gt + 1..].find("</p>")
    {
        let inner = &html[p_start + p_gt + 1..p_start + p_gt + 1 + p_end];
        let with_breaks = inner
            .replace("<br>", "\n")
            .replace("<br/>", "\n")
            .replace("<br />", "\n");
        let stripped = strip_html_tags(&with_breaks);
        let decoded = decode_basic_entities(&stripped).trim().to_owned();
        (!decoded.is_empty()).then_some(decoded)
    } else {
        None
    };

    // Date is inside the last `<a href="...">Dec 13, 2026</a>` before `</blockquote>`.
    let date = if let Some(last_a_close) = lower.rfind("</a>")
        && let Some(last_a_open) = lower[..last_a_close].rfind("<a ")
        && let Some(gt) = lower[last_a_open..last_a_close].find('>')
    {
        let raw = &html[last_a_open + gt + 1..last_a_close];
        let cleaned = sanitize_line(&decode_basic_entities(raw));
        (!cleaned.is_empty()).then_some(cleaned)
    } else {
        None
    };
    (text, date)
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn decode_basic_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
}

fn format_iso_tweet_date(raw: &str) -> String {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        let local = dt.with_timezone(&chrono::Local);
        return local.format("%I:%M %p · %b %-d, %Y").to_string().trim_start_matches('0').to_owned();
    }
    sanitize_line(raw)
}

fn format_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

struct FetchedTweet {
    data: TweetData,
    avatar_path: Option<PathBuf>,
    media_path: Option<PathBuf>,
    degraded: bool,
}

fn fetch_tweet_blocking(url: &str) -> FetchedTweet {
    let Some((canonical, tweet_id, handle)) = parse_tweet_url(url) else {
        return FetchedTweet {
            data: TweetData {
                url: url.to_owned(),
                ..Default::default()
            },
            avatar_path: None,
            media_path: None,
            degraded: true,
        };
    };

    let synd = fetch_tweet_metadata(&canonical, &tweet_id);
    let oembed = if synd.as_ref().is_none_or(|d| d.is_degraded() || d.date.is_none()) {
        fetch_via_official_oembed(&canonical)
    } else {
        None
    };

    let mut best = match (synd, oembed) {
        (Some(s), Some(o)) => s.merge_missing_from(&o),
        (Some(s), None) => s,
        (None, Some(o)) => o,
        (None, None) => TweetData {
            url: canonical.clone(),
            handle,
            ..Default::default()
        },
    };
    if best.handle.is_none() {
        best.handle = parse_tweet_url(&canonical).and_then(|(_, _, h)| h);
    }

    let degraded = best.is_degraded();
    if !degraded {
        save_cached_tweet(&canonical, &best);
    }
    let avatar_path = best.avatar.as_deref().and_then(download_cached_image);
    let media_path = best.media.as_deref().and_then(download_cached_image);

    FetchedTweet {
        data: best,
        avatar_path,
        media_path,
        degraded,
    }
}

// ---------------------------------------------------------------------------
// GPUI TweetRenderer entity & Native Official-Style Card UI
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum TweetEvent {
    Updated,
    WriteBack { block: BlockId, url: String, body: String },
}

#[derive(Clone, Debug)]
struct TweetCacheEntry {
    data: TweetData,
    avatar_path: Option<PathBuf>,
    media_path: Option<PathBuf>,
    loading: bool,
}

pub struct TweetRenderer {
    entries: HashMap<String, TweetCacheEntry>,
    in_flight: HashSet<String>,
    session_failed: HashSet<String>,
    silent_hydrated_blocks: HashSet<BlockId>,
    silent_hydration_count: usize,
}

impl EventEmitter<TweetEvent> for TweetRenderer {}

impl TweetRenderer {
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

    pub fn fetch_and_writeback(&mut self, block: BlockId, url: String, cx: &mut Context<Self>) {
        let Some((canonical, _, _)) = parse_tweet_url(&url) else {
            return;
        };
        self.session_failed.remove(&canonical);
        self.start_fetch(canonical, Some(block), cx);
    }

    pub fn maybe_silent_hydrate(
        &mut self,
        block: BlockId,
        parsed: &TweetData,
        cx: &mut Context<Self>,
    ) {
        if !parsed.needs_hydration()
            || self.silent_hydrated_blocks.contains(&block)
            || self.silent_hydration_count >= MAX_SILENT_HYDRATIONS_PER_DOC
        {
            return;
        }
        let Some((canonical, _, _)) = parse_tweet_url(&parsed.url) else {
            return;
        };
        self.silent_hydrated_blocks.insert(block);
        if self.session_failed.contains(&canonical) || self.in_flight.contains(&canonical) {
            return;
        }
        if let Some(cached) = load_cached_tweet(&canonical)
            && !cached.needs_hydration()
        {
            self.ensure_images_cached(&cached, cx);
            cx.emit(TweetEvent::Updated);
            return;
        }
        self.silent_hydration_count += 1;
        self.start_fetch(canonical, None, cx);
    }

    fn ensure_images_cached(&mut self, parsed: &TweetData, cx: &mut Context<Self>) {
        let Some((canonical, _, _)) = parse_tweet_url(&parsed.url) else {
            return;
        };
        if self.entries.contains_key(&canonical) || self.in_flight.contains(&canonical) {
            return;
        }
        let avatar_local = parsed.avatar.as_deref().and_then(existing_cached_image);
        let media_local = parsed.media.as_deref().and_then(existing_cached_image);
        let need_avatar = parsed.avatar.is_some() && avatar_local.is_none();
        let need_media = parsed.media.is_some() && media_local.is_none();

        self.entries.insert(
            canonical.clone(),
            TweetCacheEntry {
                data: parsed.clone(),
                avatar_path: avatar_local,
                media_path: media_local,
                loading: false,
            },
        );
        if !need_avatar && !need_media {
            return;
        }
        self.in_flight.insert(canonical.clone());
        let av_url = parsed.avatar.clone();
        let md_url = parsed.media.clone();
        cx.spawn(async move |this, cx| {
            let (av_path, md_path) = cx
                .background_executor()
                .spawn(async move {
                    let a = av_url.as_deref().and_then(download_cached_image);
                    let m = md_url.as_deref().and_then(download_cached_image);
                    (a, m)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.in_flight.remove(&canonical);
                if let Some(entry) = this.entries.get_mut(&canonical) {
                    if av_path.is_some() {
                        entry.avatar_path = av_path;
                    }
                    if md_path.is_some() {
                        entry.media_path = md_path;
                    }
                }
                cx.emit(TweetEvent::Updated);
                cx.notify();
            });
        })
        .detach();
    }

    fn start_fetch(
        &mut self,
        canonical_url: String,
        writeback_block: Option<BlockId>,
        cx: &mut Context<Self>,
    ) {
        if self.in_flight.contains(&canonical_url) {
            return;
        }
        self.in_flight.insert(canonical_url.clone());
        self.entries
            .entry(canonical_url.clone())
            .and_modify(|e| e.loading = true)
            .or_insert_with(|| TweetCacheEntry {
                data: TweetData {
                    url: canonical_url.clone(),
                    handle: parse_tweet_url(&canonical_url).and_then(|(_, _, h)| h),
                    ..Default::default()
                },
                avatar_path: None,
                media_path: None,
                loading: true,
            });
        cx.emit(TweetEvent::Updated);
        cx.notify();

        let fetch_url = canonical_url.clone();
        cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move { fetch_tweet_blocking(&fetch_url) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.in_flight.remove(&canonical_url);
                if fetched.degraded {
                    this.session_failed.insert(canonical_url.clone());
                } else {
                    this.session_failed.remove(&canonical_url);
                }
                this.entries.insert(
                    canonical_url.clone(),
                    TweetCacheEntry {
                        data: fetched.data.clone(),
                        avatar_path: fetched.avatar_path,
                        media_path: fetched.media_path,
                        loading: false,
                    },
                );
                if let Some(block) = writeback_block
                    && !fetched.degraded
                {
                    cx.emit(TweetEvent::WriteBack {
                        block,
                        url: canonical_url.clone(),
                        body: fetched.data.serialize(),
                    });
                }
                cx.emit(TweetEvent::Updated);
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
        let parsed = TweetData::parse(&code.code());
        let canonical = parse_tweet_url(&parsed.url).map(|(c, _, _)| c);

        if interactive && canonical.is_some() {
            let needs_silent = parsed.needs_hydration();
            renderer.update(cx, |state, cx| {
                if needs_silent {
                    state.maybe_silent_hydrate(block, &parsed, cx);
                } else {
                    state.ensure_images_cached(&parsed, cx);
                }
            });
        }

        let (display, avatar_path, media_path, loading, degraded) = {
            let state = renderer.read(cx);
            if let Some(entry) = canonical.as_deref().and_then(|u| state.entries.get(u)) {
                let merged = if parsed.needs_hydration() && entry.data.avatar.is_some() {
                    entry.data.merge_missing_from(&parsed)
                } else {
                    parsed.merge_missing_from(&entry.data)
                };
                let is_degraded = !entry.loading && merged.is_degraded();
                (
                    merged,
                    entry.avatar_path.clone(),
                    entry.media_path.clone(),
                    entry.loading,
                    is_degraded,
                )
            } else {
                let av = parsed.avatar.as_deref().and_then(existing_cached_image);
                let md = parsed.media.as_deref().and_then(existing_cached_image);
                let is_degraded = parsed.is_degraded();
                (parsed.clone(), av, md, false, is_degraded)
            }
        };

        let palette = crate::theme::palette();
        let _ = editor;
        let url_open = display.url.clone();
        let url_copy = display.url.clone();
        let url_refresh = display.url.clone();
        let handle_label = display
            .handle
            .as_deref()
            .map(|h| format!("@{h}"))
            .unwrap_or_else(|| "@x".to_owned());
        let author_name = display
            .author
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| handle_label.clone());

        let avatar_el: AnyElement = if let Some(path) = avatar_path {
            img(path)
                .w(px(40.))
                .h(px(40.))
                .rounded_full()
                .object_fit(ObjectFit::Cover)
                .flex_shrink_0()
                .into_any_element()
        } else {
            div()
                .w(px(40.))
                .h(px(40.))
                .rounded_full()
                .bg(rgb(palette.hover))
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(
                    svg()
                        .path("icons/folio-x.svg")
                        .w(px(18.))
                        .h(px(18.))
                        .text_color(rgb(palette.muted)),
                )
                .into_any_element()
        };

        let header = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.stack)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .min_w_0()
                    .child(avatar_el)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(body_size * 0.9)
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(palette.text))
                                            .child(author_name),
                                    )
                                    .when(display.verified, |el| {
                                        el.child(
                                            svg()
                                                .path("icons/folio-verified.svg")
                                                .w(px(15.))
                                                .h(px(15.))
                                                .text_color(rgb(0x1d9bf0))
                                                .flex_shrink_0(),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(body_size * 0.75)
                                    .text_color(rgb(palette.muted))
                                    .child(handle_label),
                            ),
                    ),
            )
            .child(
                svg()
                    .path("icons/folio-x.svg")
                    .w(px(18.))
                    .h(px(18.))
                    .text_color(rgb(palette.text))
                    .flex_shrink_0(),
            );

        let body_el: AnyElement = if loading {
            div()
                .text_size(body_size * 0.8)
                .text_color(rgb(palette.muted))
                .child("正在通过官方 oEmbed 获取 X 推文内容…")
                .into_any_element()
        } else if degraded {
            div()
                .flex()
                .flex_col()
                .gap(SPACING.inline_tight)
                .child(
                    div()
                        .text_size(body_size * 0.8)
                        .text_color(rgb(palette.muted))
                        .child("未能获取推文正文，请检查网络或代理后点击右上角刷新重试。"),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(body_size * 0.75)
                        .text_color(rgb(palette.muted))
                        .child(display.url.clone()),
                )
                .into_any_element()
        } else {
            div()
                .w_full()
                .text_size(body_size * 0.9)
                .line_height(relative(1.5))
                .text_color(rgb(palette.text))
                .text_ellipsis()
                .line_clamp(4)
                .child(sanitize_line(display.text.as_deref().unwrap_or_default()))
                .into_any_element()
        };

        let media_el = media_path.map(|path| {
            div()
                .w_full()
                .max_h(px(280.))
                .rounded(RADIUS.card)
                .overflow_hidden()
                .border_1()
                .border_color(palette.card_border())
                .bg(rgb(palette.hover).opacity(0.25))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(path)
                        .w_full()
                        .max_h(px(280.))
                        .object_fit(ObjectFit::Contain),
                )
        });

        let date_el = display.date.clone().map(|d| {
            div()
                .text_size(body_size * 0.75)
                .text_color(rgb(palette.muted))
                .child(d)
        });

        let copy_url_for_footer = url_copy.clone();
        let footer = div()
            .w_full()
            .pt(SPACING.stack)
            .border_t_1()
                .border_color(gpui_kit::rgb(palette.divider))
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.stack)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.group_tight)
                    .when_some(display.likes, |el, likes| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    svg()
                                        .path("icons/folio-heart.svg")
                                        .w(px(15.))
                                        .h(px(15.))
                                        .text_color(rgb(0xf91880)),
                                )
                                .child(
                                    div()
                                        .text_size(body_size * 0.75)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(palette.muted))
                                        .child(format_count(likes)),
                                ),
                        )
                    })
                    .when_some(display.replies, |el, replies| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    svg()
                                        .path("icons/folio-reply.svg")
                                        .w(px(15.))
                                        .h(px(15.))
                                        .text_color(rgb(0x1d9bf0)),
                                )
                                .child(
                                    div()
                                        .text_size(body_size * 0.75)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(palette.muted))
                                        .child(format_count(replies)),
                                ),
                        )
                    })
                    .when(interactive && !copy_url_for_footer.is_empty(), |el| {
                        el.child(
                            div()
                                .id(("tweet-copy-link", block.as_u64() as usize))
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .px(SPACING.inset_compact)
                                .py(SPACING.inline_tight)
                                .rounded(RADIUS.chip)
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(palette.hover)))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_url_for_footer.clone(),
                                    ));
                                })
                                .child(
                                    Icon::new(IconName::Link)
                                        .w(px(13.))
                                        .h(px(13.))
                                        .text_color(rgb(palette.muted)),
                                )
                                .child(
                                    div()
                                        .text_size(body_size * 0.75)
                                        .text_color(rgb(palette.muted))
                                        .child("复制链接"),
                                ),
                        )
                    }),
            );

        let refresh_renderer = renderer.clone();
        let open_url_btn = url_open.clone();

        let hover_actions = interactive.then(|| {
            div()
                .absolute()
                .top(px(10.))
                .right(px(42.))
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .px(SPACING.inline_tight)
                .py(SPACING.inline_tight)
                .rounded(RADIUS.chip)
                .bg(rgb(palette.surface).opacity(0.92))
                .border_1()
                .border_color(palette.card_border())
                .when(!degraded, |el| {
                    el.opacity(0.0).group_hover("tweet-card", |s| s.opacity(1.0))
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(!url_refresh.is_empty(), |el| {
                    let tip = if loading { "正在刷新…" } else { "刷新推文" };
                    el.child(crate::ui::with_folio_tooltip(
                        ("tweet-refresh-tip", block.as_u64() as usize),
                        "embed-card",
                        tip,
                        Button::new(("tweet-refresh", block.as_u64() as usize))
                            .ghost()
                            .compact()
                            .w(px(24.))
                            .h(px(24.))
                            .icon(Icon::new(IconName::RefreshCw).w(px(13.)).h(px(13.)))
                            .accessibility_label(tip)
                            .on_click(move |_, _, cx| {
                                refresh_renderer.update(cx, |r, cx| {
                                    r.fetch_and_writeback(block, url_refresh.clone(), cx);
                                });
                            }),
                    ))
                })
                .when(!open_url_btn.is_empty(), |el| {
                    el.child(crate::ui::with_folio_tooltip(
                        ("tweet-open-tip", block.as_u64() as usize),
                        "embed-card",
                        "在浏览器中打开 (Ctrl+左键)",
                        Button::new(("tweet-open", block.as_u64() as usize))
                            .ghost()
                            .compact()
                            .w(px(24.))
                            .h(px(24.))
                            .icon(Icon::new(IconName::ExternalLink).w(px(13.)).h(px(13.)))
                            .accessibility_label("在浏览器中打开 (Ctrl+左键)")
                            .on_click(move |_, _, cx| {
                                cx.open_url(&open_url_btn);
                            }),
                    ))
                })
        });

        div()
            .w_full()
            .flex()
            .justify_start()
            .child(
                div()
                    .id(("tweet-card", block.as_u64() as usize))
                    .group("tweet-card")
                    .relative()
                    .w_full()
                    .max_w(px(520.))
                    .p(SPACING.inset_surface)
                    .rounded(RADIUS.card)
                    .border_1()
                    .border_color(palette.card_border())
                    .bg(rgb(palette.surface))
                    .flex()
                    .flex_col()
                    .gap(SPACING.stack)
                    .when(interactive, |el| {
                        el.cursor_pointer()
                            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                                if (event.modifiers.control || event.modifiers.platform)
                                    && !url_open.is_empty()
                                {
                                    cx.open_url(&url_open);
                                    cx.stop_propagation();
                                }
                            })
                    })
                    .child(header)
                    .child(body_el)
                    .children(media_el)
                    .children(date_el)
                    .child(footer)
                    .children(hover_actions),
            )
            .into_any_element()
    }
}

pub fn tweet_fence(url: &str) -> String {
    format!("```tweet\nurl: {}\n```", sanitize_line(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_tweet_url_accepts_x_and_twitter_and_strips_query() {
        let (canon, id, handle) =
            parse_tweet_url("https://x.com/ScarletKc/status/2131866953371492520?s=20").unwrap();
        assert_eq!(canon, "https://x.com/ScarletKc/status/2131866953371492520");
        assert_eq!(id, "2131866953371492520");
        assert_eq!(handle.as_deref(), Some("ScarletKc"));

        let (canon2, id2, handle2) =
            parse_tweet_url("twitter.com/i/status/1234567890").unwrap();
        assert_eq!(canon2, "https://x.com/i/status/1234567890");
        assert_eq!(id2, "1234567890");
        assert_eq!(handle2, None);

        assert!(parse_tweet_url("https://example.com/status/123").is_none());
        assert!(parse_tweet_url("https://x.com/ScarletKc").is_none());
    }

    #[test]
    fn tweet_data_round_trips_multiline_text_and_counts() {
        let orig = TweetData {
            url: "https://x.com/ScarletKc/status/2131866953371492520".into(),
            author: Some("KC".into()),
            handle: Some("ScarletKc".into()),
            verified: true,
            avatar: Some("https://pbs.twimg.com/a.jpg".into()),
            text: Some("第一段内容。\n\n第二段内容。".into()),
            media: None,
            date: Some("5:41 AM · Dec 13, 2026".into()),
            likes: Some(97),
            replies: Some(64),
        };
        let serialized = orig.serialize();
        let reparsed = TweetData::parse(&serialized);
        assert_eq!(reparsed, orig);
        assert!(!reparsed.is_degraded());
    }

    #[test]
    fn parse_oembed_blockquote_extracts_text_and_date() {
        let html = r#"<blockquote class="twitter-tweet"><p lang="zh" dir="ltr">第一行<br>第二行 &amp; 测试</p>&mdash; KC (@ScarletKc) <a href="https://twitter.com/ScarletKc/status/123">December 13, 2026</a></blockquote>"#;
        let (text, date) = parse_oembed_blockquote(html);
        assert_eq!(text.as_deref(), Some("第一行\n第二行 & 测试"));
        assert_eq!(date.as_deref(), Some("December 13, 2026"));
    }
}
