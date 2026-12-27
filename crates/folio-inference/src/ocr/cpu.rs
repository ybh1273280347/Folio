//! PP-OCRv6 Small detection and recognition on ONNX Runtime.
use super::BgraView;
use readrs::{EngineOptions, ImageView, ModelSize, PixelFormat};

pub(super) struct Engine(readrs::Engine);

impl Engine {
    pub(super) fn load() -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let dir = exe.parent().unwrap().join("ocr");
        // readrs creates its own environment once the bundled library is loaded.
        let _ = ort::init_from(dir.join("onnxruntime.dll")).map_err(|e| e.to_string())?;
        let mut options = EngineOptions::default();
        options.model_size = ModelSize::Small;
        options.model_dir = Some(dir);
        options.threads = Some(4);
        readrs::Engine::new(options)
            .map(Self)
            .map_err(|e| e.to_string())
    }

    pub(super) fn recognize(&self, image: BgraView<'_>) -> Result<String, String> {
        self.0
            .ocr(ImageView {
                data: image.data,
                width: image.width,
                height: image.height,
                stride: image.stride,
                format: PixelFormat::Bgra8,
            })
            .map(|output| output.text)
            .map_err(|e| e.to_string())
    }
}
