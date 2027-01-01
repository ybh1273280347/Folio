//! Editable blocks in the exact revision displayed by the viewer.
use crate::{Document, NormRect};
use pdfcraft_cos::{Document as Cos, SaveOptions, write_incremental};
use std::sync::Arc;

pub struct Paragraph {
    pub original: Arc<Vec<u8>>,
    pub text: String,
    pub rect: NormRect,
    page: usize,
    index: usize,
}

pub struct EditDocument {
    original: Arc<Vec<u8>>,
    doc: Cos,
    pages: Vec<pdfcraft_model::Page>,
}

impl EditDocument {
    pub fn open(pdf: &Document) -> Result<Self, String> {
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
                    Arc::new(Paragraph {
                        original: self.original.clone(),
                        page,
                        index,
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
    pub fn rewrite(&self, text: &str) -> Result<Vec<u8>, String> {
        let mut doc = Cos::open(self.original.clone()).map_err(|e| e.to_string())?;
        pdfcraft_edit::replace_block(&mut doc, self.page, self.index, text)
            .map_err(|e| e.to_string())?;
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
