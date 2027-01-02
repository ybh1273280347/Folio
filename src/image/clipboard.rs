use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use chrono::Local;
use gpui_kit::{
    ClipboardEntry, ClipboardItem, Image, ImageFormat, ImageSource, PromptLevel, RenderImage,
    SharedUri, Styled as _, SvgRenderer, assets::IconName,
};
use super::lightbox::{DecodedLightboxImage, decode_lightbox_bytes, load_markdown_image};

#[derive(Clone)]
pub(crate) enum CopyImage {
    File(PathBuf),
    Markdown(PathBuf, String),
    Raster(Arc<RenderImage>),
    Svg(Arc<usvg::Tree>),
}

impl CopyImage {
    pub(crate) fn menu_item(self) -> crate::ui::FolioMenuItem {
        crate::ui::FolioMenuItem::new(crate::i18n::media::COPY_IMAGE.get())
            .icon(IconName::Copy)
            .on_click(move |_, window, cx| {
                let source = self.clone();
                let renderer = cx.svg_renderer();
                window.spawn(cx, async move |cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { source.copy(renderer) })
                        .await;
                    let _ = cx.update(|window, cx| match result {
                        Ok(Some(item)) => cx.write_to_clipboard(item),
                        Ok(None) => {}
                        Err(error) => {
                            drop(window.prompt(
                                PromptLevel::Critical,
                                crate::i18n::media::COPY_IMAGE_FAILED.get(),
                                Some(&error),
                                &[crate::i18n::common::CLOSE.get()],
                                cx,
                            ));
                        }
                    });
                })
                .detach();
            })
    }

    // Windows raster copies publish both PNG and CF_DIBV5 directly. Other
    // formats return a GPUI item for the window thread to publish.
    fn copy(self, renderer: SvgRenderer) -> Result<Option<ClipboardItem>, String> {
        let decoded = match self {
            Self::File(path) => {
                let bytes = fs::read(&path).map_err(|e| e.to_string())?;
                let svg = path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"));
                decode_lightbox_bytes(&bytes, svg, renderer)?
            }
            Self::Markdown(dir, uri) => load_markdown_image(&dir, &uri, renderer)?,
            Self::Raster(image) => return copy_raster(&image),
            Self::Svg(tree) => DecodedLightboxImage::Svg(tree),
        };
        match decoded {
            DecodedLightboxImage::Raster { image, .. } => copy_raster(&image),
            DecodedLightboxImage::Svg(tree) => {
                let pixels = folio_svg::rasterize_pixmap(&tree, 1., crate::svg::PREVIEW_LIMIT)
                    .ok_or("Failed to allocate SVG bitmap")?;
                let png = pixels.encode_png().map_err(|e| e.to_string())?;
                let svg = tree.to_string(&usvg::WriteOptions::default()).into_bytes();
                Ok(Some(ClipboardItem {
                    entries: vec![
                        ClipboardEntry::Image(Image::from_bytes(ImageFormat::Svg, svg)),
                        ClipboardEntry::Image(Image::from_bytes(ImageFormat::Png, png)),
                    ],
                }))
            }
        }
    }

    pub(crate) fn ocr_menu_item(
        self,
        on_trigger: impl Fn(
            gpui_kit::Point<gpui_kit::Pixels>,
            gpui_kit::Task<Result<String, String>>,
            &mut gpui_kit::Window,
            &mut gpui_kit::App,
        ) + 'static,
    ) -> crate::ui::FolioMenuItem {
        crate::ui::FolioMenuItem::new(crate::i18n::media::OCR_TITLE.get())
            .custom_icon(|_, _| {
                gpui_kit::component::Icon::default()
                    .data(include_bytes!(
                        "../../crates/folio-pdf-viewer/assets/scan-text.svg"
                    ))
                    .size(gpui_kit::px(14.))
            })
            .on_click(move |_, window, cx| {
                let source = self.clone();
                let renderer = cx.svg_renderer();
                let anchor = window.mouse_position();
                let task = cx
                    .background_executor()
                    .spawn(async move { source.recognize_text_cpu(renderer) });
                on_trigger(anchor, task, window, cx);
            })
    }

    /// Recognize text using the bundled CPU PP-OCRv6 Small engine (never invokes HunyuanOCR).
    fn recognize_text_cpu(self, renderer: SvgRenderer) -> Result<String, String> {
        let decoded = match self {
            Self::File(path) => {
                let bytes = fs::read(&path).map_err(|e| e.to_string())?;
                let svg = path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"));
                decode_lightbox_bytes(&bytes, svg, renderer)?
            }
            Self::Markdown(dir, uri) => load_markdown_image(&dir, &uri, renderer)?,
            Self::Raster(image) => DecodedLightboxImage::Raster {
                natural_size: (image.size(0).width.0 as f32, image.size(0).height.0 as f32),
                image,
            },
            Self::Svg(tree) => DecodedLightboxImage::Svg(tree),
        };
        let (bgra, width, height) = match decoded {
            DecodedLightboxImage::Raster { image, .. } => {
                let size = image.size(0);
                let width = size.width.0.max(0) as usize;
                let height = size.height.0.max(0) as usize;
                if width == 0 || height == 0 {
                    return Ok(String::new());
                }
                let mut bgra = image.copy_bytes(0).ok_or("Image pixels unavailable")?;
                flatten_straight_bgra_on_white(&mut bgra);
                (bgra, width, height)
            }
            DecodedLightboxImage::Svg(tree) => {
                let density = folio_svg::bounded_raster_density(&tree, 2., crate::svg::PREVIEW_LIMIT);
                let pixels = folio_svg::rasterize_pixmap(&tree, density, crate::svg::PREVIEW_LIMIT)
                    .ok_or("Failed to allocate SVG bitmap")?;
                let width = pixels.width() as usize;
                let height = pixels.height() as usize;
                if width == 0 || height == 0 {
                    return Ok(String::new());
                }
                let bgra = premul_rgba_to_opaque_bgra_on_white(pixels.data());
                (bgra, width, height)
            }
        };
        folio_inference::ocr::recognize_cpu(folio_inference::ocr::BgraView {
            data: &bgra,
            width,
            height,
            stride: width * 4,
        })
    }
}

fn flatten_straight_bgra_on_white(bgra: &mut [u8]) {
    for px in bgra.chunks_exact_mut(4) {
        let a = px[3] as u16;
        if a < 255 {
            let inv = 255 - a;
            px[0] = ((px[0] as u16 * a + 255 * inv) / 255) as u8;
            px[1] = ((px[1] as u16 * a + 255 * inv) / 255) as u8;
            px[2] = ((px[2] as u16 * a + 255 * inv) / 255) as u8;
            px[3] = 255;
        }
    }
}

fn premul_rgba_to_opaque_bgra_on_white(rgba: &[u8]) -> Vec<u8> {
    let mut bgra = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        let inv = 255 - px[3];
        bgra.push(px[2].saturating_add(inv));
        bgra.push(px[1].saturating_add(inv));
        bgra.push(px[0].saturating_add(inv));
        bgra.push(255);
    }
    bgra
}

fn copy_raster(image: &RenderImage) -> Result<Option<ClipboardItem>, String> {
    let size = image.size(0);
    let mut rgba = image.copy_bytes(0).ok_or("Image pixels unavailable")?;
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    #[cfg(windows)]
    {
        arboard::Clipboard::new()
            .and_then(|mut clipboard| {
                clipboard.set_image(arboard::ImageData {
                    width: size.width.0 as usize,
                    height: size.height.0 as usize,
                    bytes: rgba.into(),
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(None)
    }
    #[cfg(not(windows))]
    {
        use image::ImageEncoder;
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                &rgba,
                size.width.0 as u32,
                size.height.0 as u32,
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| e.to_string())?;
        Ok(Some(ClipboardItem::new_image(&Image::from_bytes(
            ImageFormat::Png, png,
        ))))
    }
}

const SUPPORTED_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "svg"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PastedImageSource {
    Bytes {
        extension: &'static str,
        bytes: Vec<u8>,
    },
    CopyFile(PathBuf),
}

pub fn is_supported_image_path(path: &Path) -> bool {
    has_supported_image_extension(path) && path.is_file()
}

pub(crate) fn has_supported_image_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    SUPPORTED_IMAGE_EXTENSIONS.contains(&lower.as_str())
}

/// Extract valid SVG XML bytes from clipboard plain text (e.g. draw.io "Copy as SVG").
pub fn extract_svg_text(text: &str) -> Option<Vec<u8>> {
    let trimmed = text
        .trim_matches(|ch: char| ch == '\0' || ch == '\u{feff}' || ch.is_whitespace());
    if trimmed.is_empty() || trimmed.len() > 16 * 1024 * 1024 {
        return None;
    }
    let lower_head: String = trimmed
        .chars()
        .take(256)
        .collect::<String>()
        .to_ascii_lowercase();
    let looks_like_svg = lower_head.starts_with("<svg")
        || (lower_head.starts_with("<?xml") && lower_head.contains("<svg"))
        || (lower_head.starts_with("<!doctype svg") && lower_head.contains("<svg"));
    if !looks_like_svg {
        return None;
    }
    let doc = roxmltree::Document::parse(trimmed).ok()?;
    if doc.root_element().tag_name().name().eq_ignore_ascii_case("svg") {
        Some(trimmed.as_bytes().to_vec())
    } else {
        None
    }
}

fn convert_bytes_to_png(bytes: &[u8], src_format: image::ImageFormat) -> Result<Vec<u8>, String> {
    let decoded = image::load_from_memory_with_format(bytes, src_format)
        .map_err(|err| format!("Failed to decode clipboard image: {err}"))?;
    let mut out = Vec::new();
    decoded
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|err| format!("Failed to encode clipboard image as PNG: {err}"))?;
    Ok(out)
}

fn clipboard_image_to_bytes(img: &Image) -> Result<PastedImageSource, String> {
    let (extension, bytes) = match img.format {
        ImageFormat::Png => ("png", img.bytes.clone()),
        ImageFormat::Jpeg => ("jpg", img.bytes.clone()),
        ImageFormat::Webp => ("webp", img.bytes.clone()),
        ImageFormat::Gif => ("gif", img.bytes.clone()),
        ImageFormat::Svg => ("svg", folio_svg::sanitize_svg_bytes(&img.bytes)),
        ImageFormat::Bmp => ("png", convert_bytes_to_png(&img.bytes, image::ImageFormat::Bmp)?),
        ImageFormat::Tiff => ("png", convert_bytes_to_png(&img.bytes, image::ImageFormat::Tiff)?),
        ImageFormat::Ico => ("png", convert_bytes_to_png(&img.bytes, image::ImageFormat::Ico)?),
        ImageFormat::Pnm => ("png", convert_bytes_to_png(&img.bytes, image::ImageFormat::Pnm)?),
    };
    Ok(PastedImageSource::Bytes { extension, bytes })
}

/// Extract pasteable image/SVG entries from a GPUI `ClipboardItem`.
/// Returns an empty vector when the clipboard contains no images or SVG payloads.
pub fn extract_images_from_clipboard(item: &ClipboardItem) -> Result<Vec<PastedImageSource>, String> {
    let mut external_images = Vec::new();
    let mut direct_image: Option<(ImageFormat, PastedImageSource)> = None;
    let mut svg_text: Option<Vec<u8>> = None;

    for entry in item.entries() {
        match entry {
            ClipboardEntry::ExternalPaths(ext) => {
                for path in ext.paths() {
                    if is_supported_image_path(path) {
                        external_images.push(PastedImageSource::CopyFile(path.to_path_buf()));
                    }
                }
            }
            ClipboardEntry::Image(img) if direct_image.is_none() => {
                direct_image = Some((img.format, clipboard_image_to_bytes(img)?));
            }
            ClipboardEntry::String(s) if svg_text.is_none() => {
                svg_text = extract_svg_text(&s.text);
            }
            _ => {}
        }
    }

    if !external_images.is_empty() {
        return Ok(external_images);
    }

    match (direct_image, svg_text) {
        (Some((ImageFormat::Svg, source)), _) => Ok(vec![source]),
        // Some apps place both SVG markup text and a fallback DIB bitmap on the clipboard.
        (Some((ImageFormat::Bmp, _)), Some(bytes)) | (None, Some(bytes)) => {
            Ok(vec![PastedImageSource::Bytes {
                extension: "svg",
                bytes,
            }])
        }
        (Some((_, source)), _) => Ok(vec![source]),
        (None, None) => Ok(Vec::new()),
    }
}

fn unique_destination_path(target_dir: &Path, stem: &str, extension: &str) -> PathBuf {
    let clean_stem = if stem.trim().is_empty() {
        "image"
    } else {
        stem.trim()
    };
    let clean_ext = extension.trim_start_matches('.');
    let first = if clean_ext.is_empty() {
        target_dir.join(clean_stem)
    } else {
        target_dir.join(format!("{clean_stem}.{clean_ext}"))
    };
    if !first.exists() {
        return first;
    }
    for index in 1usize.. {
        let candidate = if clean_ext.is_empty() {
            target_dir.join(format!("{clean_stem}-{index}"))
        } else {
            target_dir.join(format!("{clean_stem}-{index}.{clean_ext}"))
        };
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!("unbounded range always produces a unique path")
}

/// Copy a file received by paste or drop into a prepared image directory.
pub(crate) fn copy_image_to_dir(source: &Path, target_dir: &Path) -> Result<PathBuf, String> {
    let stem = source.file_stem().and_then(|stem| stem.to_str()).unwrap_or("image");
    let ext = source.extension().and_then(|ext| ext.to_str()).unwrap_or("png");
    let target = unique_destination_path(target_dir, stem, ext);
    // Publish only a complete copy, without replacing a file created meanwhile.
    let copy = (|| -> io::Result<()> {
        let mut staged = tempfile::NamedTempFile::new_in(target_dir)?;
        io::copy(&mut fs::File::open(source)?, staged.as_file_mut())?;
        staged.persist_noclobber(&target).map_err(|error| error.error)?;
        Ok(())
    })();
    copy.map_err(|err| {
        format!("Failed to copy {} to {}: {err}", source.display(), target.display())
    })?;
    Ok(target)
}

/// Persist all extracted clipboard images/SVGs into `target_dir` without prompting.
pub fn save_clipboard_images_to_dir(
    item: &ClipboardItem,
    target_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    let sources = extract_images_from_clipboard(item)?;
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    fs::create_dir_all(target_dir)
        .map_err(|err| format!("Failed to create image directory {}: {err}", target_dir.display()))?;

    let timestamp = Local::now().format("%Y%m%d-%H%M%S").to_string();
    let mut saved = Vec::with_capacity(sources.len());

    for source in sources {
        let dest = match source {
            PastedImageSource::Bytes { extension, bytes } => {
                let stem = format!("paste-{timestamp}");
                let dest = unique_destination_path(target_dir, &stem, extension);
                fs::write(&dest, bytes)
                    .map_err(|err| format!("Failed to write {}: {err}", dest.display()))?;
                dest
            }
            PastedImageSource::CopyFile(src) => copy_image_to_dir(&src, target_dir)?,
        };
        saved.push(dest);
    }

    Ok(saved)
}

/// Directory `<md_dir>/images/<md_stem>/` for pasted and dropped Markdown images.
pub fn markdown_paste_image_dir(markdown_path: &Path) -> PathBuf {
    let parent = markdown_path.parent().unwrap_or_else(|| Path::new("."));
    let stem = markdown_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("document");
    parent.join("images").join(stem)
}

/// Relative forward-slash path from `markdown_path`'s parent directory to `saved_image`.
pub fn markdown_relative_image_ref(markdown_path: &Path, saved_image: &Path) -> String {
    let doc_dir = markdown_path.parent().unwrap_or_else(|| Path::new("."));
    let rel = saved_image.strip_prefix(doc_dir).unwrap_or(saved_image);
    rel.to_string_lossy().replace('\\', "/")
}

/// Resolve a non-remote Markdown image URI to a local filesystem path when applicable.
pub fn resolve_markdown_image_path(doc_dir: &Path, uri: &str) -> Option<PathBuf> {
    let raw = uri.trim();
    if raw.is_empty()
        || raw.starts_with("http://")
        || raw.starts_with("https://")
        || raw.starts_with("data:")
    {
        return None;
    }
    if raw.starts_with("file://") {
        return url::Url::parse(raw).ok()?.to_file_path().ok();
    }

    let candidate_path = Path::new(raw);
    let resolved = if candidate_path.is_absolute() {
        candidate_path.to_path_buf()
    } else {
        let direct = doc_dir.join(candidate_path);
        if direct.exists() {
            direct
        } else {
            let decoded = crate::files::percent_decode(raw);
            let decoded_path = doc_dir.join(Path::new(&decoded));
            if decoded_path.exists() {
                decoded_path
            } else {
                direct
            }
        }
    };
    Some(resolved)
}

const MAX_CACHED_MARKDOWN_SVGS: usize = 64;

#[derive(Default, Clone)]
pub struct MarkdownImageCache {
    svgs: Arc<Mutex<HashMap<PathBuf, (Option<SystemTime>, u64, Arc<Image>)>>>,
}

/// Resolve Markdown image URIs relative to the owning document's directory,
/// preprocessing `.svg` files (e.g. draw.io `light-dark` and `<foreignObject>`)
/// with modification-time caching.
pub fn resolve_markdown_image_source_cached(
    doc_dir: &Path,
    uri: &SharedUri,
    cache: &MarkdownImageCache,
) -> ImageSource {
    if let Some(source) = super::lightbox::remote_image_source(uri) {
        return source;
    }
    let Some(path) = resolve_markdown_image_path(doc_dir, uri.as_ref()) else {
        return uri.clone().into();
    };
    let is_svg = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    if is_svg && let Ok(meta) = fs::metadata(&path) {
        let mtime = meta.modified().ok();
        let len = meta.len();
        if let Ok(guard) = cache.svgs.lock()
            && let Some((cached_mtime, cached_len, cached_img)) = guard.get(&path)
            && *cached_mtime == mtime
            && *cached_len == len
        {
            return ImageSource::Image(cached_img.clone());
        }
        if let Ok(raw) = fs::read(&path) {
            let preprocessed = folio_svg::preprocess_svg_bytes(&raw);
            let image = Arc::new(Image::from_bytes(ImageFormat::Svg, preprocessed.bytes));
            if let Ok(mut guard) = cache.svgs.lock() {
                if guard.len() >= MAX_CACHED_MARKDOWN_SVGS && !guard.contains_key(&path) {
                    guard.clear();
                }
                guard.insert(path, (mtime, len, image.clone()));
            }
            return ImageSource::Image(image);
        }
    }
    path.as_path().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_valid_drawio_svg_text() {
        let svg = r#"  <svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="100" height="50"/></svg>  "#;
        let extracted = extract_svg_text(svg).expect("valid SVG should extract");
        assert!(extracted.starts_with(b"<svg"));
        assert!(extracted.ends_with(b"</svg>"));
    }

    #[test]
    fn extracts_xml_prefixed_svg_text() {
        let svg = r#"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><circle cx="5" cy="5" r="4"/></svg>"#;
        assert!(extract_svg_text(svg).is_some());
    }

    #[test]
    fn rejects_non_svg_text_and_non_svg_xml() {
        assert!(extract_svg_text("hello <svg></svg>").is_none());
        assert!(extract_svg_text("<div>not svg</div>").is_none());
        assert!(extract_svg_text("<svg>unclosed").is_none());
    }

    #[test]
    fn computes_scheme_b_dir_and_relative_ref() {
        let dir = tempfile::tempdir().unwrap();
        let md = dir.path().join("notes").join("chapter-1.md");
        let img_dir = markdown_paste_image_dir(&md);
        assert_eq!(img_dir, dir.path().join("notes").join("images").join("chapter-1"));
        let saved = img_dir.join("paste-20261121-234500.svg");
        assert_eq!(
            markdown_relative_image_ref(&md, &saved),
            "images/chapter-1/paste-20261121-234500.svg"
        );
    }

    #[test]
    fn saves_clipboard_svg_text_with_unique_names() {
        let dir = tempfile::tempdir().unwrap();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"></svg>"#;
        let item = ClipboardItem::new_string(svg.to_owned());

        let first = save_clipboard_images_to_dir(&item, dir.path()).unwrap();
        let second = save_clipboard_images_to_dir(&item, dir.path()).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 1);
        assert_ne!(first[0], second[0]);
        assert_eq!(first[0].extension().and_then(|e| e.to_str()), Some("svg"));
        assert_eq!(fs::read_to_string(&first[0]).unwrap(), svg);
    }

    #[test]
    fn resolves_relative_markdown_image_path_against_doc_dir() {
        let dir = tempfile::tempdir().unwrap();
        let img_dir = dir.path().join("images").join("doc");
        fs::create_dir_all(&img_dir).unwrap();
        let img_file = img_dir.join("pic 1.png");
        fs::write(&img_file, b"png").unwrap();

        let resolved = resolve_markdown_image_path(dir.path(), "images/doc/pic%201.png");
        assert_eq!(resolved.as_deref(), Some(img_file.as_path()));
        assert_eq!(resolve_markdown_image_path(dir.path(), "https://example.com/a.png"), None);
    }

    #[test]
    fn strips_trailing_nul_bytes_from_clipboard_svg_image() {
        let dir = tempfile::tempdir().unwrap();
        let raw_svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"20\"><rect width=\"20\" height=\"20\"/></svg>\0";
        let item = ClipboardItem::new_image(&Image {
            format: ImageFormat::Svg,
            bytes: raw_svg.to_vec(),
            id: 1,
        });
        let saved = save_clipboard_images_to_dir(&item, dir.path()).unwrap();
        assert_eq!(saved.len(), 1);
        let written = fs::read(&saved[0]).unwrap();
        assert!(!written.ends_with(b"\0"));
        assert!(usvg::Tree::from_data(&written, &usvg::Options::default()).is_ok());
    }

    #[test]
    fn flattens_transparent_pixels_to_white_for_cpu_ocr() {
        // Straight BGRA: transparent black, opaque red, 50% blue
        let mut bgra = vec![0, 0, 0, 0, 0, 0, 200, 255, 255, 0, 0, 128];
        flatten_straight_bgra_on_white(&mut bgra);
        assert_eq!(&bgra[0..4], &[255, 255, 255, 255]);
        assert_eq!(&bgra[4..8], &[0, 0, 200, 255]);
        assert_eq!(bgra[8], 255);
        assert!(bgra[9] >= 127 && bgra[9] <= 128);
        assert_eq!(bgra[11], 255);

        // Premultiplied RGBA: transparent -> white, opaque red (R=200,G=0,B=0,A=255) -> BGRA (0,0,200,255)
        let premul_rgba = [0, 0, 0, 0, 200, 0, 0, 255];
        let out = premul_rgba_to_opaque_bgra_on_white(&premul_rgba);
        assert_eq!(out, vec![255, 255, 255, 255, 0, 0, 200, 255]);
    }
}
