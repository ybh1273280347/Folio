//! Local image recognition. Call from a background thread.
mod cpu;
use std::sync::Mutex;

/// Opaque BGRA, starting at the first pixel of a crop. Stride is in bytes.
pub struct BgraView<'a> {
    pub data: &'a [u8],
    pub width: usize,
    pub height: usize,
    pub stride: usize,
}

/// Serialize requests across panes so they share one model and CPU budget.
pub fn recognize(image: BgraView<'_>) -> Result<String, String> {
    static ENGINE: Mutex<Option<cpu::Engine>> = Mutex::new(None);
    let mut engine = ENGINE.lock().unwrap();
    if engine.is_none() {
        *engine = Some(cpu::Engine::load()?);
    }
    engine.as_ref().unwrap().recognize(image)
}
