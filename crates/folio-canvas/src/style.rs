//! Style presets matching the Excalidraw-aligned canvas style panel.

use crate::scene::{CornerStyle, FillStyle, StrokeStyle};

/// 5 stroke preset colors for light theme (black, red, green, blue, orange).
pub const STROKE_COLORS: [u32; 5] = [0x1e1e1e, 0xe03131, 0x2f9e44, 0x1971c2, 0xf08c00];

/// 5 stroke preset colors for dark theme (off-white, red, green, blue, orange).
pub const STROKE_COLORS_DARK: [u32; 5] = [0xf1f3f5, 0xff6b6b, 0x51cf66, 0x4dabf7, 0xffa94d];

/// Extended stroke palette shown when clicking the active stroke swatch.
pub const EXTENDED_STROKE_COLORS: [u32; 10] = [
    0x1e1e1e, 0xffffff, 0x868e96, 0xe03131, 0xe64980, 0x7950f2, 0x1971c2, 0x0ca678, 0x2f9e44,
    0xf08c00,
];

/// 5 background fill presets: transparent (None) + 4 soft pastels (pink, mint, sky, butter).
pub const BG_COLORS: [Option<u32>; 5] = [
    None,
    Some(0xffc9c9),
    Some(0xb2f2bb),
    Some(0xa5d8ff),
    Some(0xffec99),
];

/// Extended background palette shown when clicking the active background swatch.
pub const EXTENDED_BG_COLORS: [Option<u32>; 10] = [
    None,
    Some(0xffffff),
    Some(0xf1f3f5),
    Some(0xffc9c9),
    Some(0xfcc2d7),
    Some(0xd0bfff),
    Some(0xa5d8ff),
    Some(0x96f2d7),
    Some(0xb2f2bb),
    Some(0xffec99),
];

/// 3 Excalidraw fill styles: Hachure (条纹), CrossHatch (网格), Solid (实心背景).
pub const FILL_STYLES: [FillStyle; 3] = [FillStyle::Hachure, FillStyle::CrossHatch, FillStyle::Solid];

/// 3 stroke line styles: Solid, Dashed, Dotted.
pub const STROKE_STYLES: [StrokeStyle; 3] = [
    StrokeStyle::Solid,
    StrokeStyle::Dashed,
    StrokeStyle::Dotted,
];

/// 2 edge / corner rounding styles: Sharp, Rounded.
pub const CORNER_STYLES: [CornerStyle; 2] = [CornerStyle::Sharp, CornerStyle::Rounded];

/// 4 font size presets: (world font size, icon px size).
pub const TEXT_SIZES: [(f64, f32); 4] = [(16.0, 10.0), (24.0, 13.0), (36.0, 16.0), (56.0, 19.0)];

/// 3 stroke width presets: (world width, preview bar height px).
pub const STROKE_WIDTHS: [(f64, f32); 3] = [(1.0, 1.5), (2.0, 2.5), (4.0, 4.0)];

/// 3 roughness presets: clean architectural (0.0), subtle sketch (1.0), expressive hand-drawn (2.0).
pub const ROUGHNESS_LEVELS: [f32; 3] = [0.0, 1.0, 2.0];

/// Fit an image of natural dimensions `(iw, ih)` into `(max_w, max_h)` preserving aspect ratio (never upscaling).
pub fn fit_image(iw: f64, ih: f64, max_w: f64, max_h: f64) -> (f64, f64) {
    let (iw, ih) = (iw.max(1.0), ih.max(1.0));
    let k = (max_w / iw).min(max_h / ih).min(1.0);
    (iw * k, ih * k)
}
