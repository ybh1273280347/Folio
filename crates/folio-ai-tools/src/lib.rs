//! Headless Rust engine for Folio's native AI local tools.
//!
//! Designed to run inside Folio's Rust process (dispatched directly by `ai::rpc::Host`
//! on background threads, independent of GPUI windows) as well as standalone benchmarks.

pub mod edit;
pub mod html_md;
pub mod index;
pub mod outline;
pub mod search;
pub mod shared;
pub mod web;
pub mod web_http;

use serde_json::{Value, json};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Clone)]
pub struct ToolExecutionOutput {
    pub text: String,
    pub is_error: bool,
    pub details: Option<Value>,
}

impl ToolExecutionOutput {
    pub fn into_rpc_result(self) -> Value {
        let mut obj = json!({
            "status": "ok",
            "text": self.text,
            "isError": self.is_error,
        });
        if let Some(details) = self.details {
            obj["details"] = details;
        }
        obj
    }
}

pub fn cancelled_rpc_result() -> Value {
    json!({
        "status": "cancelled",
        "error": {
            "code": "cancelled",
            "message": "操作已取消。"
        }
    })
}

pub fn error_rpc_result(code: &str, message: impl Into<String>, retryable: bool) -> Value {
    json!({
        "status": "error",
        "error": {
            "code": code,
            "message": message.into(),
            "retryable": retryable,
        }
    })
}

#[derive(Default)]
pub struct NativeToolEngine {
    pub index: index::ProjectIndexStore,
    pub mutation_locks: edit::FileMutationLocks,
    pub web: web::WebEngine,
}

impl NativeToolEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_web_settings(settings: web::WebSettings) -> Self {
        Self {
            index: index::ProjectIndexStore::new(),
            mutation_locks: edit::FileMutationLocks::default(),
            web: web::WebEngine::new(settings),
        }
    }

    pub fn dispatch_web(&self, operation: &str, params: Value, cancel: &AtomicBool) -> Value {
        self.web.dispatch(operation, params, cancel)
    }

    pub fn dispatch_local(
        &self,
        project_root: &Path,
        operation: &str,
        params: Value,
        cancel: &AtomicBool,
    ) -> Value {
        if cancel.load(Ordering::Acquire) {
            return cancelled_rpc_result();
        }
        match operation {
            "batch_search" => match search::execute_batch_search(self, project_root, &params, cancel) {
                Ok(output) => output.into_rpc_result(),
                Err(search::SearchExecError::Cancelled) => cancelled_rpc_result(),
                Err(search::SearchExecError::Fatal(message)) => {
                    error_rpc_result("batch_search_error", message, false)
                }
            },
            "quick_outline" => match outline::execute_quick_outline(project_root, &params, cancel) {
                Ok(output) => output.into_rpc_result(),
                Err(outline::OutlineExecError::Cancelled) => cancelled_rpc_result(),
            },
            "read_slices" => match outline::execute_read_slices(project_root, &params, cancel) {
                Ok(output) => output.into_rpc_result(),
                Err(outline::OutlineExecError::Cancelled) => cancelled_rpc_result(),
            },
            "apply_edits" => match edit::execute_apply_edits(self, project_root, &params, cancel) {
                Ok(output) => output.into_rpc_result(),
                Err(edit::EditExecError::Cancelled) => cancelled_rpc_result(),
            },
            other => error_rpc_result(
                "unknown_operation",
                format!("Unsupported native_local operation: {other}"),
                false,
            ),
        }
    }
}
