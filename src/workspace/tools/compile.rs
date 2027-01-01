//! Saves the active workspace before launching a headless TeX batch for AI.

use super::super::{documents::SaveOpenBuffersError, Workspace};
use crate::{
    ai::{WorkspaceToolAction, WorkspaceToolRequest},
    build::{
        batch::{CompileParams, Failure, resolve_targets, run_batch_with},
        compiler,
    },
    storage,
};
use gpui_kit::{Context, Window};
use serde::Deserialize;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

#[derive(Debug, Deserialize)]
struct CompileOperation {
    operation: String,
    params: CompileParams,
}

impl Workspace {
    pub(super) fn compile_request(
        &mut self,
        request: &WorkspaceToolRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if request.action == WorkspaceToolAction::Cancel {
            if let Some(cancelled) = self.tool_requests.compile_requests.remove(&request.id) {
                cancelled.store(true, Ordering::Relaxed);
            }
            return;
        }
        if let Err(error) = self.start_compile_request(request, window, cx) {
            self.ai.read(cx).respond_workspace_tool(request, error.result());
        }
    }

    fn start_compile_request(
        &mut self,
        request: &WorkspaceToolRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), Failure> {
        let operation: CompileOperation = serde_json::from_value(request.arguments.clone())
            .map_err(|error| Failure::new("invalid_request", error.to_string()))?;
        if operation.operation != "compile_tex" {
            return Err(Failure::new(
                "invalid_request",
                format!("未知编译操作: {}", operation.operation),
            ));
        }

        let active = self.tool_project(request).map_err(|error| {
            let (code, message) = error.details();
            Failure::new(code, message)
        })?;
        let mut project = active.project.clone();
        if let Some(engine) = operation.params.engine {
            project.engine = engine;
        }

        let targets = resolve_targets(&active.root, &operation.params)?;
        self.save_open_buffers(cx).map_err(|error| match error {
            SaveOpenBuffersError::Blocked(path) => Failure::new(
                "document_conflict",
                format!("文档存在未解决的冲突或已被删除，无法编译：{path}"),
            ),
            SaveOpenBuffersError::Conflict(path) => Failure::new(
                "document_conflict",
                format!("文档在保存时检测到外部修改冲突：{path}"),
            ),
            SaveOpenBuffersError::Failed { path, error } => Failure::new(
                "save_failed",
                format!("保存文档 {path} 失败：{error}"),
            ),
        })?;

        let build_root = storage::data_directory()
            .map_err(|error| Failure::new("build_root_unavailable", error.to_string()))?
            .join("builds");
        let cancelled = Arc::new(AtomicBool::new(false));
        self.tool_requests.compile_requests
            .insert(request.id.clone(), cancelled.clone());

        let worker_cancelled = cancelled.clone();
        let task = cx.background_executor().spawn(async move {
            run_batch_with(
                &project,
                &build_root,
                targets,
                worker_cancelled,
                |item_project, item_build_root, cancel| {
                    compiler::compile_tex(item_project, item_build_root, cancel, |_| {}, None)
                },
            )
        });

        let request = request.clone();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = task.await;
            let _ = this.update_in(cx, |app, window, cx| {
                if app.tool_requests.compile_requests.remove(&request.id).is_none() {
                    return;
                }
                if app.tool_project(&request).is_ok() {
                    let _ = app.refresh_files(window, cx);
                }
                app.ai.read(cx).respond_workspace_tool(&request, outcome);
            });
        })
        .detach();
        Ok(())
    }

}
