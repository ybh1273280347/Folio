use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

pub(crate) const DEFAULT_SANS_FONT: &str = "Segoe UI";
pub(super) const DEFAULT_MONOSPACE_FONT: &str = "Consolas";
pub(crate) const BACKDROP_OPACITY: RangeInclusive<u8> = 0..=100;
pub(crate) const INTERFACE_FONT_SIZE: RangeInclusive<u8> = 11..=20;
pub(crate) const BODY_FONT_SIZE: RangeInclusive<u8> = 11..=26;
pub(crate) const BODY_WEIGHT: RangeInclusive<u16> = 400..=700;
pub(crate) const WEIGHT_STEP: u16 = 50;

// Six steps up to roughly half a device pixel of extra coverage per edge.
pub(crate) fn stroke_strength(weight: u16) -> u8 {
    ((weight - BODY_WEIGHT.start()) / WEIGHT_STEP * 22) as u8
}
pub(crate) const TERMINAL_FONT_SIZE: RangeInclusive<u8> = 10..=32;
pub(crate) const TERMINAL_PANEL_WIDTH: RangeInclusive<f32> = 280. ..=1600.;
pub(crate) const LATIN_FONT_SCALE: RangeInclusive<f32> = 0.8..=1.4;
pub(crate) const CODE_FONT_SCALE: RangeInclusive<f32> = 0.5..=1.5;
pub(crate) const MARKDOWN_LINE_HEIGHT_MIN: f32 = 1.0;
pub(crate) const MARKDOWN_LINE_HEIGHT_MAX: f32 = 5.0;
pub(crate) const MD_LINE_HEIGHT_RATIO: f32 = 1.82;
pub(crate) const MATH_FONT_SCALE: RangeInclusive<f32> = 0.5..=3.;

pub(crate) fn adjust_body_font_size(size: u8, delta: i16) -> u8 {
    (i16::from(size) + delta)
        .clamp(i16::from(*BODY_FONT_SIZE.start()), i16::from(*BODY_FONT_SIZE.end())) as u8
}

pub(crate) fn sans_family(family: &str) -> &str {
    let family = family.trim();
    if family.is_empty() { DEFAULT_SANS_FONT } else { family }
}

pub(crate) fn monospace_family(family: &str) -> &str {
    if family.is_empty() { DEFAULT_MONOSPACE_FONT } else { family }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum MathFont {
    #[default]
    StixTwo,
    LatinModern,
    TexGyrePagella,
}
impl MathFont {
    pub const ALL: [Self; 3] = [Self::StixTwo, Self::LatinModern, Self::TexGyrePagella];
    pub fn family(self) -> &'static str {
        match self {
            Self::StixTwo => "STIX Two Math",
            Self::LatinModern => "Latin Modern Math",
            Self::TexGyrePagella => "TeX Gyre Pagella Math",
        }
    }
    pub fn filename(self) -> &'static str {
        match self {
            Self::StixTwo => "STIXTwoMath-Regular.otf",
            Self::LatinModern => "latinmodern-math.otf",
            Self::TexGyrePagella => "texgyrepagella-math.otf",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "mode", content = "value")]
pub enum MarkdownLineHeight {
    Standard,
    #[default]
    Relaxed,
    Custom(f32),
}

impl MarkdownLineHeight {
    pub const fn ratio(self) -> Option<f32> {
        match self {
            Self::Standard => None,
            Self::Relaxed => Some(MD_LINE_HEIGHT_RATIO),
            Self::Custom(value) => Some(value),
        }
    }
}

pub const MAX_TEXT_COLOR_PRESETS: usize = 10;

pub const DEFAULT_TEXT_COLOR_PRESETS: &[&str] = &[
    "#dc2626", // Red
    "#ea580c", // Orange
    "#16a34a", // Green
    "#0d9488", // Teal
    "#2563eb", // Blue
    "#7c3aed", // Purple
];

pub fn default_text_color_presets() -> Vec<String> {
    DEFAULT_TEXT_COLOR_PRESETS
        .iter()
        .map(|hex| (*hex).to_owned())
        .collect()
}

pub fn normalize_hex_color(raw: &str) -> Option<String> {
    let hex = raw.trim().strip_prefix('#').unwrap_or_else(|| raw.trim());
    let expanded = match hex.len() {
        3 => {
            let mut chars = hex.chars();
            let (r, g, b) = (chars.next()?, chars.next()?, chars.next()?);
            if !r.is_ascii_hexdigit() || !g.is_ascii_hexdigit() || !b.is_ascii_hexdigit() {
                return None;
            }
            format!("{r}{r}{g}{g}{b}{b}")
        }
        6 => {
            if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            hex.to_owned()
        }
        _ => return None,
    };
    Some(format!("#{}", expanded.to_ascii_lowercase()))
}

pub fn parse_rgb_hex(raw: &str) -> Option<u32> {
    let normalized = normalize_hex_color(raw)?;
    u32::from_str_radix(&normalized[1..], 16).ok()
}

pub fn sanitize_text_color_presets(list: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in list {
        if let Some(normalized) = normalize_hex_color(&item)
            && !out.contains(&normalized)
        {
            out.push(normalized);
            if out.len() >= MAX_TEXT_COLOR_PRESETS {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_color_normalization_and_parsing() {
        assert_eq!(normalize_hex_color("DC2626").as_deref(), Some("#dc2626"));
        assert_eq!(normalize_hex_color(" #f0a ").as_deref(), Some("#ff00aa"));
        assert_eq!(normalize_hex_color("#12345"), None);
        assert_eq!(normalize_hex_color("#zzzzzz"), None);
        assert_eq!(parse_rgb_hex("#2563EB"), Some(0x2563eb));
    }

    #[test]
    fn preset_sanitization_dedups_and_enforces_cap() {
        let input: Vec<String> = (0..15)
            .map(|i| format!("#{i:02x}1122"))
            .chain(["invalid".to_owned(), "#001122".to_owned()])
            .collect();
        let sanitized = sanitize_text_color_presets(input);
        assert_eq!(sanitized.len(), MAX_TEXT_COLOR_PRESETS);
        assert_eq!(sanitized[0], "#001122");
        assert_eq!(sanitized[MAX_TEXT_COLOR_PRESETS - 1], "#091122");
    }
}
