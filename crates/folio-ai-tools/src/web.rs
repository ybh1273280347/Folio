//! Native Rust web search (`exa_search`, `baidu_qianfan_search`) and HTTP/PDF `web_fetch`.
//!
//! Keeps API credentials inside the Rust process, enforces mandatory Windows system proxy
//! routing for Exa (rejecting DIRECT and ignoring env proxy overrides), parses PDFs in-process
//! via `pdf-inspector`, and converts static HTML to Markdown via `html_md`.

use crate::{
    html_md::html_bytes_to_markdown,
    web_http::{
        HttpError, HttpRequest, HttpResponse, ProxyMode, ProxyResolutionError,
        resolve_mandatory_system_proxy, send_request,
    },
};
use chrono::{Duration as ChronoDuration, FixedOffset, Utc};
use pdf_inspector::{PdfOptions, PdfType, process_pdf_with_options};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use url::Url;
use uuid::Uuid;

const SEARCH_TIMEOUT: Duration = Duration::from_secs(25);
const FETCH_TIMEOUT: Duration = Duration::from_secs(35);
const MAX_SEARCH_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_FETCH_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const EXA_PROXY_CACHE_TTL: Duration = Duration::from_secs(30);
const MAX_INLINE_MARKDOWN_CHARS: usize = 30_000;

#[derive(Debug, Clone, Default)]
pub struct WebSettings {
    pub exa_api_key: String,
    pub baidu_qianfan_api_key: String,
    pub artifacts_root: Option<PathBuf>,
}

struct CachedProxy {
    endpoint: String,
    expires_at: Instant,
}

#[derive(Default)]
pub struct WebEngine {
    settings: RwLock<WebSettings>,
    exa_proxy_cache: Mutex<Option<CachedProxy>>,
}

impl WebEngine {
    pub fn new(settings: WebSettings) -> Self {
        Self {
            settings: RwLock::new(settings),
            exa_proxy_cache: Mutex::new(None),
        }
    }

    pub fn update_settings(&self, settings: WebSettings) {
        let mut guard = self.settings.write().expect("web settings write lock");
        // Preserve artifacts_root if not overridden.
        let artifacts_root = settings.artifacts_root.or_else(|| guard.artifacts_root.clone());
        *guard = WebSettings {
            exa_api_key: settings.exa_api_key,
            baidu_qianfan_api_key: settings.baidu_qianfan_api_key,
            artifacts_root,
        };
    }

    pub fn settings_snapshot(&self) -> WebSettings {
        self.settings.read().expect("web settings read lock").clone()
    }

    fn resolve_exa_proxy_cached(
        &self,
        resolver: &dyn Fn(&str) -> Result<String, ProxyResolutionError>,
    ) -> Result<String, WebFailure> {
        let now = Instant::now();
        {
            let guard = self.exa_proxy_cache.lock().expect("exa proxy cache lock");
            if let Some(ref cached) = *guard {
                if now < cached.expires_at {
                    return Ok(cached.endpoint.clone());
                }
            }
        }
        let endpoint = resolver("https://api.exa.ai/search").map_err(|err| match err {
            ProxyResolutionError::DirectForbidden => WebFailure::new(
                "configuration_error",
                "Exa 必须通过系统代理，但系统为该地址返回了直连，请启用系统代理。",
                false,
            ),
            ProxyResolutionError::InvalidProxy(msg) => {
                WebFailure::new("configuration_error", msg, false)
            }
            ProxyResolutionError::SystemError(_) => WebFailure::new(
                "proxy_error",
                "读取 Windows 系统代理失败，请检查系统代理设置。",
                true,
            ),
        })?;
        let mut guard = self.exa_proxy_cache.lock().expect("exa proxy cache lock");
        *guard = Some(CachedProxy {
            endpoint: endpoint.clone(),
            expires_at: now + EXA_PROXY_CACHE_TTL,
        });
        Ok(endpoint)
    }

    pub fn dispatch(&self, operation: &str, params: Value, cancel: &AtomicBool) -> Value {
        if cancel.load(Ordering::Acquire) {
            return cancelled_web_result();
        }
        let settings = self.settings_snapshot();
        match operation {
            "exa_search" => match self.execute_exa_search(
                &params,
                &settings,
                cancel,
                &resolve_mandatory_system_proxy,
                &send_request,
            ) {
                Ok(v) => v,
                Err(f) => f.into_value(),
            },
            "baidu_qianfan_search" => match execute_baidu_search(&params, &settings, cancel, &send_request) {
                Ok(v) => v,
                Err(f) => f.into_value(),
            },
            "web_fetch" => {
                let artifacts_dir = settings
                    .artifacts_root
                    .unwrap_or_else(|| std::env::temp_dir().join("folio-ai-artifacts"));
                match execute_web_fetch(&params, &artifacts_dir, cancel, &send_request) {
                    Ok(v) => v,
                    Err(f) => f.into_value(),
                }
            }
            other => WebFailure::new(
                "invalid_request",
                format!("Unsupported native_web operation: {other}"),
                false,
            )
            .into_value(),
        }
    }

    pub fn execute_exa_search(
        &self,
        params: &Value,
        settings: &WebSettings,
        cancel: &AtomicBool,
        proxy_resolver: &dyn Fn(&str) -> Result<String, ProxyResolutionError>,
        transport: &dyn Fn(&HttpRequest<'_>, &AtomicBool) -> Result<HttpResponse, HttpError>,
    ) -> Result<Value, WebFailure> {
        if cancel.load(Ordering::Acquire) {
            return Err(WebFailure::cancelled());
        }
        if settings.exa_api_key.trim().is_empty() {
            return Err(WebFailure::new("configuration_error", "Exa 未配置 API Key。", false));
        }
        let query = params
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if query.is_empty() {
            return Err(WebFailure::new("invalid_request", "query 不能为空白。", false));
        }
        let max_results = params
            .get("max_results")
            .and_then(Value::as_u64)
            .unwrap_or(10)
            .clamp(1, 20) as usize;
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("web");

        let proxy_endpoint = self.resolve_exa_proxy_cached(proxy_resolver)?;
        if cancel.load(Ordering::Acquire) {
            return Err(WebFailure::cancelled());
        }

        let focus = params
            .get("focus")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let highlights = match focus {
            Some(f) => json!({ "query": f }),
            None => Value::Bool(true),
        };
        let mut body = json!({
            "query": query,
            "type": "auto",
            "numResults": max_results,
            "contents": {
                "highlights": highlights,
                "text": false,
                "summary": false,
            }
        });
        if mode == "academic" {
            body["category"] = json!("research paper");
        }
        if let Some(domains) = string_array(params.get("include_domains")) {
            if !domains.is_empty() {
                body["includeDomains"] = json!(domains);
            }
        }
        if let Some(domains) = string_array(params.get("exclude_domains")) {
            if !domains.is_empty() {
                body["excludeDomains"] = json!(domains);
            }
        }
        if let Some(recency) = params.get("recency").and_then(Value::as_str) {
            let days = match recency {
                "day" => Some(1i64),
                "week" => Some(7),
                "month" => Some(30),
                "year" => Some(365),
                _ => None,
            };
            if let Some(d) = days {
                let start = Utc::now() - ChronoDuration::days(d);
                body["startPublishedDate"] = json!(start.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
            }
        }

        let data = post_json(
            "https://api.exa.ai/search",
            &[("x-api-key", settings.exa_api_key.as_str())],
            &body,
            ProxyMode::MandatoryNamed(proxy_endpoint),
            cancel,
            transport,
        )?;

        let Some(results) = data.get("results").and_then(Value::as_array) else {
            return Err(WebFailure::new(
                "invalid_response",
                "Exa 响应缺少 results 数组。",
                false,
            ));
        };

        let candidates: Vec<Value> = results
            .iter()
            .map(|item| {
                let mut obj = serde_json::Map::new();
                if let Some(v) = item.get("title") {
                    obj.insert("title".into(), v.clone());
                }
                if let Some(v) = item.get("url") {
                    obj.insert("url".into(), v.clone());
                }
                if let Some(v) = item.get("publishedDate") {
                    obj.insert("published_date".into(), v.clone());
                }
                let evidences = item
                    .get("highlights")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                obj.insert("evidences".into(), evidences);
                let mut meta = serde_json::Map::new();
                if let Some(v) = item.get("author") {
                    meta.insert("author".into(), v.clone());
                }
                if let Some(v) = item.get("highlightScores") {
                    meta.insert("highlight_scores".into(), v.clone());
                }
                if let Some(v) = item.get("entities") {
                    meta.insert("entities".into(), v.clone());
                }
                obj.insert("metadata".into(), Value::Object(meta));
                Value::Object(obj)
            })
            .collect();

        Ok(format_search_result("exa", query, mode, candidates, max_results))
    }
}

pub fn execute_baidu_search(
    params: &Value,
    settings: &WebSettings,
    cancel: &AtomicBool,
    transport: &dyn Fn(&HttpRequest<'_>, &AtomicBool) -> Result<HttpResponse, HttpError>,
) -> Result<Value, WebFailure> {
    if cancel.load(Ordering::Acquire) {
        return Err(WebFailure::cancelled());
    }
    if settings.baidu_qianfan_api_key.trim().is_empty() {
        return Err(WebFailure::new("configuration_error", "百度千帆未配置 API Key。", false));
    }
    let query = params
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if query.is_empty() {
        return Err(WebFailure::new("invalid_request", "query 不能为空白。", false));
    }
    let max_results = params
        .get("max_results")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .clamp(1, 20) as usize;

    let mut payload = json!({
        "messages": [{ "role": "user", "content": query }],
        "search_source": "baidu_search_v2",
        "resource_type_filter": [{ "type": "web", "top_k": max_results }],
    });

    let mut search_filter = serde_json::Map::new();
    if let Some(domains) = string_array(params.get("include_domains")) {
        if !domains.is_empty() {
            search_filter.insert("match".into(), json!({ "site": domains }));
        }
    }
    if let Some(recency) = params.get("recency").and_then(Value::as_str) {
        if recency == "day" {
            let beijing = FixedOffset::east_opt(8 * 3600).unwrap();
            let today = Utc::now().with_timezone(&beijing).format("%Y-%m-%d").to_string();
            search_filter.insert(
                "range".into(),
                json!({ "page_time": { "gte": today, "lte": today } }),
            );
        } else if !recency.is_empty() {
            payload["search_recency_filter"] = json!(recency);
        }
    }
    if !search_filter.is_empty() {
        payload["search_filter"] = Value::Object(search_filter);
    }

    let auth = format!("Bearer {}", settings.baidu_qianfan_api_key);
    let data = post_json(
        "https://qianfan.baidubce.com/v2/ai_search/web_search",
        &[("X-Appbuilder-Authorization", auth.as_str())],
        &payload,
        ProxyMode::SystemAuto,
        cancel,
        transport,
    )?;

    let Some(refs) = data.get("references").and_then(Value::as_array) else {
        return Err(WebFailure::new(
            "invalid_response",
            "百度千帆响应缺少 references 数组。",
            false,
        ));
    };

    let candidates: Vec<Value> = refs
        .iter()
        .map(|item| {
            let mut obj = serde_json::Map::new();
            if let Some(v) = item.get("title") {
                obj.insert("title".into(), v.clone());
            }
            if let Some(v) = item.get("url") {
                obj.insert("url".into(), v.clone());
            }
            if let Some(v) = item.get("date") {
                obj.insert("published_date".into(), v.clone());
            }
            let evidence = item
                .get("markdown_content")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| item.get("content").and_then(Value::as_str).filter(|s| !s.is_empty()))
                .or_else(|| item.get("snippet").and_then(Value::as_str).filter(|s| !s.is_empty()));
            let evidences = match evidence {
                Some(e) => json!([e]),
                None => json!([]),
            };
            obj.insert("evidences".into(), evidences);
            let mut meta = serde_json::Map::new();
            if let Some(v) = item.get("authority_score") {
                meta.insert("authority_score".into(), v.clone());
            }
            if let Some(v) = item.get("rerank_score") {
                meta.insert("rerank_score".into(), v.clone());
            }
            if let Some(v) = item.get("aladdin") {
                meta.insert("aladdin".into(), v.clone());
            }
            obj.insert("metadata".into(), Value::Object(meta));
            Value::Object(obj)
        })
        .collect();

    Ok(format_search_result(
        "baidu_qianfan",
        query,
        "web",
        candidates,
        max_results,
    ))
}

pub fn parse_selected_pages(value: Option<&str>) -> Result<Option<Vec<u32>>, WebFailure> {
    let Some(raw) = value.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let mut pages = BTreeSet::new();
    for item in raw.split(',') {
        let bounds: Vec<&str> = item.trim().split('-').collect();
        if bounds.is_empty() || bounds.len() > 2 {
            return Err(WebFailure::new(
                "invalid_request",
                "页码必须是从 1 开始的数字或范围",
                false,
            ));
        }
        let start: u32 = bounds[0].trim().parse().map_err(|_| {
            WebFailure::new("invalid_request", "页码必须是从 1 开始的数字或范围", false)
        })?;
        let end: u32 = bounds[bounds.len() - 1].trim().parse().map_err(|_| {
            WebFailure::new("invalid_request", "页码必须是从 1 开始的数字或范围", false)
        })?;
        if start < 1 || end < start {
            return Err(WebFailure::new(
                "invalid_request",
                "页码必须是从 1 开始的数字或范围",
                false,
            ));
        }
        for p in start..=end {
            pages.insert(p);
        }
    }
    Ok(Some(pages.into_iter().collect()))
}

fn pdf_type_str(pdf_type: &PdfType) -> &'static str {
    match pdf_type {
        PdfType::TextBased => "text_based",
        PdfType::Scanned => "scanned",
        PdfType::ImageBased => "image_based",
        PdfType::Mixed => "mixed",
    }
}

pub fn execute_web_fetch(
    params: &Value,
    artifacts_root: &Path,
    cancel: &AtomicBool,
    transport: &dyn Fn(&HttpRequest<'_>, &AtomicBool) -> Result<HttpResponse, HttpError>,
) -> Result<Value, WebFailure> {
    if cancel.load(Ordering::Acquire) {
        return Err(WebFailure::cancelled());
    }
    let raw_url = params
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let parsed_url = Url::parse(raw_url)
        .map_err(|_| WebFailure::new("invalid_request", "web_fetch 只接受 HTTP(S) URL", false))?;
    if !matches!(parsed_url.scheme(), "http" | "https") {
        return Err(WebFailure::new(
            "invalid_request",
            "web_fetch 只接受 HTTP(S) URL",
            false,
        ));
    }

    let mode = params
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("http");
    let pages = parse_selected_pages(params.get("pages").and_then(Value::as_str))?;

    let req = HttpRequest {
        method: "GET",
        url: raw_url,
        headers: &[("User-Agent", "Mozilla/5.0 Folio/1.0")],
        body: None,
        proxy: ProxyMode::SystemAuto,
        timeout: FETCH_TIMEOUT,
        max_response_bytes: MAX_FETCH_RESPONSE_BYTES,
        prefix_only_for_html: mode == "dynamic",
    };

    let response = transport(&req, cancel).map_err(|err| match err {
        HttpError::Cancelled => WebFailure::cancelled(),
        HttpError::Timeout(_) => WebFailure::new("timeout", "连接或读取网页超时。", true),
        HttpError::Connection(_) => WebFailure::new(
            "connection_error",
            "无法连接网页，请检查网络、代理、DNS 或证书。",
            true,
        ),
        HttpError::InvalidUrl(msg) => WebFailure::new("invalid_request", msg, false),
        HttpError::Protocol(_) => WebFailure::new(
            "invalid_response",
            "网页响应协议异常或重定向次数过多。",
            false,
        ),
        HttpError::TooLarge(_) => {
            WebFailure::new("invalid_response", "网页响应体积超过限制。", false)
        }
    })?;

    if response.status < 200 || response.status >= 300 {
        let status = response.status;
        let kind = http_status_error_type(status);
        return Err(WebFailure::with_http_status(
            kind,
            format!("网页返回 HTTP {status}。"),
            status == 429 || status >= 500,
            status,
        ));
    }

    let ct_lower = response.content_type.to_ascii_lowercase();
    let final_url_parsed = Url::parse(&response.final_url).ok();
    let path_is_pdf = final_url_parsed
        .as_ref()
        .is_some_and(|u| u.path().to_ascii_lowercase().ends_with(".pdf"));
    let ct_base = ct_lower.split(';').next().unwrap_or("").trim();
    let pdf_download =
        path_is_pdf && (ct_base.is_empty() || ct_base == "application/octet-stream");
    let is_pdf = response.body.trim_ascii_start().starts_with(b"%PDF-")
        || ct_lower.contains("application/pdf")
        || pdf_download;

    if mode == "dynamic" && !is_pdf {
        // Hand off non-PDF dynamic pages to Python Patchright/Scrapling with the resolved URL.
        return Ok(json!({
            "status": "dynamic_required",
            "url": response.final_url,
        }));
    }

    let output_dir = match params.get("outputDir").and_then(Value::as_str) {
        Some(dir) if !dir.trim().is_empty() => PathBuf::from(dir),
        _ => artifacts_root.join(Uuid::new_v4().to_string()),
    };
    fs::create_dir_all(&output_dir).map_err(|e| {
        WebFailure::new(
            "file_error",
            format!("读写抓取产物失败（{}）。", e.kind()),
            false,
        )
    })?;

    let mut result = serde_json::Map::new();
    result.insert("url".into(), json!(response.final_url));
    result.insert("title".into(), json!(""));
    result.insert("needs_ocr_pages".into(), json!([]));

    let markdown = if is_pdf {
        let pdf_path = output_dir.join("source.pdf");
        fs::write(&pdf_path, &response.body).map_err(|e| {
            WebFailure::new(
                "file_error",
                format!("读写抓取产物失败（{}）。", e.kind()),
                false,
            )
        })?;
        let resolved_pdf = dunce::canonicalize(&pdf_path).unwrap_or(pdf_path.clone());
        let resolved_pdf_str = resolved_pdf.to_string_lossy().into_owned();

        let mut opts = PdfOptions::new();
        if let Some(page_list) = pages {
            opts = opts.pages(page_list);
        }
        let extracted = process_pdf_with_options(&pdf_path, opts).map_err(|err| {
            let first_line = err.to_string();
            let short: String = first_line
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(200)
                .collect();
            let mut f = WebFailure::new("parse_error", format!("PDF 转换失败：{short}"), false);
            f.extra
                .insert("pdf_path".into(), Value::String(resolved_pdf_str.clone()));
            f
        })?;

        let md = extracted.markdown.unwrap_or_default();
        result.insert("kind".into(), json!("pdf"));
        result.insert("pdf_path".into(), json!(resolved_pdf_str));
        result.insert("pdf_type".into(), json!(pdf_type_str(&extracted.pdf_type)));
        result.insert("page_count".into(), json!(extracted.page_count));
        result.insert("title".into(), json!(extracted.title.unwrap_or_default()));
        if !extracted.pages_needing_ocr.is_empty() {
            result.insert(
                "next_step".into(),
                json!("将 pdf_path 传给 folio_ocr_parse 的 source，或渲染指定页面读图。"),
            );
        }
        result.insert("needs_ocr_pages".into(), json!(extracted.pages_needing_ocr));
        md
    } else {
        let extracted = html_bytes_to_markdown(&response.body, &response.content_type, &response.final_url);
        result.insert("kind".into(), json!("html"));
        result.insert("title".into(), json!(extracted.title));
        extracted.markdown
    };

    let markdown_path = output_dir.join("content.md");
    fs::write(&markdown_path, markdown.as_bytes()).map_err(|e| {
        WebFailure::new(
            "file_error",
            format!("读写抓取产物失败（{}）。", e.kind()),
            false,
        )
    })?;
    let resolved_md = dunce::canonicalize(&markdown_path).unwrap_or(markdown_path);

    let has_ocr = result
        .get("needs_ocr_pages")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    let status = if !markdown.trim().is_empty() || has_ocr {
        "ok"
    } else {
        "empty"
    };
    let char_count = markdown.chars().count();
    let truncated = char_count > MAX_INLINE_MARKDOWN_CHARS;
    let inline_md: String = if truncated {
        markdown.chars().take(MAX_INLINE_MARKDOWN_CHARS).collect()
    } else {
        markdown
    };

    result.insert("status".into(), json!(status));
    result.insert("markdown".into(), json!(inline_md));
    result.insert("truncated".into(), json!(truncated));
    result.insert(
        "markdown_path".into(),
        json!(resolved_md.to_string_lossy().into_owned()),
    );
    Ok(Value::Object(result))
}

#[derive(Debug, Clone)]
pub struct WebFailure {
    pub status: &'static str,
    pub kind: &'static str,
    pub message: String,
    pub retryable: bool,
    pub http_status: Option<u16>,
    pub extra: serde_json::Map<String, Value>,
}

impl WebFailure {
    pub fn new(kind: &'static str, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            status: "error",
            kind,
            message: message.into(),
            retryable,
            http_status: None,
            extra: serde_json::Map::new(),
        }
    }

    pub fn with_http_status(
        kind: &'static str,
        message: impl Into<String>,
        retryable: bool,
        http_status: u16,
    ) -> Self {
        Self {
            status: "error",
            kind,
            message: message.into(),
            retryable,
            http_status: Some(http_status),
            extra: serde_json::Map::new(),
        }
    }

    pub fn cancelled() -> Self {
        Self {
            status: "cancelled",
            kind: "cancelled",
            message: "工具调用已取消。".to_owned(),
            retryable: false,
            http_status: None,
            extra: serde_json::Map::new(),
        }
    }

    pub fn into_value(self) -> Value {
        let mut err = serde_json::Map::new();
        err.insert("type".into(), json!(self.kind));
        err.insert("message".into(), json!(self.message));
        err.insert("retryable".into(), json!(self.retryable));
        if let Some(code) = self.http_status {
            err.insert("http_status".into(), json!(code));
        }
        for (k, v) in self.extra {
            err.insert(k, v);
        }
        json!({
            "status": self.status,
            "error": Value::Object(err),
        })
    }
}

pub fn cancelled_web_result() -> Value {
    WebFailure::cancelled().into_value()
}

fn http_status_error_type(status: u16) -> &'static str {
    match status {
        401 => "authentication_error",
        402 => "quota_exceeded",
        403 => "permission_denied",
        429 => "rate_limited",
        s if s >= 500 => "remote_error",
        _ => "invalid_request",
    }
}

fn string_array(val: Option<&Value>) -> Option<Vec<String>> {
    let arr = val?.as_array()?;
    let out: Vec<String> = arr
        .iter()
        .filter_map(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    Some(out)
}

fn post_json(
    url: &str,
    extra_headers: &[(&str, &str)],
    body: &Value,
    proxy: ProxyMode,
    cancel: &AtomicBool,
    transport: &dyn Fn(&HttpRequest<'_>, &AtomicBool) -> Result<HttpResponse, HttpError>,
) -> Result<Value, WebFailure> {
    let body_bytes = serde_json::to_vec(body)
        .map_err(|e| WebFailure::new("invalid_request", e.to_string(), false))?;
    let mut headers = Vec::with_capacity(extra_headers.len() + 1);
    headers.push(("Content-Type", "application/json"));
    headers.extend_from_slice(extra_headers);

    let req = HttpRequest {
        method: "POST",
        url,
        headers: &headers,
        body: Some(&body_bytes),
        proxy,
        timeout: SEARCH_TIMEOUT,
        max_response_bytes: MAX_SEARCH_RESPONSE_BYTES,
        prefix_only_for_html: false,
    };

    let resp = transport(&req, cancel).map_err(|err| match err {
        HttpError::Cancelled => WebFailure::cancelled(),
        HttpError::Timeout(_) => WebFailure::new("timeout", "连接或读取搜索服务超时。", true),
        HttpError::Connection(_) | HttpError::Protocol(_) => WebFailure::new(
            "connection_error",
            "无法连接搜索服务，请检查网络、代理或 DNS。",
            true,
        ),
        HttpError::InvalidUrl(m) => WebFailure::new("invalid_request", m, false),
        HttpError::TooLarge(_) => {
            WebFailure::new("invalid_response", "搜索服务返回的内容超出大小限制。", false)
        }
    })?;

    if resp.status < 200 || resp.status >= 300 {
        let host = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_else(|| "remote".to_owned());
        let kind = http_status_error_type(resp.status);
        return Err(WebFailure::with_http_status(
            kind,
            format!("{host} 返回 HTTP {}（{kind}）。", resp.status),
            resp.status == 429 || resp.status >= 500,
            resp.status,
        ));
    }

    serde_json::from_slice(&resp.body).map_err(|_| {
        WebFailure::new(
            "invalid_response",
            "搜索服务返回的内容不是有效 JSON。",
            false,
        )
    })
}

fn format_search_result(
    provider: &str,
    query: &str,
    mode: &str,
    candidates: Vec<Value>,
    max_results: usize,
) -> Value {
    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    for cand in candidates {
        if let Some(url) = cand.get("url").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            if !seen.insert(url.to_owned()) {
                continue;
            }
        }
        unique.push(cand);
        if unique.len() >= max_results {
            break;
        }
    }
    let is_empty = unique.is_empty();
    let mut obj = json!({
        "status": if is_empty { "empty" } else { "ok" },
        "provider": provider,
        "query": query,
        "mode": mode,
        "candidates": unique,
    });
    if is_empty {
        obj["notice"] = json!("没有找到结果。可调整查询，或尝试另一个搜索工具；请保留所需的来源和学术范围约束。");
    }
    obj
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc, Mutex as StdMutex,
            atomic::AtomicUsize,
        },
    };
    use tempfile::tempdir;

    #[test]
    fn exa_rejects_direct_without_making_any_network_request() {
        let engine = WebEngine::new(WebSettings {
            exa_api_key: "secret-key".into(),
            ..Default::default()
        });
        let calls = AtomicUsize::new(0);
        let res = engine
            .execute_exa_search(
                &json!({ "query": "测试" }),
                &engine.settings_snapshot(),
                &AtomicBool::new(false),
                &|_| Err(ProxyResolutionError::DirectForbidden),
                &|_, _| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    unreachable!("direct request must never fire");
                },
            )
            .unwrap_err()
            .into_value();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(res["status"], "error");
        assert_eq!(res["error"]["type"], "configuration_error");
        assert!(!res.to_string().contains("secret-key"));
    }

    #[test]
    fn exa_reuses_mandatory_proxy_within_ttl_and_deduplicates_results() {
        let engine = WebEngine::new(WebSettings {
            exa_api_key: "exa-secret".into(),
            ..Default::default()
        });
        let proxy_calls = AtomicUsize::new(0);
        let seen_proxies = StdMutex::new(Vec::new());

        let resolver = |_: &str| {
            proxy_calls.fetch_add(1, Ordering::SeqCst);
            Ok("127.0.0.1:7897".to_owned())
        };
        let transport = |req: &HttpRequest<'_>, _: &AtomicBool| {
            seen_proxies.lock().unwrap().push(req.proxy.clone());
            Ok(HttpResponse {
                status: 200,
                final_url: req.url.to_owned(),
                content_type: "application/json".into(),
                body: serde_json::to_vec(&json!({
                    "results": [
                        { "title": "A", "url": "https://example.com/1", "highlights": ["ev1"] },
                        { "title": "Dup", "url": "https://example.com/1", "highlights": ["ev2"] },
                        { "title": "NoUrl1", "highlights": ["ev3"] },
                        { "title": "NoUrl2", "highlights": ["ev4"] }
                    ]
                }))
                .unwrap(),
                prefix_only: false,
            })
        };

        let r1 = engine
            .execute_exa_search(
                &json!({ "query": "first", "mode": "academic", "focus": "method" }),
                &engine.settings_snapshot(),
                &AtomicBool::new(false),
                &resolver,
                &transport,
            )
            .unwrap();
        let r2 = engine
            .execute_exa_search(
                &json!({ "query": "second" }),
                &engine.settings_snapshot(),
                &AtomicBool::new(false),
                &resolver,
                &transport,
            )
            .unwrap();

        assert_eq!(proxy_calls.load(Ordering::SeqCst), 1);
        assert_eq!(r1["candidates"].as_array().unwrap().len(), 3);
        assert_eq!(r2["status"], "ok");
        let proxies = seen_proxies.lock().unwrap();
        assert_eq!(proxies[0], ProxyMode::MandatoryNamed("127.0.0.1:7897".into()));
        assert_eq!(proxies[1], ProxyMode::MandatoryNamed("127.0.0.1:7897".into()));
        assert!(!r1.to_string().contains("exa-secret"));
    }

    #[cfg(windows)]
    #[test]
    fn exa_real_winhttp_routes_connect_through_local_proxy_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let observed = Arc::new(StdMutex::new(Vec::<String>::new()));
        let obs_clone = Arc::clone(&observed);

        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                if let Ok(n) = stream.read(&mut buf) {
                    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let first_line = req.lines().next().unwrap_or("").to_owned();
                    obs_clone.lock().unwrap().push(first_line);
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                );
            }
        });

        let engine = WebEngine::new(WebSettings {
            exa_api_key: "key".into(),
            ..Default::default()
        });
        let proxy_addr = format!("127.0.0.1:{port}");
        let err = engine
            .execute_exa_search(
                &json!({ "query": "test" }),
                &engine.settings_snapshot(),
                &AtomicBool::new(false),
                &|_| Ok(proxy_addr.clone()),
                &send_request,
            )
            .unwrap_err()
            .into_value();

        let _ = server.join();
        let lines = observed.lock().unwrap();
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].starts_with("CONNECT api.exa.ai:443"),
            "unexpected proxy request: {}",
            lines[0]
        );
        assert!(
            matches!(
                err["error"]["type"].as_str(),
                Some("connection_error" | "remote_error")
            ),
            "unexpected error: {err}"
        );
        assert_eq!(err["error"]["retryable"], true);
    }

    #[test]
    fn baidu_preserves_site_beijing_day_and_metadata() {
        let settings = WebSettings {
            baidu_qianfan_api_key: "baidu-secret".into(),
            ..Default::default()
        };
        let captured = StdMutex::new(None::<Value>);
        let res = execute_baidu_search(
            &json!({ "query": "查询", "recency": "day", "include_domains": ["Example.com"] }),
            &settings,
            &AtomicBool::new(false),
            &|req, _| {
                *captured.lock().unwrap() = Some(serde_json::from_slice(req.body.unwrap()).unwrap());
                Ok(HttpResponse {
                    status: 200,
                    final_url: req.url.to_owned(),
                    content_type: "application/json".into(),
                    body: serde_json::to_vec(&json!({
                        "references": [{
                            "title": "来源",
                            "url": "https://example.com",
                            "date": "2026-12-30",
                            "markdown_content": "Markdown 证据",
                            "authority_score": 0,
                            "rerank_score": 0.9,
                            "aladdin": { "type": "news" }
                        }]
                    }))
                    .unwrap(),
                    prefix_only: false,
                })
            },
        )
        .unwrap();

        let sent = captured.lock().unwrap().clone().unwrap();
        assert_eq!(sent["search_filter"]["match"]["site"], json!(["example.com"]));
        assert!(sent["search_filter"]["range"]["page_time"]["gte"].is_string());
        assert_eq!(res["provider"], "baidu_qianfan");
        assert_eq!(res["candidates"][0]["evidences"], json!(["Markdown 证据"]));
        assert_eq!(res["candidates"][0]["metadata"]["rerank_score"], json!(0.9));
        assert!(!res.to_string().contains("baidu-secret"));
    }

    #[cfg(windows)]
    #[test]
    fn web_fetch_downloads_and_extracts_html_pdf_and_dynamic_handoff() {
        let pdf_bytes = fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/annotations.pdf"),
        )
        .unwrap();
        let pdf_for_server = pdf_bytes.clone();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req.split_whitespace().nth(1).unwrap_or("/");
                if path == "/download" {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        pdf_for_server.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(&pdf_for_server);
                } else {
                    let body = b"<html><head><title>Folio</title></head><body><main><article><h1>Folio benchmark</h1><p>Local document.</p></article></main></body></html>";
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                }
            }
        });

        let artifacts = tempdir().unwrap();

        // 1. Static HTML
        let html_res = execute_web_fetch(
            &json!({ "url": format!("http://127.0.0.1:{port}/article"), "mode": "http" }),
            artifacts.path(),
            &AtomicBool::new(false),
            &send_request,
        )
        .unwrap();
        assert_eq!(html_res["status"], "ok");
        assert_eq!(html_res["kind"], "html");
        assert_eq!(html_res["title"], "Folio");
        assert!(html_res["markdown"].as_str().unwrap().contains("Folio benchmark"));
        assert!(Path::new(html_res["markdown_path"].as_str().unwrap()).is_file());

        // 2. Extension-less PDF
        let pdf_res = execute_web_fetch(
            &json!({ "url": format!("http://127.0.0.1:{port}/download"), "mode": "http" }),
            artifacts.path(),
            &AtomicBool::new(false),
            &send_request,
        )
        .unwrap();
        assert_eq!(pdf_res["status"], "ok");
        assert_eq!(pdf_res["kind"], "pdf");
        assert_eq!(pdf_res["pdf_type"], "text_based");
        assert_eq!(pdf_res["page_count"], 2);
        assert_eq!(pdf_res["needs_ocr_pages"], json!([1, 2]));
        assert_eq!(
            fs::read(pdf_res["pdf_path"].as_str().unwrap()).unwrap(),
            pdf_bytes
        );

        // 3. Dynamic HTML returns dynamic_required handoff cleanly
        let dyn_res = execute_web_fetch(
            &json!({ "url": format!("http://127.0.0.1:{port}/article"), "mode": "dynamic" }),
            artifacts.path(),
            &AtomicBool::new(false),
            &send_request,
        )
        .unwrap();
        assert_eq!(dyn_res["status"], "dynamic_required");

        let _ = server.join();
    }
}
