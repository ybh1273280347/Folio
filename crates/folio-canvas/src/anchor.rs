//! Knowledge reference anchors linking canvas NoteCard elements back to Folio notes, PDFs, and KB hits.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum KnowledgeAnchor {
    MarkdownFile {
        path: String,
    },
    MarkdownHeading {
        path: String,
        heading: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        heading_path: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_hint: Option<usize>,
    },
    MarkdownQuote {
        path: String,
        quote: String,
        #[serde(default)]
        occurrence: usize,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        heading_path: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_hint: Option<usize>,
    },
    PdfPage {
        path: String,
        /// 1-based page number matching Folio's user-facing PDF jump API.
        page: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quote: Option<String>,
    },
    PdfAnnotation {
        path: String,
        annotation_id: u64,
        /// 1-based page number.
        page: usize,
        #[serde(default)]
        quote: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        rects: Vec<NormalizedRect>,
    },
    KbChunk {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        docid: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        heading: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_start: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snippet: Option<String>,
    },
}

/// Remap a project-relative path when a file or folder is moved/renamed.
/// Matches complete path components and preserves descendant suffixes.
pub fn remap_project_path(
    raw_path: &str,
    moves: &[(String, String)],
    is_folder: bool,
) -> Option<String> {
    let path = raw_path.replace('\\', "/");
    for (from, to) in moves {
        let from = from.replace('\\', "/");
        let Some((prefix, suffix)) = path.split_at_checked(from.len()) else {
            continue;
        };
        if (suffix.is_empty() || (is_folder && suffix.starts_with('/'))) && prefix == from {
            let mut relocated = to.replace('\\', "/");
            relocated.push_str(suffix);
            return Some(relocated);
        }
    }
    None
}

impl KnowledgeAnchor {
    pub fn target_path(&self) -> &str {
        match self {
            Self::MarkdownFile { path }
            | Self::MarkdownHeading { path, .. }
            | Self::MarkdownQuote { path, .. }
            | Self::PdfPage { path, .. }
            | Self::PdfAnnotation { path, .. }
            | Self::KbChunk { path, .. } => path,
        }
    }

    pub fn set_target_path(&mut self, new_path: String) {
        match self {
            Self::MarkdownFile { path }
            | Self::MarkdownHeading { path, .. }
            | Self::MarkdownQuote { path, .. }
            | Self::PdfPage { path, .. }
            | Self::PdfAnnotation { path, .. }
            | Self::KbChunk { path, .. } => *path = new_path,
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::MarkdownFile { .. } => "md",
            Self::MarkdownHeading { .. } => "heading",
            Self::MarkdownQuote { .. } => "quote",
            Self::PdfPage { .. } => "pdf",
            Self::PdfAnnotation { .. } => "pdf-ann",
            Self::KbChunk { .. } => "kb",
        }
    }

    /// Full un-truncated excerpt text carried by this anchor, if any.
    pub fn excerpt_text(&self) -> Option<&str> {
        match self {
            Self::MarkdownQuote { quote, .. } | Self::PdfAnnotation { quote, .. } => {
                let trimmed = quote.trim();
                (!trimmed.is_empty()).then_some(trimmed)
            }
            Self::PdfPage { quote: Some(q), .. } => {
                let trimmed = q.trim();
                (!trimmed.is_empty()).then_some(trimmed)
            }
            Self::KbChunk {
                snippet: Some(s), ..
            } => {
                let trimmed = s.trim();
                (!trimmed.is_empty()).then_some(trimmed)
            }
            _ => None,
        }
    }

    /// Stable highlight-level reference key used by `canvas_links` to match
    /// individual PDF annotations or Markdown highlights back to canvas cards.
    pub fn anchor_ref(&self) -> String {
        match self {
            Self::PdfAnnotation { annotation_id, .. } if *annotation_id != 0 => {
                format!("pdf_ann:{annotation_id}")
            }
            Self::MarkdownQuote {
                quote, occurrence, ..
            } => {
                let trimmed = quote.trim();
                if trimmed.is_empty() {
                    String::new()
                } else {
                    format!("md_quote_at:{occurrence}:{trimmed}")
                }
            }
            _ => String::new(),
        }
    }

    pub fn to_subpath(&self) -> Option<String> {
        match self {
            Self::MarkdownHeading { heading, .. } if !heading.trim().is_empty() => {
                Some(format!("#{}", heading.trim()))
            }
            Self::MarkdownQuote { heading_path, .. } => heading_path
                .last()
                .filter(|h| !h.trim().is_empty())
                .map(|h| format!("#{}", h.trim())),
            Self::PdfPage { page, .. } | Self::PdfAnnotation { page, .. } => {
                Some(format!("#page={page}"))
            }
            Self::KbChunk {
                page: Some(page), ..
            } => Some(format!("#page={page}")),
            Self::KbChunk {
                heading: Some(heading),
                ..
            } if !heading.trim().is_empty() => Some(format!("#{}", heading.trim())),
            _ => None,
        }
    }

    /// Remaps the target path when a file or folder is renamed/moved inside the workspace.
    pub fn relocate_paths(&mut self, moves: &[(String, String)], is_folder: bool) -> bool {
        let Some(next) = remap_project_path(self.target_path(), moves, is_folder) else {
            return false;
        };
        self.set_target_path(next);
        true
    }
}

/// Visual character width estimate used to pick a comfortable initial size for NoteCards.
fn visual_char_units(line: &str) -> f64 {
    line.chars()
        .map(|ch| if ch.is_ascii() { 1.0 } else { 1.85 })
        .sum()
}

/// Estimate comfortable initial `(width, height)` in world units for a newly created NoteCard.
pub fn estimate_note_card_size(anchor: &KnowledgeAnchor, note: Option<&str>) -> (f64, f64) {
    let Some(excerpt) = anchor.excerpt_text() else {
        return (280.0, 108.0);
    };
    let total_units: f64 = excerpt.lines().map(visual_char_units).sum();
    let line_count = excerpt.lines().filter(|l| !l.trim().is_empty()).count();
    let width: f64 = if total_units <= 48.0 && line_count <= 1 {
        290.0
    } else if total_units <= 160.0 && line_count <= 3 {
        340.0
    } else {
        380.0
    };
    let inner_w = (width - 28.0).max(90.0);
    let units_per_line = (inner_w / 7.2).max(12.0);
    let mut total_h = 46.0;
    if let Some(n) = note.map(str::trim).filter(|s| !s.is_empty()) {
        let mut note_lines = 0usize;
        for raw in n.lines() {
            let u = visual_char_units(raw.trim());
            note_lines += ((u / units_per_line).ceil() as usize).max(1);
        }
        total_h += note_lines as f64 * 19.0 + 10.0;
    }
    let mut non_empty_paras = 0usize;
    let mut body_lines = 0usize;
    for raw in excerpt.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            total_h += 7.0;
            continue;
        }
        non_empty_paras += 1;
        let cleaned = trimmed
            .trim_start_matches(['#', '>', '-', '*', ' '])
            .replace("**", "")
            .replace("__", "")
            .replace('`', "");
        let u = visual_char_units(&cleaned);
        body_lines += ((u / units_per_line).ceil() as usize).max(1);
    }
    if non_empty_paras > 1 {
        total_h += (non_empty_paras - 1) as f64 * 4.0;
    }
    total_h += (body_lines.max(1) as f64) * 20.5;
    (width, total_h.clamp(116.0, 360.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchor_relocates_file_and_folder_paths() {
        let mut anchor = KnowledgeAnchor::MarkdownQuote {
            path: "notes/deep/intro.md".into(),
            quote: "hello".into(),
            occurrence: 0,
            heading_path: vec!["Intro".into()],
            line_hint: Some(3),
        };
        assert!(!anchor.relocate_paths(&[("notes/other.md".into(), "notes/x.md".into())], false));
        assert!(anchor.relocate_paths(&[("notes/deep".into(), "archive".into())], true));
        assert_eq!(anchor.target_path(), "archive/intro.md");
    }
}
