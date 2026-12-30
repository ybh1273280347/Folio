//! Annotation requests are prepared off-thread, then committed through the active workspace.
use super::super::{Workspace, documents::MarkdownSnapshot};
use super::ToolProjectError;
use crate::{
    ai::{WorkspaceToolAction, WorkspaceToolRequest},
    annotations::{self, Failure, Params, Prepared},
    files,
};
use gpui_kit::{Context, Window};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    id: u64,
    comment: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Delete {
    id: u64,
}

enum Snapshot {
    Markdown(MarkdownSnapshot),
    Pdf { length: u64, modified: std::time::SystemTime },
}

impl Workspace {
    pub(super) fn annotation_request(&mut self, request: &WorkspaceToolRequest, window: &mut Window, cx: &mut Context<Self>) {
        if request.action == WorkspaceToolAction::Cancel {
            self.tool_requests.annotation_requests.remove(&request.id);
            return;
        }
        let result = self.start_annotation(request, window, cx);
        if let Err(error) = result {
            self.ai.read(cx).respond_workspace_tool(request, error.0);
        }
    }

    fn annotation_root(&self, request: &WorkspaceToolRequest) -> Result<PathBuf, Failure> {
        self.tool_project(request).map(|project| project.root).map_err(|error| match error {
            ToolProjectError::Unavailable(error) => Failure::from(error),
            ToolProjectError::DirectoryRequired | ToolProjectError::Switched => {
                Failure::new("project_not_active", crate::i18n::tags::ERR_AGENT_SWITCH_PROJECT_RETRY.get())
            }
        })
    }

    fn start_annotation(&mut self, request: &WorkspaceToolRequest, window: &mut Window, cx: &mut Context<Self>) -> Result<(), Failure> {
        let root = self.annotation_root(request)?;
        if request.arguments["operation"] == "list"
            && let Some(items) = super::batch_items(&request.arguments["params"])
                .map_err(|message| Failure::new("invalid_request", message))?
        {
            let paths = items.iter().map(|item| serde_json::from_value::<String>(item["path"].clone()))
                .collect::<Result<Vec<_>, _>>().map_err(|e| Failure::new("invalid_request", e.to_string()))?;
            let task = cx.background_executor().spawn(async move {
                let mut remaining = 192 * 1024;
                super::batch_result(annotations::list_many(&root, &paths)
                    .map(|result| super::bounded_read(result, &mut remaining)).collect())
            });
            self.tool_requests.annotation_requests.insert(request.id.clone());
            let request = request.clone();
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |app, cx| {
                    if !app.tool_requests.annotation_requests.remove(&request.id) { return; }
                    let result = app.annotation_root(&request).map(|_| result).unwrap_or_else(|error| error.0);
                    app.ai.read(cx).respond_workspace_tool(&request, result);
                });
            }).detach();
            return Ok(());
        }
        let mut params: serde_json::Map<String, Value> = serde_json::from_value(request.arguments["params"].clone())
            .map_err(|e| Failure::new("invalid_request", e.to_string()))?;
        let requested: String = serde_json::from_value(params.remove("path").unwrap_or_default())
            .map_err(|e| Failure::new("invalid_request", e.to_string()))?;
        let path = annotations::resolve_path(&root, &requested)?;
        if request.arguments["operation"] == "list" && params.is_empty() {
            self.ai.read(cx).respond_workspace_tool(request, annotations::list(&path)?);
            return Ok(());
        }
        let batch = params.contains_key("items");
        let options = if let Some(items) = params.remove("items") {
            if !params.is_empty() || !items.as_array().is_some_and(|a| !a.is_empty()) {
                return Err(Failure::new("invalid_request", "Expected path and a non-empty items array"));
            }
            items
        } else {
            Value::Array(vec![Value::Object(params)])
        };
        let invalid = |e: serde_json::Error| Failure::new("invalid_request", e.to_string());
        let options: Vec<Params> = match request.arguments["operation"].as_str() {
            Some("create") => serde_json::from_value(options).map_err(invalid)?,
            Some("update") => {
                let updates = serde_json::from_value(options).map_err(invalid)?;
                let result = self.update_annotations(&path, updates, batch, cx)?;
                self.ai.read(cx).respond_workspace_tool(request, result);
                return Ok(());
            }
            Some("delete") => {
                let deletes: Vec<Delete> = serde_json::from_value(options).map_err(invalid)?;
                let ids: Vec<_> = deletes.into_iter().map(|item| item.id).collect();
                let outcomes = self.delete_document_annotations(&path, &ids, window, cx)?;
                let deleted = outcomes.iter().filter(|outcome| outcome.is_ok()).count();
                let results = ids.into_iter().zip(outcomes).map(|(id, outcome)| match outcome {
                    Ok(()) => json!({"status":"ok", "deleted":true, "id":id}),
                    Err(error) => error.0,
                }).collect();
                self.ai.read(cx).respond_workspace_tool(request, annotations::mutation_reply(results, batch, "deleted", deleted));
                return Ok(());
            }
            _ => return Err(Failure::new("invalid_request", crate::i18n::tags::ERR_ANN_UNKNOWN_ACTION.get())),
        };
        if !batch { annotations::validate_create(&options[0])?; }
        let snapshot = if files::is_markdown(&path.to_string_lossy()) {
            Snapshot::Markdown(self.markdown_snapshot(&path)?)
        } else {
            let metadata = std::fs::metadata(&path)?;
            Snapshot::Pdf { length: metadata.len(), modified: metadata.modified()? }
        };
        let source = match &snapshot {
            Snapshot::Markdown(snapshot) => Some(snapshot.text.clone()),
            Snapshot::Pdf { .. } => None,
        };
        let target = path.clone();
        let extensions = crate::markdown::extensions::markdown_extensions(
            &self.math,
            crate::math::MathDisplaySize::Markdown,
            cx,
        );
        let prepare = cx.background_executor().spawn(async move {
            match source {
                Some(text) => annotations::prepare_markdown(&text, &options, extensions, annotations::try_load_annotations(&target)?),
                None => annotations::prepare_pdf(std::fs::read(&target)?, &options),
            }
        });
        self.tool_requests.annotation_requests.insert(request.id.clone());
        let request = request.clone();
        cx.spawn_in(window, async move |this, cx| {
            let prepared = prepare.await;
            let _ = this.update_in(cx, |app, window, cx| {
                // Cancellation and project changes can happen while PDF text is extracted.
                if !app.tool_requests.annotation_requests.remove(&request.id) { return; }
                let result = prepared.and_then(|prepared|
                    app.commit_annotation(&request, &requested, &path, &snapshot, prepared, batch, window, cx));
                app.ai.read(cx).respond_workspace_tool(&request, result.unwrap_or_else(|error| error.0));
            });
        }).detach();
        Ok(())
    }

    fn commit_annotation(&mut self, request: &WorkspaceToolRequest, requested: &str, path: &Path, snapshot: &Snapshot,
        prepared: Prepared, batch: bool, window: &mut Window, cx: &mut Context<Self>) -> Result<Value, Failure>
    {
        if annotations::resolve_path(&self.annotation_root(request)?, requested)? != path {
            return Err(Failure::new("document_changed", crate::i18n::tags::ERR_ANN_PATH_CHANGED.get()));
        }
        let markdown_target = match snapshot {
            Snapshot::Markdown(snapshot) => Some(self.revalidate_markdown_snapshot(path, snapshot)?),
            Snapshot::Pdf { length, modified } => {
                let metadata = std::fs::metadata(path)?;
                if metadata.len() != *length || metadata.modified()? != *modified {
                    return Err(Failure::new("document_changed", crate::i18n::tags::ERR_ANN_PDF_CHANGED.get()));
                }
                None
            }
        };
        // This completion runs serially on GPUI. Always merge the latest per-directory store,
        // rather than a snapshot taken before another session or manual annotation committed.
        let mut items = annotations::try_load_annotations(path)?;
        if let Some((_, stored)) = &prepared.markdown && stored != &items {
            return Err(Failure::new("document_changed", crate::i18n::tags::ERR_ANN_DOC_CHANGED.get()));
        }
        let (result, changed) = annotations::merge_placements(&mut items, prepared.placements, path, batch);
        if !changed { return Ok(result); }
        if let Some((text, _)) = &prepared.markdown {
            let target = markdown_target.expect("only Markdown preparation replaces the source");
            if !self.save_markdown_snapshot(path, target, text, None, window, cx)? {
                return Err(Failure::new("document_changed", crate::i18n::tags::ERR_ANN_DISK_CHANGED.get()));
            }
        }
        if let Err(error) = annotations::save_annotations(path, &items) {
            cx.notify();
            let prefix = if prepared.markdown.is_some() {
                crate::i18n::tags::ERR_ANN_SAVE_HIGHLIGHT_ONLY.get()
            } else {
                crate::i18n::tags::ERR_ANN_SAVE_RECORD.get()
            };
            return Err(Failure::new("save_failed", format!("{prefix}: {error}")));
        }
        self.sync_document_annotations(path, &items, cx);
        cx.notify();
        Ok(result)
    }

    fn update_annotations(&mut self, path: &Path, updates: Vec<Update>, batch: bool,
        cx: &mut Context<Self>) -> Result<Value, Failure>
    {
        let mut items = annotations::try_load_annotations(path)?;
        let pdf = files::is_pdf(path);
        let mut results = Vec::with_capacity(updates.len());
        let mut updated = 0;
        for Update { id, comment } in updates {
            let Some(item) = items.iter_mut().find(|item| item.id == id && (!pdf || !item.comment.is_empty())) else {
                results.push(Failure::new("annotation_not_found", crate::i18n::tags::ERR_ANN_ID_NOT_FOUND.get()).0);
                continue;
            };
            let annotation = if pdf && comment.trim().is_empty() {
                let mut cleared = item.clone();
                cleared.comment.clear();
                annotations::delete_pdf_note(&mut items, id)?;
                annotations::item_json(&cleared, path)
            } else {
                item.comment = comment;
                annotations::item_json(item, path)
            };
            results.push(json!({"status":"ok", "annotation":annotation}));
            updated += 1;
        }
        if updated > 0 {
            annotations::save_annotations(path, &items).map_err(|error| {
                let prefix = crate::i18n::tags::ERR_ANN_SAVE_RECORD.get();
                Failure::new("save_failed", format!("{prefix}: {error}"))
            })?;
            self.sync_document_annotations(path, &items, cx);
            self.schedule_rag_sync();
            cx.notify();
        }
        Ok(annotations::mutation_reply(results, batch, "updated", updated))
    }
}
