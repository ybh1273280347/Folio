//! Annotation placement and records shared by the editor, PDF viewer, and AI tools.

mod sidecar;
pub(crate) use sidecar::edit_pdf_marks;
#[cfg(test)]
mod tests;
pub mod ui;

pub use sidecar::{
    annotations_store_path, load_annotations, load_pdf_bookmarks, relocate_annotations,
    save_annotations, save_pdf_bookmarks, try_load_annotations,
};

use crate::files;
use gpui_kit::base::text::MarkdownExtensions;
use markdown_editor::{BlockEditorModel, BlockKind, BlockPosition, BlockSelection, EditorCommand, MarkChange};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io, path::Path, sync::Arc};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationItem {
    pub id: u64,
    pub file: String,
    pub page: usize,
    pub quote: String,
    pub occurrence: usize,
    pub color: String, // Empty for legacy PDF notes without a fluorescent fill.
    pub comment: String, // Empty for pure highlights or empty bookmark notes.
    #[serde(default)]
    pub is_note: bool, // True when explicitly created as a note (empty comment allowed).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    #[serde(default)]
    pub region: Option<AnnotationRect>,
    #[serde(default)]
    pub rects: Vec<AnnotationRect>,
}

impl AnnotationItem {
    /// True if this mark is a note (either explicitly created as a note or carrying comment text).
    pub fn has_note(&self) -> bool {
        self.is_note || !self.comment.is_empty()
    }
}

/// Canvas anchors outlive deleted PDF marks. Keep new IDs independent of the
/// current mark list and within the exact integer range of the JS tool host.
pub fn new_pdf_mark_id() -> u64 {
    const PREFIX: u64 = 1 << 52;
    (uuid::Uuid::new_v4().as_u128() as u64 & (PREFIX - 1)) | PREFIX
}

/// 5 fluorescent highlight colors (name, hex string for Markdown `<mark>`, RGB hex for UI).
pub const HIGHLIGHT_COLORS: &[(&str, &str, u32)] = &[
    ("yellow", "#fef08a", 0xfacc15),
    ("green", "#bbf7d0", 0x4ade80),
    ("blue", "#bae6fd", 0x38bdf8),
    ("pink", "#fbcfe8", 0xf472b6),
    ("orange", "#fed7aa", 0xfb923c),
];

/// RGB hex for Markdown `<mark>` highlight text background (matches the light `#fef08a` default).
pub fn highlight_mark_rgb(name: &str) -> u32 {
    match name {
        "green" => 0xbbf7d0,
        "blue" => 0xbae6fd,
        "pink" => 0xfbcfe8,
        "orange" => 0xfed7aa,
        _ => 0xfef08a,
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Params {
    pub quote: Option<String>,
    pub comment: Option<String>,
    pub page: Option<usize>,
    pub occurrence: Option<usize>,
}

#[derive(Debug)]
pub struct Failure(pub Value);
impl Failure {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self(json!({"status":"error", "error":{"code":code, "message":message.into()}}))
    }
}
impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        let code = match error.kind() {
            io::ErrorKind::NotFound => "file_not_found",
            io::ErrorKind::PermissionDenied => "permission_denied",
            _ => "io_error",
        };
        Self::new(code, error.to_string())
    }
}

pub struct Prepared {
    pub placements: Vec<Result<AnnotationItem, Failure>>,
    /// The serializer skips existing highlights, so their records must still match at commit.
    pub markdown: Option<(String, Vec<AnnotationItem>)>,
}

/// Canonical paths enforce the same project boundary for all annotation operations.
pub fn resolve_path(root: &Path, path: &str) -> Result<std::path::PathBuf, Failure> {
    let root = dunce::canonicalize(root)?;
    let target = if Path::new(path).is_absolute() {
        dunce::canonicalize(path)?
    } else { files::project_path(&root, path)? };
    if !target.starts_with(&root) {
        return Err(Failure::new("outside_project", crate::i18n::tags::ERR_ANN_OUTSIDE_PROJECT.get()));
    }
    if !target.is_file() || (!files::is_markdown(&target.to_string_lossy()) && !files::is_pdf(&target)) {
        return Err(Failure::new("unsupported_format", crate::i18n::tags::ERR_ANN_UNSUPPORTED_FORMAT.get()));
    }
    Ok(target)
}

fn choose_match(params: &Params, candidates: Vec<Value>) -> Result<usize, Failure> {
    if candidates.is_empty() {
        return Err(Failure::new("quote_not_found", crate::i18n::tags::ERR_ANN_QUOTE_NOT_FOUND.get()));
    }
    if params.occurrence.is_none() && candidates.len() > 1 {
        let mut error = Failure::new("ambiguous_match", crate::i18n::tags::ERR_ANN_AMBIGUOUS_MATCH.get());
        error.0["candidates"] = json!(candidates);
        return Err(error);
    }
    let number = params.occurrence.unwrap_or(1);
    if number == 0 || number > candidates.len() {
        return Err(Failure::new("invalid_occurrence", crate::i18n::tags::err_ann_invalid_occurrence(candidates.len())));
    }
    Ok(number - 1)
}

pub fn validate_create(params: &Params) -> Result<(&str, &str), Failure> {
    let quote = params.quote.as_deref().filter(|q| !q.trim().is_empty())
        .ok_or_else(|| Failure::new("invalid_request", crate::i18n::tags::ERR_ANN_EMPTY_QUOTE.get()))?;
    let comment = params.comment.as_deref().filter(|q| !q.trim().is_empty())
        .ok_or_else(|| Failure::new("invalid_request", crate::i18n::tags::ERR_ANN_EMPTY_COMMENT.get()))?;
    Ok((quote, comment))
}

pub fn prepare_markdown(source: &str, params: &[Params], extensions: MarkdownExtensions, stored: Vec<AnnotationItem>) -> Result<Prepared, Failure> {
    let mut model = BlockEditorModel::from_markdown(source, extensions)
        .map_err(|e| Failure::new("parse_error", e.to_string()))?;
    let mut marked: std::collections::HashSet<_> = stored.iter()
        .map(|item| (item.quote.clone(), item.occurrence)).collect();
    let placements = params.iter().map(|p| place_markdown(&mut model, p, &mut marked)).collect();
    Ok(Prepared { placements, markdown: Some((model.source(), stored)) })
}

fn place_markdown(model: &mut BlockEditorModel, params: &Params, marked: &mut std::collections::HashSet<(String, usize)>) -> Result<AnnotationItem, Failure> {
    let (quote, comment) = validate_create(params)?;
    if params.page.is_some() {
        return Err(Failure::new("invalid_request", crate::i18n::tags::ERR_ANN_MD_NO_PAGE.get()));
    }
    let mut matches = Vec::new();
    for leaf in model.document().leaves() {
        let Some(text) = leaf.text() else { continue; };
        for (start, _) in text.match_indices(quote) {
            let prefix = text[..start].chars().count();
            let preview: String = text.chars().skip(prefix.saturating_sub(35)).take(120).collect();
            matches.push((leaf.id(), start, leaf.kind(), preview));
        }
    }
    let index = choose_match(params, matches.iter().enumerate()
        .map(|(i, (_, _, _, preview))| json!({"occurrence":i+1, "preview":preview})).collect())?;
    let (block, start, kind, _) = &matches[index];
    if !matches!(kind, BlockKind::Paragraph | BlockKind::Heading { .. } | BlockKind::TableCell) || quote.contains('\u{fffc}') {
        return Err(Failure::new("unsupported_target", crate::i18n::tags::ERR_ANN_UNSUPPORTED_TARGET.get()));
    }
    let item = AnnotationItem { id: 0, file: String::new(), page: 0,
        quote: quote.into(), occurrence: index, color: "yellow".into(), comment: comment.into(), is_note: true, pinned: false, region: None, rects: vec![] };
    let key = (quote.to_owned(), index);
    if marked.contains(&key) {
        return Ok(item);
    }
    model.set_selection(BlockSelection::Text {
        anchor: BlockPosition::new(*block, *start), head: BlockPosition::new(*block, start + quote.len()),
    }).map_err(|e| Failure::new("placement_error", format!("{e:?}")))?;
    model.run(EditorCommand::ApplyMark(MarkChange::new().with_highlight(gpui_kit::rgb(highlight_mark_rgb("yellow")).into())))
        .map_err(|e| Failure::new("placement_error", format!("{e:?}")))?;
    marked.insert(key);
    Ok(item)
}

pub fn prepare_pdf(bytes: Vec<u8>, params: &[Params]) -> Result<Prepared, Failure> {
    let document = folio_pdf::parse(Arc::new(bytes)).map_err(|e| Failure::new("parse_error", crate::i18n::tags::err_ann_pdf_parse(&e)))?;
    let mut pages = std::collections::HashMap::new();
    let placements = params.iter().map(|p| place_pdf(&document, &mut pages, p)).collect();
    Ok(Prepared { placements, markdown: None })
}

fn place_pdf(document: &folio_pdf::Document, pages: &mut std::collections::HashMap<usize, Option<folio_pdf::PageText>>, params: &Params) -> Result<AnnotationItem, Failure> {
    let (quote, comment) = validate_create(params)?;
    let page = params.page.filter(|p| *p > 0)
        .ok_or_else(|| Failure::new("invalid_page", crate::i18n::tags::ERR_ANN_PDF_PAGE_REQUIRED.get()))?;
    if page > document.pages().len() {
        return Err(Failure::new("invalid_page", crate::i18n::tags::err_ann_pdf_page_count(document.pages().len())));
    }
    let text = pages.entry(page).or_insert_with(|| folio_pdf::extract_page_text(document, page - 1)).as_ref()
        .filter(|text| !text.is_empty()).ok_or_else(|| Failure::new("no_text_layer", crate::i18n::tags::ERR_ANN_PDF_NO_TEXT_LAYER.get()))?;
    let matches = text.find_matches(quote);
    let index = choose_match(params, matches.iter().enumerate().map(|(i, rects)|
        json!({"page":page, "occurrence":i+1, "vertical_position":rects.first().map(|r| r.y)})).collect())?;
    let rects = matches[index].iter().map(|r| AnnotationRect { x:r.x, y:r.y, w:r.w, h:r.h }).collect();
    Ok(AnnotationItem { id:0, file:String::new(), page:page-1, quote:quote.into(),
        occurrence:index, color:"yellow".into(), comment:comment.into(), is_note: true, pinned: false, region:None, rects })
}

pub fn item_json(item: &AnnotationItem, path: &Path) -> Value {
    json!({"id":item.id, "path":path, "quote":item.quote, "comment":item.comment, "color":item.color,
        "occurrence":item.occurrence+1,
        "page": if files::is_pdf(path) { Some(item.page+1) } else { None }})
}

/// Resolve every saved quote against one model, keeping text and unrelated marks.
pub fn remove_markdown_highlights(
    source: &str, removed: &[AnnotationItem], extensions: MarkdownExtensions,
) -> Result<Option<String>, Failure> {
    let mut model = BlockEditorModel::from_markdown(source, extensions)
        .map_err(|e| Failure::new("parse_error", e.to_string()))?;
    // Deletion targets the saved ID. If its excerpt has disappeared, remove
    // only the sidecar record, never a different occurrence in the document.
    let mut changed = false;
    for item in removed {
        changed |= model.clear_saved_highlight(&item.quote, item.occurrence)
            .map_err(|e| Failure::new("placement_error", format!("{e:?}")))? == Some(true);
    }
    Ok(changed.then(|| model.source()))
}

/// Runs on the UI thread: callers merge a fresh store and refresh all panes before the next request commits.
pub fn merge_placements(items: &mut Vec<AnnotationItem>, placements: Vec<Result<AnnotationItem, Failure>>, path: &Path, batch: bool) -> (Value, bool) {
    let pdf = files::is_pdf(path);
    let mut last_id = items.iter().map(|item| item.id).max().unwrap_or(0);
    let mut created = 0;
    let mut results = Vec::with_capacity(placements.len());
    for placement in placements {
        let mut item = match placement {
            Ok(item) => item,
            Err(error) => {
                results.push(error.0);
                continue;
            }
        };
        match existing(items, &item, path) {
            Ok(Some(result)) => results.push(result),
            Err(error) => {
                results.push(error.0);
            }
            Ok(None) => {
                if pdf && let Some(index) = pdf_mark_index(items, &item) {
                    items[index].comment = item.comment;
                    item = items[index].clone();
                } else {
                    item.id = if pdf { new_pdf_mark_id() } else {
                        last_id += 1;
                        last_id
                    };
                    items.push(item.clone());
                }
                created += 1;
                results.push(json!({"status":"ok", "created":true, "annotation":item_json(&item, path)}));
            }
        }
    }
    (mutation_reply(results, batch, "created", created), created > 0)
}

pub fn mutation_reply(mut results: Vec<Value>, batch: bool, action: &str, count: usize) -> Value {
    if !batch { return results.pop().unwrap(); }
    let failed = results.iter().filter(|result| result["status"] == "error").count();
    let status = if failed == 0 { "ok" } else if failed == results.len() { "error" } else { "partial" };
    json!({"status":status, (action):count, "failed":failed, "results":results})
}

fn existing(items: &[AnnotationItem], prepared: &AnnotationItem, path: &Path) -> Result<Option<Value>, Failure> {
    let existing = if files::is_pdf(path) {
        pdf_mark_index(items, prepared).map(|index| &items[index]).filter(|item| !item.comment.is_empty())
    } else {
        items.iter().find(|item| item.occurrence == prepared.occurrence && item.quote == prepared.quote)
    };
    if let Some(item) = existing
    {
        if item.comment == prepared.comment {
            return Ok(Some(json!({"status":"ok", "created":false, "annotation":item_json(item, path)})));
        }
        let mut error = Failure::new("already_annotated", crate::i18n::tags::ERR_ANN_ALREADY_ANNOTATED.get());
        error.0["annotation"] = item_json(item, path);
        return Err(error);
    }
    Ok(None)
}

/// Resolve one PDF anchor, including repeated text and text-free region marks.
pub fn pdf_mark_index(items: &[AnnotationItem], mark: &AnnotationItem) -> Option<usize> {
    let normalize = |s: &str| s.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect::<String>();
    let quote = normalize(&mark.quote);
    items.iter().position(|item| {
        item.page == mark.page && match (item.region, mark.region) {
            (Some(a), Some(b)) => a == b,
            (None, None) => item.occurrence == mark.occurrence && normalize(&item.quote) == quote,
            _ => false,
        }
    })
}

/// Delete the note while retaining any fluorescent fill at the same anchor.
pub fn delete_pdf_note(items: &mut Vec<AnnotationItem>, id: u64) -> Result<(), Failure> {
    let index = items.iter().position(|item| item.id == id && !item.comment.is_empty())
        .ok_or_else(|| Failure::new("annotation_not_found", crate::i18n::tags::ERR_ANN_ID_NOT_FOUND.get()))?;
    if items[index].color.is_empty() {
        items.remove(index);
    } else {
        items[index].comment.clear();
    }
    Ok(())
}

pub fn list(path: &Path) -> Result<Value, Failure> {
    let items = try_load_annotations(path)?;
    Ok(list_json(path, items.iter()))
}

fn list_json<'a>(path: &Path, items: impl Iterator<Item = &'a AnnotationItem>) -> Value {
    let pdf = files::is_pdf(path);
    json!({"status":"ok", "annotations":items.filter(|item| !pdf || !item.comment.is_empty()).map(|a| item_json(a, path)).collect::<Vec<_>>()})
}

pub fn list_many(root: &Path, paths: &[String]) -> impl Iterator<Item = Value> {
    let mut stores = std::collections::HashMap::new();
    paths.iter().map(move |requested| {
        let path = match resolve_path(root, requested) {
            Ok(path) => path,
            Err(error) => return error.0,
        };
        let store = annotations_store_path(&path);
        let records = stores.entry(store.clone()).or_insert_with(||
            crate::storage::read_json::<Vec<AnnotationItem>>(&store).map_err(Failure::from));
        let items = match records {
            Ok(items) => items,
            Err(error) => return error.0.clone(),
        };
        let name = path.file_name().unwrap().to_string_lossy();
        let mut result = list_json(&path, items.iter().filter(|item| item.file == name));
        result["path"] = json!(requested);
        result
    })
}
