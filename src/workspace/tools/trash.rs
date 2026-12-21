use super::{Workspace, WorkspaceToolRequest};
use gpui_kit::{Context, Window};
use serde_json::{Value, json};
use std::collections::BTreeSet;

impl Workspace {
    pub(super) fn trash_request(
        &mut self,
        request: &WorkspaceToolRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Value {
        let error = |code: &str, message: String| json!({
            "status": "error", "error": {"code": code, "message": message, "retryable": false}
        });
        let active = match self.tool_project(request) {
            Ok(active) => active,
            Err(reason) => {
                let (code, message) = reason.channel_details(
                    ("directory_workspace_required", "仅支持项目或默认空间中的文件。"),
                    "活动项目已切换，无法移入废纸篓。",
                );
                return error(code, message);
            }
        };
        let args = &request.arguments;
        let Ok(paths) = serde_json::from_value::<Vec<String>>(args["params"]["paths"].clone()) else {
            return error("invalid_request", "请指定文件相对路径列表。".into());
        };
        if args["operation"] != "move_to_trash" || !(1..=50).contains(&paths.len()) {
            return error("invalid_request", "仅支持一次移入废纸篓 1 到 50 个文件。".into());
        }
        let mut seen = BTreeSet::new();
        for path in &paths {
            if !seen.insert(path) || !self.tree.files().iter().any(|file| file.path == *path)
                || !crate::files::project_path(&active.root, path)
                    .is_ok_and(|target| target == active.root.join(path) && target.is_file())
            {
                return error("invalid_path", format!("文件重复、不可用或不在当前文件树中：{path}"));
            }
        }
        for path in &paths {
            self.flush_markdown_pane(path, cx);
            if self.documents.needs_save_before_removal(path) {
                return error("unsaved_file", format!("请先保存文件并解决冲突：{path}"));
            }
        }
        let moved = self.delete_paths(paths.clone(), None, window, cx);
        if moved.len() != paths.len() {
            let mut result = error("trash_failed", "移入废纸篓失败，已停止后续操作。".into());
            result["remaining"] = json!(&paths[moved.len()..]);
            result["moved"] = json!(moved);
            return result;
        }
        json!({"status": "ok", "moved": moved})
    }
}
