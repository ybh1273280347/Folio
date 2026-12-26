//! Optional `texlab` Language Server Protocol (LSP) client pool.
//!
//! Adapted from Lattice (`src-tauri/lattice-core/src/texlab.rs`, Apache-2.0).
//! Gracefully returns `Ok(None)` / empty results when `texlab` is not installed.

use crate::tex_env;
use crate::{Diagnostic, DiagnosticLevel};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const REQUEST_TIMEOUT: Duration = Duration::from_millis(1200);
static TEXLAB_AVAILABLE: OnceLock<bool> = OnceLock::new();

#[derive(Clone, Debug)]
pub struct TexlabCompletion {
    pub label: String,
    pub insert_text: Option<String>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TexlabLocation {
    pub path: String,
    /// 1-based line number.
    pub line: u32,
}

#[derive(Default)]
pub struct TexlabPool {
    session: Option<Session>,
}

impl TexlabPool {
    pub fn available() -> bool {
        *TEXLAB_AVAILABLE.get_or_init(|| tex_env::available("texlab"))
    }

    pub fn shutdown(&mut self) {
        self.session = None;
    }

    /// Sync document text and return the latest published diagnostics for `rel_path` (if any).
    pub fn sync_document(
        &mut self,
        project_root: &Path,
        rel_path: &str,
        text: &str,
    ) -> Result<Vec<Diagnostic>, String> {
        if !Self::available() || !rel_path.to_ascii_lowercase().ends_with(".tex") {
            return Ok(Vec::new());
        }
        let session = self.session_for(project_root)?;
        let abs = project_root.join(rel_path);
        session.sync_file(&abs, rel_path, text)?;
        // Drain any immediately published diagnostics (non-blocking brief wait).
        Ok(session.take_diagnostics(rel_path))
    }

    pub fn completion(
        &mut self,
        project_root: &Path,
        rel_path: &str,
        text: &str,
        line_0based: u32,
        character_0based: u32,
    ) -> Result<Vec<TexlabCompletion>, String> {
        if !Self::available() || !rel_path.to_ascii_lowercase().ends_with(".tex") {
            return Ok(Vec::new());
        }
        let session = self.session_for(project_root)?;
        let abs = project_root.join(rel_path);
        let uri = session.sync_file(&abs, rel_path, text)?;
        let result = session.request(
            "textDocument/completion",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": line_0based, "character": character_0based }
            }),
        )?;
        let items = match result {
            Some(Value::Array(arr)) => arr,
            Some(Value::Object(mut obj)) => obj
                .remove("items")
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        Ok(items
            .into_iter()
            .filter_map(|item| {
                let label = item.get("label")?.as_str()?.to_string();
                let insert_text = item
                    .get("insertText")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let detail = item
                    .get("detail")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                Some(TexlabCompletion {
                    label,
                    insert_text,
                    detail,
                })
            })
            .collect())
    }

    pub fn hover(
        &mut self,
        project_root: &Path,
        rel_path: &str,
        text: &str,
        line_0based: u32,
        character_0based: u32,
    ) -> Result<Option<String>, String> {
        if !Self::available() || !rel_path.to_ascii_lowercase().ends_with(".tex") {
            return Ok(None);
        }
        let session = self.session_for(project_root)?;
        let abs = project_root.join(rel_path);
        let uri = session.sync_file(&abs, rel_path, text)?;
        let result = session.request(
            "textDocument/hover",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": line_0based, "character": character_0based }
            }),
        )?;
        let Some(contents) = result.and_then(|mut v| v.get_mut("contents").map(Value::take)) else {
            return Ok(None);
        };
        let text = match contents {
            Value::String(s) => s,
            Value::Object(obj) => obj
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            Value::Array(arr) => arr
                .into_iter()
                .filter_map(|v| match v {
                    Value::String(s) => Some(s),
                    Value::Object(obj) => obj.get("value").and_then(Value::as_str).map(str::to_string),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n\n"),
            _ => String::new(),
        };
        Ok((!text.trim().is_empty()).then_some(text))
    }

    pub fn definition(
        &mut self,
        project_root: &Path,
        rel_path: &str,
        text: &str,
        line_0based: u32,
        character_0based: u32,
    ) -> Result<Option<TexlabLocation>, String> {
        if !Self::available() || !rel_path.to_ascii_lowercase().ends_with(".tex") {
            return Ok(None);
        }
        let session = self.session_for(project_root)?;
        let abs = project_root.join(rel_path);
        let uri = session.sync_file(&abs, rel_path, text)?;
        let result = session.request(
            "textDocument/definition",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": line_0based, "character": character_0based }
            }),
        )?;
        let loc = match result {
            Some(Value::Array(arr)) => arr.into_iter().next(),
            Some(Value::Object(obj)) => Some(Value::Object(obj)),
            _ => None,
        };
        let Some(loc) = loc else {
            return Ok(None);
        };
        Ok(parse_texlab_location(project_root, &loc))
    }

    fn session_for(&mut self, project_root: &Path) -> Result<&mut Session, String> {
        let canon = std::fs::canonicalize(project_root).unwrap_or_else(|_| project_root.to_path_buf());
        if self.session.as_ref().is_some_and(|s| s.root != canon) {
            self.shutdown();
        }
        if self.session.is_none() {
            self.session = Some(Session::start(project_root, canon)?);
        }
        Ok(self.session.as_mut().unwrap())
    }
}

struct Session {
    root: PathBuf,
    child: Child,
    stdin: Arc<Mutex<ChildStdin>>,
    responses: mpsc::Receiver<Value>,
    latest_diagnostics: Arc<Mutex<std::collections::HashMap<String, Vec<Diagnostic>>>>,
    next_id: u64,
    open_uri: String,
    version: i32,
}

impl Session {
    fn start(root: &Path, canon_root: PathBuf) -> Result<Self, String> {
        let mut cmd = tex_env::command("texlab");
        cmd.current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to start texlab: {e}"))?;
        let stdin = Arc::new(Mutex::new(
            child.stdin.take().ok_or("Missing texlab stdin")?,
        ));
        let stdout = child.stdout.take().ok_or("Missing texlab stdout")?;

        let (tx, rx) = mpsc::channel::<Value>();
        let latest_diagnostics = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let diag_store = latest_diagnostics.clone();
        let root_for_reader = canon_root.clone();

        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Some(msg) = read_lsp_message(&mut reader) {
                if msg.get("method").and_then(Value::as_str)
                    == Some("textDocument/publishDiagnostics")
                {
                    if let Some(params) = msg.get("params") {
                        store_published_diagnostics(&root_for_reader, params, &diag_store);
                    }
                    continue;
                }
                if msg.get("id").is_some() && msg.get("method").is_none() {
                    let _ = tx.send(msg);
                }
            }
        });

        let mut session = Self {
            root: canon_root.clone(),
            child,
            stdin,
            responses: rx,
            latest_diagnostics,
            next_id: 1,
            open_uri: String::new(),
            version: 0,
        };
        let root_uri = path_to_uri(&canon_root);
        let _ = session.request(
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": root_uri,
                "capabilities": {},
                "clientInfo": { "name": "Folio", "version": env!("CARGO_PKG_VERSION") }
            }),
        )?;
        session.notify("initialized", json!({}))?;
        Ok(session)
    }

    fn sync_file(&mut self, abs_path: &Path, _rel: &str, text: &str) -> Result<String, String> {
        let canon = std::fs::canonicalize(abs_path).unwrap_or_else(|_| abs_path.to_path_buf());
        let uri = path_to_uri(&canon);
        if self.open_uri != uri {
            if !self.open_uri.is_empty() {
                self.notify(
                    "textDocument/didClose",
                    json!({ "textDocument": { "uri": self.open_uri } }),
                )?;
                self.open_uri.clear();
            }
            self.notify(
                "textDocument/didOpen",
                json!({
                    "textDocument": {
                        "uri": uri,
                        "languageId": "latex",
                        "version": 1,
                        "text": text
                    }
                }),
            )?;
            self.open_uri = uri.clone();
            self.version = 1;
        } else {
            self.notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri, "version": self.version + 1 },
                    "contentChanges": [{ "text": text }]
                }),
            )?;
            self.version += 1;
        }
        Ok(uri)
    }

    fn take_diagnostics(&self, rel_path: &str) -> Vec<Diagnostic> {
        let norm = rel_path.replace('\\', "/");
        self.latest_diagnostics
            .lock()
            .ok()
            .and_then(|map| map.get(&norm).cloned())
            .unwrap_or_default()
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Option<Value>, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))?;
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("TexLab timed out on {method}"));
            }
            let msg = self
                .responses
                .recv_timeout(remaining)
                .map_err(|err| match err {
                    mpsc::RecvTimeoutError::Timeout => format!("TexLab timed out on {method}"),
                    mpsc::RecvTimeoutError::Disconnected => format!("TexLab disconnected during {method}"),
                })?;
            if msg.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(error) = msg.get("error") {
                    return Err(format!("TexLab {method}: {error}"));
                }
                return Ok(msg.get("result").cloned());
            }
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        }))
    }

    fn send(&self, payload: &Value) -> Result<(), String> {
        let body = payload.to_string();
        let header = format!("Content-Length: {}\r\n\r\n", body.len());
        let mut stdin = self.stdin.lock().map_err(|_| "TexLab stdin lock poisoned")?;
        stdin
            .write_all(header.as_bytes())
            .and_then(|_| stdin.write_all(body.as_bytes()))
            .and_then(|_| stdin.flush())
            .map_err(|e| format!("Failed writing to TexLab: {e}"))
    }

}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.notify("exit", json!(null));
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_lsp_message(reader: &mut BufReader<impl Read>) -> Option<Value> {
    let mut content_len: Option<usize> = None;
    let mut header_line = String::new();
    loop {
        header_line.clear();
        if reader.read_line(&mut header_line).ok()? == 0 {
            return None;
        }
        let trimmed = header_line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            if name.eq_ignore_ascii_case("Content-Length") {
                content_len = value.trim().parse().ok();
            }
        }
    }
    let len = content_len?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

fn store_published_diagnostics(
    canon_root: &Path,
    params: &Value,
    store: &Arc<Mutex<std::collections::HashMap<String, Vec<Diagnostic>>>>,
) {
    let Some(uri_str) = params.get("uri").and_then(Value::as_str) else {
        return;
    };
    let Ok(parsed) = url::Url::parse(uri_str) else {
        return;
    };
    let Ok(path) = parsed.to_file_path() else {
        return;
    };
    let canon = std::fs::canonicalize(&path).unwrap_or(path);
    let Ok(rel) = canon.strip_prefix(canon_root) else {
        return;
    };
    let rel = rel.to_string_lossy().replace('\\', "/");
    let items: Vec<Diagnostic> = params
        .get("diagnostics")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|d| {
                    let message = d.get("message")?.as_str()?.to_string();
                    let line = d
                        .get("range")
                        .and_then(|r| r.get("start"))
                        .and_then(|s| s.get("line"))
                        .and_then(Value::as_u64)
                        .map(|l| l as u32 + 1);
                    let level = match d.get("severity").and_then(Value::as_u64) {
                        Some(1) => DiagnosticLevel::Error,
                        Some(2) => DiagnosticLevel::Warning,
                        _ => DiagnosticLevel::Info,
                    };
                    Some(Diagnostic::new(Some(rel.clone()), line, level, message))
                })
                .collect()
        })
        .unwrap_or_default();
    if let Ok(mut map) = store.lock() {
        map.insert(rel, items);
    }
}

fn parse_texlab_location(project_root: &Path, loc: &Value) -> Option<TexlabLocation> {
    let uri_str = loc
        .get("targetUri")
        .or_else(|| loc.get("uri"))
        .and_then(Value::as_str)?;
    let range = loc
        .get("targetSelectionRange")
        .or_else(|| loc.get("range"))?;
    let line = range
        .get("start")
        .and_then(|s| s.get("line"))
        .and_then(Value::as_u64)? as u32
        + 1;
    let parsed = url::Url::parse(uri_str).ok()?;
    let path = parsed.to_file_path().ok()?;
    let canon_root =
        std::fs::canonicalize(project_root).unwrap_or_else(|_| project_root.to_path_buf());
    let canon_path = std::fs::canonicalize(&path).unwrap_or(path);
    let rel = canon_path
        .strip_prefix(&canon_root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    Some(TexlabLocation { path: rel, line })
}

fn path_to_uri(path: &Path) -> String {
    url::Url::from_file_path(path)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| format!("file:///{}", path.to_string_lossy().replace('\\', "/")))
}
