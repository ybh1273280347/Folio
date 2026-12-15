//! Project the active theme's terminal color into terminal chrome and ANSI colors.
use crate::{model::TerminalSettings, theme::{Palette, is_dark_color}};
use gpui_kit::{Edges, px};
use gpui_xterm::{ColorPalette, CursorStyle, TerminalConfig};

fn blend_rgb(base: u32, tint: u32, amount: f32) -> u32 {
    let mix = |shift: u32| -> u32 {
        let a = ((base >> shift) & 0xff) as f32;
        let b = ((tint >> shift) & 0xff) as f32;
        (a + (b - a) * amount).round().clamp(0.0, 255.0) as u32
    };
    (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

pub fn terminal_palette(palette: Palette) -> Palette {
    let bg = palette.terminal_background;
    let dark = is_dark_color(bg);
    let base = if dark {
        if palette.is_dark() {
            palette
        } else {
            Palette::dark()
        }
    } else if !palette.is_dark() {
        palette
    } else {
        Palette::light()
    };
    Palette {
        background: bg,
        surface: bg,
        border: blend_rgb(bg, base.text, if dark { 0.11 } else { 0.14 }),
        hover: blend_rgb(bg, base.text, if dark { 0.08 } else { 0.06 }),
        pressed: blend_rgb(bg, base.text, if dark { 0.14 } else { 0.11 }),
        selection: blend_rgb(bg, base.accent, if dark { 0.30 } else { 0.22 }),
        ..base
    }
}

pub fn config(settings: &TerminalSettings, palette: Palette) -> TerminalConfig {
    let palette = terminal_palette(palette);
    let dark = is_dark_color(palette.surface);
    let rgb = |value: u32| ((value >> 16) as u8, (value >> 8) as u8, value as u8);
    let (r, g, b) = rgb(palette.surface);
    let colors = ColorPalette::builder().background(r, g, b);
    let (r, g, b) = rgb(palette.text);
    let colors = colors.foreground(r, g, b).cursor(r, g, b);
    let (r, g, b) = rgb(palette.selection);
    let colors = colors.selection(r, g, b);
    let colors = if dark {
        colors
            .black(0x20, 0x20, 0x1e)
            .red(0xec, 0x83, 0x7b)
            .green(0x9a, 0xbd, 0x81)
            .yellow(0xe7, 0xbd, 0x7c)
            .blue(0x8b, 0xb6, 0xdb)
            .magenta(0xc5, 0xa1, 0xdc)
            .cyan(0x88, 0xc5, 0xc0)
            .white(0xd8, 0xd5, 0xcb)
            .bright_black(0x86, 0x84, 0x7e)
            .bright_red(0xff, 0xa0, 0x96)
            .bright_green(0xb6, 0xd7, 0x9c)
            .bright_yellow(0xff, 0xd9, 0x98)
            .bright_blue(0xa8, 0xd0, 0xf2)
            .bright_magenta(0xdf, 0xbc, 0xf5)
            .bright_cyan(0xa4, 0xe0, 0xda)
            .bright_white(0xfa, 0xf9, 0xf5)
    } else {
        colors
            .black(0x24, 0x29, 0x2f)
            .red(0xcf, 0x22, 0x2e)
            .green(0x1a, 0x7f, 0x37)
            .yellow(0x9a, 0x67, 0x00)
            .blue(0x09, 0x69, 0xda)
            .magenta(0x82, 0x50, 0xdf)
            .cyan(0x1b, 0x7c, 0x83)
            .white(0x6e, 0x77, 0x81)
            .bright_black(0x57, 0x60, 0x6a)
            .bright_red(0xa4, 0x0e, 0x26)
            .bright_green(0x11, 0x63, 0x29)
            .bright_yellow(0x7d, 0x4e, 0x00)
            .bright_blue(0x21, 0x8b, 0xff)
            .bright_magenta(0xa4, 0x75, 0xf9)
            .bright_cyan(0x31, 0x92, 0xaa)
            .bright_white(0x8c, 0x95, 0x9f)
    };
    TerminalConfig {
        font_family: crate::model::monospace_family(&settings.font_family).to_owned(),
        font_size: px(settings.font_size as f32),
        line_height_multiplier: 1.2,
        padding: Edges::all(px(8.)),
        colors: colors.build(),
        cursor_style: CursorStyle::Beam,
        cursor_blink: true,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_palette_uses_default_and_adapts_contrast() {
        let light = Palette::light();
        assert_eq!(light.terminal_background, 0x24273a);
        let term = terminal_palette(light);
        assert_eq!(term.surface, 0x24273a);
        assert!(!is_dark_color(term.text));

        let mut light_term = Palette::dark();
        light_term.terminal_background = 0xf5f5f5;
        let term = terminal_palette(light_term);
        assert_eq!(term.surface, 0xf5f5f5);
        assert!(is_dark_color(term.text));
    }
}
