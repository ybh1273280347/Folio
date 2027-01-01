//! Editable blocks in the exact revision displayed by the viewer.
use crate::{Document, NormPoint, NormRect, TextExtractor};
use pdfcraft_cos::{Document as Cos, SaveOptions, write_incremental};
use std::sync::Arc;

pub struct Paragraph {
    pub original: Arc<Vec<u8>>,
    pub text: String,
    pub rect: NormRect,
    /// Dominant font size normalized to page display height.
    pub font_size: f32,
    /// Dominant line height normalized to page display height.
    pub line_height: f32,
    /// Dominant RGB text fill color in `0.0..=1.0`.
    pub color: [f32; 3],
    pub bold: bool,
    pub italic: bool,
    pub is_single_line: bool,
    pub carets: Vec<(usize, NormRect)>,
    rows: Vec<Vec<usize>>,
    page: usize,
    index: usize,
    page_dims: (f32, f32),
}

pub struct EditDocument {
    pdf: Arc<Document>,
    original: Arc<Vec<u8>>,
    doc: Cos,
    pages: Vec<pdfcraft_model::Page>,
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
                let [x0, y0, x1, y1] = block.rect;
                let r = to_view
                    .transform_rect_bbox(kurbo::Rect::new(x0, y0, x1, y1))
                    .intersect(kurbo::Rect::new(0., 0., w, h));
                (r.width() > 0. && r.height() > 0.).then(|| {
                    let mut carets = Vec::new();
                    for (span, id) in &block.spans {
                        let line = &lines[*id];
                        let [x0, y0, x1, y1] = line.rect;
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
                        for (byte, ch) in line.text.char_indices() {
                            let x =
                                row[next..]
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
                    let dominant = block
                        .lines
                        .iter()
                        .filter_map(|&id| lines.get(id))
                        .max_by_key(|l| l.text.chars().count());
                    let size_pt = dominant.map_or(block.size, |l| l.size).max(1.0);
                    let leading_pt = dominant
                        .map_or(size_pt * 1.25, |l| l.wrap_leading())
                        .clamp(size_pt * 1.15, size_pt * 1.85);
                    let color = dominant.map_or(block.color, |l| l.color);
                    let bold = dominant.map_or(block.bold, |l| l.bold);
                    let italic = dominant.map_or(block.italic, |l| l.italic);
                    let is_single_line = block.rows.len() <= 1;
                    let page_h = h.max(1.0);
                    Arc::new(Paragraph {
                        carets,
                        rows: block.rows,
                        original: self.original.clone(),
                        page,
                        index,
                        page_dims: (w.max(1.0) as f32, page_h as f32),
                        font_size: (size_pt / page_h) as f32,
                        line_height: (leading_pt / page_h) as f32,
                        color: [
                            color[0].clamp(0.0, 1.0) as f32,
                            color[1].clamp(0.0, 1.0) as f32,
                            color[2].clamp(0.0, 1.0) as f32,
                        ],
                        bold,
                        italic,
                        is_single_line,
                        text: block.editor_text,
                        rect: NormRect {
                            x: (r.x0 / w) as f32,
                            y: (1. - r.y1 / h) as f32,
                            w: (r.width() / w) as f32,
                            h: (r.height() / h) as f32,
                        },
                    })
                })
            })
            .collect())
    }
}

impl Paragraph {
    pub fn hit(&self, point: NormPoint) -> usize {
        self.carets
            .iter()
            .min_by(|(_, a), (_, b)| {
                let distance = |r: &NormRect| {
                    let dy = (point.y - r.center_y()).abs();
                    (point.x - r.x).abs() + 4. * dy
                };
                distance(a).total_cmp(&distance(b))
            })
            .unwrap()
            .0
    }

    pub fn caret(&self, byte: usize) -> NormRect {
        let i = self.carets.partition_point(|(offset, _)| *offset <= byte);
        self.carets[i.saturating_sub(1)].1
    }

    /// Render a clean cropped background patch covering this paragraph with only
    /// its own glyphs erased, preserving page background, rules, borders, and graphics.
    pub fn backdrop(&self, scale: f32) -> Result<(NormRect, (u32, u32, Vec<u8>)), String> {
        let mut doc = Cos::open(self.original.clone()).map_err(|e| e.to_string())?;
        pdfcraft_edit::clear_block(&mut doc, self.page, self.index).map_err(|e| e.to_string())?;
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
        let pdf = crate::parse(bytes).map_err(|_| "无法生成段落底图")?;
        let pad_x = (4.0 / self.page_dims.0).min(0.05);
        let pad_y = (4.0 / self.page_dims.1).min(0.05);
        let x0 = (self.rect.x - pad_x).max(0.0);
        let y0 = (self.rect.y - pad_y).max(0.0);
        let x1 = (self.rect.right() + pad_x).min(1.0);
        let y1 = (self.rect.bottom() + pad_y).min(1.0);
        let region = NormRect {
            x: x0,
            y: y0,
            w: (x1 - x0).max(1e-4),
            h: (y1 - y0).max(1e-4),
        };
        crate::rasterize_region_bgra(&pdf, self.page, region, scale)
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
