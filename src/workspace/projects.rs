//! Project selection, workspace restoration and navigation persistence.

use super::{Workspace, OpenProject, dialogs::{Dialog, DialogButtons}};
use crate::{
    files::{self, FileKind, ProjectFile},
    model::{Engine, Project, WorkspaceLocation},
    storage,
    ui::{FolioContextMenuExt, FolioTooltipExt},
};
use folio_ui::{DropdownSearchField, RADIUS, SPACING};
use gpui_kit::{
    assets::IconName, base::StyledExt, component::{input::{InputEvent, InputState}},
    prelude::FluentBuilder, *,
};
use std::{collections::{BTreeMap, BTreeSet}, io, path::{Path, PathBuf}};
use super::documents::DocumentWatch;
use crate::model::{ProjectConfig, WorkspaceSession};
use crate::markdown::links;

pub(super) fn project_monogram(name: &str) -> String {
    let trimmed = name.trim();
    let Some(first_char) = trimmed.chars().next() else {
        return "P".to_owned();
    };
    if !first_char.is_ascii() {
        return first_char.to_string();
    }
    let tokens: Vec<&str> = trimmed
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    if tokens.len() >= 2 {
        let mut out = String::with_capacity(2);
        if let Some(a) = tokens[0].chars().next() {
            out.push(a.to_ascii_uppercase());
        }
        if let Some(b) = tokens[1].chars().next() {
            out.push(b.to_ascii_uppercase());
        }
        if !out.is_empty() {
            return out;
        }
    }
    let letters: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(2)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if letters.is_empty() {
        "P".to_owned()
    } else {
        letters
    }
}

pub(super) struct ProjectMenu {
    open: bool,
    presence: std::cell::RefCell<crate::ui::MotionPresence>,
    search: Entity<InputState>,
}

impl ProjectMenu {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::workspace::SEARCH_PROJECTS_PLACEHOLDER.get())
        });
        cx.subscribe_in(
            &search,
            window,
            |app, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    if !app.project_menu.open {
                        return;
                    }
                    let query = input.read(cx).value().trim().to_lowercase();
                    let matched_id = app
                        .projects
                        .registered()
                        .iter()
                        .find(|project| {
                            query.is_empty() || project.name.to_lowercase().contains(&query)
                        })
                        .map(|project| project.id.clone());
                    if let Some(id) = matched_id {
                        app.close_project_menu(cx);
                        app.trash.dismiss();
                        app.switch_project(&id, window, cx);
                    }
                }
                _ => {}
            },
        )
        .detach();
        Self {
            open: false,
            presence: std::cell::RefCell::new(crate::ui::MotionPresence::default()),
            search,
        }
    }

    pub(super) fn refresh_locale(&self, window: &mut Window, cx: &mut App) {
        self.search.update(cx, |input, cx| {
            input.set_placeholder(
                crate::i18n::workspace::SEARCH_PROJECTS_PLACEHOLDER.get(),
                window,
                cx,
            );
        });
    }
}

/// Project registration and saved navigation. The session key is set only after
/// selection preflight succeeds, so startup never saves an empty window into a session.
pub(super) struct Projects {
    saved_projects: Vec<Project>,
    default_workspace: Project,
    config: ProjectConfig,
    workspace_sessions: BTreeMap<String, WorkspaceSession>,
    pub(super) loose_files: BTreeSet<String>,
    loose_modified: Option<std::time::SystemTime>,
    #[cfg(windows)]
    pub(super) file_events: BTreeMap<String, crate::instance::FileEvent>,
    active_session: Option<String>,
    switch_task: Option<(WorkspaceLocation, Task<()>)>,
    pub(super) link_task: Option<Task<()>>,
    awaiting_drafts: Option<PreparedProject>,
    recent_listings: Vec<ProjectListing>,
}

type MarkdownStamps = BTreeMap<String, Option<(i64, i64)>>;

struct ProjectListing {
    id: String,
    root: PathBuf,
    files: Vec<ProjectFile>,
    folders: Vec<String>,
}

impl ProjectListing {
    fn scan(project: &Project) -> io::Result<(Self, MarkdownStamps)> {
        let root = project.root_path();
        let mut stamps = BTreeMap::new();
        let (files, folders) = files::list_project_with(&root, |file, entry| {
            if file.kind == FileKind::Markdown {
                // Windows already supplies size and mtime in the directory entry.
                stamps.insert(file.path.clone(), entry.metadata().ok().map(links::metadata_stamp));
            }
        })?;
        Ok((Self { id: project.id.clone(), root, files, folders }, stamps))
    }
}

struct PreparedProject {
    project: Project,
    watcher: DocumentWatch,
    listing: ProjectListing,
    stamps: Option<MarkdownStamps>,
}

impl PreparedProject {
    fn load(project: Project, cached: Option<(ProjectListing, Vec<String>)>) -> io::Result<Self> {
        let root = project.root_path();
        if project.id == "__folio_default" {
            std::fs::create_dir_all(&root)?;
        }
        // Start watching before enumeration so changes during indexing are queued.
        let watcher = DocumentWatch::new(Some(&root))?;
        if let Some((listing, paths)) = cached
            && !paths.is_empty()
            && paths.iter().all(|path| files::project_path(&root, path).is_ok_and(|p| p.is_file()))
        {
            return Ok(Self { project, watcher, listing, stamps: None });
        }
        let (listing, stamps) = ProjectListing::scan(&project)?;
        Ok(Self { project, watcher, listing, stamps: Some(stamps) })
    }
}

impl Projects {
    fn take_cached_listing(&mut self, project: &Project) -> Option<(ProjectListing, Vec<String>)> {
        let session = self.workspace_sessions.get(&project.id)?;
        let root = project.root_path();
        let index = self.recent_listings.iter()
            .position(|entry| entry.id == project.id && entry.root == root)?;
        let paths = session.tabs.iter().chain(&session.reading_panes).cloned().collect();
        Some((self.recent_listings.remove(index), paths))
    }

    fn project_by_id(&self, id: &str) -> Option<&Project> {
        if id == "__folio_default" {
            Some(&self.default_workspace)
        } else {
            self.registered().iter().find(|project| project.id == id)
        }
    }

    pub(super) fn load(external_files: bool) -> (Self, WorkspaceLocation) {
        let config = storage::load_projects().expect(crate::i18n::workspace::ERR_LOAD_PROJECTS.get());
        let mut workspace_sessions =
            storage::load_workspace_sessions().expect(crate::i18n::workspace::ERR_LOAD_SESSIONS.get());
        // The old default session contained external paths, never default-space files.
        if let Some(session) = workspace_sessions.remove("default") {
            workspace_sessions.insert("loose".into(), session);
        }
        let loose_files = storage::load_loose_files(!external_files)
            .expect(crate::i18n::workspace::ERR_LOAD_SESSIONS.get());
        // Only the active tab is restored. Membership is independent of open tabs.
        for session in workspace_sessions.values_mut() {
            let keep = if !session.active.is_empty() && session.tabs.contains(&session.active) {
                Some(session.active.clone())
            } else {
                session.tabs.last().cloned()
            };
            session.tabs = keep.iter().cloned().collect();
            session.active = keep.unwrap_or_default();
        }
        let initial_location = if external_files {
            workspace_sessions.remove("loose");
            WorkspaceLocation::LooseFiles
        } else {
            config.active_workspace.clone().unwrap_or_else(|| {
                config.active_id.clone().map(WorkspaceLocation::Project).unwrap_or(
                    if workspace_sessions.contains_key("loose") {
                        WorkspaceLocation::LooseFiles
                    } else { WorkspaceLocation::Default }
                )
            })
        };
        let default_workspace = Project {
            id: "__folio_default".into(),
            name: "默认空间".into(),
            folder: dirs::home_dir().expect("用户主目录存在").join(".Folio").to_string_lossy().into_owned(),
            main_file: String::new(),
            engine: Engine::Xelatex,
            shell_escape: false,
            document_engines: Default::default(),
        };
        (Self {
            default_workspace, saved_projects: config.projects.clone(), config, workspace_sessions, loose_files,
            loose_modified: None,
            #[cfg(windows)]
            file_events: BTreeMap::new(),
            active_session: None, switch_task: None, link_task: None, awaiting_drafts: None,
            recent_listings: Vec::new(),
        }, initial_location)
    }

    pub(super) fn directory(&self) -> Option<&Project> {
        if self.is_default() {
            return Some(&self.default_workspace);
        }
        self.config
            .projects
            .iter()
            .find(|project| Some(&project.id) == self.config.active_id.as_ref())
    }

    pub(super) fn active_id(&self) -> Option<&str> {
        self.config.active_id.as_deref()
    }

    pub(super) fn pending_location(&self) -> Option<&WorkspaceLocation> {
        self.switch_task.as_ref().map(|(location, _)| location)
    }

    pub(super) fn cancel_switch(&mut self) {
        self.switch_task = None;
    }

    pub(super) fn is_default(&self) -> bool {
        self.config.active_workspace == Some(WorkspaceLocation::Default)
    }

    pub(super) fn registered(&self) -> &[Project] {
        &self.config.projects
    }

    /// Moves `id` to the front of recent projects and prunes IDs no longer registered.
    pub(super) fn touch_recent_project(&mut self, id: &str) {
        if !self.config.projects.iter().any(|project| project.id == id) {
            return;
        }
        self.config
            .recent_project_ids
            .retain(|existing| existing != id && self.config.projects.iter().any(|p| p.id == *existing));
        self.config.recent_project_ids.insert(0, id.to_owned());
    }

    /// Returns up to `limit` recently visited projects, backfilling from registration order.
    pub(super) fn recent_projects(&self, limit: usize) -> Vec<&Project> {
        if limit == 0 {
            return Vec::new();
        }
        let mut ordered = Vec::with_capacity(limit.min(self.config.projects.len()));
        for id in &self.config.recent_project_ids {
            if let Some(project) = self.config.projects.iter().find(|project| &project.id == id)
                && !ordered.iter().any(|added: &&Project| added.id == project.id)
            {
                ordered.push(project);
                if ordered.len() >= limit {
                    return ordered;
                }
            }
        }
        for project in &self.config.projects {
            if !ordered.iter().any(|added| added.id == project.id) {
                ordered.push(project);
                if ordered.len() >= limit {
                    break;
                }
            }
        }
        ordered
    }

    pub(super) fn record_loose_file(&mut self, path: &str) -> io::Result<()> {
        if self.directory().is_none() && !self.loose_files.contains(path) {
            self.loose_files = storage::update_loose_files(|paths| { paths.insert(path.to_owned()); })?;
        }
        Ok(())
    }

    pub(super) fn sync_loose_files(&mut self) -> io::Result<bool> {
        let path = storage::data_directory()?.join("loose-files.json");
        let modified = std::fs::metadata(&path)?.modified()?;
        if self.loose_modified == Some(modified) {
            return Ok(false);
        }
        let files = storage::read_json(&path)?;
        self.loose_modified = Some(modified);
        let changed = self.loose_files != files;
        self.loose_files = files;
        Ok(changed)
    }

    pub(super) fn save(&mut self) -> io::Result<()> {
        storage::save_projects(&self.config, &self.saved_projects)?;
        self.saved_projects.clone_from(&self.config.projects);
        Ok(())
    }

    fn active_project_mut(&mut self) -> Option<&mut Project> {
        self.config.projects.iter_mut()
            .find(|project| Some(&project.id) == self.config.active_id.as_ref())
    }

    pub(super) fn rename(&mut self, id: &str, name: String) -> io::Result<()> {
        if name.is_empty() {
            return Err(io::Error::other(crate::i18n::workspace::ERR_PROJECT_NAME_EMPTY.get()));
        }
        self.config.projects.iter_mut().find(|project| project.id == id)
            .expect("menu project exists").name = name;
        self.save()
    }

    pub(super) fn relocate_main_file(&mut self, old: &str, new: &str) {
        if self.default_workspace.main_file == old
            && self.directory().is_some_and(|p| p.id == self.default_workspace.id)
        {
            self.default_workspace.main_file = new.to_owned();
        }
        if let Some(project) = self.active_project_mut()
            && project.main_file == old
        {
            project.main_file = if files::is_tex(Path::new(new)) { new.to_owned() } else { String::new() };
        }
    }

    pub(super) fn remove_main_file(&mut self, id: &str) -> io::Result<()> {
        if id == self.default_workspace.id {
            self.default_workspace.main_file.clear();
        } else if let Some(project) = self.config.projects.iter_mut().find(|project| project.id == id) {
            project.main_file.clear();
        }
        self.save()
    }

    pub(super) fn restore_main_file(&mut self, id: &str, path: &str) -> io::Result<()> {
        if id == self.default_workspace.id && self.default_workspace.main_file.is_empty() {
            self.default_workspace.main_file = path.to_owned();
        } else if let Some(project) = self.config.projects.iter_mut().find(|project| project.id == id && project.main_file.is_empty()) {
            project.main_file = path.to_owned();
            self.save()?;
        }
        Ok(())
    }
}

impl Workspace {
    pub(in crate::workspace) fn canonical_project_root(&self) -> Option<PathBuf> {
        self.projects
            .directory()
            .and_then(|project| dunce::canonicalize(project.root_path()).ok())
    }

    pub(super) fn metadata_db_path(&self) -> Option<PathBuf> {
        match self.projects.directory() {
            Some(project) => Some(storage::project_metadata_path(&project.root_path())),
            None => storage::loose_metadata_path().ok(),
        }
    }

    pub(super) fn set_engine(&mut self, engine: Engine, cx: &mut Context<Self>) {
        if self.build.is_running() {
            return;
        }
        let active_target = self.compile_target();
        if let Some(project) = self.projects.active_project_mut() {
            let target = active_target
                .as_deref()
                .filter(|t| files::is_tex(Path::new(t)))
                .unwrap_or(&project.main_file.clone())
                .to_owned();
            project.set_document_engine(&target, engine);
            if let Err(error) = self.projects.save() {
                self.report(error, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn toggle_shell_escape(&mut self, cx: &mut Context<Self>) {
        if self.build.is_running() {
            return;
        }
        if let Some(project) = self.projects.active_project_mut() {
            project.shell_escape = !project.shell_escape;
            if let Err(error) = self.projects.save() {
                self.report(error, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn enable_shell_escape(&mut self, cx: &mut Context<Self>) {
        if self.build.is_running() {
            return;
        }
        if let Some(project) = self.projects.active_project_mut() {
            if !project.shell_escape {
                project.shell_escape = true;
                if let Err(error) = self.projects.save() {
                    self.report(error, cx);
                }
                cx.notify();
            }
        }
    }

    pub(super) fn set_main_file(&mut self, file: &str, cx: &mut Context<Self>) {
        self.documents.keep_document(file);
        if self.build.is_running() {
            return;
        }
        self.projects.active_project_mut().expect("main file belongs to project").main_file = file.to_owned();
        if let Err(error) = self.projects.save() {
            self.report(error, cx);
        }
        cx.notify();
    }

    pub(super) fn active_project_name(&self) -> Option<String> {
        self.projects.directory()
            .filter(|project| project.id != "__folio_default")
            .map(|project| project.name.clone())
    }

    pub(super) fn terminal_directory(&self) -> PathBuf {
        self.projects.directory().map(Project::root_path)
            .or_else(|| (!self.documents.active().is_empty()).then(|| self.document_path(self.documents.active())).and_then(|path| path.parent().map(Path::to_path_buf)))
            .unwrap_or_else(|| dirs::home_dir().expect("user home"))
    }

    // Save only navigation state; documents themselves remain authoritative on disk.
    pub(super) fn remember_session(&mut self) -> io::Result<()> {
        let Some(key) = self.projects.active_session.clone() else {
            return Ok(());
        };
        let session = WorkspaceSession {
            tabs: self.documents.tabs().to_vec(),
            active: self.documents.active().to_owned(),
            reading_panes: self.documents.reading_panes().to_vec(),
            collapsed_folders: Some(self.tree.collapsed_folders().clone()),
        };
        #[cfg(windows)]
        {
            let events = &mut self.projects.file_events;
            events.retain(|path, _| key == "loose" && (session.tabs.contains(path) || session.reading_panes.contains(path)));
            if key == "loose" {
                for path in session.tabs.iter().chain(&session.reading_panes) {
                    if !events.contains_key(path) {
                        events.insert(path.clone(), crate::instance::FileEvent::open(Path::new(path))?.0);
                    }
                }
            }
        }
        storage::queue_workspace_session(&key, Some(session.clone()));
        self.projects.workspace_sessions.insert(key, session);
        Ok(())
    }

    fn cache_departing_listing(&mut self) {
        let Some(project) = self.projects.directory() else { return };
        if self.projects.active_session.as_deref() != Some(&project.id) {
            return;
        }
        let (files, folders) = self.tree.take_listing();
        let entry = ProjectListing { id: project.id.clone(), root: project.root_path(), files, folders };
        let recent = &mut self.projects.recent_listings;
        recent.retain(|old| old.id != entry.id);
        recent.insert(0, entry);
        recent.truncate(3);
    }

    pub(super) fn select_loose_files(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        if self.build.is_busy() {
            return Err(io::Error::other(crate::i18n::workspace::ERR_WAIT_BUILD_SWITCH_WORKSPACE.get()));
        }
        self.projects.switch_task = None;
        let departing_db = self
            .projects
            .directory()
            .map(|p| storage::project_metadata_path(&p.root_path()));
        let watcher = DocumentWatch::new(None)?;
        self.recycle_unused_on_departure(window, cx);
        self.remember_session()?;
        self.cache_departing_listing();
        self.projects.link_task = None;
        self.trash.dismiss();
        self.tags.reset();
        if let Some(db) = departing_db {
            storage::close_metadata_db(&db);
        }
        self.tool_requests.clear_tag_proposals();
        self.documents.replace_watch(watcher);
        self.projects.config.active_id = None;
        self.projects.config.active_workspace = Some(WorkspaceLocation::LooseFiles);
        self.projects.active_session = Some("loose".into());
        self.tree.clear_directory();
        self.build.reset_workspace(window, cx);
        self.clear_open_documents(window, cx);

        let session = self.projects.workspace_sessions
            .get("loose")
            .cloned()
            .unwrap_or_default();
        for path in &session.tabs {
            if !self.projects.loose_files.contains(path) { continue; }
            let path = Path::new(path);
            if files::is_relevant(path) && path.is_file()
                && let Err(error) = self.open_standalone_file(path, window, cx)
            {
                self.report(error, cx);
            }
        }
        for path in &session.reading_panes {
            if !self.projects.loose_files.contains(path) { continue; }
            let path = Path::new(path);
            if files::is_relevant(path) && path.is_file() {
                match self.prepare_standalone_file(path) {
                    Ok(file) => { self.open_reading_pane(&file, window, cx); }
                    Err(error) => self.report(error, cx),
                }
            }
        }
        self.documents.restore_active_tab(&session.active);
        self.refresh_tags(cx);
        self.projects.save()?;
        self.remember_session()?;
        self.refresh_active_backlinks(cx);
        self.reset_rag_sync_on_project_switch(cx);
        self.reset_graph_after_project_switch(cx);
        self.cards = super::CardViews::new(self.math.clone(), &self.settings, window, cx);
        self.reset_database_after_project_switch(cx);
        self.reset_latex_on_project_switch();
        self.refresh_scholar_imported_map(cx);
        cx.notify();
        Ok(())
    }

    pub(super) fn select_project(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        if self.build.is_busy() {
            return Err(io::Error::other(crate::i18n::workspace::ERR_WAIT_BUILD_SWITCH_WORKSPACE.get()));
        }
        self.projects.switch_task = None;
        let project = self.projects.project_by_id(id).expect("selected project exists").clone();
        self.activate_project(PreparedProject::load(project, None)?, window, cx)
    }

    fn activate_project(
        &mut self, prepared: PreparedProject, window: &mut Window, cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let PreparedProject { project, watcher, listing, stamps } = prepared;
        let departing_db = self
            .projects
            .directory()
            .filter(|current| current.id != project.id)
            .map(|p| storage::project_metadata_path(&p.root_path()));
        if departing_db.is_some() {
            self.recycle_unused_on_departure(window, cx);
        }
        self.remember_session()?;
        let id = project.id.as_str();
        let default_space = id == "__folio_default";
        let previous_pdf = storage::data_directory()?
            .join("builds")
            .join(&project.id)
            .join("preview.pdf");

        self.cache_departing_listing();
        self.projects.recent_listings.retain(|entry| entry.id != id);
        self.trash.dismiss();
        self.tags.reset();
        if let Some(db) = departing_db {
            storage::close_metadata_db(&db);
        }
        self.tool_requests.clear_tag_proposals();
        self.projects.active_session = Some(id.to_owned());
        if default_space {
            self.projects.config.active_id = None;
            self.projects.config.active_workspace = Some(WorkspaceLocation::Default);
        } else {
            self.projects.config.active_id = Some(id.to_owned());
            self.projects.config.active_workspace = Some(WorkspaceLocation::Project(id.to_owned()));
            self.projects.touch_recent_project(id);
        }
        self.documents.replace_watch(watcher);
        self.tree.replace_listing(listing.files, listing.folders);
        self.projects.link_task = None;
        self.refresh_tags(cx);
        self.notice = None;
        self.build.reset_workspace(window, cx);
        self.clear_open_documents(window, cx);
        self.tree.reset_selection();
        if previous_pdf.exists() {
            self.publish_build_preview(previous_pdf, window, cx);
        }
        let session = self.projects.workspace_sessions.get(id).cloned().unwrap_or_default();
        self.tree.restore_collapsed_folders(session.collapsed_folders);
        for path in &session.tabs {
            if let Some(file) = self.tree.files().iter().find(|file| &file.path == path).cloned()
                && let Err(error) = self.open_file(&file, window, cx)
            {
                self.report(error, cx);
            }
        }
        for path in &session.reading_panes {
            if let Some(file) = self.tree.files().iter().find(|file| &file.path == path).cloned() {
                self.open_reading_pane(&file, window, cx);
            }
        }
        if self.documents.tabs().is_empty() {
            let first = self
                .tree.files()
                .iter()
                .find(|file| file.path == project.main_file)
                .or_else(|| self.tree.files().iter().find(|file| file.kind.is_text()))
                .cloned();
            if let Some(first) = first
                && let Err(error) = self.open_file(&first, window, cx)
            {
                self.report(error, cx);
            }
        }
        self.documents.restore_active_tab(&session.active);
        self.refresh_active_markdown_backlinks(cx);
        self.start_project_index(project, stamps, cx);
        self.projects.save()?;
        self.remember_session()?;
        self.refresh_active_canvas_backlinks();
        self.reset_rag_sync_on_project_switch(cx);
        self.reset_graph_after_project_switch(cx);
        self.cards = super::CardViews::new(self.math.clone(), &self.settings, window, cx);
        self.reset_database_after_project_switch(cx);
        self.reset_latex_on_project_switch();
        self.refresh_latex_index(cx);
        self.refresh_scholar_imported_map(cx);
        cx.notify();
        Ok(())
    }

    fn start_project_index(&mut self, project: Project, stamps: Option<MarkdownStamps>, cx: &mut Context<Self>) {
        let revision = self.tree.listing_revision;
        self.projects.link_task = Some(cx.spawn(async move |this, cx| {
            let root = project.root_path();
            let stamps = if let Some(stamps) = stamps {
                stamps
            } else {
                let (project, result) = cx.background_executor().spawn(async move {
                    let result = ProjectListing::scan(&project);
                    (project, result)
                }).await;
                let Ok(Some(stamps)) = this.update(cx, |app, cx| {
                    // Local operations and watcher refreshes own newer listings.
                    if app.tree.listing_revision != revision {
                        app.start_project_index(project, None, cx);
                        return None;
                    }
                    let (listing, stamps) = match result {
                        Ok(scan) => scan,
                        Err(error) => {
                            app.projects.link_task = None;
                            app.report(error, cx);
                            return None;
                        }
                    };
                    if app.tree.files() != listing.files || app.tree.folders() != listing.folders {
                        let previous = app.tree.files().iter().map(|f| f.path.clone()).collect();
                        app.tree.replace_listing(listing.files, listing.folders);
                        app.mark_cards_dirty(cx);
                        app.refresh_tags(cx);
                        app.refresh_active_markdown_backlinks(cx);
                        app.mark_graph_dirty(cx);
                        app.mark_database_dirty(cx);
                        app.reconcile_rag_on_tree_change(&previous);
                        app.schedule_rag_sync();
                        cx.notify();
                    }
                    Some(stamps)
                }) else { return };
                stamps
            };
            let result = cx.background_executor().spawn(async move {
                links::sync_project_markdown_stamps(&storage::project_metadata_path(&root), &root, &stamps)
            }).await;
            let _ = this.update(cx, |app, cx| {
                app.projects.link_task = None;
                match result {
                    Ok(false) => return,
                    Ok(true) => {}
                    Err(error) => app.report(error, cx),
                }
                app.refresh_active_markdown_backlinks(cx);
                app.mark_graph_dirty(cx);
                cx.notify();
            });
        }));
    }
    pub(super) fn switch_project(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Dropping the previous GPUI task cancels its foreground continuation.
        self.projects.switch_task = None;
        if self.build.is_busy() || self.projects.active_session.as_deref() == Some(id) {
            return;
        }
        let project = self.projects.project_by_id(id).expect("selected project exists").clone();
        let cached = self.projects.take_cached_listing(&project);
        let load = cx.background_spawn(async move { PreparedProject::load(project, cached) });
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = load.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.projects.switch_task = None;
                cx.notify();
                if app.dialogs.is_open() || app.build.is_busy() {
                    return;
                }
                match result {
                    Ok(prepared) => {
                        app.projects.awaiting_drafts = Some(prepared);
                        app.finish_project_switch(window, cx);
                    }
                    Err(error) => app.report(error, cx),
                }
            });
        });
        let target = if id == self.projects.default_workspace.id {
            WorkspaceLocation::Default
        } else {
            WorkspaceLocation::Project(id.to_owned())
        };
        self.projects.switch_task = Some((target, task));
        cx.notify();
    }

    fn finish_project_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The old space remains editable throughout the scan. Confirm its latest drafts.
        let confirmed = self.confirm_drafts(cx, Self::finish_project_switch);
        if self.dialogs.is_open() {
            return;
        }
        let prepared = self.projects.awaiting_drafts.take().expect("switch preflight completed");
        if confirmed && !self.build.is_busy()
            && self.projects.project_by_id(&prepared.project.id) == Some(&prepared.project)
            && let Err(error) = self.activate_project(prepared, window, cx)
        {
            self.report(error, cx);
        }
    }

    pub(super) fn switch_to_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_project("__folio_default", window, cx);
    }
    pub(super) fn add_folder(&mut self, folder: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let previous_id = self.projects.config.active_id.clone();
        if let Err(error) = self.remember_session() {
            self.report(error, cx);
            return;
        }
        match storage::add_project(&mut self.projects.config, folder) {
            Ok(project) => {
                self.projects.config.active_id = previous_id;
                if let Err(error) = self.select_project(&project.id, window, cx) {
                    self.report(error, cx);
                }
            }
            Err(error) => self.report(error, cx),
        }
    }
    pub(super) fn add_project(&mut self, _: &OpenProject, window: &mut Window, cx: &mut Context<Self>) {
        if self.build.is_busy()
            || !self.confirm_drafts(cx, |app, window, cx| {
                app.add_project(&OpenProject, window, cx)
            })
        {
            return;
        }
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_title(crate::i18n::workspace::DIALOG_SELECT_PROJECT_FOLDER.get());
        self.dialogs.set_native_open(true);
        cx.spawn_in(window, async move |this, cx| {
            let folder = dialog.pick_folder().await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.dialogs.set_native_open(false);
                if let Some(folder) = folder {
                    app.add_folder(folder.path(), window, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn open_file_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let supported = files::supported_dialog_extensions();
        let supported_refs: Vec<&str> = supported.iter().map(String::as_str).collect();
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_title(crate::i18n::workspace::DIALOG_OPEN_DOCUMENT.get())
            .add_filter(
                crate::i18n::workspace::DIALOG_SUPPORTED_FILES.get(),
                &supported_refs,
            );
        self.dialogs.set_native_open(true);
        cx.spawn_in(window, async move |this, cx| {
            let selected = dialog.pick_file().await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.dialogs.set_native_open(false);
                if let Some(file) = selected
                    && let Err(error) = app.open_path(file.path(), window, cx)
                {
                    app.report(error, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn open_paths(&mut self, paths: Vec<PathBuf>, external: bool, window: &mut Window, cx: &mut Context<Self>) {
        let paths: Result<Vec<_>, _> = paths
            .into_iter()
            .map(|path| dunce::canonicalize(path))
            .collect();
        let paths = match paths {
            Ok(paths) => paths,
            Err(error) => {
                self.report(error, cx);
                return;
            }
        };
        if paths.len() == 1 && paths[0].is_dir() {
            self.add_folder(&paths[0], window, cx);
            return;
        }
        if paths.iter().any(|path| path.is_dir()) {
            self.report(crate::i18n::workspace::ERR_SINGLE_PROJECT_OR_DOCS.get(), cx);
            return;
        }
        let mut project_files = Vec::new();
        let mut default_space_files = Vec::new();
        let mut default_files = Vec::new();
        let project_root = self.canonical_project_root();
        for path in paths {
            if !files::is_relevant(&path) {
                self.report(
                    crate::i18n::workspace::err_unsupported_file_type(&path),
                    cx,
                );
                return;
            }
            if external {
                default_files.push(path);
            } else if let Some(root) = &project_root
                && let Ok(relative) = path.strip_prefix(root)
            {
                let relative = relative.to_string_lossy().replace('\\', "/");
                project_files.push(ProjectFile {
                    kind: FileKind::for_open_path(&path),
                    path: relative,
                });
            } else if path.starts_with(self.projects.default_workspace.root_path()) {
                default_space_files.push(path);
            } else {
                default_files.push(path);
            }
        }
        for file in project_files {
            if let Err(error) = self.open_file(&file, window, cx) {
                self.report(error, cx);
                return;
            }
        }
        if !default_space_files.is_empty() {
            let retry_paths = default_space_files.clone();
            if !self.confirm_drafts(cx, move |app, window, cx| app.open_paths(retry_paths, external, window, cx)) {
                return;
            }
            if let Err(error) = self.select_project("__folio_default", window, cx) {
                self.report(error, cx);
                return;
            }
            for path in default_space_files {
                let relative = path.strip_prefix(self.projects.default_workspace.root_path()).unwrap().to_string_lossy().replace('\\', "/");
                let file = ProjectFile { kind: FileKind::for_open_path(&path), path: relative };
                if let Err(error) = self.open_file(&file, window, cx) { self.report(error, cx); return; }
            }
        }
        if default_files.is_empty() {
            return;
        }
        if self.projects.directory().is_some() {
            let retry_paths = default_files.clone();
            if !self.confirm_drafts(cx, move |app, window, cx| {
                app.open_paths(retry_paths, external, window, cx);
            }) {
                return;
            }
            if let Err(error) = self.select_loose_files(window, cx) {
                self.report(error, cx);
                return;
            }
        }
        for path in default_files {
            if let Err(error) = self.open_standalone_file(&path, window, cx) {
                self.report(error, cx);
                return;
            }
        }
        self.refresh_tags(cx);
    }

    pub(super) fn open_path(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        self.open_paths(vec![path.to_path_buf()], false, window, cx);
        Ok(())
    }

    pub(super) fn remove_project(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let retry_id = id.to_owned();
        let removing = self.dialogs.has_response(Dialog::RemoveProject);
        if self.build.is_busy()
            || (!removing
                && !self.confirm_drafts(cx, move |app, window, cx| {
                    app.remove_project(&retry_id, window, cx)
                }))
        {
            return;
        }
        let retry_id = id.to_owned();
        if self.ask(
            Dialog::RemoveProject,
            crate::i18n::workspace::DIALOG_REMOVE_PROJECT_TITLE.get().into(),
            crate::i18n::workspace::DIALOG_REMOVE_PROJECT_BODY.get().into(),
            DialogButtons::Confirm(crate::i18n::workspace::DIALOG_REMOVE_PROJECT_CONFIRM.get().into()),
            cx,
            move |app, window, cx| app.remove_project(&retry_id, window, cx),
        ) != Some(rfd::MessageDialogResult::Ok)
        {
            return;
        }
        if let Err(error) = self.remember_session() {
            self.report(error, cx);
            return;
        }
        let departing_db = self
            .projects
            .project_by_id(id)
            .map(|p| storage::project_metadata_path(&p.root_path()));
        self.projects.config.projects.retain(|project| project.id != id);
        self.projects.config.recent_project_ids.retain(|recent_id| recent_id != id);
        self.projects.workspace_sessions.remove(id);
        self.projects.recent_listings.retain(|entry| entry.id != id);
        if let Some(db) = departing_db {
            storage::close_metadata_db(&db);
        }
        if let Err(error) = storage::save_workspace_session(id, None) {
            self.report(error, cx);
        }
        if self.projects.config.active_id.as_deref() == Some(id) {
            self.projects.config.active_id = None;
            self.projects.active_session = None;
            if let Some(project) = self.projects.config.projects.first() {
                let id = project.id.clone();
                if let Err(error) = self.select_project(&id, window, cx) {
                    self.report(error, cx);
                }
            } else if let Err(error) = self.select_loose_files(window, cx) {
                self.report(error, cx);
            }
        }
        if let Err(error) = self.projects.save() {
            self.report(error, cx);
        }
        cx.notify();
    }

    pub(super) fn open_new_window(&mut self, cx: &mut Context<Self>) {
        let result = self
            .remember_session()
            .and_then(|_| storage::flush_pending_workspace_sessions())
            .and_then(|_| std::env::current_exe())
            .and_then(|exe| {
                std::process::Command::new(exe)
                    .spawn()
                    .map(|_| ())
            });
        if let Err(error) = result {
            self.report(error, cx);
        }
    }

    pub(super) fn switch_to_loose_files(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.projects.switch_task = None;
        self.trash.dismiss();
        if self.projects.directory().is_none() {
            cx.notify();
            return;
        }
        if self.build.is_busy()
            || !self.confirm_drafts(cx, |app, window, cx| {
                if let Err(error) = app.select_loose_files(window, cx) {
                    app.report(error, cx);
                }
            })
        {
            cx.notify();
            return;
        }
        if let Err(error) = self.select_loose_files(window, cx) {
            self.report(error, cx);
        }
    }

    pub(super) fn is_project_menu_open(&self) -> bool {
        self.project_menu.open
    }

    pub(super) fn toggle_project_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_menu.open {
            self.close_project_menu(cx);
        } else {
            self.open_project_menu(window, cx);
        }
    }

    pub(super) fn open_project_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.project_menu.open = true;
        let search = self.project_menu.search.clone();
        search.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        window.defer(cx, move |window, cx| {
            search.update(cx, |input, cx| input.focus(window, cx));
        });
        cx.notify();
    }

    pub(super) fn close_project_menu(&mut self, cx: &mut Context<Self>) {
        if self.project_menu.open {
            self.project_menu.open = false;
            cx.notify();
        }
    }

    pub(super) fn render_space_switcher_button(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.settings.theme.palette;
        let menu_open = self.is_project_menu_open();
        let hover_bg = gpui_kit::rgb(palette.hover);
        let active_bg = gpui_kit::rgb(palette.selection);
        let text = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let on_accent = gpui_kit::rgb(palette.on_accent);

        let active_project = self.projects.active_id().and_then(|id| {
            self.projects
                .registered()
                .iter()
                .find(|project| project.id == id)
                .cloned()
        });
        let (badge, title): (AnyElement, SharedString) = if let Some(project) = active_project.as_ref() {
            let monogram = project_monogram(&project.name);
            (
                div()
                    .size(px(20.))
                    .rounded(px(6.))
                    .flex_shrink_0()
                    .bg(accent)
                    .text_color(on_accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.))
                    .font_semibold()
                    .line_height(relative(1.))
                    .child(monogram)
                    .into_any_element(),
                project.name.clone().into(),
            )
        } else if self.projects.is_default() {
            (
                div()
                    .size(px(20.))
                    .rounded(px(6.))
                    .flex_shrink_0()
                    .bg(palette.accent_alpha(0.14))
                    .text_color(accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::ui::icon(IconName::NotebookPen).size(px(12.)))
                    .into_any_element(),
                crate::i18n::workspace::DEFAULT_SPACE.get().into(),
            )
        } else {
            (
                div()
                    .size(px(20.))
                    .rounded(px(6.))
                    .flex_shrink_0()
                    .bg(gpui_kit::rgb(palette.selection))
                    .text_color(text)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::ui::icon(IconName::Files).size(px(12.)))
                    .into_any_element(),
                crate::i18n::workspace::LOOSE_FILES.get().into(),
            )
        };

        let trigger_font = f32::from(self.settings.interface_font_size).clamp(12., 12.5);
        let trigger = div()
            .id(id)
            .h(px(28.))
            .px(px(5.))
            .pr(SPACING.inline)
            .rounded(px(6.))
            .min_w_0()
            .flex_1()
            .flex()
            .items_center()
            .gap(px(7.))
            .cursor_pointer()
            .text_size(px(trigger_font))
            .font_medium()
            .text_color(text)
            .when(menu_open, |el| el.bg(active_bg))
            .hover(move |s| s.bg(hover_bg))
            .folio_tooltip(
                "projects-bar",
                crate::i18n::workspace::TOOLTIP_PROJECT_SWITCHER.get(),
            )
            .on_click(cx.listener(|app, _, window, cx| {
                app.toggle_project_menu(window, cx);
            }))
            .child(badge)
            .child(div().flex_1().min_w_0().text_ellipsis().child(title))
            .child(
                crate::ui::icon(IconName::ChevronDown)
                    .size(px(12.))
                    .flex_shrink_0()
                    .text_color(muted),
            );

        if let Some(project) = active_project {
            let app = cx.entity();
            let root = project.root_path();
            let id = project.id.clone();
            let name = project.name.clone();
            trigger
                .folio_context_menu(move |menu, _, _| {
                    let root = root.clone();
                    let rename_app = app.clone();
                    let remove_app = app.clone();
                    let rename_id = id.clone();
                    let remove_id = id.clone();
                    let rename_name = name.clone();
                    menu.min_w(px(164.))
                        .item(
                            crate::ui::FolioMenuItem::new(
                                crate::i18n::workspace::MENU_REVEAL_IN_FILE_MANAGER.get(),
                            )
                            .icon(IconName::FolderOpen)
                            .on_click(move |_, _, cx| cx.reveal_path(&root)),
                        )
                        .item(
                            crate::ui::FolioMenuItem::new(
                                crate::i18n::workspace::MENU_RENAME_PROJECT.get(),
                            )
                            .icon(IconName::PencilLine)
                            .on_click(move |_, window, cx| {
                                rename_app.update(cx, |app, cx| {
                                    app.start_rename_project(
                                        rename_id.clone(),
                                        &rename_name,
                                        window,
                                        cx,
                                    );
                                });
                            }),
                        )
                        .separator()
                        .item(
                            crate::ui::FolioMenuItem::new(
                                crate::i18n::workspace::MENU_REMOVE_PROJECT.get(),
                            )
                            .icon(IconName::Trash)
                            .danger()
                            .on_click(move |_, window, cx| {
                                remove_app.update(cx, |app, cx| {
                                    app.remove_project(&remove_id, window, cx)
                                });
                            }),
                        )
                })
                .into_any_element()
        } else if self.projects.is_default() {
            let app = cx.entity();
            trigger
                .folio_context_menu(move |menu, _, _| {
                    let app = app.clone();
                    menu.min_w(px(164.)).item(
                        crate::ui::FolioMenuItem::new(
                            crate::i18n::workspace::MENU_NEW_DEFAULT_MD.get(),
                        )
                        .icon(IconName::NotebookPen)
                        .on_click(move |_, window, cx| {
                            app.update(cx, |app, cx| {
                                app.trash.dismiss();
                                if let Err(error) = app.new_default_markdown(window, cx) {
                                    app.report(error, cx);
                                }
                            });
                        }),
                    )
                })
                .into_any_element()
        } else {
            trigger.into_any_element()
        }
    }

    pub(super) fn render_project_menu_popover(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.project_menu.open;
        if self.zen_mode || !self.project_menu.presence.borrow().should_render(open) {
            return None;
        }
        let palette = self.settings.theme.palette;
        let ui_font = f32::from(self.settings.interface_font_size).clamp(12., 20.);
        let row_font = ui_font.min(12.5);
        let shortcut_font = (row_font - 1.0).max(11.0);
        let row_height = (row_font + 13.0).max(26.0);
        let row_radius = px(6.);
        let divider_color = palette.divider();
        let query = self
            .project_menu
            .search
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let all_projects = self.projects.registered();
        let filtered: Vec<&Project> = all_projects
            .iter()
            .filter(|project| query.is_empty() || project.name.to_lowercase().contains(&query))
            .collect();
        let active_id = self.projects.active_id();
        let is_default = self.projects.is_default();
        let is_loose = self.projects.directory().is_none();
        let loose_count = self.projects.loose_files.len();

        let hover_bg = gpui_kit::rgb(palette.hover);
        let active_bg = gpui_kit::rgb(palette.selection);
        let muted = gpui_kit::rgb(palette.muted);
        let text = gpui_kit::rgb(palette.text);
        let accent = gpui_kit::rgb(palette.accent);
        let on_accent = gpui_kit::rgb(palette.on_accent);
        let danger = gpui_kit::rgb(palette.danger);
        let list_scroll = window
            .use_keyed_state(("project-menu-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();

        let inner_list = div()
            .id("project-menu-scroll")
            .max_h(px(230.))
            .overflow_y_scroll()
            .track_scroll(&list_scroll)
            .px(px(6.))
            .py(px(2.))
            .pr(px(10.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .when(all_projects.is_empty() || filtered.is_empty(), |body| {
                body.child(
                    div()
                        .h(px(row_height))
                        .px(SPACING.inline)
                        .flex()
                        .items_center()
                        .text_size(px(row_font))
                        .text_color(muted)
                        .child(if all_projects.is_empty() {
                            crate::i18n::workspace::NO_PROJECTS_YET.get()
                        } else {
                            crate::i18n::workspace::NO_MATCHING_PROJECTS.get()
                        }),
                )
            })
            .when(!all_projects.is_empty() && !filtered.is_empty(), |body| {
                body.children(filtered.into_iter().map(|project| {
                    let id = project.id.clone();
                    let rename_id = id.clone();
                    let remove_id = id.clone();
                    let name = project.name.clone();
                    let rename_name = name.clone();
                    let monogram = project_monogram(&name);
                    let root = project.root_path();
                    let is_active = active_id == Some(project.id.as_str());
                    let row_group = SharedString::from(format!("pm-row-{}", project.id));

                    let action_btn = |btn_id: SharedString, icon: IconName, hover_fg: Rgba| {
                        div()
                            .id(btn_id)
                            .size(px(18.))
                            .rounded(RADIUS.chip)
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(muted)
                            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                            .child(crate::ui::icon(icon).size(px(11.5)))
                    };

                    div()
                        .id(SharedString::from(format!("project-menu-item-{}", project.id)))
                        .group(row_group.clone())
                        .w_full()
                        .h(px(row_height))
                        .px(SPACING.inline)
                        .rounded(row_radius)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline_tight)
                        .cursor_pointer()
                        .when(is_active, |row| row.bg(active_bg))
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.close_project_menu(cx);
                            app.trash.dismiss();
                            app.switch_project(&id, window, cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .text_size(px(row_font))
                                .when(is_active, |el| el.font_medium())
                                .text_color(text)
                                .child(
                                    div()
                                        .size(px(17.))
                                        .rounded(px(5.))
                                        .flex_shrink_0()
                                        .bg(if is_active {
                                            accent
                                        } else {
                                            gpui_kit::rgb(palette.hover)
                                        })
                                        .text_color(if is_active { on_accent } else { muted })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(9.))
                                        .font_semibold()
                                        .line_height(relative(1.))
                                        .child(monogram),
                                )
                                .child(div().min_w_0().text_ellipsis().child(name)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .flex_shrink_0()
                                .opacity(0.)
                                .group_hover(row_group, |s| s.opacity(1.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    action_btn(
                                        SharedString::from(format!("pm-reveal-{}", project.id)),
                                        IconName::ExternalLink,
                                        text,
                                    )
                                    .folio_tooltip(
                                        "projects-menu",
                                        crate::i18n::workspace::MENU_REVEAL_IN_FILE_MANAGER.get(),
                                    )
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        cx.stop_propagation();
                                        app.close_project_menu(cx);
                                        cx.reveal_path(&root);
                                    })),
                                )
                                .child(
                                    action_btn(
                                        SharedString::from(format!("pm-rename-{}", project.id)),
                                        IconName::PencilLine,
                                        text,
                                    )
                                    .folio_tooltip(
                                        "projects-menu",
                                        crate::i18n::workspace::MENU_RENAME_PROJECT.get(),
                                    )
                                    .on_click(cx.listener(move |app, _, window, cx| {
                                        cx.stop_propagation();
                                        app.close_project_menu(cx);
                                        app.start_rename_project(
                                            rename_id.clone(),
                                            &rename_name,
                                            window,
                                            cx,
                                        );
                                    })),
                                )
                                .child(
                                    action_btn(
                                        SharedString::from(format!("pm-remove-{}", project.id)),
                                        IconName::Trash,
                                        danger,
                                    )
                                    .folio_tooltip(
                                        "projects-menu",
                                        crate::i18n::workspace::MENU_REMOVE_PROJECT.get(),
                                    )
                                    .on_click(cx.listener(move |app, _, window, cx| {
                                        cx.stop_propagation();
                                        app.close_project_menu(cx);
                                        app.remove_project(&remove_id, window, cx);
                                    })),
                                ),
                        )
                }))
            });
        let list_body = div()
            .relative()
            .child(inner_list)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(crate::ui::scrollbar_vertical_popover(&list_scroll)),
            )
            .into_any_element();

        let open_file_shortcut =
            crate::model::AppSettings::format_key_badge(&self.settings.key_for("open_file"));
        let open_project_shortcut =
            crate::model::AppSettings::format_key_badge(&self.settings.key_for("open_project"));

        let action_row = |id: &'static str, icon: IconName, label: &'static str, shortcut: Option<String>| {
            div()
                .id(id)
                .w_full()
                .h(px(row_height))
                .px(SPACING.inline)
                .rounded(row_radius)
                .flex()
                .items_center()
                .justify_between()
                .gap(SPACING.inline)
                .cursor_pointer()
                .text_size(px(row_font))
                .text_color(text)
                .hover(move |s| s.bg(hover_bg))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .min_w_0()
                        .child(crate::ui::icon(icon).size(px(13.)).text_color(muted))
                        .child(label),
                )
                .when_some(shortcut.filter(|s| !s.is_empty()), |row, key| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(shortcut_font))
                            .text_color(muted)
                            .child(key),
                    )
                })
        };

        let inset_divider = || div().mx(px(10.)).my(px(4.)).h(px(1.)).bg(divider_color);

        let built_in_spaces = query.is_empty().then(|| {
            let loose_badge = if loose_count > 9 {
                "9+".to_owned()
            } else {
                loose_count.to_string()
            };
            div()
                .w_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .w_full()
                        .px(px(6.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .id("project-menu-default-space")
                                .w_full()
                                .h(px(row_height))
                                .px(SPACING.inline)
                                .rounded(row_radius)
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .cursor_pointer()
                                .text_size(px(row_font))
                                .text_color(text)
                                .when(is_default, |row| row.bg(active_bg).font_medium())
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.close_project_menu(cx);
                                    app.trash.dismiss();
                                    app.switch_to_default(window, cx);
                                    cx.notify();
                                }))
                                .child(
                                    crate::ui::icon(IconName::NotebookPen)
                                        .size(px(13.5))
                                        .text_color(if is_default { accent } else { muted }),
                                )
                                .child(crate::i18n::workspace::DEFAULT_SPACE.get()),
                        )
                        .child(
                            div()
                                .id("project-menu-loose-files")
                                .w_full()
                                .h(px(row_height))
                                .px(SPACING.inline)
                                .rounded(row_radius)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(SPACING.inline)
                                .cursor_pointer()
                                .text_size(px(row_font))
                                .text_color(text)
                                .when(is_loose, |row| row.bg(active_bg).font_medium())
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.close_project_menu(cx);
                                    app.switch_to_loose_files(window, cx);
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline)
                                        .child(
                                            crate::ui::icon(IconName::Files)
                                                .size(px(13.5))
                                                .text_color(if is_loose { text } else { muted }),
                                        )
                                        .child(crate::i18n::workspace::LOOSE_FILES.get()),
                                )
                                .when(loose_count > 0, |row| {
                                    row.child(
                                        div()
                                            .min_w(px(16.))
                                            .h(px(16.))
                                            .px(SPACING.inline_tight)
                                            .rounded_full()
                                            .bg(if is_loose {
                                                accent
                                            } else {
                                                gpui_kit::rgb(palette.border)
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(10.))
                                            .line_height(relative(1.))
                                            .text_color(if is_loose { on_accent } else { text })
                                            .child(loose_badge),
                                    )
                                }),
                        ),
                )
                .child(inset_divider())
        });

        let popover_card = crate::ui::popover_card("project-menu-popover")
            .w(px(232.))
            .max_h(px(440.))
            .py(px(4.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .w_full()
                    .px(px(10.))
                    .pb(px(4.))
                    .child(
                        DropdownSearchField::new(&self.project_menu.search)
                            .text_size(px(row_font)),
                    ),
            )
            .children(built_in_spaces)
            .child(div().w_full().child(list_body))
            .child(inset_divider())
            .child(
                div()
                    .px(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        action_row(
                            "project-menu-new-window",
                            IconName::ExternalLink,
                            crate::i18n::workspace::MENU_NEW_WINDOW.get(),
                            None,
                        )
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.close_project_menu(cx);
                            app.open_new_window(cx);
                        })),
                    )
                    .child(
                        action_row(
                            "project-menu-open-file",
                            IconName::FolderOpen,
                            crate::i18n::workspace::OPEN_FILE.get(),
                            Some(open_file_shortcut),
                        )
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.close_project_menu(cx);
                            app.open_file_dialog(window, cx);
                        })),
                    )
                    .child(
                        action_row(
                            "project-menu-add",
                            IconName::Plus,
                            crate::i18n::workspace::ADD_LOCAL_PROJECT.get(),
                            Some(open_project_shortcut),
                        )
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.close_project_menu(cx);
                            app.add_project(&OpenProject, window, cx);
                        })),
                    ),
            );

        crate::ui::popover_panel(
            "project-menu-panel",
            open,
            &self.project_menu.presence,
            div()
                .absolute()
                .top(px(crate::ui::TITLEBAR_HEIGHT + 40.))
                .left(px(10.))
                .font_family(crate::ui::sans_font(&self.settings.interface_font))
                .child(popover_card),
            crate::ui::RevealAnchor::TopLeft,
            px(crate::ui::TITLEBAR_HEIGHT),
            cx.listener(|app, _, _, cx| {
                cx.stop_propagation();
                app.close_project_menu(cx);
            }),
            cx.reduce_motion(),
            window,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Projects;
    use crate::model::{Engine, Project, ProjectConfig};
    use std::collections::BTreeMap;

    #[test]
    fn cached_listing_reopens_before_scan_and_rechecks_renamed_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut project = sample_project("notes");
        project.folder = root.to_string_lossy().into_owned();
        std::fs::write(root.join("active.md"), "active").unwrap();
        std::fs::write(root.join("old.md"), "old").unwrap();
        let (listing, _) = super::ProjectListing::scan(&project).unwrap();
        std::fs::rename(root.join("old.md"), root.join("new.md")).unwrap();
        let cached = super::PreparedProject::load(
            project.clone(), Some((listing, vec!["active.md".into()])),
        ).unwrap();
        assert_eq!(cached.listing.files[1].path, "old.md");
        let (fresh, _) = super::ProjectListing::scan(&project).unwrap();
        assert_eq!(fresh.files[1].path, "new.md");
        std::fs::remove_file(root.join("active.md")).unwrap();
        let reopened = super::PreparedProject::load(
            project, Some((fresh, vec!["active.md".into()])),
        ).unwrap();
        assert_eq!(reopened.listing.files.len(), 1);
        assert_eq!(reopened.listing.files[0].path, "new.md");
    }

    #[test]
    #[ignore = "manual space switch I/O benchmark"]
    fn space_switch_io_bench() {
        use std::time::Instant;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        (0..100).for_each(|i| {
            let folder = root.join(i.to_string());
            std::fs::create_dir(&folder).unwrap();
            (0..100).for_each(|j| {
                std::fs::write(folder.join(format!("{j}.md")), "# Note\n[home](../0/0.md)").unwrap();
            });
        });
        let measure = || {
            let mut project = sample_project("bench");
            project.folder = root.to_string_lossy().into_owned();
            let start = Instant::now();
            let prepared = super::PreparedProject::load(project, None).unwrap();
            let listed = start.elapsed();
            super::links::sync_project_markdown_stamps(
                &crate::storage::project_metadata_path(root), root, prepared.stamps.as_ref().unwrap(),
            ).unwrap();
            eprintln!("listing={listed:?} total={:?}", start.elapsed());
            let cached = Some((prepared.listing, vec!["0/0.md".into()]));
            drop(prepared.watcher);
            let start = Instant::now();
            let reopened = super::PreparedProject::load(prepared.project, cached).unwrap();
            eprintln!("cached={:?}", start.elapsed());
            assert!(reopened.stamps.is_none());
        };
        measure();
        measure();
        measure();
        measure();
    }

    fn sample_project(id: &str) -> Project {
        Project {
            id: id.to_owned(),
            name: format!("Project {id}"),
            folder: format!("/tmp/{id}"),
            main_file: String::new(),
            engine: Engine::default(),
            shell_escape: false,
            document_engines: Default::default(),
        }
    }

    fn sample_projects(ids: &[&str], recent: &[&str]) -> Projects {
        Projects {
            default_workspace: sample_project("__folio_default"),
            saved_projects: ids.iter().map(|id| sample_project(id)).collect(),
            config: ProjectConfig {
                projects: ids.iter().map(|id| sample_project(id)).collect(),
                active_id: ids.first().map(|id| (*id).to_owned()),
                active_workspace: None,
                recent_project_ids: recent.iter().map(|id| (*id).to_owned()).collect(),
            },
            workspace_sessions: BTreeMap::new(),
            loose_files: Default::default(),
            loose_modified: None,
            #[cfg(windows)]
            file_events: BTreeMap::new(),
            active_session: None,
            switch_task: None,
            link_task: None,
            awaiting_drafts: None,
            recent_listings: Vec::new(),
        }
    }

    #[test]
    fn touch_recent_project_moves_to_front_and_prunes_stale_ids() {
        let mut projects = sample_projects(&["a", "b", "c"], &["b", "stale", "a"]);
        projects.touch_recent_project("c");
        assert_eq!(projects.config.recent_project_ids, vec!["c", "b", "a"]);

        projects.touch_recent_project("a");
        assert_eq!(projects.config.recent_project_ids, vec!["a", "c", "b"]);

        projects.touch_recent_project("missing");
        assert_eq!(projects.config.recent_project_ids, vec!["a", "c", "b"]);
    }

    #[test]
    fn recent_projects_backfills_legacy_config_and_respects_limit() {
        let projects = sample_projects(&["a", "b", "c", "d"], &[]);
        let top2: Vec<&str> = projects
            .recent_projects(2)
            .into_iter()
            .map(|project| project.id.as_str())
            .collect();
        assert_eq!(top2, vec!["a", "b"]);

        let partial = sample_projects(&["a", "b", "c", "d"], &["c"]);
        let top3: Vec<&str> = partial
            .recent_projects(3)
            .into_iter()
            .map(|project| project.id.as_str())
            .collect();
        assert_eq!(top3, vec!["c", "a", "b"]);
    }

    #[test]
    fn project_monogram_formats_ascii_and_cjk_names() {
        assert_eq!(super::project_monogram("gpui-prototype"), "GP");
        assert_eq!(super::project_monogram("my_thesis_notes"), "MT");
        assert_eq!(super::project_monogram("Folio"), "FO");
        assert_eq!(super::project_monogram("论文笔记"), "论");
        assert_eq!(super::project_monogram("   "), "P");
    }

    #[test]
    fn recent_projects_ignores_removed_ids() {
        let mut projects = sample_projects(&["a", "b", "c"], &["c", "b", "a"]);
        projects.config.projects.retain(|project| project.id != "b");
        projects.config.recent_project_ids.retain(|id| id != "b");
        let ids: Vec<&str> = projects
            .recent_projects(4)
            .into_iter()
            .map(|project| project.id.as_str())
            .collect();
        assert_eq!(ids, vec!["c", "a"]);
    }
}
