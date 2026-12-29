use folio_canvas::{ElementKind, ElementLink, SceneFile};
use std::{
    path::Path,
    sync::{Arc, OnceLock},
};

pub type LinkRow = (String, String, &'static str, String, String);

/// One immutable publication. Background preparation only fills this version's cells.
#[derive(Debug)]
pub struct CanvasDraft {
    pub file: Result<SceneFile, String>,
    json: OnceLock<String>,
    links: OnceLock<Vec<LinkRow>>,
}

impl CanvasDraft {
    pub fn parse(text: &str) -> Arc<Self> {
        Arc::new(Self {
            file: SceneFile::parse(text),
            json: OnceLock::from(text.to_owned()),
            links: OnceLock::new(),
        })
    }

    pub fn new(file: SceneFile) -> Arc<Self> {
        Arc::new(Self {
            file: Ok(file),
            json: OnceLock::new(),
            links: OnceLock::new(),
        })
    }

    pub fn text(&self) -> &str {
        self.json.get_or_init(|| {
            self.file
                .as_ref()
                .unwrap()
                .to_json_pretty()
                .expect("canvas scene serializes")
        })
    }

    pub fn matches_saved(&self, saved: &Self, bytes: &str) -> bool {
        let (Ok(a), Ok(b)) = (&self.file, &saved.file) else { return false };
        a.camera == b.camera && a.show_grid == b.show_grid && a.background == b.background
            && a.same_elements(&b.elements) && self.text() == bytes
    }

    pub fn links(&self) -> &[LinkRow] {
        self.links
            .get_or_init(|| self.file.as_ref().map(extract_links).unwrap_or_default())
    }
}

pub fn extract_links(doc: &SceneFile) -> Vec<LinkRow> {
    let mut links = Vec::new();
    for el in &doc.elements {
        let (anchor, target, label) = if let ElementKind::NoteCard { anchor, file, .. } = &el.kind {
            let target = if anchor.target_path().is_empty() {
                file.as_deref().unwrap_or_default()
            } else {
                anchor.target_path()
            };
            (
                anchor,
                target.replace('\\', "/"),
                el.note_card_display_label(),
            )
        } else if let Some(ElementLink::Document { anchor }) = &el.link {
            let target = anchor.target_path().replace('\\', "/");
            let label = el
                .text()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.lines().next().unwrap().chars().take(48).collect())
                .unwrap_or_else(|| {
                    Path::new(&target)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&target)
                        .to_owned()
                });
            (anchor, target, label)
        } else {
            continue;
        };
        if !target.is_empty() {
            links.push((
                el.id.to_string(),
                target,
                anchor.kind_label(),
                label,
                anchor.anchor_ref(),
            ));
        }
    }
    links.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    links
}
