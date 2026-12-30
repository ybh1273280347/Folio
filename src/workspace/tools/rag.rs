//! Handles AI knowledge-base requests and replies for the active workspace project.

use super::super::Workspace;
use crate::{
    ai::{WorkspaceToolAction, WorkspaceToolRequest},
    rag::{
        RagError, SearchRequest,
        ocr,
        project_index::{ProjectIndex, ReindexOptions},
    },
    tags::Snapshot,
};
use gpui_kit::{AppContext, Context};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Debug, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum RagOperation {
    Search {
        params: SearchToolParams,
    },
    Status,
    Reindex {
        #[serde(default)]
        params: ReindexToolParams,
    },
    ReadPdf {
        params: Value,
    },
    ParseOcr {
        params: OcrToolParams,
    },
}

#[derive(Debug, Deserialize)]
struct OcrToolParams {
    source: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadPdfToolParams {
    path: String,
    pages: Option<String>,
    #[serde(default, alias = "start_page")]
    start_page: Option<usize>,
    #[serde(default, alias = "end_page")]
    end_page: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchToolParams {
    searches: Vec<crate::rag::SubSearch>,
    #[serde(default)]
    intent: Option<String>,
    #[serde(default)]
    rerank: Option<bool>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default = "default_match")]
    r#match: String,
    #[serde(default, alias = "under_directory")]
    under_directory: Option<String>,
    #[serde(default)]
    extensions: Vec<String>,
    #[serde(default = "default_limit")]
    limit: usize,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReindexToolParams {
    #[serde(default, alias = "force_rebuild")]
    force_rebuild: bool,
    #[serde(default)]
    accurate: Option<crate::rag::AccuratePdfMode>,
    #[serde(default)]
    paths: Vec<String>,
}

fn default_match() -> String {
    "all".to_owned()
}

fn default_limit() -> usize {
    8
}

impl Workspace {
    pub(super) fn rag_request(&mut self, request: &WorkspaceToolRequest, cx: &mut Context<Self>) {
        if request.action == WorkspaceToolAction::Cancel {
            if let Some(cancelled) = self.tool_requests.rag_requests.remove(&request.id) {
                cancelled.store(true, Ordering::Relaxed);
            }
            return;
        }
        if let Err(error) = self.start_rag_request(request, cx) {
            self.ai.read(cx).respond_workspace_tool(request, error_json(&error));
        }
    }

    fn start_rag_request(
        &mut self,
        request: &WorkspaceToolRequest,
        cx: &mut Context<Self>,
    ) -> Result<(), RagError> {
        let operation: RagOperation = serde_json::from_value(request.arguments.clone())
            .map_err(|e| RagError::new("invalid_request", e.to_string()))?;

        let root = self.tool_project(request).map_err(|error| {
            let (code, message) = error.details();
            RagError::new(code, message)
        })?.root;

        let config = self.settings.rag.clone();
        // The workspace thread only copies inputs used by this operation.
        let (eligible_paths, dirty_docs, tag_snapshot) = match &operation {
            RagOperation::Search { params } => (
                self.rag_eligible_paths(),
                self.dirty_rag_documents(),
                (!params.tags.is_empty()).then(|| self.tags.snapshot().clone()),
            ),
            RagOperation::Reindex { .. } => (self.rag_eligible_paths(), Vec::new(), None),
            RagOperation::Status | RagOperation::ReadPdf { .. } | RagOperation::ParseOcr { .. } => {
                (Vec::new(), Vec::new(), None)
            }
        };

        let cancelled = Arc::new(AtomicBool::new(false));
        if let Some(previous) = self.tool_requests.rag_requests.insert(request.id.clone(), cancelled.clone()) {
            previous.store(true, Ordering::Relaxed);
        }
        let worker_cancelled = cancelled.clone();

        let task = cx.background_spawn(async move {
            let cancelled = worker_cancelled;
            if cancelled.load(Ordering::Relaxed) {
                return Err(RagError::cancelled());
            }
            if let RagOperation::ParseOcr { params } = operation {
                return Ok((ocr::parse_document(&root, &config, &params.source, &cancelled)?, None));
            }
            if let RagOperation::ReadPdf { params } = operation {
                return Ok((read_pdf_request(&root, params, &cancelled)?, None));
            }

            let mut index = ProjectIndex::open(&root, &config)?;

            match operation {
                RagOperation::ReadPdf { .. } | RagOperation::ParseOcr { .. } => unreachable!(),
                RagOperation::Status => {
                    let (report, snapshot) = index.status()?;
                    Ok((json!({ "status": "ok", "report": report }), Some(snapshot)))
                }
                RagOperation::Reindex { params } => {
                    let report = index.reindex(
                        &eligible_paths,
                        ReindexOptions {
                            force_rebuild: params.force_rebuild,
                            accurate_mode: params.accurate,
                            accurate_paths: &params.paths,
                        },
                        &cancelled,
                    )?;
                    let snapshot = index.snapshot().ok();
                    Ok((json!({ "status": "ok", "report": report }), snapshot))
                }
                RagOperation::Search { params } => {
                    let allowed_paths = match tag_snapshot.as_ref() {
                        Some(tags) => Some(resolve_tag_filter(
                            tags,
                            &eligible_paths,
                            &params.tags,
                            &params.r#match,
                        )?),
                        None => None,
                    };

                    let search_req = SearchRequest {
                        searches: params.searches,
                        intent: params.intent,
                        rerank: params.rerank,
                        extensions: params.extensions,
                        under_directory: params.under_directory,
                        limit: params.limit,
                    };
                    let (response, did_initial_sync) = index.search(
                        &search_req,
                        &eligible_paths,
                        &dirty_docs,
                        allowed_paths.as_ref(),
                        &cancelled,
                    )?;
                    let snapshot = did_initial_sync.then(|| index.snapshot().ok()).flatten();
                    Ok((
                        json!({
                            "status": "ok",
                            "mode_used": response.mode_used,
                            "degraded_reason": response.degraded_reason,
                            "indexed_files": response.indexed_files,
                            "pending_vectors": response.pending_vectors,
                            "results": response.results,
                        }),
                        snapshot,
                    ))
                }
            }
        });

        let request = request.clone();
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |app, cx| {
                if !app.tool_requests.finish_rag_request(&request.id, &cancelled) {
                    return;
                }
                let outcome = if cancelled.load(Ordering::Relaxed) {
                    Err(RagError::cancelled())
                } else {
                    outcome
                };
                let payload = match outcome {
                    Ok((payload, snapshot)) => {
                        if let Some((stats, items)) = snapshot
                            && app.tool_project(&request).is_ok()
                        {
                            app.publish_tool_kb_snapshot(stats, items, cx);
                        }
                        payload
                    }
                    Err(err) => error_json(&err),
                };
                app.ai.read(cx).respond_workspace_tool(&request, payload);
            });
        })
        .detach();

        Ok(())
    }
}

fn resolve_tag_filter(
    snapshot: &Snapshot,
    eligible_paths: &[String],
    tag_names: &[String],
    match_mode: &str,
) -> Result<HashSet<String>, RagError> {
    if !matches!(match_mode, "all" | "any") {
        return Err(RagError::new(
            "invalid_request",
            format!("match 仅支持 all 或 any，收到 `{match_mode}`"),
        ));
    }
    let mut tag_ids = Vec::with_capacity(tag_names.len());
    for name in tag_names {
        let Some(tag) = snapshot.tags.iter().find(|t| t.name == *name) else {
            return Ok(HashSet::new());
        };
        tag_ids.push(tag.id.as_str());
    }

    let allowed: HashSet<String> = eligible_paths
        .iter()
        .filter(|path| {
            if match_mode == "any" {
                tag_ids.iter().any(|id| snapshot.has(path, id))
            } else {
                tag_ids.iter().all(|id| snapshot.has(path, id))
            }
        })
        .cloned()
        .collect();
    Ok(allowed)
}

fn read_pdf_request(root: &std::path::Path, params: Value, cancelled: &AtomicBool) -> Result<Value, RagError> {
    let batch = super::batch_items(&params).map_err(|e| RagError::new("invalid_request", e))?;
    let items = batch.unwrap_or_else(|| std::slice::from_ref(&params));
    let mut results = vec![Value::Null; items.len()];
    let mut groups = std::collections::BTreeMap::new();
    for (index, item) in items.iter().enumerate() {
        let query: ReadPdfToolParams = serde_json::from_value(item.clone())
            .map_err(|e| RagError::new("invalid_request", e.to_string()))?;
        groups.entry(query.path.clone()).or_insert_with(Vec::new).push((index, query));
    }
    // Keep only one full document in memory. Replies retain the caller's order.
    let mut remaining = 256 * 1024;
    let mut pages_left = 60;
    for (path, queries) in groups {
        if cancelled.load(Ordering::Relaxed) { return Err(RagError::cancelled()); }
        let document = ocr::load_pdf_markdown(root, &path);
        for (index, query) in queries {
            let selected = match &document {
                Ok(doc) => doc.select_pages(query.start_page, query.end_page, query.pages.as_deref()),
                Err(error) => { results[index] = error_json(error); continue; }
            };
            results[index] = match selected {
                Err(error) => error_json(&error),
                Ok(read) if batch.is_some() && read.pages.len() > pages_left =>
                    error_json(&RagError::new("page_limit", "Batch limit is 60 pages")),
                Ok(read) => {
                    pages_left -= read.pages.len();
                    let mut value = json!(read);
                    value["status"] = json!("ok");
                    if batch.is_some() { super::bounded_read(value, &mut remaining) } else { value }
                }
            };
        }
    }
    Ok(if batch.is_some() { super::batch_result(results) } else { results.pop().unwrap() })
}

fn error_json(error: &RagError) -> Value {
    let status = if error.code == "cancelled" {
        "cancelled"
    } else {
        "error"
    };
    json!({
        "status": status,
        "error": {
            "code": error.code,
            "message": error.message,
            "retryable": false
        }
    })
}
