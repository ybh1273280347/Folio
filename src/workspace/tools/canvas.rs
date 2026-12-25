//! Workspace tool handler for `.canvas` files.
//! Phase 4 (after interactive canvas acceptance) will wire the new `folio-canvas` AI tool primitives here.

use super::super::Workspace;
use crate::ai::{WorkspaceToolAction, WorkspaceToolRequest};
use gpui_kit::Context;
use serde_json::json;

impl Workspace {
    pub(super) fn canvas_request(
        &mut self,
        request: &WorkspaceToolRequest,
        cx: &mut Context<Self>,
    ) {
        if request.action == WorkspaceToolAction::Cancel {
            return;
        }
        let result = json!({
            "status": "error",
            "error": {
                "code": "canvas_ai_pending_phase4",
                "message": "新版画布的 AI 工具将在交互体验验收通过后的 Phase 4 接入。"
            }
        });
        self.ai.read(cx).respond_workspace_tool(request, result);
    }
}
