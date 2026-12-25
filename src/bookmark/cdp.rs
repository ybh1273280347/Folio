//! Optional local Chrome CDP background rendering fallback (127.0.0.1 only)
//! and minimal RFC 6455 loopback WebSocket client.

use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use base64::Engine as _;

use super::{
    BookmarkData, DEFAULT_CHROME_CDP_URL, sanitize_single_line,
    fetch::{looks_incomplete_or_blocked, resolve_relative_url},
};
use crate::http::{self, RequestOptions};
use crate::tweet::{TweetData, parse_tweet_url};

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

pub(super) fn parse_devtools_active_port(content: &str) -> Option<(u16, String)> {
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