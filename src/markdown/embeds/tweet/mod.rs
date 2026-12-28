//! Official X (Twitter) oEmbed / Syndication tweet cards (`tweet` fenced blocks):
//! metadata parsing, official oEmbed + Syndication fetching, local disk cache,
//! and native GPUI card rendering.

mod cache;
mod fetch;
mod renderer;

pub(super) use fetch::{fetch_tweet_metadata, fetch_via_official_oembed};
pub(crate) use renderer::{TweetEvent, TweetRenderer};

use serde::{Deserialize, Serialize};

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
}
