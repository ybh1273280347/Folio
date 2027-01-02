//! Project-scoped tab ownership. Conversation entities stay alive while their tasks run off screen.
use super::*;
use crate::ui::{RADIUS, SPACING};
use folio_ui::DropdownSearchField;
use gpui_kit::base::Selectable;
use gpui_kit::component::Sizable;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Default, Deserialize, Serialize)]
struct ProjectTabs {
    tabs: Vec<String>,
    active: Option<String>,
}
#[derive(Default, Deserialize, Serialize)]
struct TabStore {
    projects: BTreeMap<String, ProjectTabs>,
}

#[derive(Clone, Deserialize)]
struct HistoryEntry {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default, rename = "firstMessage")]
    preview: String,
    #[serde(default)]
    modified: String,
    #[serde(default)]
    pinned: bool,
    #[serde(default, rename = "isStreaming")]
    running: bool,
    #[serde(default)]
    waiting: bool,
    #[serde(default)]
    failed: bool,
}
fn single_line_text(raw: &str, max_chars: Option<usize>) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            if max_chars.is_some_and(|limit| count >= limit) {
                break;
            }
            out.push(' ');
            count += 1;
            pending_space = false;
        }
        if max_chars.is_some_and(|limit| count >= limit) {
            break;
        }
        out.push(ch);
        count += 1;
    }
    out
}

impl HistoryEntry {
    fn title(&self) -> String {
        self.name
            .as_deref()
            .map(|s| single_line_text(s, None))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                let preview = self.preview.split_once("<response-annotations>\n")
                    .and_then(|(_, data)| data.lines().next())
                    .and_then(|line| serde_json::from_str::<Vec<Question>>(line).ok())
                    .and_then(|questions| questions.into_iter().next())
                    .map(|q| single_line_text(&q.annotation, Some(48)))
                    .unwrap_or_else(|| single_line_text(&self.preview, Some(48)));
                if preview.is_empty() {
                    crate::i18n::ai::NEW_SESSION.get().into()
                } else {
                    preview
                }
            })
    }
}

pub struct AiPane {
    cwd: PathBuf,
    project_key: String,
    project_name: Option<String>,
    settings: AppSettings,
    math: Entity<MathRenderer>,
    host: Option<Arc<rpc::Host>>,
    controls: HashMap<String, RpcClient>,
    sessions: HashMap<(String, String), SessionTab>,
    store: TabStore,
    histories: HashMap<String, Vec<HistoryEntry>>,
    search: Entity<InputState>,
    rename: Entity<InputState>,
    renaming: Option<String>,
    drawer: bool,
    history_presence: std::cell::RefCell<crate::ui::MotionPresence>,
    drawer_anim_gen: u64,
    history_expanded: bool,
    history_page_anim_gen: u64,
    history_page_direction: i8,
    history_from_height: f32,
    history_scroll: ScrollHandle,
    pending_focus: Option<(String, String)>,
    displayed_view: Option<(String, String)>,
    error: Option<String>,
    error_task: Task<()>,
    creating: HashSet<String>,
    restoring: HashSet<String>,
    pending_deletion: Option<(String, bool)>,
    deleted: HashMap<String, String>,
    attached: Option<AttachedFile>,
    pending_selections: HashMap<String, (String, Option<AttachedFile>, String)>,
    pending_questions: HashMap<String, Vec<Question>>,
    opened: bool,
    wake: async_channel::Sender<()>,
    _poll: Task<()>,
    _inputs: Vec<Subscription>,
}

/// The manager owns each runtime by project/session identity. Closing a
/// running tab retains its runtime and draft until the host reports settlement.
struct SessionTab {
    state: Rc<RefCell<Session>>,
    view: Entity<ChatPane>,
    _subscriptions: [Subscription; 2],
}

impl AiPane {
    pub fn new(
        cwd: PathBuf,
        settings: AppSettings,
        math: Entity<MathRenderer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::ai::SEARCH_SESSIONS_PLACEHOLDER.get()));
        let rename = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::ai::SESSION_NAME_PLACEHOLDER.get()));
        let search_sub = cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify());
        let rename_sub = cx.subscribe(&rename, |pane, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                if let Some(id) = pane.renaming.take() {
                    let name = input.read(cx).value().trim().to_owned();
                    if !name.is_empty() {
                        pane.command(
                            json!({"type":"set_session_name", "sessionId":id, "name":name}),
                            cx,
                        );
                    }
                }
            }
        });
        let location = crate::storage::data_directory()
            .expect("application data directory")
            .join("ai-tabs.json");
        let (mut store, error): (TabStore, Option<String>) = match std::fs::read(&location) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(store) => (store, None),
                Err(e) => (TabStore::default(), Some(e.to_string())),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (TabStore::default(), None),
            Err(e) => (TabStore::default(), Some(e.to_string())),
        };
        // On cold start, keep only the last active AI tab per project instead of inheriting all old tabs.
        for tabs in store.projects.values_mut() {
            let keep = tabs
                .active
                .as_ref()
                .filter(|id| tabs.tabs.contains(id))
                .cloned()
                .or_else(|| tabs.tabs.last().cloned());
            tabs.tabs = keep.iter().cloned().collect();
            tabs.active = keep;
        }
        let restoring = store.projects.keys().cloned().collect();
        let project_key = rpc::project_key(&cwd);
        let (wake, incoming) = async_channel::bounded(1);
        let poll = cx.spawn(async move |this, cx| {
            while incoming.recv().await.is_ok() {
                if this.update(cx, |pane: &mut Self, cx| pane.poll(cx)).is_err() {
                    break;
                }
            }
        });
        let error_task = if error.is_some() {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(6))
                    .await;
                let _ = this.update(cx, |pane: &mut Self, cx| {
                    pane.error = None;
                    cx.notify();
                });
            })
        } else {
            Task::ready(())
        };
        Self {
            cwd,
            project_key,
            project_name: None,
            settings,
            math,
            host: None,
            controls: HashMap::new(),
            sessions: HashMap::new(),
            store,
            histories: HashMap::new(),
            search,
            rename,
            renaming: None,
            drawer: false,
            history_presence: std::cell::RefCell::new(crate::ui::MotionPresence::default()),
            drawer_anim_gen: 0,
            history_expanded: false,
            history_page_anim_gen: 0,
            history_page_direction: 0,
            history_from_height: 0.,
            history_scroll: ScrollHandle::new(),
            pending_focus: None,
            displayed_view: None,
            error,
            error_task,
            creating: HashSet::new(),
            restoring,
            pending_deletion: None,
            deleted: HashMap::new(),
            attached: None,
            pending_selections: HashMap::new(),
            pending_questions: HashMap::new(),
            opened: false,
            wake,
            _poll: poll,
            _inputs: vec![search_sub, rename_sub],
        }
    }

    fn project(&self) -> String {
        self.project_key.clone()
    }
    fn save(&mut self, cx: &mut Context<Self>) {
        let result = (|| -> std::io::Result<()> {
            let location = crate::storage::data_directory()?.join("ai-tabs.json");
            std::fs::create_dir_all(location.parent().expect("data parent"))?;
            let temp = location.with_extension("json.tmp");
            std::fs::write(&temp, serde_json::to_vec_pretty(&self.store)?)?;
            std::fs::rename(temp, location)
        })();
        if let Err(error) = result {
            self.set_error(crate::i18n::ai::err_save_tags(&error), cx);
        }
    }

    fn control(&mut self) -> Result<&RpcClient, String> {
        let project = self.project();
        if !self.controls.contains_key(&project) {
            let host = match &self.host {
                Some(host) => host.clone(),
                None => rpc::Host::shared(&self.settings.ai)?,
            };
            self.host = Some(host.clone());
            self.controls
                .insert(project.clone(), RpcClient::connect(host, &self.cwd, None, self.wake.clone()));
            self.error = None;
        }
        Ok(&self.controls[&project])
    }
    fn set_error(&mut self, error: impl Into<String>, cx: &mut Context<Self>) {
        let message = error.into();
        if self.error.as_deref() == Some(message.as_str()) {
            return;
        }
        self.error = Some(message);
        self.error_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(6))
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.error = None;
                cx.notify();
            });
        });
    }

    fn clear_error(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.error_task = Task::ready(());
        cx.notify();
    }

    fn command(&mut self, value: Value, cx: &mut Context<Self>) {
        if let Err(error) = self.control().and_then(|client| client.send(value)) {
            self.set_error(error, cx);
        }
        cx.notify();
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.command(json!({"type":"list_sessions"}), cx);
    }
    fn create(&mut self, cx: &mut Context<Self>) {
        self.drawer = false;
        self.history_expanded = false;
        self.history_page_direction = 0;
        self.renaming = None;
        if self.creating.insert(self.project()) {
            self.command(json!({"type":"create_session"}), cx);
        }
    }
    pub fn active_tasks(&self) -> Vec<(String, String, bool)> {
        let project = self.project();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        if let Some(entries) = self.histories.get(&project) {
            for entry in entries {
                let session = self
                    .sessions
                    .get(&(project.clone(), entry.id.clone()))
                    .map(|tab| tab.state.borrow());
                let waiting = session.as_ref().is_some_and(|v| v.pending_ui.is_some()) || entry.waiting;
                let running = session.as_ref().is_some_and(|v| v.is_streaming) || entry.running;
                if running || waiting {
                    let title = session
                        .and_then(|v| v.session_name.clone())
                        .unwrap_or_else(|| entry.title());
                    seen.insert(entry.id.clone());
                    out.push((entry.id.clone(), title, waiting));
                }
            }
        }
        for ((proj, id), tab) in &self.sessions {
            if proj != &project || seen.contains(id) {
                continue;
            }
            let v = tab.state.borrow();
            let waiting = v.pending_ui.is_some();
            if v.is_streaming || waiting {
                let title = v
                    .session_name
                    .clone()
                    .unwrap_or_else(|| crate::i18n::ai::NEW_SESSION.get().into());
                out.push((id.clone(), title, waiting));
            }
        }
        out
    }

    fn release_if_idle(&mut self, project: &str, id: &str, cx: &mut Context<Self>) {
        let identity = (project.to_owned(), id.to_owned());
        let running = self.sessions.get(&identity).is_some_and(|tab| {
            let session = tab.state.borrow();
            session.is_streaming || session.pending_ui.is_some()
        });
        if self.sessions.contains_key(&identity) {
            self.command(json!({"type":"release", "sessionId":id}), cx);
            if !running {
                self.sessions.remove(&identity);
            }
        }
    }

    pub fn activate(&mut self, id: String, cx: &mut Context<Self>) {
        let project = self.project();
        let previous = self
            .store
            .projects
            .get(&project)
            .and_then(|tabs| tabs.active.clone());
        if self.sessions.contains_key(&(project.clone(), id.clone())) {
            self.command(json!({"type":"retain", "sessionId":id}), cx);
        }
        let tabs = self.store.projects.entry(project.clone()).or_default();
        tabs.tabs = vec![id.clone()];
        tabs.active = Some(id.clone());
        if let Some(prev_id) = previous.filter(|prev| prev != &id) {
            self.release_if_idle(&project, &prev_id, cx);
        }
        self.drawer = false;
        self.history_expanded = false;
        self.history_page_direction = 0;
        self.renaming = None;
        self.save(cx);
        cx.notify();
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        // Drain conversation routes before control-route settlement can dispose
        // of a closed tab. Background sessions run on the same scheduler.
        for tab in self.sessions.values() {
            let changes = tab.state.borrow_mut().poll();
            if let Some(changes) = changes {
                tab.view.update(cx, |view, cx| view.apply_session_changes(changes, cx));
            }
        }
        let batch: Vec<_> = self
            .controls
            .iter()
            .flat_map(|(project, client)| {
                client
                    .inbound
                    .try_iter()
                    .map(|item| (project.clone(), item))
                    .collect::<Vec<_>>()
            })
            .collect();
        if batch.is_empty() {
            return;
        }
        for (project, item) in batch {
            match item {
                RpcInbound::Response {
                    command,
                    success,
                    data,
                    error,
                } => {
                    if !success {
                        if let Some(error) = error {
                            self.set_error(error, cx);
                        }
                        if command == "create_session" {
                            self.creating.remove(&project);
                        }
                        continue;
                    }
                    let data = data.expect("successful host response data");
                    match command.as_str() {
                        "list_sessions" => match serde_json::from_value::<Vec<HistoryEntry>>(
                            data["sessions"].clone(),
                        ) {
                            Ok(history) => {
                                // Blank sessions have no JSONL until their first message; do not restore vanished tabs.
                                if self.restoring.remove(&project) {
                                    let tabs =
                                        self.store.projects.entry(project.clone()).or_default();
                                    tabs.tabs
                                        .retain(|id| history.iter().any(|entry| &entry.id == id));
                                    if !tabs
                                        .active
                                        .as_ref()
                                        .is_some_and(|id| tabs.tabs.contains(id))
                                    {
                                        tabs.active = tabs.tabs.last().cloned();
                                    }
                                    self.sessions.retain(|(owner, id), _| {
                                        owner != &project || tabs.tabs.contains(id)
                                    });
                                    let empty = tabs.tabs.is_empty();
                                    self.save(cx);
                                    if empty && project == self.project() && self.opened {
                                        self.create(cx);
                                    }
                                }
                                self.histories.insert(project.clone(), history);
                            }
                            Err(error) => self.set_error(crate::i18n::ai::err_sessions_json(&error), cx),
                        },
                        "create_session" => {
                            self.creating.remove(&project);
                            let id = data["sessionId"]
                                .as_str()
                                .expect("created session id")
                                .to_owned();
                            let previous = self
                                .store
                                .projects
                                .get(&project)
                                .and_then(|tabs| tabs.active.clone());
                            let tabs = self.store.projects.entry(project.clone()).or_default();
                            tabs.tabs = vec![id.clone()];
                            tabs.active = Some(id.clone());
                            if let Some(prev_id) = previous.filter(|prev| prev != &id) {
                                self.release_if_idle(&project, &prev_id, cx);
                            }
                            self.pending_focus = Some((project.clone(), id));
                            self.save(cx);
                            if let Some(client) = self.controls.get(&project) {
                                let _ = client.send(json!({"type":"list_sessions"}));
                            }
                        }
                        "delete_session" => {
                            let mut need_create = false;
                            if let Some(id) = self.deleted.remove(&project) {
                                let tabs = self.store.projects.entry(project.clone()).or_default();
                                tabs.tabs.retain(|tab| tab != &id);
                                if tabs.active.as_ref() == Some(&id) {
                                    tabs.active = tabs.tabs.last().cloned();
                                    need_create = tabs.active.is_none()
                                        && project == self.project()
                                        && self.opened;
                                }
                                self.sessions.remove(&(project.clone(), id));
                                self.save(cx);
                            }
                            if let Some(client) = self.controls.get(&project) {
                                let _ = client.send(json!({"type":"list_sessions"}));
                            }
                            if need_create {
                                self.create(cx);
                            }
                        }
                        "set_pinned" => {
                            let id = data["sessionId"].as_str().expect("pinned session id");
                            let pinned = data["pinned"].as_bool().expect("saved pin state");
                            if let Some(entry) = self.histories.get_mut(&project)
                                .and_then(|history| history.iter_mut().find(|entry| entry.id == id))
                            {
                                entry.pinned = pinned;
                            }
                        }
                        _ => {}
                    }
                }
                RpcInbound::WorkspaceTool(request) => {
                    // Project control routes stay alive even when the originating tab is hidden.
                    cx.emit(AiPaneEvent::WorkspaceTool(request));
                }
                RpcInbound::Event(event) => {
                    let kind = event["type"].as_str().unwrap_or("");
                    if let Some(entry) = self.histories.get_mut(&project)
                        .and_then(|rows| rows.iter_mut().find(|row| event["sessionId"] == row.id))
                    {
                        if kind == "session_status" {
                            entry.running = event["isStreaming"] == true;
                            entry.waiting = event["waiting"] == true;
                            entry.failed = event["failed"] == true;
                            if let Some(modified) = event["modified"].as_str() {
                                entry.modified = modified.to_owned();
                            }
                            if let Some(preview) = event["firstMessage"].as_str() {
                                entry.preview = preview.to_owned();
                            }
                        } else if kind == "session_info_changed" {
                            entry.name = event["name"].as_str().map(str::to_owned);
                        }
                    }
                    if kind == "agent_settled" {
                        let id = event["sessionId"]
                            .as_str()
                            .expect("session event id")
                            .to_owned();
                        if !self
                            .store
                            .projects
                            .get(&project)
                            .is_some_and(|tabs| tabs.tabs.contains(&id))
                        {
                            self.sessions.remove(&(project.clone(), id));
                        }
                    }
                }
                RpcInbound::Exited(_) => {
                    self.set_error(
                        crate::i18n::ai::HOST_EXITED_REOPEN_BANNER.get(),
                        cx,
                    );
                    self.controls.clear();
                    self.host = None;
                }
                _ => {}
            }
        }
        cx.notify();
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.opened = true;
        self.refresh(cx);
        if !self
            .store
            .projects
            .get(&self.project())
            .is_some_and(|tabs| !tabs.tabs.is_empty())
        {
            self.create(cx);
        }
        self.ensure_view(window, cx);
        self.focus(window, cx);
    }
    pub fn respond_workspace_tool(&self, request: &WorkspaceToolRequest, result: Value) {
        if request.action == WorkspaceToolAction::Cancel {
            return;
        }
        if let Some(client) = self.controls.get(&request.project_key) {
            let _ = client.send(json!({ "type": "workspace_tool_response", "channel": request.channel,
                "id": request.id, "sessionId": request.session_id, "result": result }));
        }
    }

    pub fn dismiss_history(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.drawer {
            return false;
        }
        self.drawer = false;
        self.history_expanded = false;
        self.history_page_direction = 0;
        self.renaming = None;
        self.pending_deletion = None;
        self.focus(window, cx);
        cx.notify();
        true
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(id) = self
            .store
            .projects
            .get(&self.project())
            .and_then(|tabs| tabs.active.as_ref())
        {
            if let Some(tab) = self.sessions.get(&(self.project(), id.clone())) {
                let focus = tab.view.read(cx).input.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
        }
    }
    pub fn set_directory(&mut self, cwd: PathBuf, cx: &mut Context<Self>) {
        // Workspace synchronizes these setters on render; avoid filesystem work and notifications then.
        if self.cwd == cwd {
            return;
        }
        let project_key = rpc::project_key(&cwd);
        if project_key == self.project_key {
            return;
        }
        self.cwd = cwd;
        self.project_key = project_key;
        self.drawer = false;
        self.history_expanded = false;
        self.history_page_direction = 0;
        self.renaming = None;
        self.pending_deletion = None;
        if self.opened {
            self.refresh(cx);
            if !self
                .store
                .projects
                .get(&self.project())
                .is_some_and(|tabs| !tabs.tabs.is_empty())
            {
                self.create(cx);
            }
        }
        cx.notify();
    }
    pub fn set_project_name(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.project_name == name {
            return;
        }
        self.project_name = name.clone();
        for ((project, _), tab) in &self.sessions {
            if project == &self.project_key {
                tab.view.update(cx, |view, cx| view.set_project_name(name.clone(), cx));
            }
        }
        cx.notify();
    }

    pub fn refresh_locale(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::ai::SEARCH_SESSIONS_PLACEHOLDER.get(), window, cx);
        });
        self.rename.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::ai::SESSION_NAME_PLACEHOLDER.get(), window, cx);
        });
        for tab in self.sessions.values() {
            tab.view.update(cx, |view, cx| view.refresh_locale(window, cx));
        }
    }

    pub fn sync_settings(&mut self, settings: &AppSettings, cx: &mut Context<Self>) {
        let host_changed = self.settings.ai != settings.ai;
        let view_changed = self.settings.ai_font != settings.ai_font
            || self.settings.ai_font_size != settings.ai_font_size
            || self.settings.ai_font_weight != settings.ai_font_weight
            || self.settings.markdown_line_height != settings.markdown_line_height
            || self.settings.tool_execution_view != settings.tool_execution_view
            || self.settings.block_code_font != settings.block_code_font
            || self.settings.block_code_scale != settings.block_code_scale
            || self.settings.inline_code_font != settings.inline_code_font
            || self.settings.inline_code_scale != settings.inline_code_scale
            // Chat Markdown takes its code fills from the session settings.
            || self.settings.theme.palette.code_background != settings.theme.palette.code_background;
        self.settings = settings.clone();
        if host_changed && self.host.is_some() {
            self.command(json!({"type":"configure", "settings":settings.ai}), cx);
        }
        if view_changed {
            for tab in self.sessions.values() {
                tab.view.update(cx, |view, cx| view.sync_settings(settings, cx));
            }
            cx.notify();
        }
    }
    pub fn set_active_file(&mut self, file: Option<AttachedFile>, cx: &mut Context<Self>) {
        self.attached = file.clone();
        if let Some(id) = self
            .store
            .projects
            .get(&self.project())
            .and_then(|tabs| tabs.active.clone())
        {
            if let Some(tab) = self.sessions.get(&(self.project(), id)) {
                tab.view.update(cx, |view, cx| view.set_active_file(file, cx));
            }
        }
    }

    pub fn refresh_turn_changes(&mut self, session_id: &str, turn_id: &str, cx: &mut Context<Self>) {
        for ((_, id), tab) in &self.sessions {
            if id == session_id {
                let turn = turn_id.to_owned();
                tab.view.update(cx, |view, cx| {
                    view.refresh_turn_changes(Some(turn), cx);
                });
            }
        }
    }
    pub(crate) fn questions(&self, cx: &App) -> Option<Rc<Vec<Question>>> {
        let project = self.project();
        let id = self.store.projects.get(&project)?.active.clone()?;
        Some(self.sessions.get(&(project, id))?.view.read(cx).questions.clone())
    }

    pub(crate) fn attach_question(&mut self, question: Question, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_questions.entry(self.project()).or_default().push(question);
        self.open(window, cx);
    }

    pub(crate) fn remove_question(&mut self, id: &str, cx: &mut Context<Self>) {
        let project = self.project();
        if let Some(pending) = self.pending_questions.get_mut(&project) {
            pending.retain(|q| q.id != id);
        }
        let Some(active) = self
            .store
            .projects
            .get(&project)
            .and_then(|tabs| tabs.active.clone())
        else {
            return;
        };
        if let Some(tab) = self.sessions.get(&(project, active)) {
            tab.view.update(cx, |view, cx| view.remove_question_by_id(id, cx));
        }
    }

    pub fn attach_selection(
        &mut self,
        source: String,
        file: Option<AttachedFile>,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // SDK initialization is asynchronous; a project switch must not move its queued quote elsewhere.
        self.pending_selections
            .insert(self.project(), (source, file, text));
        self.open(window, cx);
    }
    fn ensure_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.project();
        let Some(id) = self
            .store
            .projects
            .get(&project)
            .and_then(|tabs| tabs.active.clone())
        else {
            return;
        };
        let identity = (project, id.clone());
        if let Err(error) = self.control() {
            self.set_error(error, cx);
            return;
        }
        let host = self.host.clone().expect("connected host");
        let pending = self.pending_questions.remove(&identity.0).unwrap_or_default();
        if let Some(tab) = self.sessions.get(&identity) {
            for q in pending {
                tab.view.update(cx, |view, cx| view.put_question(q, window, cx));
            }
            let restarted = tab.state.borrow_mut().reconnect(host);
            if restarted {
                tab.view.update(cx, |view, cx| view.open(window, cx));
            }
            if let Some((source, file, text)) = self.pending_selections.remove(&identity.0) {
                tab.view.update(cx, |view, cx| {
                    view.attach_selection(source, file, None, text, window, cx)
                });
            }
            return;
        }
        let state = Rc::new(RefCell::new(Session::new(host, self.cwd.clone(), id, self.wake.clone())));
        state.borrow_mut().connect();
        let view = cx.new(|cx| {
            ChatPane::new(
                state.clone(),
                self.settings.clone(),
                self.math.clone(),
                window,
                cx,
            )
        });
        view.update(cx, |view, cx| {
            view.set_project_name(self.project_name.clone(), cx);
            view.set_active_file(self.attached.clone(), cx);
            view.open(window, cx);
        });
        if let Some((source, file, text)) = self.pending_selections.remove(&identity.0) {
            view.update(cx, |view, cx| {
                view.attach_selection(source, file, None, text, window, cx)
            });
        }
        let subscription = cx.subscribe(&view, |_, _, event: &AiPaneEvent, cx| match event {
            AiPaneEvent::ReviewTurn {
                session,
                turn,
                root,
                focus_path,
            } => cx.emit(AiPaneEvent::ReviewTurn {
                session: session.clone(),
                turn: turn.clone(),
                root: root.clone(),
                focus_path: focus_path.clone(),
            }),
            AiPaneEvent::UndoTurn {
                session,
                turn,
                root,
            } => cx.emit(AiPaneEvent::UndoTurn {
                session: session.clone(),
                turn: turn.clone(),
                root: root.clone(),
            }),
            AiPaneEvent::QuestionsChanged => cx.emit(AiPaneEvent::QuestionsChanged),
            AiPaneEvent::LocateQuestion(question) => cx.emit(AiPaneEvent::LocateQuestion(question.clone())),
            AiPaneEvent::WorkspaceTool(_) =>
                unreachable!("workspace tool requests use the project control route"),
            AiPaneEvent::UndoTags(items) => cx.emit(AiPaneEvent::UndoTags(items.clone())),
            AiPaneEvent::OpenFile(path) => cx.emit(AiPaneEvent::OpenFile(path.clone())),
            AiPaneEvent::OpenLink(path, anchor) => cx.emit(AiPaneEvent::OpenLink(path.clone(), anchor.clone())),
            AiPaneEvent::BackToHub => cx.emit(AiPaneEvent::BackToHub),
            AiPaneEvent::ToggleMaximize => cx.emit(AiPaneEvent::ToggleMaximize),
            AiPaneEvent::OpenMermaidLightbox { tree, image } => {
                cx.emit(AiPaneEvent::OpenMermaidLightbox {
                    tree: Arc::clone(tree),
                    image: Arc::clone(image),
                });
            }
            AiPaneEvent::OpenTableLightbox { markdown } => {
                cx.emit(AiPaneEvent::OpenTableLightbox {
                    markdown: markdown.clone(),
                });
            }
        });
        let observe = cx.observe(&view, |_, _, cx| cx.notify());
        for q in pending {
            view.update(cx, |view, cx| view.put_question(q, window, cx));
        }
        self.sessions.insert(identity, SessionTab { view, state, _subscriptions: [subscription, observe] });
    }

    fn delete(&mut self, id: String, confirmed: bool, cx: &mut Context<Self>) {
        self.deleted.insert(self.project(), id.clone());
        self.command(
            json!({"type":"delete_session", "sessionId":id, "confirmed":confirmed}),
            cx,
        );
        self.pending_deletion = None;
    }

    fn render_history_row(
        &self,
        entry: &HistoryEntry,
        active_id: Option<&str>,
        palette: Palette,
        font_size: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let project = self.project();
        let id = entry.id.clone();
        let open = id.clone();
        let pin = id.clone();
        let rename = id.clone();
        let delete = id.clone();
        let session = self
            .sessions
            .get(&(project, id.clone()))
            .map(|tab| tab.state.borrow());
        let waiting = session.as_ref().is_some_and(|v| v.pending_ui.is_some()) || entry.waiting;
        let running = session.as_ref().is_some_and(|v| v.is_streaming) || entry.running;
        let failed = entry.failed;
        let title = session
            .as_ref()
            .and_then(|v| v.session_name.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| entry.title());
        let initial = title.clone();
        let pinned = entry.pinned;
        let is_active = active_id == Some(id.as_str());
        let is_renaming = self.renaming.as_ref() == Some(&id);
        let row_group: SharedString = format!("history-row-{id}").into();

        let text_color = gpui_kit::rgb(palette.text);
        let muted_color = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let pressed_bg = gpui_kit::rgb(palette.pressed);
        let accent_color = gpui_kit::rgb(palette.accent);
        let danger_fg = gpui_kit::rgb(palette.danger);
        let danger_bg = palette.danger_surface();
        let active_bg = mix_color(
            palette.surface,
            palette.accent,
            if palette.is_dark() { 0.24 } else { 0.14 },
        );
        let pin_tint = mix_color(palette.surface, palette.accent, 0.045);

        let status_dot = if waiting {
            Some(gpui_kit::rgb(0xd97706))
        } else if running {
            Some(accent_color)
        } else if failed {
            Some(danger_fg)
        } else {
            None
        };
        let pin_tip = if pinned {
            crate::i18n::ai::UNPIN.get()
        } else {
            crate::i18n::ai::PIN.get()
        };

        div()
            .id(SharedString::from(format!("history-{id}")))
            .group(row_group.clone())
            .h(px(34.))
            .flex_shrink_0()
            .px(SPACING.inset)
            .rounded(RADIUS.control)
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .when(is_active, |row| row.bg(active_bg))
            .when(!is_active && pinned, |row| row.bg(pin_tint))
            .cursor_pointer()
            .when(!is_active, |row| row.hover(move |s| s.bg(hover_bg)))
            .on_click(cx.listener(move |pane, _, _, cx| {
                if pane.renaming.as_ref() != Some(&open) {
                    pane.activate(open.clone(), cx);
                }
            }))
            .child(
                div()
                    .w(px(14.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if let Some(dot) = status_dot {
                        div()
                            .size(px(6.))
                            .rounded_full()
                            .bg(dot)
                            .into_any_element()
                    } else {
                        crate::ui::icon(IconName::TextAlignStart)
                            .size(px(13.5))
                            .text_color(if is_active { accent_color } else { muted_color })
                            .into_any_element()
                    }),
            )
            .child(if is_renaming {
                div()
                    .flex_1()
                    .min_w_0()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        crate::ui::TextField::new(&self.rename)
                            .compact()
                            .surface_bg()
                            .text_size(px(font_size)),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .when(is_active, |el| el.font_medium())
                    .text_color(text_color)
                    .child(title)
                    .into_any_element()
            })
            .when(!is_renaming, |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .child(
                            div()
                                .id(SharedString::from(format!("pin-{id}")))
                                .size(px(22.))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(if pinned { accent_color } else { muted_color })
                                .when(!pinned, |btn| {
                                    btn.opacity(0.0)
                                        .group_hover(row_group.clone(), |s| s.opacity(1.0))
                                })
                                .hover(move |s| {
                                    s.bg(pressed_bg)
                                        .text_color(if pinned { accent_color } else { text_color })
                                })
                                .folio_tooltip("ai-history", pin_tip)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    cx.stop_propagation();
                                    pane.command(
                                        json!({"type":"set_pinned","sessionId":pin,"pinned":!pinned}),
                                        cx,
                                    );
                                }))
                                .child(crate::ui::icon(IconName::Pin).size(px(12.5))),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("rename-{id}")))
                                .size(px(22.))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(muted_color)
                                .opacity(0.0)
                                .group_hover(row_group.clone(), |s| s.opacity(1.0))
                                .hover(move |s| s.bg(pressed_bg).text_color(text_color))
                                .folio_tooltip("ai-history", crate::i18n::ai::RENAME.get())
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |pane, _, window, cx| {
                                    cx.stop_propagation();
                                    pane.renaming = Some(rename.clone());
                                    pane.rename.update(cx, |input, cx| {
                                        input.set_value(initial.clone(), window, cx);
                                        input.focus(window, cx);
                                    });
                                    cx.notify();
                                }))
                                .child(crate::ui::icon(IconName::PencilLine).size(px(12.5))),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("delete-{id}")))
                                .size(px(22.))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(muted_color)
                                .opacity(0.0)
                                .group_hover(row_group, |s| s.opacity(1.0))
                                .hover(move |s| s.bg(danger_bg).text_color(danger_fg))
                                .folio_tooltip("ai-history", crate::i18n::ai::DELETE_SESSION.get())
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    cx.stop_propagation();
                                    pane.pending_deletion =
                                        Some((delete.clone(), running || waiting));
                                    cx.notify();
                                }))
                                .child(crate::ui::icon(IconName::Trash).size(px(12.5))),
                        ),
                )
            })
            .into_any_element()
    }

    fn history(&self, cx: &mut Context<Self>) -> AnyElement {
        const RECENT_LIMIT: usize = 5;
        const ROW_H: f32 = 34.;
        let row_gap = f32::from(SPACING.inline_tight);
        // 4px list padding keeps inner rows concentric with the 12px popover: 12 - 4 = 8.
        let list_pad = 2.0 * f32::from(SPACING.inline_tight);

        let palette = active_palette();
        let ui_font = crate::ui::sans_font(&self.settings.ai_font);
        let font_size = (self.settings.ai_font_size as f32 - 2.).clamp(11.5, 13.5);
        let active_id = self
            .store
            .projects
            .get(&self.project())
            .and_then(|tabs| tabs.active.as_deref());

        let mut all_rows: Vec<HistoryEntry> = self
            .histories
            .get(&self.project())
            .cloned()
            .unwrap_or_default();
        // Keep pinned sessions first, then most recently modified.
        all_rows.sort_by(|left, right| {
            right
                .pinned
                .cmp(&left.pinned)
                .then_with(|| right.modified.cmp(&left.modified))
        });

        let has_more = all_rows.len() > RECENT_LIMIT;
        let compact_shown = all_rows.len().min(RECENT_LIMIT);
        let compact_height = if compact_shown == 0 {
            48.
        } else {
            list_pad
                + compact_shown as f32 * ROW_H
                + compact_shown.saturating_sub(1) as f32 * row_gap
                + if has_more {
                    ROW_H + row_gap + 2.0 * f32::from(SPACING.inline_tight)
                } else {
                    0.
                }
        };

        let query = if self.history_expanded {
            self.search.read(cx).value().to_lowercase()
        } else {
            String::new()
        };
        let mut filtered_rows: Vec<(usize, HistoryEntry)> = if self.history_expanded {
            all_rows
                .iter()
                .filter_map(|entry| {
                    fuzzy_rank(&entry.title(), &query).map(|rank| (rank, entry.clone()))
                })
                .collect()
        } else {
            Vec::new()
        };
        filtered_rows.sort_by(|(left_rank, left), (right_rank, right)| {
            left_rank
                .cmp(right_rank)
                .then_with(|| right.pinned.cmp(&left.pinned))
                .then_with(|| right.modified.cmp(&left.modified))
        });

        let expanded_list_h = if filtered_rows.is_empty() {
            56.
        } else {
            (list_pad
                + filtered_rows.len() as f32 * ROW_H
                + filtered_rows.len().saturating_sub(1) as f32 * row_gap)
                .min(340.)
        };
        // Header (38px) + Search bar (42px) + list
        let expanded_height = 80. + expanded_list_h;

        let target_height = if self.history_expanded {
            expanded_height
        } else {
            compact_height
        };
        let from_height = if self.history_page_direction != 0 && self.history_from_height > 0. {
            self.history_from_height
        } else {
            target_height
        };

        let text_color = gpui_kit::rgb(palette.text);
        let muted_color = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);

        let page_content: AnyElement = if !self.history_expanded {
            div()
                .p(SPACING.inline_tight)
                .flex()
                .flex_col()
                .gap(SPACING.inline_tight)
                .children(
                    all_rows
                        .iter()
                        .take(RECENT_LIMIT)
                        .map(|entry| self.render_history_row(entry, active_id, palette, font_size, cx)),
                )
                .when(has_more, |list| {
                    list.child(
                        div()
                            .mt(SPACING.inline_tight)
                            .pt(SPACING.inline_tight)
                            .border_t_1()
                            .border_color(palette.divider())
                            .child(
                                div()
                                    .id("ai-history-more")
                                    .h(px(ROW_H))
                                    .px(SPACING.inset)
                                    .rounded(RADIUS.control)
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .cursor_pointer()
                                    .text_color(text_color)
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(move |pane, _, window, cx| {
                                        pane.history_from_height = compact_height;
                                        pane.history_expanded = true;
                                        pane.history_page_direction = 1;
                                        pane.history_page_anim_gen =
                                            pane.history_page_anim_gen.wrapping_add(1);
                                        pane.history_scroll.set_offset(point(px(0.), px(0.)));
                                        pane.search.update(cx, |input, cx| {
                                            input.set_value(String::new(), window, cx);
                                            input.focus(window, cx);
                                        });
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .w(px(14.))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                crate::ui::icon(IconName::Ellipsis)
                                                    .size(px(14.))
                                                    .text_color(muted_color),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(crate::i18n::ai::MORE_SESSIONS.get()),
                                    )
                                    .child(
                                        crate::ui::icon(IconName::ChevronRight)
                                            .size(px(13.5))
                                            .text_color(muted_color),
                                    ),
                            ),
                    )
                })
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(38.))
                        .flex_shrink_0()
                        .px(SPACING.inset_compact)
                        .flex()
                        .items_center()
                        .border_b_1()
                        .border_color(palette.divider())
                        .child(
                            div()
                                .id("ai-history-back")
                                .flex_1()
                                .h(px(30.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.control)
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .cursor_pointer()
                                .text_color(text_color)
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(move |pane, _, window, cx| {
                                    pane.history_from_height = expanded_height;
                                    pane.history_expanded = false;
                                    pane.history_page_direction = -1;
                                    pane.history_page_anim_gen =
                                        pane.history_page_anim_gen.wrapping_add(1);
                                    pane.renaming = None;
                                    pane.search.update(cx, |input, cx| {
                                        input.set_value(String::new(), window, cx);
                                    });
                                    cx.notify();
                                }))
                                .child(
                                    crate::ui::icon(IconName::ChevronLeft)
                                        .size(px(14.))
                                        .text_color(muted_color),
                                )
                                .child(div().font_medium().child(crate::i18n::ai::BACK.get())),
                        ),
                )
                .child(
                    div()
                        .h(px(42.))
                        .flex_shrink_0()
                        .px(SPACING.inset_compact)
                        .flex()
                        .items_center()
                        .child(
                            div().w_full().child(
                                DropdownSearchField::new(&self.search)
                                    .text_size(px(font_size))
                                    .font_family(ui_font.clone()),
                            ),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("ai-history-list")
                                .size_full()
                                .py(SPACING.inset_compact)
                                .pl(SPACING.inset_compact)
                                .pr(px(16.))
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .overflow_y_scroll()
                                .track_scroll(&self.history_scroll)
                                .when(filtered_rows.is_empty(), |list| {
                                    list.child(
                                        div()
                                            .py(SPACING.stack)
                                            .text_center()
                                            .text_color(muted_color)
                                            .child(crate::i18n::ai::NO_MATCHING_SESSIONS.get()),
                                    )
                                })
                                .children(filtered_rows.into_iter().map(|(_, entry)| {
                                    self.render_history_row(
                                        &entry, active_id, palette, font_size, cx,
                                    )
                                })),
                        )
                        .child(
                            div()
                                .absolute()
                                .right_0()
                                .top(px(4.))
                                .bottom(px(4.))
                                .child(crate::ui::scrollbar_vertical(&self.history_scroll)),
                        ),
                )
                .into_any_element()
        };

        let animated_page: AnyElement =
            if self.history_page_direction != 0 && !cx.reduce_motion() {
                let slide_from = if self.history_page_direction > 0 {
                    18.0_f32
                } else {
                    -18.0_f32
                };
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(page_content)
                    .with_animation(
                        ("ai-history-page-slide", self.history_page_anim_gen),
                        Animation::new(Duration::from_millis(210)).with_easing(ease_out_quint()),
                        move |el, t| el.ml(px(slide_from * (1. - t))).opacity(0.25 + 0.75 * t),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(page_content)
                    .into_any_element()
            };

        let card = crate::ui::popover_card("ai-history-popover")
            .w(px(256.))
            .font_family(ui_font)
            .text_size(px(font_size))
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(animated_page);

        if self.history_page_direction != 0
            && (from_height - target_height).abs() > 0.5
            && !cx.reduce_motion()
        {
            card.with_animation(
                ("ai-history-height", self.history_page_anim_gen),
                Animation::new(Duration::from_millis(210)).with_easing(ease_out_quint()),
                move |el, t| el.h(px(from_height + (target_height - from_height) * t)),
            )
            .into_any_element()
        } else {
            card.h(px(target_height)).into_any_element()
        }
    }
}

// Substrings rank above ordered-character matches; stable sorting preserves pin/activity order.
fn fuzzy_rank(title: &str, query: &str) -> Option<usize> {
    let title = title.to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    if let Some(index) = title.find(query) {
        return Some(index);
    }
    let mut chars = title.chars();
    for ch in query.chars() {
        if !chars.by_ref().any(|candidate| candidate == ch) {
            return None;
        }
    }
    Some(title.len() + 1000)
}

impl Render for AiPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_view(window, cx);
        if let Some((project, id)) = self.pending_focus.take() {
            // Apply focus after the new textarea mounts; the toolbar click must not reclaim it.
            let this = cx.entity().downgrade();
            window.on_next_frame(move |window, cx| {
                let _ = this.update(cx, |pane, cx| {
                    if pane.project_key == project
                        && pane
                            .store
                            .projects
                            .get(&project)
                            .and_then(|tabs| tabs.active.as_ref())
                            == Some(&id)
                    {
                        pane.focus(window, cx);
                    }
                });
            });
        }
        let project = self.project();
        let palette = active_palette();
        let active = self
            .store
            .projects
            .get(&project)
            .and_then(|tabs| tabs.active.clone());
        let displayed_view = active.as_ref().map(|id| (project.clone(), id.clone()));
        if self.displayed_view != displayed_view {
            // A background conversation keeps its draft, but must retire its transient selection UI.
            if let Some(tab) = self.displayed_view.as_ref().and_then(|key| self.sessions.get(key)) {
                tab.view.update(cx, |view, cx| {
                    view.question_overflow = None;
                    view.editing_question = None;
                    view.dismiss_quote(cx);
                });
            }
            self.displayed_view = displayed_view;
            cx.emit(AiPaneEvent::QuestionsChanged);
        }
        let active_entry = active.as_ref().and_then(|id| {
            self.histories
                .get(&project)
                .into_iter()
                .flatten()
                .find(|entry| &entry.id == id)
        });
        let active_session = active
            .as_ref()
            .and_then(|id| self.sessions.get(&(project.clone(), id.clone())))
            .map(|tab| tab.state.borrow());
        let active_title = active_session
            .as_ref()
            .and_then(|v| v.session_name.as_deref())
            .map(|s| single_line_text(s, None))
            .filter(|s| !s.is_empty())
            .or_else(|| active_entry.map(HistoryEntry::title))
            .unwrap_or_else(|| crate::i18n::ai::NEW_SESSION.get().into());
        let active_waiting = active_session.as_ref().is_some_and(|v| v.pending_ui.is_some())
            || active_entry.is_some_and(|e| e.waiting);
        let active_running = active_session.as_ref().is_some_and(|v| v.is_streaming)
            || active_entry.is_some_and(|e| e.running);
        let active_dot = if active_waiting {
            Some(gpui_kit::rgb(0xd97706))
        } else if active_running {
            Some(gpui_kit::rgb(palette.accent))
        } else {
            None
        };
        drop(active_session);
        let active_view = active.and_then(|id| self.sessions.get(&(project, id)).map(|tab| tab.view.clone()));

        let header_bg = palette.surface;
        div()
            .id("ai-manager")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .rounded(px(crate::ui::PANEL_RADIUS))
            .bg(gpui_kit::rgb(palette.surface))
            .text_color(gpui_kit::rgb(palette.text))
            .font_family(crate::ui::sans_font(&self.settings.ai_font))
            .text_size(px(self.settings.ai_font_size as f32))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|pane, _, _, cx| {
                    if pane.drawer {
                        pane.drawer = false;
                        pane.history_expanded = false;
                        pane.history_page_direction = 0;
                        pane.renaming = None;
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .h(px(crate::ui::PANE_HEADER_HEIGHT))
                    .px(SPACING.inset_compact)
                    .overflow_hidden()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .rounded_t(px(crate::ui::PANEL_RADIUS))
                    .bg(gpui_kit::rgb(header_bg))
                    .border_b_1()
                    .border_color(gpui_kit::rgb(palette.divider))
                    .child(with_folio_tooltip(
                        "ai-back-to-hub-tip",
                        "right-panel-header",
                        crate::i18n::common::BACK_TO_HUB.get(),
                        crate::ui::panel_toolbar_button("ai-back-to-hub", palette, cx)
                            .icon(crate::ui::icon(IconName::ChevronLeft).size(px(15.)))
                            .accessibility_label(crate::i18n::common::BACK_TO_HUB.get())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(AiPaneEvent::BackToHub))),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(SPACING.inline_tight)
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .when_some(active_dot, |el, dot| {
                                el.child(
                                    div()
                                        .size(px(6.))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(dot),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(13.))
                                    .font_medium()
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(active_title),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(with_folio_tooltip(
                                        "ai-history-tip",
                                        "right-panel-header",
                                        crate::i18n::ai::MORE_MENU.get(),
                                        crate::ui::panel_toolbar_button(
                                            "ai-history",
                                            palette,
                                            cx,
                                        )
                                        .selected(self.drawer)
                                        .toggled(self.drawer)
                                        .icon(
                                            crate::ui::icon(IconName::EllipsisVertical)
                                                .size(px(15.)),
                                        )
                                        .accessibility_label(crate::i18n::ai::MORE_MENU.get())
                                        .on_click(cx.listener(|pane, _, window, cx| {
                                            pane.drawer = !pane.drawer;
                                            pane.history_expanded = false;
                                            pane.history_page_direction = 0;
                                            pane.renaming = None;
                                            if pane.drawer {
                                                pane.drawer_anim_gen =
                                                    pane.drawer_anim_gen.wrapping_add(1);
                                                pane.search.update(cx, |input, cx| {
                                                    input.set_value(String::new(), window, cx);
                                                });
                                                pane.refresh(cx);
                                            }
                                            cx.notify();
                                        })),
                                    )),
                            )
                            .when_some(active_view.clone(), |row, view| {
                                let label = crate::i18n::ai::FIND_TRANSCRIPT.get();
                                row.child(with_folio_tooltip(
                                    "ai-find-tip",
                                    "right-panel-header",
                                    format!("{label} ({})", self.settings.key_for("md_find")),
                                    crate::ui::panel_toolbar_button("ai-find", palette, cx)
                                        .icon(crate::ui::icon(IconName::Search).size(px(15.)))
                                        .accessibility_label(label)
                                        .on_click(move |_, window, cx| {
                                            view.update(cx, |pane, cx| pane.open_find(window, cx));
                                        }),
                                ))
                            })
                            .child(with_folio_tooltip(
                                "ai-add-tab-tip",
                                "right-panel-header",
                                crate::i18n::ai::START_NEW_CHAT.get(),
                                crate::ui::panel_toolbar_button("ai-add-tab", palette, cx)
                                    .icon(crate::ui::icon(IconName::SquarePen).size(px(15.)))
                                    .accessibility_label(crate::i18n::ai::START_NEW_CHAT.get())
                                    .on_click(cx.listener(|pane, _, _, cx| pane.create(cx))),
                            ))
                            .child(with_folio_tooltip(
                                "ai-maximize-tip",
                                "right-panel-header",
                                crate::i18n::ai::MAXIMIZE_RESTORE.get(),
                                crate::ui::panel_toolbar_button("ai-maximize", palette, cx)
                                    .icon(crate::ui::icon(IconName::Maximize2).size(px(15.)))
                                    .accessibility_label(crate::i18n::ai::MAXIMIZE_RESTORE.get())
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(AiPaneEvent::ToggleMaximize)
                                    })),
                            )),
                    ),
            )
            .when_some(self.error.clone(), |root, error| {
                root.child(
                    div()
                        .px(SPACING.inset)
                        .py(SPACING.inline_tight)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline)
                        .bg(mix_color(palette.surface, palette.danger, 0.1))
                        .text_xs()
                        .text_color(gpui_kit::rgb(palette.danger))
                        .child(div().flex_1().min_w_0().child(error))
                        .child(with_folio_tooltip(
                            "dismiss-ai-error-tip",
                            "ai-error-banner",
                            crate::i18n::common::CLOSE.get(),
                            Button::new("dismiss-ai-error")
                                .ghost()
                                .compact()
                                .with_size(px(14.))
                                .w(px(18.))
                                .h(px(18.))
                                .flex_shrink_0()
                                .icon(crate::ui::icon(IconName::Close))
                                .accessibility_label(crate::i18n::common::CLOSE.get())
                                .on_click(cx.listener(|pane, _, _, cx| pane.clear_error(cx))),
                        )),
                )
            })
            .when_some(
                active_view,
                |root, view| root.child(div().flex_1().min_h_0().child(view)),
            )
            .when_some(
                crate::ui::popover_panel(
                    "ai-history-panel",
                    self.drawer,
                    &self.history_presence,
                    div()
                        .absolute()
                        .top(px(42.))
                        .right_2()
                        .child(self.history(cx)),
                    crate::ui::RevealAnchor::TopRight,
                    px(crate::ui::PANE_HEADER_HEIGHT),
                    cx.listener(|pane, _, _, cx| {
                        pane.drawer = false;
                        pane.history_expanded = false;
                        pane.history_page_direction = 0;
                        pane.renaming = None;
                        cx.notify();
                    }),
                    cx.reduce_motion(),
                    window,
                ),
                |root, panel| root.child(panel),
            )
            .when_some(self.pending_deletion.clone(), |root, (id, active_task)| {
                let prompt = if active_task {
                    crate::i18n::ai::DELETE_ACTIVE_SESSION_MSG.get()
                } else {
                    crate::i18n::ai::DELETE_SESSION_MSG.get()
                };
                let confirm_label = if active_task {
                    crate::i18n::ai::STOP_AND_DELETE.get()
                } else {
                    crate::i18n::common::DELETE.get()
                };
                let confirm_card = crate::ui::popover_card("ai-delete-confirm")
                    .w(px(284.))
                    .p(SPACING.inset_surface)
                    .font_family(crate::ui::sans_font(&self.settings.ai_font))
                    .flex()
                    .flex_col()
                    .gap(SPACING.stack)
                    .text_size(px(12.5))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().text_color(gpui_kit::rgb(palette.text)).child(prompt))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(SPACING.inline)
                            .child(
                                crate::ui::button_secondary(
                                    "cancel-ai-delete",
                                    crate::i18n::common::CANCEL.get(),
                                )
                                .text_size(px(12.))
                                .px(SPACING.inset)
                                .on_click(cx.listener(|pane, _, _, cx| {
                                    pane.pending_deletion = None;
                                    cx.notify();
                                })),
                            )
                            .child(
                                crate::ui::button_danger("confirm-ai-delete", confirm_label)
                                    .text_size(px(12.))
                                    .on_click(cx.listener(move |pane, _, _, cx| {
                                        pane.delete(id.clone(), active_task, cx)
                                    })),
                            ),
                    );
                root.child(
                    deferred(
                        div()
                            .absolute()
                            .top(px(44.))
                            .right_2()
                            .child(crate::ui::popover_enter(
                                confirm_card,
                                "ai-delete-confirm-enter",
                                crate::ui::PopoverDirection::Down,
                            )),
                    )
                    .with_priority(6),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::HistoryEntry;

    #[test]
    fn history_entry_title_collapses_newlines_and_limits_chars() {
        let entry = HistoryEntry {
            id: "s1".into(),
            name: None,
            preview: "@图论证明通关(第八章).md\n\n选出你认为最困难的三个证明".into(),
            modified: String::new(),
            pinned: false,
            running: false,
            waiting: false,
            failed: false,
        };
        assert_eq!(
            entry.title(),
            "@图论证明通关(第八章).md 选出你认为最困难的三个证明"
        );
    }

    #[test]
    fn history_entry_title_prefers_single_line_name_and_handles_blank() {
        let named = HistoryEntry {
            id: "s2".into(),
            name: Some("  标题第一行\n标题第二行  ".into()),
            preview: "ignored".into(),
            modified: String::new(),
            pinned: false,
            running: false,
            waiting: false,
            failed: false,
        };
        assert_eq!(named.title(), "标题第一行 标题第二行");

        let blank = HistoryEntry {
            id: "s3".into(),
            name: Some(" \n\t ".into()),
            preview: "  \r\n ".into(),
            modified: String::new(),
            pinned: false,
            running: false,
            waiting: false,
            failed: false,
        };
        assert_eq!(blank.title(), crate::i18n::ai::NEW_SESSION.get());
    }
}
