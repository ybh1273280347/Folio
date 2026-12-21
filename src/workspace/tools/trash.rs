use super::{Workspace, WorkspaceToolRequest};
use gpui_kit::{Context, Window};
use serde_json::{Value, json};
use crate::files::{self, ProjectFile};
use std::{collections::BTreeSet, path::Path};

fn resolve_targets(
    root: &Path,
    files: &[ProjectFile],
    folders: &[String],
    requested: &[String],
) -> Result<Vec<String>, String> {
    let mut seen = BTreeSet::new();
    let mut paths = Vec::new();
    for item in requested {
        let folder = item.strip_suffix('/').unwrap_or(item);
        if folders.iter().any(|name| name == folder) {
            let prefix = format!("{folder}/");
            for file in files.iter().filter(|file| file.path.starts_with(&prefix)) {
                if seen.insert(file.path.as_str()) {
                    paths.push(file.path.clone());
                }
            }
        } else if files.iter().any(|file| file.path == *item) {
            if seen.insert(item.as_str()) {
                paths.push(item.clone());
            }
        } else {
            return Err(format!("文件或文件夹不在当前 Folio 文件树中：{item}"));
        }
    }
    for path in &paths {
        if !files::project_path(root, path)
            .is_ok_and(|target| target == root.join(path) && target.is_file())
        {
            return Err(format!("文件不可用或位置已改变：{path}"));
        }
    }
    Ok(paths)
}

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
            return error("invalid_request", "请指定文件或文件夹的相对路径列表。".into());
        };
        if args["operation"] != "move_to_trash" || !(1..=50).contains(&paths.len()) {
            return error("invalid_request", "请指定 1 到 50 个文件或文件夹路径。".into());
        }
        let paths = match resolve_targets(&active.root, self.tree.files(), self.tree.folders(), &paths) {
            Ok(paths) => paths,
            Err(message) => return error("invalid_path", message),
        };
        if paths.is_empty() {
            return json!({"status": "empty", "moved": []});
        }
        if self.build.is_running() {
            return error("build_running", "请等待编译完成后再移入废纸篓。".into());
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn trash_folder_selects_supported_descendants_once_and_preserves_neighbors() {
        let temp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        fs::create_dir_all(root.join("notes/sub")).unwrap();
        fs::create_dir(root.join("notes-old")).unwrap();
        fs::write(root.join("notes/a.md"), "a").unwrap();
        fs::write(root.join("notes/sub/b.md"), "b").unwrap();
        fs::write(root.join("notes/sub/other.docx"), "other").unwrap();
        fs::write(root.join("notes-old/keep.md"), "keep").unwrap();
        let (files, folders) = files::list_project(&root).unwrap();
        let requested = ["notes/", "notes/sub", "notes/a.md"].map(String::from);
        let paths = resolve_targets(&root, &files, &folders, &requested).unwrap();
        assert_eq!(paths, ["notes/a.md", "notes/sub/b.md"]);
    }
}
