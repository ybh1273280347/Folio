//! Local image recognition. Call from a background thread.
//!
//! Uses the native Windows PTX 8.0 HunyuanOCR (`Q8_0`) engine when its GGUF weights and an
//! NVIDIA SM >= 8.0 GPU are available, and falls back to the bundled CPU PP-OCRv6 Small engine.

mod cpu;
#[cfg(windows)]
mod hunyuan;
mod hunyuan_preproc;
#[cfg(windows)]
mod hunyuan_ptx;
mod postprocess;

use std::sync::Mutex;

/// Opaque BGRA, starting at the first pixel of a crop. Stride is in bytes.
#[derive(Clone, Copy)]
pub struct BgraView<'a> {
    pub data: &'a [u8],
    pub width: usize,
    pub height: usize,
    pub stride: usize,
}

/// Serialize requests across panes so they share one model and GPU/CPU budget.
pub fn recognize(image: BgraView<'_>) -> Result<String, String> {
    #[cfg(windows)]
    if let Some(model_dir) = hunyuan::find_model_dir() {
        match hunyuan::recognize(image, &model_dir) {
            Ok(raw) => return Ok(postprocess::format_ocr_output(&raw)),
            Err(err) => {
                eprintln!("HunyuanOCR PTX 推理失败，回退至 CPU PP-OCRv6 Small: {err}");
            }
        }
    }
    recognize_cpu(image)
}

/// Run OCR directly with the bundled CPU PP-OCRv6 Small engine (never loads HunyuanOCR).
pub fn recognize_cpu(image: BgraView<'_>) -> Result<String, String> {
    static ENGINE: Mutex<Option<cpu::Engine>> = Mutex::new(None);
    let mut engine = ENGINE.lock().unwrap();
    if engine.is_none() {
        *engine = Some(cpu::Engine::load()?);
    }
    engine.as_ref().unwrap().recognize(image)
}

/// Release resident OCR GPU weights if idle for longer than `idle_secs` (0 uses default 300s).
pub fn reap_idle(idle_secs: u64) {
    #[cfg(windows)]
    hunyuan::reap_idle(idle_secs);
    #[cfg(not(windows))]
    let _ = idle_secs;
}

/// Immediately release resident OCR GPU weights.
pub fn shutdown() {
    #[cfg(windows)]
    hunyuan::shutdown();
}
