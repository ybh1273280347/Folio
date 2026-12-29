//! Windowless PDF structural operations powered by `pdfc-core` and `pdfc-ops`:
//! metadata inspection/editing, merging, splitting/extracting, page rotation/deletion/reordering,
//! and AES-256 encryption/decryption.

use std::collections::{HashMap, HashSet};
use std::fmt;

use pdfc_core::{Dictionary, Document, EncryptionSettings, Object, ObjectId};
use pdfc_ops::{
    boxes::{self, PageBox},
    doc,
    merge::{self, MergeError},
    metadata,
    pages::{self, PageSource},
    range,
    subset::PageSubsetter,
    text as pdf_text,
    OpsError,
};

/// Metadata fields stored in a PDF's `/Info` dictionary (and mirrored to XMP on write).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PdfMetadata {
    pub title: String,
    pub author: String,
    pub subject: String,
    pub keywords: String,
    pub creator: String,
    pub producer: String,
}

/// Summary of a PDF file's structural and metadata properties.
#[derive(Clone, Debug, PartialEq)]
pub struct PdfDocumentInfo {
    pub version: String,
    pub page_count: usize,
    /// Width and height of the first page in PDF points (1/72 inch), if available.
    pub first_page_size: Option<(f64, f64)>,
    pub byte_len: usize,
    pub encrypted: bool,
    pub metadata: PdfMetadata,
}

/// Error returned by PDF structural operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpsFailure {
    /// The PDF is encrypted and requires a password (or the supplied password was wrong).
    Locked,
    /// User-supplied parameters (page ranges, empty list, invalid angle, etc.) are invalid.
    InvalidInput(String),
    /// The PDF uses an unsupported feature or structure.
    Unsupported(String),
    /// Parsing, rewriting, or internal limits failed.
    Failed(String),
}

impl fmt::Display for OpsFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Locked => f.write_str("PDF 已加密或密码不正确"),
            Self::InvalidInput(msg) | Self::Unsupported(msg) | Self::Failed(msg) => {
                f.write_str(msg)
            }
        }
    }
}

impl std::error::Error for OpsFailure {}

fn map_ops_error(err: OpsError) -> OpsFailure {
    match err {
        OpsError::Password => OpsFailure::Locked,
        OpsError::Unsupported(msg)
            if msg.contains("password") || msg.contains("encrypted") =>
        {
            OpsFailure::Locked
        }
        OpsError::Unsupported(msg) => OpsFailure::Unsupported(msg.to_owned()),
        OpsError::Invalid(msg) => OpsFailure::InvalidInput(msg),
        OpsError::Limit(msg) => OpsFailure::Failed(format!("超出处理上限: {msg}")),
        other => OpsFailure::Failed(other.to_string()),
    }
}

fn map_core_error(err: pdfc_core::Error) -> OpsFailure {
    match err {
        pdfc_core::Error::Decryption(_) => OpsFailure::Locked,
        pdfc_core::Error::Unsupported(msg) => OpsFailure::Unsupported(msg.to_owned()),
        other => OpsFailure::Failed(other.to_string()),
    }
}

fn open_document<'a>(
    bytes: &'a [u8],
    password: Option<&str>,
) -> Result<(Document<'a>, bool), OpsFailure> {
    if bytes.is_empty() {
        return Err(OpsFailure::InvalidInput("PDF 文件为空".to_owned()));
    }
    let mut document = Document::load(bytes).map_err(map_core_error)?;
    let encrypted = document.is_encrypted() || document.was_encrypted();
    if document.is_encrypted() {
        let Some(pw) = password else {
            return Err(OpsFailure::Locked);
        };
        document
            .decrypt(pw.as_bytes())
            .map_err(|_| OpsFailure::Locked)?;
    }
    Ok((document, encrypted))
}

fn resolve_object<'a>(document: &'a Document<'a>, mut object: &'a Object<'a>) -> &'a Object<'a> {
    let mut depth = 0usize;
    while let Object::Reference(id) = object {
        depth += 1;
        if depth > 32 {
            break;
        }
        let Ok(next) = document.get_object(*id) else {
            break;
        };
        object = next;
    }
    object
}

fn effective_page_rotation(document: &Document<'_>, page_id: ObjectId) -> i32 {
    let mut visited = HashSet::new();
    let mut current = Some(page_id);
    while let Some(id) = current {
        if !visited.insert(id) {
            break;
        }
        let Some(Object::Dictionary(dict)) = document.objects.get(&id) else {
            break;
        };
        if let Ok(value) = dict.get(b"Rotate")
            && let Ok(angle) = resolve_object(document, value).as_i64()
        {
            return (angle as i32).rem_euclid(360);
        }
        current = dict.get(b"Parent").ok().and_then(|o| o.as_reference().ok());
    }
    0
}

fn clean_opt(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Inspect a PDF's page count, version, dimensions, encryption state, and `/Info` metadata.
pub fn inspect_info(bytes: &[u8], password: Option<&str>) -> Result<PdfDocumentInfo, OpsFailure> {
    let (document, encrypted) = open_document(bytes, password)?;
    let page_count = document.page_ids().len();
    let first_page_size = if page_count > 0 {
        boxes::page_size(&document, 0).ok()
    } else {
        None
    };
    let info = metadata::read_info(&document);
    let get = |k: &str| info.get(k).cloned().unwrap_or_default();
    Ok(PdfDocumentInfo {
        version: document.version.clone(),
        page_count,
        first_page_size,
        byte_len: bytes.len(),
        encrypted,
        metadata: PdfMetadata {
            title: get("Title"),
            author: get("Author"),
            subject: get("Subject"),
            keywords: get("Keywords"),
            creator: get("Creator"),
            producer: get("Producer"),
        },
    })
}

/// Update editable metadata fields (`Title`, `Author`, `Subject`, `Keywords`) and return new PDF bytes.
/// Syncs catalog XMP metadata from `/Info` so external viewers see consistent values.
pub fn update_metadata(
    bytes: &[u8],
    password: Option<&str>,
    patch: &PdfMetadata,
) -> Result<Vec<u8>, OpsFailure> {
    let (mut document, _) = open_document(bytes, password)?;
    metadata::set_info(&mut document, "Title", clean_opt(&patch.title));
    metadata::set_info(&mut document, "Author", clean_opt(&patch.author));
    metadata::set_info(&mut document, "Subject", clean_opt(&patch.subject));
    metadata::set_info(&mut document, "Keywords", clean_opt(&patch.keywords));
    let xmp = metadata::xmp_from_info(&document);
    let _ = metadata::set_xmp(&mut document, &xmp);
    Ok(doc::save(&document))
}

/// Merge multiple PDFs in input order.
/// Uses `pdfc-ops`'s fast zero-copy merger when inputs qualify, and seamlessly normalizes
/// inputs with outlines, linearized xrefs, incremental updates, or passwords via `PageSubsetter`.
pub fn merge_pdfs(inputs: &[(&[u8], Option<&str>)]) -> Result<Vec<u8>, OpsFailure> {
    if inputs.len() < 2 {
        return Err(OpsFailure::InvalidInput(
            "合并至少需要 2 个 PDF 文件".to_owned(),
        ));
    }

    let any_password = inputs.iter().any(|(_, pw)| pw.is_some());
    if !any_password {
        let raw_slices: Vec<&[u8]> = inputs.iter().map(|(bytes, _)| *bytes).collect();
        match merge::merge_pdfs(&raw_slices) {
            Ok(merged) => return Ok(merged),
            Err(MergeError::Unsupported(_)) => {}
            Err(MergeError::Invalid(msg)) => return Err(OpsFailure::InvalidInput(msg)),
        }
    }

    // Fallback: normalize each document into a clean single-xref page tree via PageSubsetter,
    // which supports linearized PDFs, incremental updates, outlines, and decrypted inputs.
    let mut normalized: Vec<Vec<u8>> = Vec::with_capacity(inputs.len());
    for (bytes, password) in inputs {
        let (document, _) = open_document(bytes, *password)?;
        let subsetter = PageSubsetter::from_document(document).map_err(map_ops_error)?;
        let indices: Vec<usize> = (0..subsetter.page_count()).collect();
        let clean = subsetter.extract(&indices).map_err(map_ops_error)?;
        normalized.push(clean);
    }

    let normalized_slices: Vec<&[u8]> = normalized.iter().map(Vec::as_slice).collect();
    match merge::merge_pdfs(&normalized_slices) {
        Ok(merged) => Ok(merged),
        Err(MergeError::Unsupported(_)) => merge_via_import(&normalized_slices),
        Err(MergeError::Invalid(msg)) => Err(OpsFailure::InvalidInput(msg)),
    }
}

/// Last-resort merger when normalized inputs still trigger strict merge checks (e.g. named destinations).
fn merge_via_import(inputs: &[&[u8]]) -> Result<Vec<u8>, OpsFailure> {
    let mut target = Document::with_version("1.7");
    let pages_id = target.new_object_id();
    let catalog_id = target.new_object_id();
    let mut imported_pages: Vec<ObjectId> = Vec::new();

    for bytes in inputs {
        let (source, _) = open_document(bytes, None)?;
        let count = source.page_ids().len();
        for idx in 0..count {
            let page_id =
                pdfc_ops::xobject::import_page(&mut target, &source, idx).map_err(map_ops_error)?;
            if let Ok(dict) = target.get_dictionary_mut(page_id) {
                dict.set("Parent", Object::Reference(pages_id));
            }
            imported_pages.push(page_id);
        }
    }

    let mut pages_dict = Dictionary::with_capacity(3);
    pages_dict.set("Type", Object::name("Pages"));
    pages_dict.set("Count", imported_pages.len());
    pages_dict.set(
        "Kids",
        Object::Array(imported_pages.into_iter().map(Object::Reference).collect()),
    );
    target
        .objects
        .insert(pages_id, Object::Dictionary(pages_dict));

    let mut catalog = Dictionary::with_capacity(2);
    catalog.set("Type", Object::name("Catalog"));
    catalog.set("Pages", Object::Reference(pages_id));
    target
        .objects
        .insert(catalog_id, Object::Dictionary(catalog));
    target.trailer.set("Root", Object::Reference(catalog_id));
    Ok(doc::save(&target))
}

/// Extract pages matching a page-range expression (e.g. `"1-3,5,end-1-end,odd,even,reverse"`).
pub fn extract_pages(
    bytes: &[u8],
    password: Option<&str>,
    range_expr: &str,
) -> Result<Vec<u8>, OpsFailure> {
    let (document, _) = open_document(bytes, password)?;
    let subsetter = PageSubsetter::from_document(document).map_err(map_ops_error)?;
    let indices =
        range::parse_page_range(range_expr, subsetter.page_count()).map_err(map_ops_error)?;
    subsetter.extract(&indices).map_err(map_ops_error)
}

/// Extract an explicit list of 1-based page numbers in order.
pub fn extract_page_indices(
    bytes: &[u8],
    password: Option<&str>,
    one_based_pages: &[usize],
) -> Result<Vec<u8>, OpsFailure> {
    if one_based_pages.is_empty() {
        return Err(OpsFailure::InvalidInput("未指定要抽取的页码".to_owned()));
    }
    let (document, _) = open_document(bytes, password)?;
    let subsetter = PageSubsetter::from_document(document).map_err(map_ops_error)?;
    let total = subsetter.page_count();
    let mut indices = Vec::with_capacity(one_based_pages.len());
    for &page in one_based_pages {
        if page == 0 || page > total {
            return Err(OpsFailure::InvalidInput(format!(
                "页码 {page} 超出范围（共 {total} 页）"
            )));
        }
        indices.push(page - 1);
    }
    subsetter.extract(&indices).map_err(map_ops_error)
}

/// Split a PDF into fixed-size chunks of `chunk_pages` pages.
/// Returns `(suffix_label, pdf_bytes)` pairs (e.g. `"p1-3"`, `"p4-6"`).
pub fn split_every(
    bytes: &[u8],
    password: Option<&str>,
    chunk_pages: usize,
) -> Result<Vec<(String, Vec<u8>)>, OpsFailure> {
    if chunk_pages == 0 {
        return Err(OpsFailure::InvalidInput("每份页数必须大于 0".to_owned()));
    }
    let (document, _) = open_document(bytes, password)?;
    let subsetter = PageSubsetter::from_document(document).map_err(map_ops_error)?;
    let total = subsetter.page_count();
    let mut parts = Vec::new();
    let mut start = 0usize;
    while start < total {
        let end = (start + chunk_pages).min(total);
        let indices: Vec<usize> = (start..end).collect();
        let label = if start + 1 == end {
            format!("p{}", start + 1)
        } else {
            format!("p{}-{end}", start + 1)
        };
        let out = subsetter.extract(&indices).map_err(map_ops_error)?;
        parts.push((label, out));
        start = end;
    }
    Ok(parts)
}

/// Split a PDF by multiple range expressions (e.g. `["1-3", "4-6", "7-end"]`).
/// Returns `(suffix_label, pdf_bytes)` pairs.
pub fn split_ranges(
    bytes: &[u8],
    password: Option<&str>,
    range_exprs: &[&str],
) -> Result<Vec<(String, Vec<u8>)>, OpsFailure> {
    if range_exprs.is_empty() {
        return Err(OpsFailure::InvalidInput("请至少提供一个页码范围".to_owned()));
    }
    let (document, _) = open_document(bytes, password)?;
    let subsetter = PageSubsetter::from_document(document).map_err(map_ops_error)?;
    let total = subsetter.page_count();
    let mut parts = Vec::with_capacity(range_exprs.len());
    for (i, expr) in range_exprs.iter().enumerate() {
        let indices = range::parse_page_range(expr, total).map_err(map_ops_error)?;
        let out = subsetter.extract(&indices).map_err(map_ops_error)?;
        parts.push((format!("part{}", i + 1), out));
    }
    Ok(parts)
}

/// Rotate all pages (when `range_expr` is `None` or blank) or selected pages clockwise by a multiple of 90°.
pub fn rotate_pages(
    bytes: &[u8],
    password: Option<&str>,
    range_expr: Option<&str>,
    clockwise_degrees: i32,
) -> Result<Vec<u8>, OpsFailure> {
    if clockwise_degrees.rem_euclid(90) != 0 {
        return Err(OpsFailure::InvalidInput(
            "旋转角度必须是 90 度的整数倍（90 / 180 / 270）".to_owned(),
        ));
    }
    let delta = clockwise_degrees.rem_euclid(360);
    let (mut document, _) = open_document(bytes, password)?;
    let page_ids = document.page_ids();
    if page_ids.is_empty() {
        return Err(OpsFailure::InvalidInput("PDF 不包含任何页面".to_owned()));
    }
    let target_indices: HashSet<usize> = match range_expr.map(str::trim).filter(|s| !s.is_empty()) {
        Some(expr) => range::parse_page_range(expr, page_ids.len())
            .map_err(map_ops_error)?
            .into_iter()
            .collect(),
        None => (0..page_ids.len()).collect(),
    };
    if delta != 0 {
        for idx in target_indices {
            let page_id = page_ids[idx];
            let next = (effective_page_rotation(&document, page_id) + delta).rem_euclid(360);
            let page = document
                .get_dictionary_mut(page_id)
                .map_err(|_| OpsFailure::Failed("页面对象损坏".to_owned()))?;
            page.set("Rotate", Object::Integer(i64::from(next)));
        }
    }
    Ok(doc::save(&document))
}

/// Delete pages matching `range_expr` and keep the remaining pages in original order.
pub fn delete_pages(
    bytes: &[u8],
    password: Option<&str>,
    range_expr: &str,
) -> Result<Vec<u8>, OpsFailure> {
    let (mut document, _) = open_document(bytes, password)?;
    let total = document.page_ids().len();
    if total == 0 {
        return Err(OpsFailure::InvalidInput("PDF 不包含任何页面".to_owned()));
    }
    let to_delete: HashSet<usize> = range::parse_page_range(range_expr, total)
        .map_err(map_ops_error)?
        .into_iter()
        .collect();
    let kept: Vec<PageSource> = (0..total)
        .filter(|i| !to_delete.contains(i))
        .map(PageSource::Existing)
        .collect();
    if kept.is_empty() {
        return Err(OpsFailure::InvalidInput(
            "不能删除全部页面，至少需要保留 1 页".to_owned(),
        ));
    }
    pages::rebuild_pages(&mut document, &kept).map_err(map_ops_error)?;
    doc::remove_unused_objects(&mut document);
    Ok(doc::save(&document))
}

/// Reorder/select pages according to `range_expr` (e.g. `"3,1,2,4-end"` or `"reverse"`).
pub fn reorder_pages(
    bytes: &[u8],
    password: Option<&str>,
    range_expr: &str,
) -> Result<Vec<u8>, OpsFailure> {
    let (mut document, _) = open_document(bytes, password)?;
    let total = document.page_ids().len();
    if total == 0 {
        return Err(OpsFailure::InvalidInput("PDF 不包含任何页面".to_owned()));
    }
    let indices = range::parse_page_range(range_expr, total).map_err(map_ops_error)?;
    let sources: Vec<PageSource> = indices.into_iter().map(PageSource::Existing).collect();
    pages::rebuild_pages(&mut document, &sources).map_err(map_ops_error)?;
    doc::remove_unused_objects(&mut document);
    Ok(doc::save(&document))
}

/// Encrypt a PDF using AES-256 (PDF 2.0 Standard Security Handler R6).
pub fn encrypt_pdf(
    bytes: &[u8],
    open_password: Option<&str>,
    user_password: &str,
    owner_password: Option<&str>,
) -> Result<Vec<u8>, OpsFailure> {
    if user_password.is_empty() && owner_password.is_none_or(str::is_empty) {
        return Err(OpsFailure::InvalidInput(
            "请至少设置打开密码或权限密码".to_owned(),
        ));
    }
    let (document, _) = open_document(bytes, open_password)?;
    let owner = owner_password.filter(|s| !s.is_empty()).unwrap_or(user_password);
    let settings = EncryptionSettings::aes256(user_password.as_bytes(), owner.as_bytes());
    doc::save_encrypted(&document, &settings).map_err(map_ops_error)
}

/// Decrypt a password-protected PDF and save an unencrypted copy.
pub fn decrypt_pdf(bytes: &[u8], password: &str) -> Result<Vec<u8>, OpsFailure> {
    let (document, _) = open_document(bytes, Some(password))?;
    Ok(doc::save(&document))
}

/// Validate a page-range expression against `page_count` and return the 1-based selected pages.
pub fn preview_page_range(range_expr: &str, page_count: usize) -> Result<Vec<usize>, OpsFailure> {
    let indices = range::parse_page_range(range_expr, page_count).map_err(map_ops_error)?;
    Ok(indices.into_iter().map(|i| i + 1).collect())
}

/// Normalized rectangle in Folio's rotated display space (`0..1`, top-left origin).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExportRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Windowless annotation payload to bake into standard PDF `/Annots`.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportAnnotation {
    /// 0-based page index.
    pub page: usize,
    /// Normalized RGB color `[0.0..=1.0; 3]`.
    pub color_rgb: [f32; 3],
    /// Whether this mark carries a fluorescent highlight fill.
    pub has_highlight: bool,
    /// Text-selection normalized rectangles in display space.
    pub rects: Vec<ExportRect>,
    /// Optional area-selection normalized rectangle in display space.
    pub region: Option<ExportRect>,
    /// User comment / note text.
    pub comment: String,
    /// Quoted source text (used when comment is empty for pure notes).
    pub quote: String,
}

/// Map a normalized point `(u, v)` in rotated display space (`0..1`, top-left origin)
/// back to unrotated PDF user space `(x, y)` inside `crop` (bottom-left origin).
fn display_norm_to_user(
    u: f64,
    v: f64,
    crop: pdfc_ops::geom::Rect,
    rotate: i32,
) -> (f64, f64) {
    let cw = crop.x1 - crop.x0;
    let ch = crop.y1 - crop.y0;
    match rotate.rem_euclid(360) {
        90 => (crop.x0 + v * cw, crop.y0 + u * ch),
        180 => (crop.x1 - u * cw, crop.y0 + v * ch),
        270 => (crop.x1 - v * cw, crop.y1 - u * ch),
        _ => (crop.x0 + u * cw, crop.y1 - v * ch),
    }
}

fn rect_quad_and_bbox(
    rect: ExportRect,
    crop: pdfc_ops::geom::Rect,
    rotate: i32,
) -> ([f64; 8], [f64; 4]) {
    let u0 = f64::from(rect.x.clamp(0.0, 1.0));
    let v0 = f64::from(rect.y.clamp(0.0, 1.0));
    let u1 = f64::from((rect.x + rect.w).clamp(0.0, 1.0));
    let v1 = f64::from((rect.y + rect.h).clamp(0.0, 1.0));

    let tl = display_norm_to_user(u0, v0, crop, rotate);
    let tr = display_norm_to_user(u1, v0, crop, rotate);
    let bl = display_norm_to_user(u0, v1, crop, rotate);
    let br = display_norm_to_user(u1, v1, crop, rotate);

    let xs = [tl.0, tr.0, bl.0, br.0];
    let ys = [tl.1, tr.1, bl.1, br.1];
    let min_x = xs.into_iter().fold(f64::INFINITY, f64::min);
    let max_x = xs.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let min_y = ys.into_iter().fold(f64::INFINITY, f64::min);
    let max_y = ys.into_iter().fold(f64::NEG_INFINITY, f64::max);

    (
        [tl.0, tl.1, tr.0, tr.1, bl.0, bl.1, br.0, br.1],
        [min_x, min_y, max_x, max_y],
    )
}

fn pdf_real_array(values: &[f64]) -> Object<'static> {
    Object::Array(values.iter().map(|&v| Object::Real(v)).collect())
}

/// Bake Folio highlights and notes into standard PDF `/Annots` (`/Highlight`, `/Square`, `/Text`)
/// and return new PDF bytes without mutating the source file.
pub fn bake_annotations(
    bytes: &[u8],
    password: Option<&str>,
    annotations: &[ExportAnnotation],
) -> Result<Vec<u8>, OpsFailure> {
    let (mut document, _) = open_document(bytes, password)?;
    let page_ids = document.page_ids();
    if page_ids.is_empty() {
        return Err(OpsFailure::InvalidInput("PDF 不包含任何页面".to_owned()));
    }

    let mut per_page: HashMap<usize, Vec<&ExportAnnotation>> = HashMap::new();
    for item in annotations {
        if item.page < page_ids.len() {
            per_page.entry(item.page).or_default().push(item);
        }
    }

    for (page_idx, items) in per_page {
        let page_id = page_ids[page_idx];
        let crop = boxes::page_box(&document, page_idx, PageBox::Crop)
            .or_else(|_| boxes::page_box(&document, page_idx, PageBox::Media))
            .map_err(map_ops_error)?;
        let rotate = effective_page_rotation(&document, page_id);

        let mut new_annot_ids = Vec::with_capacity(items.len());
        for item in items {
            let color = [
                f64::from(item.color_rgb[0].clamp(0.0, 1.0)),
                f64::from(item.color_rgb[1].clamp(0.0, 1.0)),
                f64::from(item.color_rgb[2].clamp(0.0, 1.0)),
            ];
            let note_text = item.comment.trim();
            let mut annot = Dictionary::new();
            annot.set("Type", Object::name("Annot"));
            annot.set("P", Object::Reference(page_id));
            // Print flag (bit 3 = 4) so standard viewers render & print exported annotations.
            annot.set("F", Object::Integer(4));
            annot.set("T", pdf_text::text_object("Folio"));
            annot.set("C", pdf_real_array(&color));

            if let Some(region) = item.region {
                let (_, bbox) = rect_quad_and_bbox(region, crop, rotate);
                annot.set("Subtype", Object::name("Square"));
                annot.set("Rect", pdf_real_array(&bbox));
                annot.set("IC", pdf_real_array(&color));
                annot.set("CA", Object::Real(0.28));
                let mut border = Dictionary::new();
                border.set("W", Object::Real(1.2));
                annot.set("BS", Object::Dictionary(border));
                if !note_text.is_empty() {
                    annot.set("Contents", pdf_text::text_object(note_text));
                }
            } else if !item.rects.is_empty() {
                let mut quads = Vec::with_capacity(item.rects.len() * 8);
                let mut min_x = f64::INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for &r in &item.rects {
                    let (q, b) = rect_quad_and_bbox(r, crop, rotate);
                    quads.extend_from_slice(&q);
                    min_x = min_x.min(b[0]);
                    min_y = min_y.min(b[1]);
                    max_x = max_x.max(b[2]);
                    max_y = max_y.max(b[3]);
                }
                annot.set("Subtype", Object::name("Highlight"));
                annot.set("Rect", pdf_real_array(&[min_x, min_y, max_x, max_y]));
                annot.set("QuadPoints", pdf_real_array(&quads));
                annot.set("CA", Object::Real(if item.has_highlight { 0.45 } else { 0.25 }));
                if !note_text.is_empty() {
                    annot.set("Contents", pdf_text::text_object(note_text));
                }
            } else {
                // Fallback sticky note near top-right margin when no geometry was recorded.
                let fallback_text = if !note_text.is_empty() {
                    note_text
                } else {
                    item.quote.trim()
                };
                if fallback_text.is_empty() {
                    continue;
                }
                let (_, bbox) = rect_quad_and_bbox(
                    ExportRect {
                        x: 0.90,
                        y: 0.05,
                        w: 0.04,
                        h: 0.03,
                    },
                    crop,
                    rotate,
                );
                annot.set("Subtype", Object::name("Text"));
                annot.set("Rect", pdf_real_array(&bbox));
                annot.set("Name", Object::name("Comment"));
                annot.set("Contents", pdf_text::text_object(fallback_text));
            }

            let annot_id = document.add_object(Object::Dictionary(annot));
            new_annot_ids.push(Object::Reference(annot_id));
        }

        if new_annot_ids.is_empty() {
            continue;
        }

        // Preserve any existing `/Annots` array (direct or indirect reference).
        let existing_annots: Vec<Object<'static>> = document
            .get_dictionary(page_id)
            .ok()
            .and_then(|d| d.get(b"Annots").ok())
            .map(|obj| resolve_object(&document, obj))
            .and_then(|obj| obj.as_array().ok())
            .map(|arr| arr.iter().cloned().map(Object::into_owned).collect())
            .unwrap_or_default();

        let mut combined = existing_annots;
        combined.extend(new_annot_ids);
        let page_dict = document
            .get_dictionary_mut(page_id)
            .map_err(|_| OpsFailure::Failed("页面对象损坏".to_owned()))?;
        page_dict.set("Annots", Object::Array(combined));
    }

    Ok(doc::save(&document))
}

/// Deduplicate and keep a stable map of page numbers -> 0-based subset positions.
/// Helper for OCR subset extraction (Stage 2).
pub fn build_subset_page_map(one_based_pages: &[usize]) -> HashMap<usize, usize> {
    one_based_pages
        .iter()
        .enumerate()
        .map(|(subset_idx, &orig_page)| (subset_idx + 1, orig_page))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdfc_core::Stream;

    fn make_sample_pdf(page_count: usize, title: Option<&str>) -> Vec<u8> {
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let mut kids = Vec::with_capacity(page_count);
        for i in 0..page_count {
            let content = doc.add_object(Stream::new(
                Dictionary::new(),
                format!("BT /F1 12 Tf 72 720 Td (Page {}) Tj ET", i + 1).into_bytes(),
            ));
            let mut page = Dictionary::new();
            page.set("Type", Object::name("Page"));
            page.set("Parent", Object::Reference(pages_id));
            page.set(
                "MediaBox",
                Object::Array(vec![
                    Object::Integer(0),
                    Object::Integer(0),
                    Object::Integer(595),
                    Object::Integer(842),
                ]),
            );
            page.set("Contents", Object::Reference(content));
            kids.push(Object::Reference(doc.add_object(page)));
        }
        let mut pages = Dictionary::new();
        pages.set("Type", Object::name("Pages"));
        pages.set("Count", page_count);
        pages.set("Kids", Object::Array(kids));
        doc.objects.insert(pages_id, Object::Dictionary(pages));
        let mut catalog = Dictionary::new();
        catalog.set("Type", Object::name("Catalog"));
        catalog.set("Pages", Object::Reference(pages_id));
        let catalog_id = doc.add_object(catalog);
        doc.trailer.set("Root", Object::Reference(catalog_id));
        if let Some(t) = title {
            metadata::set_info(&mut doc, "Title", Some(t));
        }
        doc.save_modern()
    }

    #[test]
    fn metadata_roundtrip_supports_cjk_and_xmp() {
        let raw = make_sample_pdf(2, Some("Old Title"));
        let info = inspect_info(&raw, None).unwrap();
        assert_eq!(info.page_count, 2);
        assert_eq!(info.metadata.title, "Old Title");
        assert!(!info.encrypted);
        assert!(info.first_page_size.is_some());

        let updated = update_metadata(
            &raw,
            None,
            &PdfMetadata {
                title: "深度学习与排版研究".to_owned(),
                author: "张三, Alice".to_owned(),
                subject: "LaTeX & PDF".to_owned(),
                keywords: "folio, rust, pdf".to_owned(),
                ..Default::default()
            },
        )
        .unwrap();

        let after = inspect_info(&updated, None).unwrap();
        assert_eq!(after.metadata.title, "深度学习与排版研究");
        assert_eq!(after.metadata.author, "张三, Alice");
        assert_eq!(after.metadata.subject, "LaTeX & PDF");
        assert_eq!(after.metadata.keywords, "folio, rust, pdf");
        // Verify hayro (Folio's viewer) can also parse the rewritten PDF cleanly.
        assert_eq!(crate::parse(std::sync::Arc::new(updated)).unwrap().pages().len(), 2);
    }

    #[test]
    fn merge_split_extract_delete_reorder_and_rotate() {
        let pdf_a = make_sample_pdf(2, Some("A"));
        let pdf_b = make_sample_pdf(3, Some("B"));

        let merged = merge_pdfs(&[(&pdf_a, None), (&pdf_b, None)]).unwrap();
        assert_eq!(inspect_info(&merged, None).unwrap().page_count, 5);

        let extracted = extract_pages(&merged, None, "1,3-4").unwrap();
        assert_eq!(inspect_info(&extracted, None).unwrap().page_count, 3);

        let chunks = split_every(&merged, None, 2).unwrap();
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].0, "p1-2");
        assert_eq!(inspect_info(&chunks[0].1, None).unwrap().page_count, 2);
        assert_eq!(chunks[2].0, "p5");
        assert_eq!(inspect_info(&chunks[2].1, None).unwrap().page_count, 1);

        let ranges = split_ranges(&merged, None, &["1-2", "3-5"]).unwrap();
        assert_eq!(ranges.len(), 2);
        assert_eq!(inspect_info(&ranges[1].1, None).unwrap().page_count, 3);

        let deleted = delete_pages(&merged, None, "2,4").unwrap();
        assert_eq!(inspect_info(&deleted, None).unwrap().page_count, 3);

        let reordered = reorder_pages(&merged, None, "5,1,2-4").unwrap();
        assert_eq!(inspect_info(&reordered, None).unwrap().page_count, 5);

        // Rotate only page 2 by 90 degrees clockwise and verify dimensions swap on page 2 only.
        let rotated = rotate_pages(&merged, None, Some("2"), 90).unwrap();
        let parsed = crate::parse(std::sync::Arc::new(rotated)).unwrap();
        let dims = crate::page_dims(&parsed);
        assert!(dims[0].0 < dims[0].1); // page 1 stays portrait
        assert!(dims[1].0 > dims[1].1); // page 2 rotated to landscape
        assert!(dims[2].0 < dims[2].1); // page 3 stays portrait
    }

    #[test]
    fn encrypt_and_decrypt_roundtrip() {
        let raw = make_sample_pdf(2, Some("Secret"));
        let encrypted = encrypt_pdf(&raw, None, "open123", Some("owner456")).unwrap();

        assert!(matches!(inspect_info(&encrypted, None), Err(OpsFailure::Locked)));
        assert!(matches!(
            inspect_info(&encrypted, Some("wrong")),
            Err(OpsFailure::Locked)
        ));

        let info = inspect_info(&encrypted, Some("open123")).unwrap();
        assert!(info.encrypted);
        assert_eq!(info.page_count, 2);

        let decrypted = decrypt_pdf(&encrypted, "open123").unwrap();
        let dec_info = inspect_info(&decrypted, None).unwrap();
        assert!(!dec_info.encrypted);
        assert_eq!(dec_info.page_count, 2);
    }

    #[test]
    fn delete_all_pages_and_bad_angle_rejected() {
        let raw = make_sample_pdf(2, None);
        assert!(matches!(
            delete_pages(&raw, None, "1-2"),
            Err(OpsFailure::InvalidInput(_))
        ));
        assert!(matches!(
            rotate_pages(&raw, None, None, 45),
            Err(OpsFailure::InvalidInput(_))
        ));
    }

    #[test]
    fn display_norm_to_user_handles_all_rotations_and_crop_offset() {
        let crop = pdfc_ops::geom::Rect {
            x0: 10.0,
            y0: 20.0,
            x1: 110.0,
            y1: 220.0,
        };
        // 0 deg: top-left (0,0) -> (10, 220), bottom-right (1,1) -> (110, 20)
        assert_eq!(display_norm_to_user(0.0, 0.0, crop, 0), (10.0, 220.0));
        assert_eq!(display_norm_to_user(1.0, 1.0, crop, 0), (110.0, 20.0));
        // 90 deg CW: top-left (0,0) -> old bottom-left (10, 20)
        assert_eq!(display_norm_to_user(0.0, 0.0, crop, 90), (10.0, 20.0));
        assert_eq!(display_norm_to_user(1.0, 0.0, crop, 90), (10.0, 220.0));
        // 180 deg: top-left (0,0) -> (110, 20)
        assert_eq!(display_norm_to_user(0.0, 0.0, crop, 180), (110.0, 20.0));
        // 270 deg CW: top-left (0,0) -> old top-right (110, 220)
        assert_eq!(display_norm_to_user(0.0, 0.0, crop, 270), (110.0, 220.0));
    }

    #[test]
    fn bake_annotations_writes_highlight_square_and_text_annots_valid_for_hayro() {
        let raw = make_sample_pdf(2, Some("Annotated Paper"));
        let baked = bake_annotations(
            &raw,
            None,
            &[
                ExportAnnotation {
                    page: 0,
                    color_rgb: [0.98, 0.80, 0.08],
                    has_highlight: true,
                    rects: vec![ExportRect {
                        x: 0.1,
                        y: 0.2,
                        w: 0.4,
                        h: 0.03,
                    }],
                    region: None,
                    comment: "重要结论".to_owned(),
                    quote: "Important result".to_owned(),
                },
                ExportAnnotation {
                    page: 0,
                    color_rgb: [0.22, 0.74, 0.97],
                    has_highlight: true,
                    rects: vec![],
                    region: Some(ExportRect {
                        x: 0.1,
                        y: 0.5,
                        w: 0.5,
                        h: 0.25,
                    }),
                    comment: "图 1".to_owned(),
                    quote: String::new(),
                },
                ExportAnnotation {
                    page: 1,
                    color_rgb: [0.98, 0.80, 0.08],
                    has_highlight: false,
                    rects: vec![],
                    region: None,
                    comment: "纯便签批注".to_owned(),
                    quote: String::new(),
                },
            ],
        )
        .unwrap();

        let doc = Document::load(&baked).unwrap();
        let pages = doc.page_ids();
        assert_eq!(pages.len(), 2);
        let p0_annots = doc
            .get_dictionary(pages[0])
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(p0_annots.len(), 2);
        let p1_annots = doc
            .get_dictionary(pages[1])
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(p1_annots.len(), 1);

        // Ensure hayro (Folio's viewer) renders & parses the baked PDF cleanly.
        assert_eq!(
            crate::parse(std::sync::Arc::new(baked)).unwrap().pages().len(),
            2
        );
    }
}
