//! Style presets matching the canvas style panel (colors, fill styles, font sizes, stroke widths, roughness).

use crate::scene::{ElementStyle, FillStyle};

/// 6 stroke preset colors (black, white, red, green, blue, orange).
pub const STROKE_COLORS: [u32; 6] = [0x1e1e1e, 0xffffff, 0xe03131, 0x2f9e44, 0x1971c2, 0xf08c00];

/// 4 background fill preset colors (pink, mint, sky, butter) plus None (transparent).
pub const BG_COLORS: [Option<u32>; 5] = [
    None,
    Some(0xffc9c9),
    Some(0xb2f2bb),
    Some(0xa5d8ff),
    Some(0xffec99),
];

/// 5 fill styles: 纹 / 密 / 实 / 彩 / 渐.
pub const FILL_STYLES: [(FillStyle, &str); 5] = [
    (FillStyle::Hachure, "纹"),
    (FillStyle::Dense, "密"),
    (FillStyle::Solid, "实"),
    (FillStyle::Watercolor, "彩"),
    (FillStyle::Gradient, "渐"),
];

/// 4 font size presets: (world font size, icon px size).
pub const TEXT_SIZES: [(f64, f32); 4] = [(16.0, 10.0), (24.0, 13.0), (36.0, 16.0), (56.0, 19.0)];

/// 3 stroke width presets: (world width, preview bar height px).
pub const STROKE_WIDTHS: [(f64, f32); 3] = [(1.0, 1.0), (2.0, 2.0), (4.0, 4.0)];

/// 3 roughness presets: clean architectural (0.0), subtle sketch (1.0), expressive hand-drawn (2.0).
pub const ROUGHNESS_LEVELS: [f32; 3] = [0.0, 1.0, 2.0];

/// Fit an image of natural dimensions `(iw, ih)` into `(max_w, max_h)` preserving aspect ratio (never upscaling).
pub fn fit_image(iw: f64, ih: f64, max_w: f64, max_h: f64) -> (f64, f64) {
    let (iw, ih) = (iw.max(1.0), ih.max(1.0));
    let k = (max_w / iw).min(max_h / ih).min(1.0);
    (iw * k, ih * k)
}

/// Apply a fill style selection: switching to Gradient with no background gives a soft sky tint so the effect is visible immediately.
pub fn apply_fill_style(style: &mut ElementStyle, fill_style: FillStyle) {
    style.fill_style = fill_style;
    if fill_style == FillStyle::Gradient && style.background.is_none() {
        style.background = Some(0xa5d8ff);
    }
}
