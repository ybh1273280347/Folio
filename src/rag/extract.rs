//! Extract page and annotation text from Folio documents for indexing.

use crate::annotations::AnnotationItem;
use folio_rag::chunker::{ExtractedDocument, append_chunks, chunk_pdf_pages};
use std::sync::Arc;

/// Extract per-page markdown (with page-level OCR flags) and build search chunks.
pub fn extract_and_chunk_pdf_with_pages(
    rel_path: &str,
    bytes: &[u8],
) -> Result<(ExtractedDocument, Vec<crate::rag::PdfPageMarkdown>), String> {
    let pages = extract_pdf_pages(rel_path, bytes)?;
    let doc = chunk_pdf_pages(rel_path, &pages, "fast_pdf");
    Ok((doc, pages))
}

/// Extract per-page markdown from raw PDF bytes using `pdf_inspector`, falling back to `folio_pdf`.
pub fn extract_pdf_pages(
    rel_path: &str,
    bytes: &[u8],
) -> Result<Vec<crate::rag::PdfPageMarkdown>, String> {
    if let Ok(inspected) = pdf_inspector::extract_pages_markdown_mem(bytes, None) {
        return Ok(pages_from_inspected(inspected));
    }
    extract_pdf_pages_gpui(rel_path, bytes)
}

fn pages_from_inspected(
    inspected: pdf_inspector::PagesExtractionResult,
) -> Vec<crate::rag::PdfPageMarkdown> {
    let page_count = inspected.pages.len();
    let non_ws_chars: usize = inspected
        .pages
        .iter()
        .map(|p| p.markdown.chars().filter(|c| !c.is_whitespace()).count())
        .sum();
    let whole_needs_ocr = page_count > 0 && non_ws_chars < 40;
    let content_ocr_pages: std::collections::HashSet<usize> = inspected
        .ocr_reasons_by_page
        .iter()
        .filter(|entry| {
            entry
                .reasons
                .iter()
                .any(|reason| reason != pdf_inspector::OCR_REASON_NO_TEXT)
        })
        .map(|entry| entry.page as usize)
        .collect();

    inspected
        .pages
        .into_iter()
        .map(|page| {
            let page_num = (page.page as usize) + 1;
            let page_needs_ocr = whole_needs_ocr || content_ocr_pages.contains(&page_num);
            crate::rag::PdfPageMarkdown {
                page: page_num,
                markdown: if page_needs_ocr {
                    String::new()
                } else {
                    page.markdown.trim().to_owned()
                },
                source: (!page_needs_ocr).then(|| "fast".to_owned()),
                needs_ocr: page_needs_ocr,
            }
        })
        .collect()
}

fn extract_pdf_pages_gpui(
    rel_path: &str,
    bytes: &[u8],
) -> Result<Vec<crate::rag::PdfPageMarkdown>, String> {
    let document = folio_pdf::parse(Arc::new(bytes.to_vec()))
        .map_err(|err| format!("PDF 解析失败 ({rel_path}): {err:?}"))?;
    let page_count = document.pages().len();
    let mut non_ws_chars = 0usize;
    let mut raw_pages = Vec::with_capacity(page_count);

    for idx in 0..page_count {
        let text = folio_pdf::extract_page_text(&document, idx)
            .map(|page| page.text())
            .unwrap_or_default();
        let trimmed = text.trim().to_owned();
        non_ws_chars += trimmed.chars().filter(|c| !c.is_whitespace()).count();
        raw_pages.push((idx + 1, trimmed));
    }

    let needs_ocr = page_count > 0 && non_ws_chars < 40;
    Ok(raw_pages
        .into_iter()
        .map(|(page, trimmed)| crate::rag::PdfPageMarkdown {
            page,
            markdown: if needs_ocr { String::new() } else { trimmed },
            source: (!needs_ocr).then(|| "fast".to_owned()),
            needs_ocr,
        })
        .collect())
}

pub fn chunk_annotations(target_rel_path: &str, items: &[AnnotationItem]) -> ExtractedDocument {
    let mut raw_text = String::new();
    let mut chunks = Vec::new();
    for item in items {
        let is_pdf = crate::files::is_pdf(std::path::Path::new(target_rel_path));
        let page_num = is_pdf.then_some(item.page + 1);
        let heading = match page_num {
            Some(page) => format!("{target_rel_path} > 批注 p.{page}"),
            None => format!("{target_rel_path} > 批注"),
        };
        let mut body = String::new();
        if !item.quote.trim().is_empty() {
            body.push_str("引用: ");
            body.push_str(item.quote.trim());
        }
        if !item.comment.trim().is_empty() {
            if !body.is_empty() {
                body.push('\n');
            }
            body.push_str("批注: ");
            body.push_str(item.comment.trim());
        }
        if body.trim().is_empty() {
            continue;
        }
        if !raw_text.is_empty() {
            raw_text.push_str("\n\n");
        }
        raw_text.push_str(&body);
        append_chunks(&heading, page_num, &body, &[], &mut chunks);
    }
    ExtractedDocument {
        raw_text,
        parse_tier: "annotation",
        needs_ocr: false,
        chunks,
    }
}
