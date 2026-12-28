use super::WorkspaceLocation;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Xelatex,
    Pdflatex,
    Lualatex,
}

impl Default for Engine {
    fn default() -> Self {
        Self::Xelatex
    }
}

impl Engine {
    pub fn display_name(self) -> &'static str {
        self.to_latex_core().display_name()
    }

    pub fn to_latex_core(self) -> folio_latex_core::LatexEngine {
        match self {
            Self::Xelatex => folio_latex_core::LatexEngine::Xelatex,
            Self::Pdflatex => folio_latex_core::LatexEngine::Pdflatex,
            Self::Lualatex => folio_latex_core::LatexEngine::Lualatex,
        }
    }

    pub fn from_latex_core(engine: folio_latex_core::LatexEngine) -> Self {
        match engine {
            folio_latex_core::LatexEngine::Xelatex => Self::Xelatex,
            folio_latex_core::LatexEngine::Pdflatex => Self::Pdflatex,
            folio_latex_core::LatexEngine::Lualatex => Self::Lualatex,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub main_file: String,
    pub engine: Engine,
    #[serde(default)]
    pub shell_escape: bool,
    #[serde(default)]
    pub document_engines: BTreeMap<String, Engine>,
}

impl Project {
    pub fn root_path(&self) -> std::path::PathBuf {
        std::path::PathBuf::from(&self.folder)
    }

    /// Engine for `target` (normalized forward-slash relative path), falling back to project default.
    pub fn effective_engine(&self, target: &str) -> Engine {
        let key = target.trim().replace('\\', "/");
        self.document_engines
            .get(&key)
            .copied()
            .unwrap_or(self.engine)
    }

    /// Remember an engine choice for a specific main TeX file and keep the project default in sync
    /// when `target` is the project's primary `main_file`.
    pub fn set_document_engine(&mut self, target: &str, engine: Engine) {
        let key = target.trim().replace('\\', "/");
        if !key.is_empty() {
            self.document_engines.insert(key.clone(), engine);
        }
        if key.is_empty() || key == self.main_file.trim().replace('\\', "/") {
            self.engine = engine;
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectConfig {
    pub projects: Vec<Project>,
    pub active_id: Option<String>,
    #[serde(default)]
    pub active_workspace: Option<WorkspaceLocation>,
    #[serde(default)]
    pub recent_project_ids: Vec<String>,
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            projects: Vec::new(),
            active_id: None,
            active_workspace: None,
            recent_project_ids: Vec::new(),
        }
    }
}
