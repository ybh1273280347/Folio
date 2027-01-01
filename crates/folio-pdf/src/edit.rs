//! Match a viewer selection to one editable paragraph in the exact displayed revision.
use crate::{Document, NormRect, PageText};
use pdfcraft_cos::{Document as Cos, SaveOptions, write_incremental};
use std::sync::Arc;

pub struct Paragraph {
    pub original: Arc<Vec<u8>>,
    pub text: String,
    page: usize,
    index: usize,
}

impl Paragraph {
    pub fn locate(
        pdf: &Document,
        page: usize,
        rects: &[NormRect],
        selected: &str,
    ) -> Result<Self, String> {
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
        let p = pages.get(page).ok_or("无法定位 PDF 页面")?;
        let (w, h) = p.display_size(&doc);
        let [a, b, c, d, e, f] = p.view_matrix(&doc);
        let key = PageText::search_key(selected);
        let blocks = pdfcraft_edit::text_blocks(&doc, page).map_err(|e| e.to_string())?;
        let mut matches = blocks.into_iter().enumerate().filter(|(_, block)| {
            let [left, bottom, right, top] = block.rect;
            !block.invisible
                && rects.iter().all(|r| {
                    let x = f64::from(r.x + r.w * 0.5) * w;
                    let y = (1.0 - f64::from(r.y + r.h * 0.5)) * h;
                    (left - 1.0..=right + 1.0).contains(&(a * x + c * y + e))
                        && (bottom - 1.0..=top + 1.0).contains(&(b * x + d * y + f))
                })
                && PageText::search_key(&block.editor_text).contains(&key)
        });
        let (index, block) = matches
            .next()
            .ok_or("无法定位可编辑正文，请只选中同一段内的文字")?;
        if matches.next().is_some() {
            return Err("选区有重叠文字，无法确定要修改的段落".into());
        }
        Ok(Self {
            original,
            page,
            index,
            text: block.editor_text,
        })
    }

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
