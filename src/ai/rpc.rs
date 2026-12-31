//! Multiplexed JSONL bridge to one SDK host. Dropping a view never kills another session.
use crate::model::AiSettings;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

#[derive(Debug, Clone)]
pub enum RpcInbound {
    Response {
        command: String,
        success: bool,
        data: Option<Value>,
        error: Option<String>,
    },
    Event(Value),
    ExtensionUiRequest(Value),
    WorkspaceTool(WorkspaceToolRequest),
    Stderr(String),
    Exited(Option<i32>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceToolAction {
    Request,
    Cancel,
}

/// Normalized host-tool RPC envelope. Sequence is optional because request/reply
/// traffic is correlated by ID and is not part of the host event sequence stream.
#[derive(Clone, Debug)]
pub struct WorkspaceToolRequest {
    pub channel: String,
    pub action: WorkspaceToolAction,
    pub id: String,
    pub sequence: Option<u64>,
    pub project_key: String,
    pub session_id: String,
    pub arguments: Value,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceToolEnvelope {
    #[serde(rename = "type")]
    message_type: String,
    channel: Option<String>,
    id: String,
    #[serde(default)]
    sequence: Option<u64>,
    project_key: String,
    session_id: String,
    #[serde(flatten)]
    arguments: Value,
}

impl WorkspaceToolRequest {
    fn from_host_message(value: Value) -> Result<Self, String> {
        let envelope: WorkspaceToolEnvelope = serde_json::from_value(value)
            .map_err(|error| error.to_string())?;
        let action = match envelope.message_type.as_str() {
            "workspace_tool_request" => WorkspaceToolAction::Request,
            "workspace_tool_cancel" => WorkspaceToolAction::Cancel,
            message_type => return Err(format!("Unsupported workspace tool message type: {message_type}")),
        };
        let channel = envelope.channel
            .ok_or_else(|| "Workspace tool message is missing its channel".to_owned())?;

        Ok(Self {
            channel,
            action,
            id: envelope.id,
            sequence: envelope.sequence,
            project_key: envelope.project_key,
            session_id: envelope.session_id,
            arguments: envelope.arguments,
        })
    }
}
#[derive(Clone, Debug)]
pub struct RpcImage {
    pub data: String,
    pub mime_type: String,
}
struct Route {
    project: String,
    session: Option<String>,
    sender: mpsc::Sender<RpcInbound>,
    wake: async_channel::Sender<()>,
}

impl Route {
    fn deliver(&self, message: RpcInbound) {
        if self.sender.send(message).is_ok() {
            // One pending wake drains every route belonging to this pane.
            let _ = self.wake.try_send(());
        }
    }
}

pub struct Host {
    stdin: mpsc::Sender<Option<String>>,
    routes: Arc<Mutex<HashMap<String, Route>>>,
    project_roots: Arc<Mutex<HashMap<String, PathBuf>>>,
    native_tools: Arc<folio_ai_tools::NativeToolEngine>,
    native_cancels: Arc<Mutex<HashMap<(String, String, String), Arc<AtomicBool>>>>,
    child: Arc<Mutex<Child>>,
    alive: Arc<AtomicBool>,
    exited: Mutex<mpsc::Receiver<()>>,
    next: Arc<AtomicU64>,
    #[cfg(windows)]
    _job: ProcessJob,
}

fn pi_host_settings(settings: &AiSettings) -> Value {
    json!({
        "baseUrl": settings.base_url,
        "titleModelId": settings.title_model_id,
    })
}

fn is_native_tool_channel(channel: &str) -> bool {
    matches!(channel, "native_local" | "native_web")
}

fn handle_native_tool_message(
    value: Value,
    project_roots: &Arc<Mutex<HashMap<String, PathBuf>>>,
    native_tools: &Arc<folio_ai_tools::NativeToolEngine>,
    native_cancels: &Arc<Mutex<HashMap<(String, String, String), Arc<AtomicBool>>>>,
    stdin: &mpsc::Sender<Option<String>>,
    next: &Arc<AtomicU64>,
) {
    let Ok(request) = WorkspaceToolRequest::from_host_message(value) else {
        return;
    };
    let cancel_key = (
        request.project_key.clone(),
        request.session_id.clone(),
        request.id.clone(),
    );
    if request.action == WorkspaceToolAction::Cancel {
        if let Some(token) = native_cancels.lock().expect("native cancels lock").get(&cancel_key) {
            token.store(true, Ordering::Release);
        }
        return;
    }

    let root = project_roots
        .lock()
        .expect("project roots lock")
        .get(&request.project_key)
        .cloned();
    let Some(root) = root else {
        // Untrusted or unregistered projectKey cannot access any directory.
        let reply = json!({
            "type": "workspace_tool_response",
            "requestId": format!("native-{}", next.fetch_add(1, Ordering::Relaxed)),
            "routeId": "__native_host__",
            "cwd": "",
            "projectKey": request.project_key,
            "sessionId": request.session_id,
            "channel": request.channel,
            "id": request.id,
            "result": folio_ai_tools::error_rpc_result(
                "project_not_registered",
                "项目上下文未注册，无法执行本地原生工具。",
                false,
            ),
        });
        let _ = stdin.send(Some(reply.to_string()));
        return;
    };

    let operation = request
        .arguments
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let params = request
        .arguments
        .get("params")
        .cloned()
        .unwrap_or(Value::Null);

    let cancel = Arc::new(AtomicBool::new(false));
    native_cancels
        .lock()
        .expect("native cancels lock")
        .insert(cancel_key.clone(), Arc::clone(&cancel));

    let tools = Arc::clone(native_tools);
    let cancels = Arc::clone(native_cancels);
    let stdin_tx = stdin.clone();
    let seq = Arc::clone(next);

    std::thread::spawn(move || {
        let result = match request.channel.as_str() {
            "native_local" if operation == "save_source" || (operation == "apply_edits"
                && params["dryRun"] != true) => {
                record_mutation(&tools, &root, &request, &operation, &params, &cancel)
                    .unwrap_or_else(|error| folio_ai_tools::error_rpc_result("history_write",error.to_string(),false))
            }
            "native_local" => tools.dispatch_local(&root, &operation, params, &cancel),
            "native_web" => tools.dispatch_web(&operation, params, &cancel),
            other => folio_ai_tools::error_rpc_result(
                "unknown_channel",
                format!("Unsupported native channel: {other}"),
                false,
            ),
        };
        cancels.lock().expect("native cancels lock").remove(&cancel_key);
        // Pi holds the edit queue until publication or rollback has actually finished.
        if cancel.load(Ordering::Acquire) && !matches!(operation.as_str(), "apply_edits" | "save_source") {
            return;
        }
        let reply = json!({
            "type": "workspace_tool_response",
            "requestId": format!("native-{}", seq.fetch_add(1, Ordering::Relaxed)),
            "routeId": "__native_host__",
            "cwd": root,
            "projectKey": request.project_key,
            "sessionId": request.session_id,
            "channel": request.channel,
            "id": request.id,
            "result": result,
        });
        if let Ok(line) = serde_json::to_string(&reply) {
            let _ = stdin_tx.send(Some(line));
        }
    });
}

fn record_mutation(
    tools: &folio_ai_tools::NativeToolEngine,
    root: &Path,
    request: &WorkspaceToolRequest,
    operation: &str,
    params: &Value,
    cancel: &AtomicBool,
) -> std::io::Result<Value> {
    use crate::{files, storage};
    use std::{fs, io::{Error, ErrorKind, Write}};
    let relative = params["path"].as_str().unwrap_or("");
    if operation == "save_source" && !files::supports_history(Path::new(relative)) {
        return Ok(json!({"status":"ok","untracked":true}));
    }
    let space = resolve_history_space_id(root)?;
    let database = storage::history_path(Some(&space))?;
    let turn = folio_history::Turn {
        database: &database, session: &request.session_id, supports: files::supports_history,
        entry: request.arguments["turnId"].as_str().ok_or_else(|| Error::other("缺少用户轮次"))?,
    };
    if operation == "apply_edits" {
        return Ok(match folio_ai_tools::edit::execute_with_history(tools,root,params,cancel,Some(&turn)) {
            Ok(output) => output.into_rpc_result(),
            Err(folio_ai_tools::edit::EditExecError::Cancelled) => folio_ai_tools::cancelled_rpc_result(),
        });
    }
    let key = relative.replace('\\', "/");
    let path = root.join(&key);
    let parent = dunce::canonicalize(path.parent().ok_or_else(|| Error::other("文件路径无效"))?)?;
    if !parent.starts_with(root) { return Err(Error::other("文件位于项目外")); }
    let text = params["content"].as_str().ok_or_else(|| Error::other("缺少正文"))?;
    let _guard = folio_history::WRITER.lock().unwrap();
    let before = match files::project_path(root,&key) {
        Ok(full) => Some(files::read_document_at(&full)?),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if before.as_ref().map(|d| d.text.as_str()) == Some(text) { return Ok(json!({"status":"ok"})); }
    if text.len() > 4 * 1024 * 1024 || text.contains('\0') {
        return Err(Error::other("正文超出文本编辑器支持范围"));
    }
    let before_bytes = before.as_ref().map(|d| d.text.as_bytes()).unwrap_or_default();
    let before_hash = folio_history::sha256_bytes(before_bytes);
    let after_hash = folio_history::sha256_bytes(text.as_bytes());
    let disk_hex = before.as_ref().map(|d| d.revision.as_str()).unwrap_or("");
    let created = before.is_none();
    folio_history::with_history(&database, |db| {
        db.reconcile(&key, disk_hex)?;
        let id = db.prepare_hashed(
            &key,
            folio_history::Source::Agent {
                session: turn.session,
                turn: turn.entry,
                created,
            },
            before_bytes,
            &before_hash,
            text.as_bytes(),
            &after_hash,
        )?;
        if let Some(before_doc) = &before {
            let unchanged = fs::read(&path)
                .map(|bytes| bytes == before_doc.text.as_bytes())
                .unwrap_or(false);
            if !unchanged {
                db.cancel(id)?;
                return Err(Error::other("文件在写入期间发生了变化").into());
            }
            fs::write(&path, text)?;
        } else {
            fs::File::create_new(&path)?.write_all(text.as_bytes())?;
        }
        db.finish(id)
            .map_err(|e| Error::other(format!("正文已写入，本地历史待核对：{e}")))?;
        Ok(())
    })
    .map_err(Error::other)?;
    Ok(json!({"status":"ok"}))
}

fn resolve_history_space_id(root: &Path) -> std::io::Result<String> {
    if dirs::home_dir().is_some_and(|home| home.join(".Folio") == root) {
        return Ok("__folio_default".to_owned());
    }
    type Stamp = Option<(u64, Option<std::time::SystemTime>)>;
    struct ProjectsCache {
        path: PathBuf,
        stamp: Stamp,
        entries: Vec<(String, String)>,
    }
    static CACHE: OnceLock<Mutex<Option<ProjectsCache>>> = OnceLock::new();
    let cfg_path = crate::storage::data_directory()?.join("projects.json");
    let stamp = std::fs::metadata(&cfg_path)
        .ok()
        .map(|m| (m.len(), m.modified().ok()));
    let root_str = root.to_string_lossy();
    let mut guard = CACHE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let needs_reload = guard
        .as_ref()
        .is_none_or(|c| c.path != cfg_path || c.stamp != stamp);
    if needs_reload {
        let projects = crate::storage::load_projects()?;
        let entries = projects
            .projects
            .into_iter()
            .map(|p| (p.folder, p.id))
            .collect();
        *guard = Some(ProjectsCache {
            path: cfg_path,
            stamp,
            entries,
        });
    }
    guard
        .as_ref()
        .and_then(|c| {
            c.entries
                .iter()
                .find(|(folder, _)| folder.eq_ignore_ascii_case(&root_str))
                .map(|(_, id)| id.clone())
        })
        .ok_or_else(|| std::io::Error::other("找不到写入所属的项目"))
}

pub fn project_key(cwd: &Path) -> String {
    canonical_project_key(&dunce::canonicalize(cwd).expect("workspace directory exists"))
}

pub(crate) fn canonical_project_key(root: &Path) -> String {
    root.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

impl Host {
    pub fn shared(settings: &AiSettings) -> Result<Arc<Self>, String> {
        static SHARED: OnceLock<Mutex<Weak<Host>>> = OnceLock::new();
        let mut shared = SHARED
            .get_or_init(|| Mutex::new(Weak::new()))
            .lock()
            .expect("host lock");
        if let Some(host) = shared
            .upgrade()
            .filter(|host| host.alive.load(Ordering::Acquire))
        {
            return Ok(host);
        }
        let packaged = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .parent()
            .expect("executable parent")
            .join("pi-host/host.mjs");
        let script = if packaged.is_file() {
            packaged
        } else {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("pi-host/host.mjs")
        };
        if !script
            .parent()
            .expect("host directory")
            .join("node_modules")
            .is_dir()
        {
            return Err(crate::i18n::ai::ERR_RPC_DEPS_MISSING.get().into());
        }
        let mut command = Command::new("node");
        command
            .arg(script)
            .env("NODE_COMPILE_CACHE", crate::storage::data_directory()
                .map_err(|e| e.to_string())?.join("ai/node-cache"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env(
                "FOLIO_USER_DATA",
                crate::storage::data_directory().map_err(|e| e.to_string())?,
            )
            .env(
                "FOLIO_AI_SETTINGS",
                pi_host_settings(settings).to_string(),
            );
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command
            .spawn()
            .map_err(|e| crate::i18n::ai::err_rpc_spawn(&e))?;
        #[cfg(windows)]
        let job = ProcessJob::attach(&child).map_err(|e| e.to_string())?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let (tx, rx) = mpsc::channel::<Option<String>>();
        std::thread::spawn(move || {
            for line in rx {
                let Some(line) = line else { break };
                if writeln!(stdin, "{line}")
                    .and_then(|_| stdin.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        let routes: Arc<Mutex<HashMap<String, Route>>> = Arc::default();
        let project_roots: Arc<Mutex<HashMap<String, PathBuf>>> = Arc::default();
        let artifacts_root = crate::storage::data_directory()
            .ok()
            .map(|dir| dir.join("ai-artifacts"));
        let native_tools = Arc::new(folio_ai_tools::NativeToolEngine::with_web_settings(
            folio_ai_tools::web::WebSettings {
                exa_api_key: settings.exa_api_key.clone(),
                baidu_qianfan_api_key: settings.baidu_qianfan_api_key.clone(),
                artifacts_root,
            },
        ));
        let native_cancels: Arc<Mutex<HashMap<(String, String, String), Arc<AtomicBool>>>> =
            Arc::default();
        let next = Arc::new(AtomicU64::new(1));

        let dispatch = Arc::clone(&routes);
        let native_roots = Arc::clone(&project_roots);
        let native_engine = Arc::clone(&native_tools);
        let native_cancel_map = Arc::clone(&native_cancels);
        let native_stdin = tx.clone();
        let native_next = Arc::clone(&next);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let mut value: Value = match serde_json::from_str(&line) {
                    Ok(value) => value,
                    Err(error) => {
                        for route in dispatch.lock().expect("routes lock").values() {
                            route.deliver(RpcInbound::Stderr(crate::i18n::ai::err_rpc_protocol(&error)));
                        }
                        continue;
                    }
                };
                let kind = value["type"].as_str().unwrap_or("");
                if matches!(kind, "workspace_tool_request" | "workspace_tool_cancel")
                    && value["channel"].as_str().is_some_and(is_native_tool_channel)
                {
                    handle_native_tool_message(
                        value,
                        &native_roots,
                        &native_engine,
                        &native_cancel_map,
                        &native_stdin,
                        &native_next,
                    );
                    continue;
                }
                let routes = dispatch.lock().expect("routes lock");
                let targets: Vec<_> = routes.iter().filter_map(|(id, route)| {
                    let addressed = if let Some(target) = value["routeId"].as_str() {
                        target == id
                    } else {
                        value["projectKey"].as_str() == Some(route.project.as_str())
                            && match &route.session {
                                Some(session) => value["sessionId"].as_str() == Some(session.as_str()),
                                None => matches!(kind, "session_status" | "session_info_changed"
                                    | "agent_settled" | "workspace_tool_request"
                                    | "workspace_tool_cancel"),
                            }
                    };
                    addressed.then_some(route)
                }).collect();
                let Some((first, others)) = targets.split_first() else { continue };
                let message = match kind {
                    "response" => RpcInbound::Response {
                        command: value["command"].as_str().unwrap_or("").into(),
                        success: value["success"].as_bool() == Some(true),
                        data: value.get_mut("data").map(Value::take),
                        error: value["error"].as_str().map(str::to_owned),
                    },
                    "extension_ui_request" => RpcInbound::ExtensionUiRequest(value),
                    "workspace_tool_request"
                    | "workspace_tool_cancel" => {
                        match WorkspaceToolRequest::from_host_message(value) {
                            Ok(request) => RpcInbound::WorkspaceTool(request),
                            Err(error) => RpcInbound::Stderr(crate::i18n::ai::err_rpc_protocol(&error)),
                        }
                    }
                    _ => RpcInbound::Event(value),
                };
                for route in others {
                    route.deliver(message.clone());
                }
                first.deliver(message);
            }
            for token in native_cancel_map.lock().expect("native cancels lock").values() {
                token.store(true, Ordering::Release);
            }
        });
        let diagnostic_routes = Arc::clone(&routes);
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                for route in diagnostic_routes
                    .lock()
                    .expect("routes lock")
                    .values()
                    .filter(|route| route.session.is_none())
                {
                    // Request errors are routed in responses; a different session's stderr is not a chat error.
                    route.deliver(RpcInbound::Stderr(line.clone()));
                }
            }
        });
        let alive = Arc::new(AtomicBool::new(true));
        let child = Arc::new(Mutex::new(child));
        let wait_child = Arc::clone(&child);
        let wait_alive = Arc::clone(&alive);
        let wait_routes = Arc::clone(&routes);
        let (exited_tx, exited) = mpsc::channel();
        std::thread::spawn(move || {
            loop {
                let status = wait_child.lock().expect("child lock").try_wait();
                match status {
                    Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                    status => {
                        wait_alive.store(false, Ordering::Release);
                        let _ = exited_tx.send(());
                        let code = status.ok().flatten().and_then(|status| status.code());
                        for route in wait_routes.lock().expect("routes lock").values() {
                            route.deliver(RpcInbound::Exited(code));
                        }
                        break;
                    }
                }
            }
        });
        let host = Arc::new(Self {
            stdin: tx,
            routes,
            project_roots,
            native_tools,
            native_cancels,
            child,
            alive,
            exited: Mutex::new(exited),
            next,
            #[cfg(windows)]
            _job: job,
        });
        *shared = Arc::downgrade(&host);
        Ok(host)
    }
}

#[cfg(test)]
mod tests {
    use super::{WorkspaceToolAction, WorkspaceToolRequest};
    use serde_json::json;

    #[test]
    #[ignore = "requires isolated FOLIO_USER_DATA ending in history-trash-probe"]
    fn local_history_records_sdk_and_batch_writes_in_one_turn() {
        use crate::storage;
        let data = storage::data_directory().unwrap();
        assert!(data.ends_with("history-trash-probe"));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.md"),"old").unwrap();
        let mut config = storage::load_projects().unwrap();
        let previous = config.projects.clone();
        let project = storage::add_project(&mut config,root).unwrap();
        storage::save_projects(&config,&previous).unwrap();
        let tools = folio_ai_tools::NativeToolEngine::new();
        let request = WorkspaceToolRequest::from_host_message(json!({
            "type":"workspace_tool_request","channel":"native_local","id":"1",
            "projectKey":super::project_key(root),"sessionId":"s","turnId":"t"
        })).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        super::record_mutation(&tools,root,&request,"save_source",
            &json!({"path":"a.md","content":"second"}),&cancel).unwrap();
        let result = super::record_mutation(&tools,root,&request,"apply_edits",
            &json!({"edits":[{"path":"a.md","hunks":[{"target":"second","replacement":"third"}]},
                {"path":"b.txt","create":"new"}]}),&cancel).unwrap();
        assert_eq!(result["isError"],false,"{result}");
        let database = storage::history_path(Some(&project.id)).unwrap();
        let db = folio_history::History::open(&database).unwrap();
        let segments = db.segments("s","t").unwrap();
        assert_eq!(segments.len(),2);
        assert_eq!(db.content(segments[0].before.as_ref().unwrap()).unwrap(),b"old");
        assert_eq!(db.content(&segments[0].after).unwrap(),b"third");
        assert!(segments[1].before.is_none());
        assert_eq!(std::fs::read(root.join("b.txt")).unwrap(),b"new");
    }

    #[test]
    fn workspace_tool_request_keeps_its_channel_and_operation_arguments() {
        let request = WorkspaceToolRequest::from_host_message(json!({
            "type": "workspace_tool_request",
            "channel": "tag",
            "id": "request-1",
            "projectKey": "project-root",
            "sessionId": "session-1",
            "operation": "preview_files",
            "params": { "proposal_id": "proposal-1", "edit": { "add": ["重点"] } }
        })).unwrap();

        assert_eq!(request.channel, "tag");
        assert_eq!(request.action, WorkspaceToolAction::Request);
        assert_eq!(request.project_key, "project-root");
        assert_eq!(request.session_id, "session-1");
        assert_eq!(request.sequence, None);
        assert_eq!(request.arguments["operation"], "preview_files");
        assert_eq!(request.arguments["params"]["proposal_id"], "proposal-1");
    }

    #[test]
    fn generic_request_and_cancel_keep_channel_and_action() {
        let request = WorkspaceToolRequest::from_host_message(json!({
            "type": "workspace_tool_request",
            "channel": "compile",
            "id": "compile-1",
            "projectKey": "project-root",
            "sessionId": "session-1",
            "sequence": 5,
            "operation": "compile_tex",
            "params": { "paths": ["main.tex"], "engine": "xelatex" }
        }))
        .unwrap();
        assert_eq!(request.channel, "compile");
        assert_eq!(request.action, WorkspaceToolAction::Request);
        assert_eq!(request.sequence, Some(5));
        assert_eq!(request.arguments["operation"], "compile_tex");
        assert_eq!(request.arguments["params"]["paths"][0], "main.tex");

        let cancel = WorkspaceToolRequest::from_host_message(json!({
            "type": "workspace_tool_cancel",
            "channel": "compile",
            "id": "compile-1",
            "projectKey": "project-root",
            "sessionId": "session-1"
        }))
        .unwrap();
        assert_eq!(cancel.channel, "compile");
        assert_eq!(cancel.action, WorkspaceToolAction::Cancel);
        assert_eq!(cancel.id, "compile-1");
    }

    #[test]
    fn pi_settings_exclude_native_search_credentials() {
        let settings = super::AiSettings {
            exa_api_key: "exa-secret".into(),
            baidu_qianfan_api_key: "baidu-secret".into(),
            ..Default::default()
        };
        assert_eq!(super::pi_host_settings(&settings), json!({
            "baseUrl": settings.base_url,
            "titleModelId": settings.title_model_id,
        }));
    }

    #[test]
    fn native_tool_routing_isolates_projects_rejects_unregistered_and_cancels() {
        use super::{canonical_project_key, handle_native_tool_message, is_native_tool_channel};
        use std::{
            collections::HashMap,
            sync::{
                Arc, Mutex,
                atomic::{AtomicBool, AtomicU64, Ordering},
                mpsc,
            },
            time::Duration,
        };

        assert!(is_native_tool_channel("native_local"));
        assert!(!is_native_tool_channel("annotation"));

        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        std::fs::write(dir_a.path().join("only_a.md"), "alpha_secret_a").unwrap();
        std::fs::write(dir_b.path().join("only_b.md"), "beta_secret_b").unwrap();

        let root_a = dunce::canonicalize(dir_a.path()).unwrap();
        let root_b = dunce::canonicalize(dir_b.path()).unwrap();
        let key_a = canonical_project_key(&root_a);
        let key_b = canonical_project_key(&root_b);

        let project_roots = Arc::new(Mutex::new(HashMap::from([
            (key_a.clone(), root_a.clone()),
            (key_b.clone(), root_b.clone()),
        ])));
        let native_tools = Arc::new(folio_ai_tools::NativeToolEngine::new());
        let native_cancels: Arc<Mutex<HashMap<(String, String, String), Arc<AtomicBool>>>> =
            Arc::default();
        let (tx, rx) = mpsc::channel::<Option<String>>();
        let next = Arc::new(AtomicU64::new(1));

        // 1. Background request for A after B is also registered still reads A and never sees B.
        handle_native_tool_message(
            json!({
                "type": "workspace_tool_request",
                "channel": "native_local",
                "id": "req-a",
                "projectKey": key_a,
                "sessionId": "sess-a",
                "operation": "batch_search",
                "params": {
                    "queries": [
                        { "type": "text", "pattern": "alpha_secret_a", "outputMode": "files_with_matches" },
                        { "type": "text", "pattern": "beta_secret_b", "outputMode": "files_with_matches" }
                    ]
                }
            }),
            &project_roots,
            &native_tools,
            &native_cancels,
            &tx,
            &next,
        );
        let line = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["type"], "workspace_tool_response");
        assert_eq!(reply["channel"], "native_local");
        assert_eq!(reply["id"], "req-a");
        assert_eq!(reply["result"]["status"], "ok");
        assert_eq!(reply["result"]["isError"], false);
        let text = reply["result"]["text"].as_str().unwrap();
        assert!(text.contains("only_a.md"), "expected only_a.md in {text}");
        assert!(!text.contains("only_b.md"), "project B leaked into A: {text}");

        // 2. Unregistered project key is rejected immediately.
        handle_native_tool_message(
            json!({
                "type": "workspace_tool_request",
                "channel": "native_local",
                "id": "req-unknown",
                "projectKey": "c:\\unregistered\\dir",
                "sessionId": "sess-x",
                "operation": "batch_search",
                "params": { "queries": [{ "type": "glob", "pattern": "*" }] }
            }),
            &project_roots,
            &native_tools,
            &native_cancels,
            &tx,
            &next,
        );
        let line_err = rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
        let reply_err: serde_json::Value = serde_json::from_str(&line_err).unwrap();
        assert_eq!(reply_err["result"]["status"], "error");
        assert_eq!(reply_err["result"]["error"]["code"], "project_not_registered");

        // 3. Cancel flips the matching active token without touching other requests.
        let token = Arc::new(AtomicBool::new(false));
        native_cancels.lock().unwrap().insert(
            (key_a.clone(), "sess-a".into(), "req-cancel".into()),
            Arc::clone(&token),
        );
        handle_native_tool_message(
            json!({
                "type": "workspace_tool_cancel",
                "channel": "native_local",
                "id": "req-cancel",
                "projectKey": key_a,
                "sessionId": "sess-a"
            }),
            &project_roots,
            &native_tools,
            &native_cancels,
            &tx,
            &next,
        );
        assert!(token.load(Ordering::Acquire));
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        for token in self.native_cancels.lock().expect("native cancels lock").values() {
            token.store(true, Ordering::Release);
        }
        if !self.alive.load(Ordering::Acquire) {
            return;
        }
        // Closing the pipe starts the host's async SDK shutdown. Keep the Windows job
        // alive while Pi closes its MCP transports, with a bound for stuck extensions.
        let _ = self.stdin.send(None);
        if self
            .exited
            .get_mut()
            .expect("exit receiver lock")
            .recv_timeout(Duration::from_secs(5))
            .is_ok()
        {
            return;
        }
        let _ = self.child.lock().expect("child lock").kill();
    }
}

pub struct RpcClient {
    host: Arc<Host>,
    route: String,
    project: String,
    cwd: PathBuf,
    session: Option<String>,
    pub inbound: mpsc::Receiver<RpcInbound>,
}
impl RpcClient {
    pub fn connect(host: Arc<Host>, cwd: &Path, session: Option<String>, wake: async_channel::Sender<()>) -> Self {
        let canonical = dunce::canonicalize(cwd).expect("workspace directory exists");
        let project = canonical_project_key(&canonical);
        host.project_roots
            .lock()
            .expect("project roots lock")
            .insert(project.clone(), canonical);
        let route = uuid::Uuid::new_v4().to_string();
        let (sender, inbound) = mpsc::channel();
        host.routes.lock().expect("routes lock").insert(
            route.clone(),
            Route {
                project: project.clone(),
                wake,
                session: session.clone(),
                sender,
            },
        );
        Self {
            host,
            route,
            project,
            cwd: cwd.into(),
            session,
            inbound,
        }
    }
    pub fn send(&self, mut payload: Value) -> Result<String, String> {
        if payload.get("type").and_then(Value::as_str) == Some("configure") {
            let parsed: AiSettings = serde_json::from_value(payload["settings"].take())
                .map_err(|e| e.to_string())?;
            payload["settings"] = pi_host_settings(&parsed);
            self.host.native_tools.web.update_settings(
                folio_ai_tools::web::WebSettings {
                    exa_api_key: parsed.exa_api_key,
                    baidu_qianfan_api_key: parsed.baidu_qianfan_api_key,
                    artifacts_root: None,
                },
            );
        }
        let id = format!("req-{}", self.host.next.fetch_add(1, Ordering::Relaxed));
        let obj = payload.as_object_mut().expect("host command object");
        obj.insert("requestId".into(), json!(id));
        obj.insert("routeId".into(), json!(self.route));
        obj.insert("cwd".into(), json!(self.cwd));
        obj.insert("projectKey".into(), json!(self.project));
        obj.entry("sessionId")
            .or_insert_with(|| json!(self.session));
        if !self.host.alive.load(Ordering::Acquire) {
            return Err(crate::i18n::ai::ERR_RPC_HOST_EXITED.get().into());
        }
        self.host
            .stdin
            .send(Some(serde_json::to_string(&payload).map_err(|e| e.to_string())?))
            .map_err(|_| crate::i18n::ai::ERR_RPC_STDIN_CLOSED.get().to_owned())?;
        Ok(id)
    }
    pub fn send_raw(&self, payload: Value) -> Result<(), String> {
        self.send(payload).map(|_| ())
    }
    pub fn prompt_with_images(
        &self,
        message: &str,
        images: &[RpcImage],
        title: &str,
    ) -> Result<String, String> {
        self.send(json!({ "type": "prompt", "message": message, "titleText": title,
            "images": images.iter().map(|img| json!({ "type": "image", "data": img.data, "mimeType": img.mime_type })).collect::<Vec<_>>() }))
    }
    pub fn abort(&self) -> Result<String, String> {
        self.send(json!({"type":"abort"}))
    }
    pub fn get_available_models(&self) -> Result<String, String> {
        self.send(json!({"type":"get_available_models"}))
    }
    pub fn get_available_thinking_levels(&self) -> Result<String, String> {
        self.send(json!({"type":"get_available_thinking_levels"}))
    }
    pub fn get_session_stats(&self) -> Result<String, String> {
        self.send(json!({"type":"get_session_stats"}))
    }
    pub fn get_commands(&self) -> Result<String, String> {
        self.send(json!({"type":"get_commands"}))
    }
    pub fn set_model(&self, provider: &str, model_id: &str) -> Result<String, String> {
        self.send(json!({"type":"set_model", "provider":provider,"modelId":model_id}))
    }
    pub fn set_thinking_level(&self, level: &str) -> Result<String, String> {
        self.send(json!({"type":"set_thinking_level","level":level}))
    }
    pub fn compact(&self) -> Result<String, String> {
        self.send(json!({"type":"compact"}))
    }
    pub fn respond_extension_confirm(&self, id: &str, confirmed: bool) -> Result<(), String> {
        self.send_raw(json!({"type":"extension_ui_response","id":id,"confirmed":confirmed}))
    }
    pub fn respond_extension_value(&self, id: &str, value: &str) -> Result<(), String> {
        self.send_raw(json!({"type":"extension_ui_response","id":id,"value":value}))
    }
    pub fn respond_extension_cancelled(&self, id: &str) -> Result<(), String> {
        self.send_raw(json!({"type":"extension_ui_response","id":id,"cancelled":true}))
    }
}
impl Drop for RpcClient {
    fn drop(&mut self) {
        self.host
            .routes
            .lock()
            .expect("routes lock")
            .remove(&self.route);
    }
}

#[cfg(windows)]
struct ProcessJob(windows::Win32::Foundation::HANDLE);
#[cfg(windows)]
unsafe impl Send for ProcessJob {}
#[cfg(windows)]
unsafe impl Sync for ProcessJob {}
#[cfg(windows)]
impl ProcessJob {
    fn attach(child: &Child) -> windows::core::Result<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{Foundation::HANDLE, System::JobObjects::*};
        unsafe {
            let job = Self(CreateJobObjectW(None, windows::core::PCWSTR::null())?);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &info as *const _ as _,
                std::mem::size_of_val(&info) as u32,
            )?;
            AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle()))?;
            Ok(job)
        }
    }
}
#[cfg(windows)]
impl Drop for ProcessJob {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}
