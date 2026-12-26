//! Shared completion contract for TeX compilation and PDF export.

use crate::model::Engine;
use folio_latex_core::Diagnostic;
use folio_latex_core::synctex::SyncTexContext;
use std::{path::PathBuf, time::Duration};

pub(crate) mod batch;
pub(crate) mod compiler;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuildStatus {
    Idle,
    Success,
    Failed,
    Cancelled,
}

pub(crate) struct BuildResult {
    pub status: BuildStatus,
    pub elapsed: Duration,
    pub log: String,
    pub preview: Option<PathBuf>,
    pub diagnostics: Vec<Diagnostic>,
    pub synctex: Option<SyncTexContext>,
    pub pages_written: Option<u32>,
    pub conference_template: Option<String>,
    pub engine: Option<Engine>,
    pub main_file: Option<String>,
}

impl BuildResult {
    pub(crate) fn plain(
        status: BuildStatus,
        elapsed: Duration,
        log: String,
        preview: Option<PathBuf>,
    ) -> Self {
        Self {
            status,
            elapsed,
            log,
            preview,
            diagnostics: Vec::new(),
            synctex: None,
            pages_written: None,
            conference_template: None,
            engine: None,
            main_file: None,
        }
    }
}
