use std::sync::Arc;

use folio_pdf::{Document, rasterize_page_bgra};
use gpui_kit::gpui::RenderImage;
use image::{Frame, RgbaImage};

type RenderResult = Result<Arc<RenderImage>, String>;
type Job = (
    usize,
    f32,
    std::sync::mpsc::Sender<RenderResult>,
    std::task::Waker,
);

pub(super) struct Worker {
    sender: std::sync::mpsc::Sender<Job>,
    pub page: Option<usize>,
}

impl Worker {
    pub fn new(doc: Arc<Document>) -> Self {
        let (sender, jobs) = std::sync::mpsc::channel::<Job>();
        std::thread::spawn(move || {
            let raster = folio_pdf::Rasterizer::new(&doc);
            for (page, scale, result, wake) in jobs {
                let image = raster.render(page, scale).and_then(to_image);
                // The receiver disappears when the viewer is closed.
                let _ = result.send(image);
                wake.wake();
            }
        });
        Self { sender, page: None }
    }

    pub fn render(
        &mut self,
        page: usize,
        scale: f32,
    ) -> impl Future<Output = RenderResult> + use<> {
        self.page = Some(page);
        let jobs = self.sender.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut request = Some(tx);
        std::future::poll_fn(move |cx| {
            if let Some(tx) = request.take() {
                jobs.send((page, scale, tx, cx.waker().clone()))
                    .expect("PDF render worker stopped");
            }
            match rx.try_recv() {
                Ok(image) => std::task::Poll::Ready(image),
                Err(std::sync::mpsc::TryRecvError::Empty) => std::task::Poll::Pending,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    panic!("PDF render worker stopped")
                }
            }
        })
    }
}

/// Convert an opaque BGRA page to a GPUI image for the viewer or a preview.
pub fn render_page(doc: &Document, idx: usize, scale: f32) -> Result<Arc<RenderImage>, String> {
    to_image(rasterize_page_bgra(doc, idx, scale)?)
}

pub(super) fn bgra_to_image(pixels: (u32, u32, Vec<u8>)) -> RenderResult {
    to_image(pixels)
}

fn to_image((w, h, bgra): (u32, u32, Vec<u8>)) -> RenderResult {
    let buf = RgbaImage::from_raw(w, h, bgra).ok_or_else(|| "bad pixel buffer".to_string())?;
    Ok(Arc::new(RenderImage::new(vec![Frame::new(buf)])))
}

#[cfg(test)]
pub(super) fn is_pdf(src: &str) -> bool {
    let src = src.trim_end();
    let path = src.split('?').next().unwrap_or(src);
    path.to_lowercase().ends_with(".pdf")
}
