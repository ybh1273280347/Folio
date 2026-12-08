//! Resolve the active workspace and route graph query results to the requesting session.

use super::{ToolProjectError, super::Workspace};
use crate::{
    ai::{WorkspaceToolAction, WorkspaceToolRequest},
    graph::{model::GraphSnapshot, query::{Failure, GraphQuery}},
};
use gpui_kit::{AppContext, Context, Task};
use serde_json::Value;

impl Workspace {
    pub(super) fn graph_request(&mut self, request: &WorkspaceToolRequest, cx: &mut Context<Self>) {
        if request.action == WorkspaceToolAction::Cancel {
            return;
        }
        let task = match self.start_graph_request(request, cx) {
            Ok(task) => task,
            Err(error) => {
                self.ai.read(cx).respond_workspace_tool(request, error.result());
                return;
            }
        };
        let request = request.clone();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |app, cx| {
                let payload = app.tool_project(&request)
                    .map_err(graph_project_failure)
                    .and(result)
                    .unwrap_or_else(Failure::result);
                app.ai.read(cx).respond_workspace_tool(&request, payload);
            });
        })
        .detach();
    }

    fn start_graph_request(
        &mut self,
        request: &WorkspaceToolRequest,
        cx: &mut Context<Self>,
    ) -> Result<Task<Result<Value, Failure>>, Failure> {
        self.tool_project(request).map_err(graph_project_failure)?;
        let query: GraphQuery = serde_json::from_value(request.arguments.clone())
            .map_err(|error| Failure::new("invalid_request", error.to_string()))?;
        self.ensure_project_canvas_links(cx).map_err(|error| Failure::new("graph_index_failed", error))?;
        let db_path = self.metadata_db_path();
        let files = self.tree.files().to_vec();
        let tags = self.tags.snapshot().clone();
        Ok(cx.background_spawn(async move {
            let snapshot = GraphSnapshot::build(db_path.as_deref(), &files, &tags, &[])
                .map_err(|error| Failure::new("graph_index_failed", error))?;
            query.execute(&snapshot)
        }))
    }
}

fn graph_project_failure(error: ToolProjectError) -> Failure {
    let (code, message) = error.channel_details(
        ("directory_workspace_required", "需要打开项目目录或默认空间才能查询知识图谱。"),
        "当前工作区已切换，请重试。",
    );
    Failure::new(code, message)
}
