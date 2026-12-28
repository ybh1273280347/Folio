use super::{
    TweetData, parse_tweet_url, sanitize_line,
    cache::{existing_cached_image, save_cached_image, save_cached_tweet},
};
use super::super::cdp;
use crate::http::{self, RequestOptions};
use std::path::PathBuf;

const MAX_JSON_BYTES: usize = 256 * 1024;
const MAX_IMAGE_BYTES: usize = 6 * 1024 * 1024;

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

pub(super) fn download_cached_image(image_url: &str) -> Option<PathBuf> {
    if let Some(existing) = existing_cached_image(image_url) {
        return Some(existing);
    }
    let (status, bytes) = http_get(image_url, MAX_IMAGE_BYTES, 8000).ok()?;
    if !(200..300).contains(&status) || bytes.is_empty() {
        return None;
    }
    save_cached_image(image_url, &bytes)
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
const TWEET_DOM: &str = r#"new Promise(resolve => {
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
        && let Some(mut post) = cdp::with_page(canonical, true, |page| {
            let js = TWEET_DOM.replace("$STATUS_ID", tweet_id);
            let eval = page.evaluate(&js, true)?;
            let Some(value) = eval.pointer("/result/value").filter(|v| !v.is_null()) else {
                return Ok(None);
            };
            let mut post: TweetData = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            post.url = canonical.to_owned();
            Ok(Some(post))
        })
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

pub(super) struct FetchedTweet {
    pub(super) data: TweetData,
    pub(super) avatar_path: Option<PathBuf>,
    pub(super) media_path: Option<PathBuf>,
    pub(super) degraded: bool,
}

pub(super) fn fetch_tweet_blocking(url: &str) -> FetchedTweet {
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

#[cfg(test)]
mod tests {
    use super::parse_oembed_blockquote;

    #[test]
    fn parse_oembed_blockquote_extracts_text_and_date() {
        let html = r#"<blockquote class="twitter-tweet"><p lang="zh" dir="ltr">第一行<br>第二行 &amp; 测试</p>&mdash; KC (@ScarletKc) <a href="https://twitter.com/ScarletKc/status/123">December 13, 2026</a></blockquote>"#;
        let (text, date) = parse_oembed_blockquote(html);
        assert_eq!(text.as_deref(), Some("第一行\n第二行 & 测试"));
        assert_eq!(date.as_deref(), Some("December 13, 2026"));
    }
}
