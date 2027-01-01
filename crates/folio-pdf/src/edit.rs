//! Editable blocks in the exact revision displayed by the viewer.
use crate::{Document, NormPoint, NormRect, TextExtractor};
use pdfcraft_cos::{Document as Cos, SaveOptions, write_incremental};
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Clone)]
pub struct ParagraphLayout {
    pub rect: NormRect,
    pub carets: Vec<(usize, NormRect)>,
}

impl ParagraphLayout {
    pub fn hit(&self, point: NormPoint) -> usize {
        hit_carets(&self.carets, point)
    }

    pub fn caret(&self, byte: usize) -> NormRect {
        caret_at(&self.carets, byte, self.rect)
    }
}

pub struct PreviewFrame {
    pub patch_rect: NormRect,
    pub pixels: (u32, u32, Vec<u8>),
    pub layout: Option<ParagraphLayout>,
}

pub struct Paragraph {
    pub original: Arc<Vec<u8>>,
    pub text: String,
    pub rect: NormRect,
    pub carets: Vec<(usize, NormRect)>,
    rows: Vec<Vec<usize>>,
    page: usize,
    index: usize,
}

pub struct EditDocument {
    pdf: Arc<Document>,
    original: Arc<Vec<u8>>,
    doc: Cos,
    pages: Vec<pdfcraft_model::Page>,
}

pub struct PreviewSession {
    base: Cos,
    session: pdfcraft_edit::TextSession,
    page: usize,
    rows: Vec<Vec<usize>>,
    original_text: String,
    original_rect: NormRect,
    page_size: (f64, f64),
    to_view: kurbo::Affine,
    line_fallback_chars: HashSet<char>,
}

impl EditDocument {
    pub fn open(pdf: &Arc<Document>) -> Result<Self, String> {
        let original = Arc::new(pdf.data().as_ref().to_vec());
        let doc = Cos::open(original.clone()).map_err(|e| e.to_string())?;
        if doc.security().is_some() {
            return Err("请先解密 PDF 再修改正文".into());
        }
        if let Some(root) = doc.root()
            && let Some(form) = doc
                .get(root)
                .as_dict()
                .and_then(|d| d.get(b"AcroForm"))
                .and_then(|o| doc.dict(o))
            && form
                .get(b"SigFlags")
                .is_some_and(|v| doc.resolve(v).as_int().is_some_and(|f| f & 1 != 0))
        {
            return Err("此 PDF 包含数字签名，无法直接修改正文".into());
        }
        let pages = pdfcraft_model::pages(&doc);
        if pages.len() != pdf.pages().len() {
            return Err("无法定位 PDF 页面".into());
        }
        Ok(Self {
            pdf: pdf.clone(),
            original,
            doc,
            pages,
        })
    }

    pub fn blocks(&self, page: usize) -> Result<Vec<Arc<Paragraph>>, String> {
        let p = &self.pages[page];
        let (w, h) = p.display_size(&self.doc);
        let to_view = kurbo::Affine::new(p.view_matrix(&self.doc)).inverse();
        let blocks = pdfcraft_edit::text_blocks(&self.doc, page).map_err(|e| e.to_string())?;
        let lines = pdfcraft_edit::text_lines(&self.doc, page).map_err(|e| e.to_string())?;
        let mut glyphs = TextExtractor::new(&self.pdf).glyph_origins(page);
        glyphs.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
        Ok(blocks
            .into_iter()
            .enumerate()
            .filter_map(|(index, block)| {
                if block.invisible || block.editor_text.trim().is_empty() {
                    return None;
                }
                let rect = block_norm_rect(block.rect, to_view, w, h)?;
                let carets = build_carets_from_lines(&block, &lines, &glyphs, to_view, w, h);
                Some(Arc::new(Paragraph {
                    carets,
                    rows: block.rows,
                    original: self.original.clone(),
                    page,
                    index,
                    text: block.editor_text,
                    rect,
                }))
            })
            .collect())
    }
}

impl Paragraph {
    pub fn layout(&self) -> ParagraphLayout {
        ParagraphLayout {
            rect: self.rect,
            carets: self.carets.clone(),
        }
    }

    pub fn hit(&self, point: NormPoint) -> usize {
        hit_carets(&self.carets, point)
    }

    pub fn caret(&self, byte: usize) -> NormRect {
        caret_at(&self.carets, byte, self.rect)
    }

    /// Open a reusable live-preview session for this paragraph. Parsing the page's
    /// COS document and baseline lines happens once on click, not on every keystroke.
    pub fn open_preview(&self) -> Result<PreviewSession, String> {
        let base = Cos::open(self.original.clone()).map_err(|e| e.to_string())?;
        let pages = pdfcraft_model::pages(&base);
        let p = pages
            .get(self.page)
            .ok_or_else(|| "无法定位 PDF 页面".to_string())?;
        let page_size = p.display_size(&base);
        let to_view = kurbo::Affine::new(p.view_matrix(&base)).inverse();
        let session = pdfcraft_edit::TextSession::open(&base, self.page, self.index)
            .map_err(|e| e.to_string())?;
        Ok(PreviewSession {
            base,
            session,
            page: self.page,
            rows: self.rows.clone(),
            original_text: self.text.clone(),
            original_rect: self.rect,
            page_size,
            to_view,
            line_fallback_chars: HashSet::new(),
        })
    }

    pub fn rewrite(&self, text: &str) -> Result<Vec<u8>, String> {
        if text == self.text {
            return Ok(self.original.as_ref().clone());
        }
        let mut doc = Cos::open(self.original.clone()).map_err(|e| e.to_string())?;
        // The paragraph's ink width shrinks after a deletion. Rewrapping to
        // that width on the next edit can push the restored word onto a new row.
        let mut changes = self
            .text
            .split('\n')
            .zip(text.split('\n'))
            .enumerate()
            .filter(|(_, (before, after))| before != after);
        let mut replaced = false;
        if text.split('\n').count() == self.rows.len()
            && let Some((row, (_, replacement))) = changes.next()
            && changes.next().is_none()
            && let [line] = self.rows[row].as_slice()
        {
            let edit = pdfcraft_edit::replace_line(&mut doc, self.page, *line, replacement)
                .map_err(|e| e.to_string())?;
            if edit.substituted.is_none() {
                replaced = true;
            } else {
                // The line API substitutes the entire line. Use the styled
                // writer instead so only missing glyphs need a fallback face.
                doc = Cos::open(self.original.clone()).map_err(|e| e.to_string())?;
            }
        }
        if !replaced {
            pdfcraft_edit::replace_block(&mut doc, self.page, self.index, text)
                .map_err(|e| e.to_string())?;
        }
        let bytes = Arc::new(
            write_incremental(
                &doc,
                &SaveOptions {
                    drop_unlinked: true,
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?,
        );
        let reopened = crate::parse(bytes.clone()).map_err(|_| "修改后的 PDF 无法重新打开")?;
        if reopened.pages().len() != pdfcraft_model::pages(&doc).len() {
            return Err("修改后 PDF 页数异常".into());
        }
        drop(reopened);
        Ok(Arc::unwrap_or_clone(bytes))
    }
}

impl PreviewSession {
    /// Rewrite the paragraph in memory, rasterize only the cropped bounding box
    /// covering old + new ink, and extract updated glyph-aligned carets using the
    /// same warm Hayro interpreter cache.
    pub fn render_preview(&mut self, text: &str, scale: f32) -> Result<PreviewFrame, String> {
        let mut doc = self.base.clone();
        let mut changes = self
            .original_text
            .split('\n')
            .zip(text.split('\n'))
            .enumerate()
            .filter(|(_, (before, after))| before != after);
        let mut replaced = false;
        if text.split('\n').count() == self.rows.len()
            && let Some((row, (before, replacement))) = changes.next()
            && changes.next().is_none()
            && let [line] = self.rows[row].as_slice()
            && !replacement
                .chars()
                .any(|c| self.line_fallback_chars.contains(&c))
        {
            let edit = pdfcraft_edit::replace_line(&mut doc, self.page, *line, replacement)
                .map_err(|e| e.to_string())?;
            if edit.substituted.is_none() {
                replaced = true;
            } else {
                // Remember newly introduced characters that caused substitution so
                // subsequent keystrokes skip the wasted replace_line attempt.
                for ch in replacement.chars() {
                    if !before.contains(ch) {
                        self.line_fallback_chars.insert(ch);
                    }
                }
                doc = self.base.clone();
            }
        }
        if !replaced {
            self.session
                .commit(&mut doc, Some(text), &pdfcraft_edit::BlockStyle::default())
                .map_err(|e| e.to_string())?;
        }
        let bytes = Arc::new(
            write_incremental(
                &doc,
                &SaveOptions {
                    drop_unlinked: false,
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?,
        );
        let pdf = crate::parse(bytes).map_err(|_| "无法预览 PDF")?;

        let (w, h) = self.page_size;
        let blocks = pdfcraft_edit::text_blocks(&doc, self.page).map_err(|e| e.to_string())?;
        let nearest = |exact: bool| {
            blocks
                .iter()
                .filter(|b| {
                    !b.invisible
                        && if exact {
                            b.editor_text == text
                        } else {
                            b.editor_text.trim_end() == text.trim_end()
                        }
                })
                .filter_map(|b| {
                    let rect = block_norm_rect(b.rect, self.to_view, w, h)?;
                    Some((b, rect))
                })
                .min_by(|(_, a), (_, b)| {
                    let distance = |r: NormRect| {
                        (r.x - self.original_rect.x).abs() + (r.y - self.original_rect.y).abs()
                    };
                    distance(*a).total_cmp(&distance(*b))
                })
        };
        let matched = nearest(true)
            .or_else(|| nearest(false))
            .map(|(b, rect)| (b.clone(), rect));

        let union = match &matched {
            Some((_, new_rect)) => union_rect(self.original_rect, *new_rect),
            None => self.original_rect,
        };
        let pad_x = (6.0 / w.max(1.0) as f32).min(0.05);
        let pad_y = (6.0 / h.max(1.0) as f32).min(0.05);
        let crop = NormRect {
            x: (union.x - pad_x).max(0.0),
            y: (union.y - pad_y).max(0.0),
            w: ((union.right() + pad_x).min(1.0) - (union.x - pad_x).max(0.0)).max(1e-4),
            h: ((union.bottom() + pad_y).min(1.0) - (union.y - pad_y).max(0.0)).max(1e-4),
        };

        let (patch_rect, pixels) = crate::rasterize_region_bgra(&pdf, self.page, crop, scale)?;

        let layout = if let Some((block, rect)) = matched {
            let mut glyphs = TextExtractor::new(&pdf).glyph_origins(self.page);
            glyphs.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
            let carets = if block.spans.len() == 1 {
                build_carets_for_span(
                    &block.spans[0].0,
                    block.rect,
                    &block.editor_text,
                    &glyphs,
                    self.to_view,
                    w,
                    h,
                )
            } else {
                let lines =
                    pdfcraft_edit::text_lines(&doc, self.page).map_err(|e| e.to_string())?;
                build_carets_from_lines(&block, &lines, &glyphs, self.to_view, w, h)
            };
            Some(ParagraphLayout { rect, carets })
        } else {
            None
        };

        Ok(PreviewFrame {
            patch_rect,
            pixels,
            layout,
        })
    }
}

fn union_rect(a: NormRect, b: NormRect) -> NormRect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = a.right().max(b.right());
    let y1 = a.bottom().max(b.bottom());
    NormRect {
        x: x0,
        y: y0,
        w: (x1 - x0).max(0.0),
        h: (y1 - y0).max(0.0),
    }
}

fn block_norm_rect(rect: [f64; 4], to_view: kurbo::Affine, w: f64, h: f64) -> Option<NormRect> {
    let [x0, y0, x1, y1] = rect;
    let r = to_view
        .transform_rect_bbox(kurbo::Rect::new(x0, y0, x1, y1))
        .intersect(kurbo::Rect::new(0., 0., w, h));
    (r.width() > 0. && r.height() > 0.).then(|| NormRect {
        x: (r.x0 / w) as f32,
        y: (1. - r.y1 / h) as f32,
        w: (r.width() / w) as f32,
        h: (r.height() / h) as f32,
    })
}

fn build_carets_from_lines(
    block: &pdfcraft_edit::TextBlock,
    lines: &[pdfcraft_edit::TextLine],
    glyphs: &[(char, NormPoint)],
    to_view: kurbo::Affine,
    w: f64,
    h: f64,
) -> Vec<(usize, NormRect)> {
    let mut carets = Vec::new();
    for (span, id) in &block.spans {
        let line = &lines[*id];
        append_span_carets(&mut carets, span, line.rect, &line.text, glyphs, to_view, w, h);
    }
    carets
}

fn build_carets_for_span(
    span: &std::ops::Range<usize>,
    line_rect: [f64; 4],
    line_text: &str,
    glyphs: &[(char, NormPoint)],
    to_view: kurbo::Affine,
    w: f64,
    h: f64,
) -> Vec<(usize, NormRect)> {
    let mut carets = Vec::new();
    append_span_carets(&mut carets, span, line_rect, line_text, glyphs, to_view, w, h);
    carets
}

fn append_span_carets(
    carets: &mut Vec<(usize, NormRect)>,
    span: &std::ops::Range<usize>,
    line_rect: [f64; 4],
    line_text: &str,
    glyphs: &[(char, NormPoint)],
    to_view: kurbo::Affine,
    w: f64,
    h: f64,
) {
    let [x0, y0, x1, y1] = line_rect;
    let bounds = to_view.transform_rect_bbox(kurbo::Rect::new(x0, y0, x1, y1));
    let left = (bounds.x0 / w) as f32;
    let right = (bounds.x1 / w) as f32;
    let top = (1. - bounds.y1 / h) as f32;
    let bottom = (1. - bounds.y0 / h) as f32;
    let start = glyphs.partition_point(|(_, p)| p.y < top);
    let mut row: Vec<_> = glyphs[start..]
        .iter()
        .take_while(|(_, p)| p.y <= bottom)
        .filter(|(_, p)| p.x >= left - 0.0001 && p.x < right)
        .collect();
    row.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
    // PdfCraft offsets index the editable UTF-8 string. Hayro gives
    // glyph origins, including explicit spaces. Interpolate only
    // gaps without a matching glyph (TJ spacing and ligatures).
    let mut stops = Vec::new();
    let mut next = 0;
    for (byte, ch) in line_text.char_indices() {
        let x = row[next..]
            .iter()
            .take(4)
            .position(|(c, _)| *c == ch)
            .map(|i| {
                next += i + 1;
                row[next - 1].1.x
            });
        stops.push((span.start + byte, x));
    }
    stops.push((span.end, Some(right)));
    let mut i = 0;
    while i < stops.len() {
        let x = stops[i].1.unwrap_or(left);
        let mut j = i + 1;
        while j < stops.len() && stops[j].1.is_none() {
            j += 1;
        }
        let end = stops.get(j).and_then(|s| s.1).unwrap_or(x);
        let step = (end - x) / (j - i) as f32;
        for (k, (byte, _)) in stops[i..j].iter().enumerate() {
            if carets.last().is_some_and(|(offset, _)| offset == byte) {
                carets.pop();
            }
            carets.push((
                *byte,
                NormRect {
                    x: x + k as f32 * step,
                    y: top,
                    w: step,
                    h: bottom - top,
                },
            ));
        }
        i = j;
    }
}

fn hit_carets(carets: &[(usize, NormRect)], point: NormPoint) -> usize {
    carets
        .iter()
        .min_by(|(_, a), (_, b)| {
            let distance = |r: &NormRect| {
                let dy = (point.y - r.center_y()).abs();
                (point.x - r.x).abs() + 4. * dy
            };
            distance(a).total_cmp(&distance(b))
        })
        .map_or(0, |(offset, _)| *offset)
}

fn caret_at(carets: &[(usize, NormRect)], byte: usize, fallback: NormRect) -> NormRect {
    if carets.is_empty() {
        return NormRect {
            w: 0.,
            ..fallback
        };
    }
    let i = carets.partition_point(|(offset, _)| *offset <= byte);
    carets[i.saturating_sub(1)].1
}
