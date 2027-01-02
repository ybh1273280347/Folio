//! Shared file classification, project paths and versioned document I/O.
mod discovery;
mod document;
mod kind;
mod operations;
mod path;
mod url_import;

pub(crate) use discovery::*;
pub(crate) use document::*;
pub(crate) use kind::*;
pub(crate) use operations::*;
pub(crate) use path::*;
pub(crate) use url_import::*;

/// Absolute paths and their project ID. Standalone files have no project ID.
#[derive(Clone)]
pub(crate) struct DraggedPaths(pub Vec<std::path::PathBuf>, pub Option<String>);

/// Project-relative folder, project ID and absolute folder for external consumers.
#[derive(Clone)]
pub(crate) struct DraggedFolder(pub String, pub String, pub std::path::PathBuf);
