//! Resolve the active workspace and route graph query results to the requesting session.

use super::{ToolProjectError, super::Workspace};
use crate::{
    ai::{WorkspaceToolAction, WorkspaceToolRequest},
    graph::{project::project_graph, query::{Failure, GraphQuery}},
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
        let op = &request.arguments["operation"];
        let batch = super::batch_items(&request.arguments["params"])
            .map_err(|message| Failure::new("invalid_request", message))?;
        let queries: Vec<GraphQuery> = match batch {
            Some(items) if matches!(op.as_str(), Some("neighbors" | "path")) => items.iter()
                .map(|params| serde_json::from_value(serde_json::json!({"operation":op,"params":params}))).collect(),
            Some(_) => return Err(Failure::new("invalid_request", "Expected neighbors or path")),
            None => serde_json::from_value(request.arguments.clone()).map(|query| vec![query]),
        }.map_err(|error| Failure::new("invalid_request", error.to_string()))?;
        let batch = batch.is_some();
        self.ensure_project_canvas_links(cx).map_err(|error| Failure::new("graph_index_failed", error))?;
        let db_path = self.metadata_db_path();
        let files = self.tree.files().to_vec();
        let tags = self.tags.snapshot().clone();
        Ok(cx.background_spawn(async move {
            let snapshot = project_graph(db_path.as_deref(), &files, &tags, &[])
                .map_err(|error| Failure::new("graph_index_failed", error))?;
            let mut graphs = [None, None];
            let mut remaining = 192 * 1024;
            let mut results = Vec::with_capacity(queries.len());
            for query in queries {
                let result = query.execute(&snapshot, &mut graphs);
                if !batch { return result; }
                results.push(super::bounded_read(result.unwrap_or_else(Failure::result), &mut remaining));
            }
            Ok(super::batch_result(results))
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
