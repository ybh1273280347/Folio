use crate::{DevicePixels, Pixels, Result, SharedString, Size, size};
use parking_lot::Mutex;
use smallvec::SmallVec;

use image::{Delay, Frame};
use std::{
    borrow::Cow,
    fmt,
    hash::Hash,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};

/// A source of assets for this app to use.
pub trait AssetSource: 'static + Send + Sync {
    /// Load the given asset from the source path.
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>>;

    /// List the assets at the given path.
    fn list(&self, path: &str) -> Result<Vec<SharedString>>;
}

impl AssetSource for () {
    fn load(&self, _path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(None)
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

/// A unique identifier for the image cache
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ImageId(pub usize);

static NEXT_IMAGE_ID: AtomicUsize = AtomicUsize::new(0);

#[derive(PartialEq, Eq, Hash, Clone)]
#[expect(missing_docs)]
pub struct RenderImageParams {
    pub image_id: ImageId,
    pub frame_index: usize,
}

struct RehydratableFrame {
    size: Size<DevicePixels>,
    byte_len: usize,
    pixels: Mutex<Option<Vec<u8>>>,
    reload: Mutex<Option<Box<dyn Fn() -> Option<Vec<u8>> + Send + Sync>>>,
}

impl RehydratableFrame {
    fn reload(&self) -> Option<Vec<u8>> {
        let mut reload = self.reload.lock();
        let bytes = reload.as_ref()?();
        match bytes {
            Some(bytes) if bytes.len() == self.byte_len => Some(bytes),
            _ => {
                log::error!("Failed to restore BGRA image pixels for {:?}", self.size);
                // The source snapshot is immutable. Do not repeat a failed decode every frame.
                *reload = None;
                None
            }
        }
    }
}

/// A cached and processed image, in BGRA format
pub struct RenderImage {
    /// The ID associated with this image
    pub id: ImageId,
    /// The scale factor of this image on render.
    pub(crate) scale_factor: f32,
    data: SmallVec<[Frame; 1]>,
    rehydratable: Option<RehydratableFrame>,
}

impl PartialEq for RenderImage {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for RenderImage {}

impl RenderImage {
    /// Create a new image from the given data.
    pub fn new(data: impl Into<SmallVec<[Frame; 1]>>) -> Self {
        Self {
            id: ImageId(NEXT_IMAGE_ID.fetch_add(1, SeqCst)),
            scale_factor: 1.0,
            data: data.into(),
            rehydratable: None,
        }
    }

    /// Create a single-frame BGRA image whose CPU pixel buffer is released as
    /// soon as it is uploaded to the GPU atlas, and transparently re-rendered
    /// via `reload` if the GPU atlas ever needs to re-upload (e.g. device lost).
    pub fn new_rehydratable(
        width: u32,
        height: u32,
        bgra: Vec<u8>,
        reload: impl Fn() -> Option<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            id: ImageId(NEXT_IMAGE_ID.fetch_add(1, SeqCst)),
            scale_factor: 1.0,
            data: SmallVec::new(),
            rehydratable: Some(RehydratableFrame {
                size: size(width.into(), height.into()),
                byte_len: bgra.len(),
                pixels: Mutex::new(Some(bgra)),
                reload: Mutex::new(Some(Box::new(reload))),
            }),
        }
    }

    /// Convert this image into a byte slice.
    pub fn as_bytes(&self, frame_index: usize) -> Option<&[u8]> {
        self.data
            .get(frame_index)
            .map(|frame| frame.buffer().as_raw().as_slice())
    }

    /// Obtain bytes for uploading to the GPU atlas. For rehydratable images,
    /// takes and frees the initial CPU buffer after upload, regenerating via
    /// `reload` only if the atlas later misses (such as after GPU device lost).
    pub(crate) fn upload_bytes(&self, frame_index: usize) -> Option<Cow<'_, [u8]>> {
        if let Some(rehydratable) = &self.rehydratable {
            if frame_index != 0 {
                return None;
            }
            if let Some(bytes) = rehydratable.pixels.lock().take() {
                return Some(Cow::Owned(bytes));
            }
            return rehydratable.reload().map(Cow::Owned);
        }
        self.as_bytes(frame_index).map(Cow::Borrowed)
    }

    /// Copy raw BGRA bytes for CPU consumers such as PDF export.
    pub fn copy_bytes(&self, frame_index: usize) -> Option<Vec<u8>> {
        if let Some(rehydratable) = &self.rehydratable {
            if frame_index != 0 {
                return None;
            }
            if let Some(bytes) = rehydratable.pixels.lock().as_ref() {
                return Some(bytes.clone());
            }
            return rehydratable.reload();
        }
        self.as_bytes(frame_index).map(|bytes| bytes.to_vec())
    }

    /// Get the size of this image, in pixels.
    pub fn size(&self, frame_index: usize) -> Size<DevicePixels> {
        if let Some(rehydratable) = &self.rehydratable {
            return if frame_index == 0 {
                rehydratable.size
            } else {
                Size::default()
            };
        }
        self.data
            .get(frame_index)
            .map(|frame| {
                let (width, height) = frame.buffer().dimensions();
                size(width.into(), height.into())
            })
            .unwrap_or_default()
    }

    /// Get the size of this image, in pixels for display, adjusted for the scale factor.
    pub(crate) fn render_size(&self, frame_index: usize) -> Size<Pixels> {
        self.size(frame_index)
            .map(|v| (v.0 as f32 / self.scale_factor).into())
    }

    /// Get the delay of this frame from the previous
    pub fn delay(&self, frame_index: usize) -> Delay {
        self.data
            .get(frame_index)
            .map(|frame| frame.delay())
            .unwrap_or(Delay::from_numer_denom_ms(100, 1))
    }

    /// Get the number of frames for this image.
    pub fn frame_count(&self) -> usize {
        if self.rehydratable.is_some() {
            1
        } else {
            self.data.len()
        }
    }
}

impl fmt::Debug for RenderImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let dims = if let Some(r) = &self.rehydratable {
            Some((r.size.width.0 as u32, r.size.height.0 as u32))
        } else {
            self.data.first().map(|f| f.buffer().dimensions())
        };
        f.debug_struct("ImageData")
            .field("id", &self.id)
            .field("size", &dims)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smallvec::SmallVec;

    #[test]
    fn empty_render_image_does_not_panic() {
        let image = RenderImage::new(SmallVec::new());
        assert_eq!(image.frame_count(), 0);
        assert_eq!(image.size(0), Size::default());
        assert_eq!(image.as_bytes(0), None);
        assert_eq!(image.render_size(0), Size::default());
        assert_eq!(image.delay(0), Delay::from_numer_denom_ms(100, 1));
        let _ = format!("{image:?}");
    }
}
