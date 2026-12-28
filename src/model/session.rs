use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum WorkspaceLocation {
    Default,
    Project(String),
    LooseFiles,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSession {
    pub tabs: Vec<String>,
    pub active: String,
    pub reading_panes: Vec<String>,
    #[serde(default)]
    pub collapsed_folders: Option<BTreeSet<String>>,
}
