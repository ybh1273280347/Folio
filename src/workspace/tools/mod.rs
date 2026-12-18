//! Workspace-side tool handlers resolve the active context and route results back to AI.

mod annotations;
mod canvas;
mod compile;
#[path = "../../database/tool.rs"]
mod database;
mod drawio;
mod graph;
mod rag;
mod tags;

use super::Workspace;
use crate::{
    ai::{WorkspaceToolAction, WorkspaceToolRequest, canonical_project_key},
    model::Project,
};
use gpui_kit::{Context, Window};
use std::{
    collections::{BTreeSet, HashMap},
    io,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

struct ToolProject<'a> {
    project: &'a Project,
    root: PathBuf,
}

impl<'a> ToolProject<'a> {
    fn resolve(project: Option<&'a Project>, requested_key: &str) -> Result<Self, ToolProjectError> {
        let project = project.ok_or(ToolProjectError::DirectoryRequired)?;
        let root = dunce::canonicalize(project.root_path()).map_err(ToolProjectError::Unavailable)?;
        if requested_key != canonical_project_key(&root) {
            return Err(ToolProjectError::Switched);
        }
        Ok(Self { project, root })
    }
}

enum ToolProjectError {
    DirectoryRequired,
    Unavailable(io::Error),
    Switched,
}

impl ToolProjectError {
    fn details(self) -> (&'static str, String) {
        self.channel_details(
            ("directory_workspace_required", crate::i18n::tags::ERR_AGENT_TAGS_PROJECT_OR_DEFAULT.get()),
            crate::i18n::tags::ERR_AGENT_SWITCH_PROJECT_RETRY.get(),
        )
    }

    fn channel_details(self, missing: (&'static str, &str), switched: &str) -> (&'static str, String) {
        match self {
            Self::DirectoryRequired => (missing.0, missing.1.to_owned()),
            Self::Unavailable(error) => ("project_unavailable", error.to_string()),
            Self::Switched => ("project_not_active", switched.to_owned()),
        }
    }
}

/// Tracks in-flight work until a handler publishes its result or receives cancellation.
#[derive(Default)]
pub(super) struct ToolRequests {
    annotation_requests: BTreeSet<String>,
    compile_requests: HashMap<String, Arc<AtomicBool>>,
    drawio_requests: HashMap<String, WorkspaceToolRequest>,
    rag_requests: HashMap<String, Arc<AtomicBool>>,
    tag_proposals: tags::TagProposals,
}

impl ToolRequests {
    pub(super) fn clear_tag_proposals(&mut self) {
        self.tag_proposals.clear();
    }
}

impl Workspace {
    /// Resolve the live directory when a tool starts or before publishing work
    /// that can outlive a project switch. Each channel owns its error mapping.
    fn tool_project(&self, request: &WorkspaceToolRequest) -> Result<ToolProject<'_>, ToolProjectError> {
        ToolProject::resolve(self.projects.directory(), &request.project_key)
    }

    pub(super) fn dispatch_workspace_tool(
        &mut self,
        request: &WorkspaceToolRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request.channel.as_str() {
            "annotation" => self.annotation_request(request, window, cx),
            "canvas" => self.canvas_request(request, cx),
            "compile" => self.compile_request(request, window, cx),
            "database" => self.database_request(request, window, cx),
            "drawio" => self.drawio_request(request, cx),
            "graph" => self.graph_request(request, cx),
            "rag" => self.rag_request(request, cx),
            "tag" => self.tag_request(request, cx),
            _ if request.action == WorkspaceToolAction::Request => {
                self.ai.read(cx).respond_workspace_tool(
                    request,
                    serde_json::json!({
                        "status": "error",
                        "error": {
                            "code": "unknown_workspace_tool",
                            "message": "Folio 未注册此 workspace tool 通道。",
                            "retryable": false
                        }
                    }),
                );
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Project, ToolProject, ToolProjectError};

    #[test]
    fn tool_context_rejects_the_session_key_after_a_project_switch() {
        let former = tempfile::tempdir().unwrap();
        let current = tempfile::tempdir().unwrap();
        let current_root = dunce::canonicalize(current.path()).unwrap();
        let project = Project {
            id: "current".into(),
            name: "Current".into(),
            folder: current.path().to_string_lossy().into_owned(),
            main_file: String::new(),
            engine: Default::default(),
        };

        let current_key = crate::ai::canonical_project_key(&current_root);
        let former_key = crate::ai::canonical_project_key(&dunce::canonicalize(former.path()).unwrap());
        let active = ToolProject::resolve(Some(&project), &current_key)
            .ok().expect("the active session can access its directory");
        assert_eq!(active.root, current_root);
        assert!(matches!(
            ToolProject::resolve(Some(&project), &former_key),
            Err(ToolProjectError::Switched)
        ));
    }
}
