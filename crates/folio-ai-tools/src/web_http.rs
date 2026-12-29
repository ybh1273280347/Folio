//! Native HTTP/HTTPS transport and Windows mandatory system proxy resolution.
//!
//! Critical security contract for Exa:
//! - Resolves the Windows system proxy for the target URL directly via WinHTTP
//!   (`WinHttpGetIEProxyConfigForCurrentUser` + `WinHttpGetProxyForUrl`), ignoring
//!   environment proxy variables (`HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY`).
//! - Rejects `DIRECT` / no-proxy with `ProxyResolutionError::DirectForbidden` without
//!   ever opening a direct socket to the destination.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use url::Url;

#[derive(Debug, Clone)]
pub struct HttpRequest<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: Option<&'a [u8]>,
    pub proxy: ProxyMode,
    pub timeout: Duration,
    pub max_response_bytes: usize,
    /// If true and response is HTML (not `%PDF-`), stop reading after the first prefix chunk.
    pub prefix_only_for_html: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyMode {
    /// Use OS default / automatic proxy (standard behavior for Baidu & web_fetch).
    SystemAuto,
    /// Force traffic through an explicit HTTP(S) proxy (`host:port`). Never falls back to direct.
    MandatoryNamed(String),
    /// Direct connection without proxy (used for loopback tests).
    Direct,
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub final_url: String,
    pub content_type: String,
    pub body: Vec<u8>,
    pub prefix_only: bool,
}

#[derive(Debug, Clone)]
pub enum HttpError {
    Cancelled,
    Timeout(String),
    Connection(String),
    InvalidUrl(String),
    Protocol(String),
    TooLarge(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyResolutionError {
    DirectForbidden,
    InvalidProxy(String),
    SystemError(String),
}

/// Normalize a Windows WinHTTP proxy list string (e.g. `http=127.0.0.1:7897;https=127.0.0.1:7897`
/// or `127.0.0.1:7897` or `PROXY 127.0.0.1:7897; DIRECT`) for an HTTPS target URL.
pub fn parse_windows_proxy_string(raw: &str, is_https: bool) -> Result<String, ProxyResolutionError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ProxyResolutionError::DirectForbidden);
    }

    // Handle PAC-style `PROXY host:port; DIRECT` or `HTTPS host:port` entries as well as
    // IE static config `http=h:p;https=h:p` or plain `host:port`.
    let target_scheme = if is_https { "https" } else { "http" };
    let mut scheme_entry: Option<String> = None;
    let mut generic_entry: Option<String> = None;

    for part in trimmed.split(';') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        let upper = token.to_ascii_uppercase();
        if upper == "DIRECT" {
            // If DIRECT is the first rule before any proxy, treat as direct forbidden!
            if scheme_entry.is_none() && generic_entry.is_none() {
                return Err(ProxyResolutionError::DirectForbidden);
            }
            continue;
        }
        let token = if let Some(rest) = token.strip_prefix("PROXY ").or_else(|| token.strip_prefix("proxy ")) {
            rest.trim()
        } else if let Some(rest) = token.strip_prefix("HTTPS ").or_else(|| token.strip_prefix("https ")) {
            rest.trim()
        } else if upper.starts_with("SOCKS") {
            return Err(ProxyResolutionError::InvalidProxy(
                "Exa 需要系统代理返回有效的 HTTP(S) 代理地址。".to_owned(),
            ));
        } else {
            token
        };

        if let Some((scheme, addr)) = token.split_once('=') {
            // Windows scheme assignments select destination protocols, not proxy protocols.
            if scheme.trim().eq_ignore_ascii_case(target_scheme) && !addr.trim().is_empty() {
                scheme_entry = Some(normalize_proxy_endpoint(addr.trim())?);
            }
        } else if generic_entry.is_none() {
            generic_entry = Some(normalize_proxy_endpoint(token)?);
        }
    }

    scheme_entry.or(generic_entry).ok_or(ProxyResolutionError::DirectForbidden)
}

fn normalize_proxy_endpoint(raw: &str) -> Result<String, ProxyResolutionError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(ProxyResolutionError::InvalidProxy(
            "Exa 需要系统代理返回有效的 HTTP(S) 代理地址。".to_owned(),
        ));
    }
    let lowered = trimmed.to_ascii_lowercase();
    if lowered.contains("://") {
        if !lowered.starts_with("http://") && !lowered.starts_with("https://") {
            return Err(ProxyResolutionError::InvalidProxy(
                "Exa 需要系统代理返回有效的 HTTP(S) 代理地址。".to_owned(),
            ));
        }
        let parsed = Url::parse(trimmed).map_err(|_| {
            ProxyResolutionError::InvalidProxy(
                "Exa 需要系统代理返回有效的 HTTP(S) 代理地址。".to_owned(),
            )
        })?;
        let host = parsed.host_str().ok_or_else(|| {
            ProxyResolutionError::InvalidProxy(
                "Exa 需要系统代理返回有效的 HTTP(S) 代理地址。".to_owned(),
            )
        })?;
        let port = parsed.port_or_known_default().unwrap_or(80);
        Ok(format!("{host}:{port}"))
    } else {
        // Validate `host:port` by parsing with `http://` prefix.
        let parsed = Url::parse(&format!("http://{trimmed}")).map_err(|_| {
            ProxyResolutionError::InvalidProxy(
                "Exa 需要系统代理返回有效的 HTTP(S) 代理地址。".to_owned(),
            )
        })?;
        let host = parsed.host_str().ok_or_else(|| {
            ProxyResolutionError::InvalidProxy(
                "Exa 需要系统代理返回有效的 HTTP(S) 代理地址。".to_owned(),
            )
        })?;
        let port = parsed.port().unwrap_or(80);
        Ok(format!("{host}:{port}"))
    }
}

/// Check Windows IE proxy bypass list (`;` or whitespace separated, supporting `*` wildcards and `<local>`).
pub fn host_matches_bypass(host: &str, bypass_list: &str) -> bool {
    let host_lower = host.to_ascii_lowercase();
    for entry in bypass_list.split(|c: char| c == ';' || c.is_whitespace()) {
        let pat = entry.trim().to_ascii_lowercase();
        if pat.is_empty() {
            continue;
        }
        if pat == "<local>" {
            if !host_lower.contains('.') || host_lower == "localhost" {
                return true;
            }
            continue;
        }
        let pat_host = pat
            .strip_prefix("http://")
            .or_else(|| pat.strip_prefix("https://"))
            .unwrap_or(&pat);
        if wildcard_match(pat_host, &host_lower) {
            return true;
        }
    }
    false
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Resolve the mandatory Windows system proxy for `target_url` via native WinHTTP APIs.
/// Ignores all environment proxy variables; returns `Err(DirectForbidden)` if system says DIRECT.
#[cfg(windows)]
pub fn resolve_mandatory_system_proxy(target_url: &str) -> Result<String, ProxyResolutionError> {
    use std::ffi::c_void;
    use windows::{
        Win32::{
            Foundation::{GlobalFree, HGLOBAL},
            Networking::WinHttp::{
                WINHTTP_ACCESS_TYPE_NAMED_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY,
                WINHTTP_AUTOPROXY_AUTO_DETECT, WINHTTP_AUTOPROXY_CONFIG_URL,
                WINHTTP_AUTOPROXY_OPTIONS, WINHTTP_AUTO_DETECT_TYPE_DHCP,
                WINHTTP_AUTO_DETECT_TYPE_DNS_A, WINHTTP_CURRENT_USER_IE_PROXY_CONFIG,
                WINHTTP_PROXY_INFO, WinHttpCloseHandle, WinHttpGetIEProxyConfigForCurrentUser,
                WinHttpGetProxyForUrl, WinHttpOpen,
            },
        },
        core::{HSTRING, PCWSTR, PWSTR},
    };

    unsafe fn pwstr_to_string(ptr: PWSTR) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        unsafe { ptr.to_string().ok() }
    }

    unsafe fn free_pwstr(ptr: PWSTR) {
        if !ptr.is_null() {
            let _ = unsafe { GlobalFree(Some(HGLOBAL(ptr.0.cast::<c_void>()))) };
        }
    }

    let parsed = Url::parse(target_url)
        .map_err(|e| ProxyResolutionError::SystemError(format!("invalid url: {e}")))?;
    let host = parsed.host_str().unwrap_or("");
    let is_https = parsed.scheme() == "https";

    let mut ie_cfg = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut ie_cfg) }.map_err(|e| {
        ProxyResolutionError::SystemError(format!("读取 Windows 系统代理失败：{e}"))
    })?;

    let auto_detect = ie_cfg.fAutoDetect.as_bool();
    let auto_config_url = unsafe { pwstr_to_string(ie_cfg.lpszAutoConfigUrl) };
    let static_proxy = unsafe { pwstr_to_string(ie_cfg.lpszProxy) };
    let static_bypass = unsafe { pwstr_to_string(ie_cfg.lpszProxyBypass) };

    unsafe {
        free_pwstr(ie_cfg.lpszAutoConfigUrl);
        free_pwstr(ie_cfg.lpszProxy);
        free_pwstr(ie_cfg.lpszProxyBypass);
    }

    // 1. Try WPAD / PAC first if configured.
    if auto_detect || auto_config_url.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        let ua = HSTRING::from("Mozilla/5.0 Folio/1.0");
        let session = unsafe {
            WinHttpOpen(
                &ua,
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        };
        if !session.is_null() {
            let mut flags = 0u32;
            let mut detect_flags = 0u32;
            if auto_detect {
                flags |= WINHTTP_AUTOPROXY_AUTO_DETECT;
                detect_flags = WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A;
            }
            let pac_h = auto_config_url
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(HSTRING::from);
            if pac_h.is_some() {
                flags |= WINHTTP_AUTOPROXY_CONFIG_URL;
            }
            let mut auto_opts = WINHTTP_AUTOPROXY_OPTIONS {
                dwFlags: flags,
                dwAutoDetectFlags: detect_flags,
                lpszAutoConfigUrl: pac_h.as_ref().map_or(PCWSTR::null(), |h| PCWSTR(h.as_ptr())),
                lpvReserved: std::ptr::null_mut(),
                dwReserved: 0,
                fAutoLogonIfChallenged: true.into(),
            };
            let target_h = HSTRING::from(target_url);
            let mut proxy_info = WINHTTP_PROXY_INFO::default();
            let resolved = unsafe {
                WinHttpGetProxyForUrl(session, &target_h, &mut auto_opts, &mut proxy_info)
            };
            let _ = unsafe { WinHttpCloseHandle(session) };

            if resolved.is_ok() {
                let access = proxy_info.dwAccessType;
                let proxy_str = unsafe { pwstr_to_string(proxy_info.lpszProxy) };
                let bypass_str = unsafe { pwstr_to_string(proxy_info.lpszProxyBypass) };
                unsafe {
                    free_pwstr(proxy_info.lpszProxy);
                    free_pwstr(proxy_info.lpszProxyBypass);
                }
                if access == WINHTTP_ACCESS_TYPE_NAMED_PROXY {
                    if let Some(ref bypass) = bypass_str {
                        if host_matches_bypass(host, bypass) {
                            return Err(ProxyResolutionError::DirectForbidden);
                        }
                    }
                    if let Some(raw) = proxy_str {
                        return parse_windows_proxy_string(&raw, is_https);
                    }
                }
                return Err(ProxyResolutionError::DirectForbidden);
            }
        }
    }

    // 2. Manual static proxy fallback (if configured in Windows Settings).
    if let Some(raw) = static_proxy.filter(|s| !s.trim().is_empty()) {
        if let Some(ref bypass) = static_bypass {
            if host_matches_bypass(host, bypass) {
                return Err(ProxyResolutionError::DirectForbidden);
            }
        }
        return parse_windows_proxy_string(&raw, is_https);
    }

    Err(ProxyResolutionError::DirectForbidden)
}

#[cfg(not(windows))]
pub fn resolve_mandatory_system_proxy(_target_url: &str) -> Result<String, ProxyResolutionError> {
    Err(ProxyResolutionError::DirectForbidden)
}

#[cfg(windows)]
pub fn send_request(
    req: &HttpRequest<'_>,
    cancel: &AtomicBool,
) -> Result<HttpResponse, HttpError> {
    use std::ffi::c_void;
    use windows::{
        Win32::Networking::WinHttp::{
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NAMED_PROXY,
            WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_DECOMPRESSION_FLAG_DEFLATE,
            WINHTTP_DECOMPRESSION_FLAG_GZIP, WINHTTP_DISABLE_COOKIES,
            WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_DECOMPRESSION,
            WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_URL, WINHTTP_QUERY_CONTENT_TYPE,
            WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle,
            WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
            WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
            WinHttpSetOption, WinHttpSetTimeouts,
        },
        core::{HSTRING, PCWSTR},
    };

    struct Handle(*mut c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    if cancel.load(Ordering::Acquire) {
        return Err(HttpError::Cancelled);
    }

    let parsed = Url::parse(req.url).map_err(|e| HttpError::InvalidUrl(e.to_string()))?;
    let https = match parsed.scheme() {
        "https" => true,
        "http" => false,
        other => {
            return Err(HttpError::InvalidUrl(format!(
                "Unsupported URL scheme: {other}"
            )));
        }
    };
    let host = parsed
        .host_str()
        .ok_or_else(|| HttpError::InvalidUrl("URL missing host".to_owned()))?;
    let port = parsed.port_or_known_default().unwrap_or(if https { 443 } else { 80 });
    let mut path_and_query = parsed.path().to_owned();
    if let Some(q) = parsed.query() {
        path_and_query.push('?');
        path_and_query.push_str(q);
    }

    let (access_type, named_proxy_h) = match &req.proxy {
        ProxyMode::Direct => (WINHTTP_ACCESS_TYPE_NO_PROXY, None),
        ProxyMode::SystemAuto => {
            // Loopback addresses should bypass system proxy (matching NO_PROXY=127.0.0.1).
            if matches!(host, "127.0.0.1" | "localhost" | "::1") {
                (WINHTTP_ACCESS_TYPE_NO_PROXY, None)
            } else {
                (WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None)
            }
        }
        ProxyMode::MandatoryNamed(endpoint) => (
            WINHTTP_ACCESS_TYPE_NAMED_PROXY,
            Some(HSTRING::from(endpoint.as_str())),
        ),
    };

    let ua = HSTRING::from("Mozilla/5.0 Folio/1.0");
    let proxy_ptr = named_proxy_h
        .as_ref()
        .map_or(PCWSTR::null(), |h| PCWSTR(h.as_ptr()));
    let session = unsafe { WinHttpOpen(&ua, access_type, proxy_ptr, PCWSTR::null(), 0) };
    if session.is_null() {
        return Err(HttpError::Connection("Failed to open WinHTTP session".to_owned()));
    }
    let session = Handle(session);

    let host_h = HSTRING::from(host);
    let connect = unsafe { WinHttpConnect(session.0, &host_h, port, 0) };
    if connect.is_null() {
        return Err(HttpError::Connection(format!("Failed to connect to {host}")));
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
        return Err(HttpError::Connection("Failed to open WinHTTP request".to_owned()));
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

    if cancel.load(Ordering::Acquire) {
        return Err(HttpError::Cancelled);
    }

    let started = Instant::now();
    let send_res = unsafe {
        WinHttpSendRequest(
            request.0,
            headers_h.as_deref(),
            body_ptr,
            body_slice.len() as u32,
            body_slice.len() as u32,
            0,
        )
    };
    if let Err(err) = send_res {
        if cancel.load(Ordering::Acquire) {
            return Err(HttpError::Cancelled);
        }
        return Err(classify_winhttp_error(&err, started.elapsed() >= req.timeout));
    }

    if let Err(err) = unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } {
        if cancel.load(Ordering::Acquire) {
            return Err(HttpError::Cancelled);
        }
        return Err(classify_winhttp_error(&err, started.elapsed() >= req.timeout));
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
    .map_err(|e| HttpError::Protocol(format!("Failed to read HTTP status: {e}")))?;

    // Query final URL after redirects.
    let final_url = query_winhttp_option_string(request.0, WINHTTP_OPTION_URL)
        .unwrap_or_else(|| req.url.to_owned());

    // Query Content-Type header.
    let content_type = query_winhttp_header_string(request.0, WINHTTP_QUERY_CONTENT_TYPE)
        .unwrap_or_default();

    let mut body = Vec::new();
    let mut buf = [0u8; 32 * 1024];
    let mut prefix_only = false;

    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(HttpError::Cancelled);
        }
        if started.elapsed() > req.timeout {
            return Err(HttpError::Timeout("HTTP read timed out".to_owned()));
        }
        let mut read = 0u32;
        if let Err(err) = unsafe {
            WinHttpReadData(
                request.0,
                buf.as_mut_ptr().cast::<c_void>(),
                buf.len() as u32,
                &mut read,
            )
        } {
            if cancel.load(Ordering::Acquire) {
                return Err(HttpError::Cancelled);
            }
            return Err(classify_winhttp_error(&err, started.elapsed() >= req.timeout));
        }
        let n = read as usize;
        if n == 0 {
            break;
        }
        if body.len() + n > req.max_response_bytes {
            return Err(HttpError::TooLarge(format!(
                "Response exceeded {} bytes",
                req.max_response_bytes
            )));
        }
        body.extend_from_slice(&buf[..n]);

        if req.prefix_only_for_html && body.len() >= 16 {
            let ct_lower = content_type.to_ascii_lowercase();
            let is_pdf_magic = body.trim_ascii_start().starts_with(b"%PDF-");
            if ct_lower.contains("text/html") && !is_pdf_magic {
                prefix_only = true;
                break;
            }
        }
    }

    Ok(HttpResponse {
        status: status as u16,
        final_url,
        content_type,
        body,
        prefix_only,
    })
}

#[cfg(windows)]
fn classify_winhttp_error(err: &windows::core::Error, elapsed_timeout: bool) -> HttpError {
    // ERROR_WINHTTP_TIMEOUT = 12002
    let code = (err.code().0 as u32) & 0xFFFF;
    if code == 12002 || elapsed_timeout {
        HttpError::Timeout(err.to_string())
    } else if matches!(code, 12152 | 12156) {
        // ERROR_WINHTTP_INVALID_SERVER_RESPONSE / ERROR_WINHTTP_REDIRECT_FAILED
        HttpError::Protocol(err.to_string())
    } else {
        HttpError::Connection(err.to_string())
    }
}

#[cfg(windows)]
fn query_winhttp_option_string(handle: *mut std::ffi::c_void, option: u32) -> Option<String> {
    use windows::Win32::Networking::WinHttp::WinHttpQueryOption;
    let mut len = 0u32;
    let _ = unsafe { WinHttpQueryOption(handle, option, None, &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize / 2) + 1];
    let mut byte_len = (buf.len() * 2) as u32;
    unsafe {
        WinHttpQueryOption(
            handle,
            option,
            Some(buf.as_mut_ptr().cast()),
            &mut byte_len,
        )
    }
    .ok()?;
    let chars = (byte_len as usize) / 2;
    let slice = &buf[..chars.min(buf.len())];
    let trimmed = slice.strip_suffix(&[0]).unwrap_or(slice);
    Some(String::from_utf16_lossy(trimmed))
}

#[cfg(windows)]
fn query_winhttp_header_string(handle: *mut std::ffi::c_void, query: u32) -> Option<String> {
    use windows::{Win32::Networking::WinHttp::WinHttpQueryHeaders, core::PCWSTR};
    let mut len = 0u32;
    let _ = unsafe {
        WinHttpQueryHeaders(
            handle,
            query,
            PCWSTR::null(),
            None,
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize / 2) + 1];
    let mut byte_len = (buf.len() * 2) as u32;
    unsafe {
        WinHttpQueryHeaders(
            handle,
            query,
            PCWSTR::null(),
            Some(buf.as_mut_ptr().cast()),
            &mut byte_len,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    let chars = (byte_len as usize) / 2;
    let slice = &buf[..chars.min(buf.len())];
    let trimmed = slice.strip_suffix(&[0]).unwrap_or(slice);
    Some(String::from_utf16_lossy(trimmed))
}

#[cfg(not(windows))]
pub fn send_request(
    req: &HttpRequest<'_>,
    cancel: &AtomicBool,
) -> Result<HttpResponse, HttpError> {
    if cancel.load(Ordering::Acquire) {
        return Err(HttpError::Cancelled);
    }
    let _ = req;
    Err(HttpError::Connection(
        "Native WinHTTP transport is Windows-only".to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_string_parser_rejects_direct_and_socks_and_prefers_https() {
        assert_eq!(
            parse_windows_proxy_string("DIRECT", true),
            Err(ProxyResolutionError::DirectForbidden)
        );
        assert_eq!(
            parse_windows_proxy_string("DIRECT; PROXY 127.0.0.1:7897", true),
            Err(ProxyResolutionError::DirectForbidden)
        );
        assert_eq!(
            parse_windows_proxy_string("PROXY 127.0.0.1:7897; DIRECT", true).unwrap(),
            "127.0.0.1:7897"
        );
        assert_eq!(
            parse_windows_proxy_string("http=127.0.0.1:8080", true),
            Err(ProxyResolutionError::DirectForbidden)
        );
        assert_eq!(
            parse_windows_proxy_string("http=127.0.0.1:8080;https=127.0.0.1:8443", true).unwrap(),
            "127.0.0.1:8443"
        );
        assert_eq!(
            parse_windows_proxy_string("http://127.0.0.1:7897/", true).unwrap(),
            "127.0.0.1:7897"
        );
        assert!(matches!(
            parse_windows_proxy_string("SOCKS5 127.0.0.1:1080", true),
            Err(ProxyResolutionError::InvalidProxy(_))
        ));
    }

    #[test]
    fn bypass_matcher_handles_wildcards_and_local() {
        assert!(host_matches_bypass("api.exa.ai", "*.exa.ai;localhost"));
        assert!(host_matches_bypass("localhost", "<local>"));
        assert!(!host_matches_bypass("api.exa.ai", "<local>;127.*;*.internal"));
    }
}
