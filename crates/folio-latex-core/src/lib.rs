//! Headless LaTeX build, diagnostics, SyncTeX, and project semantic indexing
//! kernel for Folio.
//!
//! Portions adapted from Lattice (`src-tauri/lattice-core`, Apache-2.0).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

pub mod bib;
pub mod build;
pub mod completion;
pub mod diagnostics;
pub mod editing;
pub mod index;
pub mod navigation;
pub mod root;
pub mod stall;
pub mod synctex;
mod synctex_records;
pub mod tex_env;
pub mod texlab;

/// User-facing UI language for localized diagnostics, completions, and hover copy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiLang {
    #[default]
    Zh,
    En,
}

impl UiLang {
    pub const fn pick<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::Zh => zh,
            Self::En => en,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum LatexEngine {
    #[default]
    Xelatex,
    Pdflatex,
    Lualatex,
}

impl LatexEngine {
    pub fn latexmk_flag(self) -> &'static str {
        match self {
            Self::Xelatex => "-xelatex",
            Self::Pdflatex => "-pdf",
            Self::Lualatex => "-lualatex",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Xelatex => "XeLaTeX",
            Self::Pdflatex => "pdfLaTeX",
            Self::Lualatex => "LuaLaTeX",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "xelatex" | "xetex" => Some(Self::Xelatex),
            "pdflatex" | "pdftex" => Some(Self::Pdflatex),
            "lualatex" | "luatex" | "luahbtex" => Some(Self::Lualatex),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticLevel {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Diagnostic {
    /// Project-relative path using forward slashes, if tied to a source file.
    pub file: Option<String>,
    /// 1-based line number, if available.
    pub line: Option<u32>,
    pub level: DiagnosticLevel,
    pub message: String,
    /// Stable diagnostic code for structured UI actions and localization.
    pub code: Option<String>,
    pub params: BTreeMap<String, String>,
    /// Suggested engine when the failure is caused by an engine mismatch.
    pub suggested_engine: Option<LatexEngine>,
    /// True when enabling `-shell-escape` for this project may resolve the error.
    pub needs_shell_escape: bool,
}

impl Diagnostic {
    pub fn new(
        file: Option<String>,
        line: Option<u32>,
        level: DiagnosticLevel,
        message: impl Into<String>,
    ) -> Self {
        Self {
            file,
            line,
            level,
            message: message.into(),
            code: None,
            params: BTreeMap::new(),
            suggested_engine: None,
            needs_shell_escape: false,
        }
    }

    pub fn advice(
        level: DiagnosticLevel,
        code: &'static str,
        params: &[(&str, &str)],
        message: impl Into<String>,
    ) -> Self {
        let mut diag = Self::new(None, None, level, message);
        diag.code = Some(code.to_string());
        diag.params = params
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        diag
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildStatus {
    Success,
    Failed,
    Cancelled,
    Stalled,
}

#[derive(Clone, Debug)]
pub struct BuildRequest {
    /// Project root directory (or parent directory for a standalone `.tex` file).
    pub project_root: PathBuf,
    /// Main `.tex` file relative to `project_root` (forward slashes or native).
    pub main_file: String,
    /// LaTeX engine to run via `latexmk`.
    pub engine: LatexEngine,
    /// Work directory where `latexmk` writes intermediate `.aux`/`.log`/`.fls`/`.synctex.gz`.
    pub work_dir: PathBuf,
    /// Destination where the preview PDF copy should be written.
    pub preview_pdf: PathBuf,
    /// Optional path to copy the final compiled PDF beside the `.tex` source.
    pub output_pdf: Option<PathBuf>,
    /// Whether to pass `-shell-escape` (false by default; needed for `minted` / TikZ externalize).
    pub shell_escape: bool,
    /// Enable `-synctex=1` so forward/inverse PDF search works.
    pub synctex: bool,
}

#[derive(Clone, Debug)]
pub struct BuildOutcome {
    pub status: BuildStatus,
    pub elapsed: Duration,
    pub log: String,
    pub trimmed_log: String,
    pub diagnostics: Vec<Diagnostic>,
    pub preview_pdf: Option<PathBuf>,
    /// Path to the `.synctex.gz` or `.synctex` map written by this build, if present.
    pub synctex_map: Option<PathBuf>,
    pub pages_written: Option<u32>,
    pub conference_template: Option<String>,
    pub main_file: String,
    pub engine: LatexEngine,
}

/// A target box on a compiled PDF page, in PDF big points (1/72 in) from top-left.
#[derive(Clone, Debug, PartialEq)]
pub struct PdfSyncTarget {
    /// 1-based page number.
    pub page: u32,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A target source location returned by inverse SyncTeX search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncTexTarget {
    /// Project-relative path using forward slashes.
    pub path: String,
    /// 1-based line number.
    pub line: u32,
}
