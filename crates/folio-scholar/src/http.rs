//! Minimal HTTP/HTTPS transport trait with WinHTTP default implementation on Windows
//! and `curl` fallback elsewhere.

use std::time::Duration;

#[derive(Clone, Debug)]
pub struct HttpRequest<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: Option<&'a [u8]>,
    pub timeout: Duration,
    pub max_response_bytes: usize,
}

#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub final_url: String,
    pub content_type: String,
    pub content_disposition: Option<String>,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug)]
pub enum HttpError {
    Timeout(String),
    Connection(String),
    InvalidUrl(String),
    Protocol(String),
    TooLarge(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout(m) => write!(f, "HTTP timeout: {m}"),
            Self::Connection(m) => write!(f, "HTTP connection error: {m}"),
            Self::InvalidUrl(m) => write!(f, "Invalid URL: {m}"),
            Self::Protocol(m) => write!(f, "HTTP protocol error: {m}"),
            Self::TooLarge(m) => write!(f, "HTTP response too large: {m}"),
        }
    }
}

/// Pluggable HTTP transport for testability and shared reuse.
pub trait HttpTransport: Send + Sync {
    fn send(&self, req: &HttpRequest<'_>) -> Result<HttpResponse, HttpError>;
}

/// Native HTTP transport backed by WinHTTP on Windows and `curl` on non-Windows.
#[derive(Default)]
pub struct NativeHttpTransport;

impl HttpTransport for NativeHttpTransport {
    fn send(&self, req: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
        #[cfg(windows)]
        {
            send_winhttp(req)
        }
        #[cfg(not(windows))]
        {
            send_curl(req)
        }
    }
}

#[cfg(windows)]
fn env_proxy() -> Option<String> {
    for key in [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                let stripped = trimmed
                    .strip_prefix("http://")
                    .or_else(|| trimmed.strip_prefix("https://"))
                    .unwrap_or(trimmed);
                return Some(stripped.trim_end_matches('/').to_owned());
            }
        }
    }
    None
}

#[cfg(windows)]
mod winhttp_pool {
    use std::{
        collections::{HashMap, hash_map::Entry},
        ffi::c_void,
        sync::{Arc, Mutex, OnceLock},
    };
    use windows::{
        Win32::Networking::WinHttp::{
            ERROR_WINHTTP_INVALID_OPTION, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            WINHTTP_ACCESS_TYPE_NAMED_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY,
            WINHTTP_OPTION_DISABLE_GLOBAL_POOLING, WinHttpCloseHandle, WinHttpOpen,
            WinHttpSetOption,
        },
        core::{HRESULT, HSTRING, PCWSTR},
    };

    use super::{HttpError, env_proxy};

    pub(super) struct Handle(pub(super) *mut c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    #[derive(Eq, Hash, PartialEq)]
    enum ProxyPolicy {
        Direct,
        System,
        Named(String),
    }

    pub(super) struct SessionHandle {
        pub(super) handle: Handle,
    }

    // SAFETY: WinHTTP session handles are thread-safe for concurrent requests when
    // `WinHttpConnect` creation is serialized through the mutex and the Arc keeps the
    // session alive until every child connect/request handle has been closed.
    unsafe impl Send for SessionHandle {}

    static SESSIONS: OnceLock<Mutex<HashMap<ProxyPolicy, Arc<Mutex<SessionHandle>>>>> =
        OnceLock::new();

    pub(super) fn acquire_session(host: &str) -> Result<Arc<Mutex<SessionHandle>>, HttpError> {
        let policy = if matches!(host, "127.0.0.1" | "localhost" | "::1") {
            ProxyPolicy::Direct
        } else if let Some(proxy) = env_proxy() {
            ProxyPolicy::Named(proxy)
        } else {
            ProxyPolicy::System
        };

        let mut map = SESSIONS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        match map.entry(policy) {
            Entry::Occupied(entry) => Ok(Arc::clone(entry.get())),
            Entry::Vacant(entry) => {
                let (access_type, named) = match entry.key() {
                    ProxyPolicy::Direct => (WINHTTP_ACCESS_TYPE_NO_PROXY, None),
                    ProxyPolicy::System => (WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None),
                    ProxyPolicy::Named(proxy) => (
                        WINHTTP_ACCESS_TYPE_NAMED_PROXY,
                        Some(HSTRING::from(proxy.as_str())),
                    ),
                };
                let ua = HSTRING::from("FolioScholar/0.1 (desktop; +https://github.com)");
                let proxy_ptr = named
                    .as_ref()
                    .map_or(PCWSTR::null(), |h| PCWSTR(h.as_ptr()));
                let raw = unsafe { WinHttpOpen(&ua, access_type, proxy_ptr, PCWSTR::null(), 0) };
                if raw.is_null() {
                    return Err(HttpError::Connection(
                        "failed to open WinHTTP session".into(),
                    ));
                }
                let handle = Handle(raw);
                if let Err(err) = unsafe {
                    WinHttpSetOption(
                        Some(handle.0),
                        WINHTTP_OPTION_DISABLE_GLOBAL_POOLING,
                        Some(&1u32.to_ne_bytes()),
                    )
                } && err.code() != HRESULT::from_win32(ERROR_WINHTTP_INVALID_OPTION)
                {
                    return Err(HttpError::Connection(format!(
                        "failed to configure WinHTTP session pooling: {err}"
                    )));
                }
                let session = Arc::new(Mutex::new(SessionHandle { handle }));
                entry.insert(Arc::clone(&session));
                Ok(session)
            }
        }
    }
}

#[cfg(windows)]
fn send_winhttp(req: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
    use std::ffi::c_void;
    use url::Url;
    use windows::{
        Win32::Networking::WinHttp::{
            WINHTTP_DECOMPRESSION_FLAG_DEFLATE, WINHTTP_DECOMPRESSION_FLAG_GZIP,
            WINHTTP_DISABLE_COOKIES, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
            WINHTTP_OPTION_DECOMPRESSION, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_URL,
            WINHTTP_QUERY_CONTENT_DISPOSITION, WINHTTP_QUERY_CONTENT_TYPE,
            WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpConnect,
            WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
            WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
        },
        core::{HSTRING, PCWSTR},
    };
    use winhttp_pool::Handle;

    let parsed = Url::parse(req.url).map_err(|e| HttpError::InvalidUrl(e.to_string()))?;
    let https = match parsed.scheme() {
        "https" => true,
        "http" => false,
        other => return Err(HttpError::InvalidUrl(format!("unsupported scheme: {other}"))),
    };
    let host = parsed
        .host_str()
        .ok_or_else(|| HttpError::InvalidUrl("missing host".to_owned()))?;
    let port = parsed
        .port_or_known_default()
        .unwrap_or(if https { 443 } else { 80 });
    let mut path_and_query = parsed.path().to_owned();
    if let Some(q) = parsed.query() {
        path_and_query.push('?');
        path_and_query.push_str(q);
    }

    // Reuse pooled WinHTTP session handle so consecutive requests keep TCP/TLS connections
    // alive and avoid per-request WPAD/PAC auto-proxy probing.
    let _session = winhttp_pool::acquire_session(host)?;
    let host_h = HSTRING::from(host);
    let connect = {
        let guard = _session.lock().unwrap_or_else(|e| e.into_inner());
        unsafe { WinHttpConnect(guard.handle.0, &host_h, port, 0) }
    };
    if connect.is_null() {
        return Err(HttpError::Connection(format!("failed to connect to {host}")));
    }
    let connect = Handle(connect);

    let verb = HSTRING::from(req.method);
    let path_h = HSTRING::from(path_and_query.as_str());
    let flags = if https {
        WINHTTP_FLAG_SECURE
    } else {
        WINHTTP_OPEN_REQUEST_FLAGS(0)
    };
    let request = unsafe {
        WinHttpOpenRequest(
            connect.0,
            &verb,
            &path_h,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        )
    };
    if request.is_null() {
        return Err(HttpError::Connection("failed to open WinHTTP request".into()));
    }
    let request = Handle(request);

    let timeout_ms = req.timeout.as_millis().min(i32::MAX as u128) as i32;
    unsafe {
        let _ = WinHttpSetTimeouts(request.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms);
        let _ = WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_DISABLE_FEATURE,
            Some(&WINHTTP_DISABLE_COOKIES.to_ne_bytes()),
        );
        let decomp: u32 = WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE;
        let _ = WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_DECOMPRESSION,
            Some(&decomp.to_ne_bytes()),
        );
    }

    let joined_headers = req
        .headers
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    let headers_h = (!joined_headers.is_empty()).then(|| HSTRING::from(joined_headers));
    let body_slice = req.body.unwrap_or(&[]);
    let body_ptr = (!body_slice.is_empty()).then_some(body_slice.as_ptr().cast::<c_void>());

    let started = std::time::Instant::now();
    if let Err(err) = unsafe {
        WinHttpSendRequest(
            request.0,
            headers_h.as_deref(),
            body_ptr,
            body_slice.len() as u32,
            body_slice.len() as u32,
            0,
        )
    } {
        return if started.elapsed() >= req.timeout {
            Err(HttpError::Timeout(err.to_string()))
        } else {
            Err(HttpError::Connection(err.to_string()))
        };
    }

    if let Err(err) = unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } {
        return if started.elapsed() >= req.timeout {
            Err(HttpError::Timeout(err.to_string()))
        } else {
            Err(HttpError::Connection(err.to_string()))
        };
    }

    let mut status: u32 = 0;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast::<c_void>()),
            &mut status_len,
            std::ptr::null_mut(),
        )
    }
    .map_err(|e| HttpError::Protocol(format!("failed to read status code: {e}")))?;

    let final_url = query_option_wstring(request.0, WINHTTP_OPTION_URL)
        .unwrap_or_else(|| req.url.to_owned());
    let content_type = query_header_wstring(request.0, WINHTTP_QUERY_CONTENT_TYPE)
        .unwrap_or_default();
    let content_disposition =
        query_header_wstring(request.0, WINHTTP_QUERY_CONTENT_DISPOSITION)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());

    let mut body = Vec::new();
    let mut buf = [0u8; 32 * 1024];
    loop {
        let mut read = 0u32;
        if let Err(err) = unsafe {
            WinHttpReadData(
                request.0,
                buf.as_mut_ptr().cast::<c_void>(),
                buf.len() as u32,
                &mut read,
            )
        } {
            return if started.elapsed() >= req.timeout {
                Err(HttpError::Timeout(err.to_string()))
            } else {
                Err(HttpError::Connection(err.to_string()))
            };
        }
        if read == 0 {
            break;
        }
        let next_len = body.len().saturating_add(read as usize);
        if next_len > req.max_response_bytes {
            return Err(HttpError::TooLarge(format!(
                "response exceeded {} bytes",
                req.max_response_bytes
            )));
        }
        body.extend_from_slice(&buf[..read as usize]);
    }

    Ok(HttpResponse {
        status: status as u16,
        final_url,
        content_type,
        content_disposition,
        body,
    })
}

#[cfg(windows)]
fn query_option_wstring(handle: *mut std::ffi::c_void, option: u32) -> Option<String> {
    use windows::Win32::Networking::WinHttp::WinHttpQueryOption;
    let mut len = 0u32;
    let _ = unsafe { WinHttpQueryOption(handle, option, None, &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize / 2).saturating_add(1)];
    let mut byte_len = (buf.len() * 2) as u32;
    unsafe {
        WinHttpQueryOption(
            handle,
            option,
            Some(buf.as_mut_ptr().cast::<std::ffi::c_void>()),
            &mut byte_len,
        )
    }
    .ok()?;
    let count = (byte_len as usize / 2).min(buf.len());
    let slice = &buf[..count];
    let trimmed = slice.strip_suffix(&[0]).unwrap_or(slice);
    Some(String::from_utf16_lossy(trimmed))
}

#[cfg(windows)]
fn query_header_wstring(handle: *mut std::ffi::c_void, info_level: u32) -> Option<String> {
    use windows::{Win32::Networking::WinHttp::WinHttpQueryHeaders, core::PCWSTR};
    let mut len = 0u32;
    let _ = unsafe {
        WinHttpQueryHeaders(
            handle,
            info_level,
            PCWSTR::null(),
            None,
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize / 2).saturating_add(1)];
    let mut byte_len = (buf.len() * 2) as u32;
    unsafe {
        WinHttpQueryHeaders(
            handle,
            info_level,
            PCWSTR::null(),
            Some(buf.as_mut_ptr().cast::<std::ffi::c_void>()),
            &mut byte_len,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    let count = (byte_len as usize / 2).min(buf.len());
    let slice = &buf[..count];
    let trimmed = slice.strip_suffix(&[0]).unwrap_or(slice);
    Some(String::from_utf16_lossy(trimmed))
}

#[cfg(not(windows))]
fn send_curl(req: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let max_secs = req.timeout.as_secs().max(1).to_string();
    let mut cmd = Command::new("curl");
    cmd.args([
        "-sSL",
        "--compressed",
        "-X",
        req.method,
        "--max-time",
        &max_secs,
        "-w",
        "\n%{http_code}\n%{content_type}\n%{url_effective}",
    ]);
    for (k, v) in req.headers {
        cmd.args(["-H", &format!("{k}: {v}")]);
    }
    if req.body.is_some() {
        cmd.args(["--data-binary", "@-"]);
    }
    cmd.arg(req.url);
    let mut child = cmd
        .stdin(if req.body.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| HttpError::Connection(e.to_string()))?;
    if let Some(payload) = req.body
        && let Some(mut stdin) = child.stdin.take()
    {
        stdin
            .write_all(payload)
            .map_err(|e| HttpError::Connection(e.to_string()))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| HttpError::Connection(e.to_string()))?;
    if !out.status.success() {
        return Err(HttpError::Connection(
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ));
    }
    let raw = out.stdout;
    let mut splits = raw.iter().enumerate().rev().filter(|&(_, b)| *b == b'\n');
    let p3 = splits.next().map(|(i, _)| i);
    let p2 = splits.next().map(|(i, _)| i);
    let p1 = splits.next().map(|(i, _)| i);
    let (Some(p1), Some(p2), Some(p3)) = (p1, p2, p3) else {
        return Err(HttpError::Protocol("malformed curl trailer".into()));
    };
    if p1 > req.max_response_bytes {
        return Err(HttpError::TooLarge("response exceeded limit".into()));
    }
    let status = std::str::from_utf8(&raw[p1 + 1..p2])
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .unwrap_or(0);
    let content_type = String::from_utf8_lossy(&raw[p2 + 1..p3]).trim().to_owned();
    let final_url = String::from_utf8_lossy(&raw[p3 + 1..]).trim().to_owned();
    Ok(HttpResponse {
        status,
        final_url,
        content_type,
        content_disposition: None,
        body: raw[..p1].to_vec(),
    })
}
