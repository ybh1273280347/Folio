//! Crisp vector glyphs drawn via GPUI `canvas()` for Excalidraw-aligned whiteboard tools and controls.

use folio_canvas::{ActiveTool, CornerStyle, FillStyle, StrokeStyle};
use gpui::{AnyElement, Bounds, FillOptions, FillRule, Hsla, PathBuilder, PathStyle, Pixels, canvas, fill, point, px, size};
use gpui_kit::*;

fn draw_stroke_poly(
    pts: &[(f32, f32)],
    closed: bool,
    stroke_w: f32,
    bounds: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    if pts.len() < 2 {
        return;
    }
    let ox = f32::from(bounds.origin.x);
    let oy = f32::from(bounds.origin.y);
    let sx = f32::from(bounds.size.width) / 16.0;
    let sy = f32::from(bounds.size.height) / 16.0;
    let mut b = PathBuilder::stroke(px(stroke_w));
    b.move_to(point(px(ox + pts[0].0 * sx), px(oy + pts[0].1 * sy)));
    for &(x, y) in &pts[1..] {
        b.line_to(point(px(ox + x * sx), px(oy + y * sy)));
    }
    if closed {
        b.close();
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

fn draw_fill_poly(
    pts: &[(f32, f32)],
    bounds: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    if pts.len() < 3 {
        return;
    }
    let ox = f32::from(bounds.origin.x);
    let oy = f32::from(bounds.origin.y);
    let sx = f32::from(bounds.size.width) / 16.0;
    let sy = f32::from(bounds.size.height) / 16.0;
    let mut b = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions {
        fill_rule: FillRule::NonZero,
    }));
    b.move_to(point(px(ox + pts[0].0 * sx), px(oy + pts[0].1 * sy)));
    for &(x, y) in &pts[1..] {
        b.line_to(point(px(ox + x * sx), px(oy + y * sy)));
    }
    b.close();
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

fn draw_dot(
    cx: f32,
    cy: f32,
    r: f32,
    bounds: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    let ox = f32::from(bounds.origin.x);
    let oy = f32::from(bounds.origin.y);
    let sx = f32::from(bounds.size.width) / 16.0;
    let sy = f32::from(bounds.size.height) / 16.0;
    let px_r = px(r * sx.min(sy));
    let rect = Bounds {
        origin: point(px(ox + cx * sx) - px_r, px(oy + cy * sy) - px_r),
        size: size(px_r * 2.0, px_r * 2.0),
    };
    window.paint_quad(gpui::quad(
        rect,
        px_r,
        color,
        px(0.0),
        color,
        gpui::BorderStyle::Solid,
    ));
}

fn glyph_box(
    size_px: f32,
    paint: impl Fn(Bounds<Pixels>, &mut Window) + 'static,
) -> AnyElement {
    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| paint(bounds, window),
            )
            .size_full(),
        )
        .into_any_element()
}

pub fn tool_icon(tool: ActiveTool, color: Hsla) -> AnyElement {
    glyph_box(16.0, move |bounds, window| {
        let sw = 1.45;
        match tool {
            ActiveTool::Hand => {
                // Clean open palm hand icon
                draw_stroke_poly(
                    &[
                        (4.5, 9.8),
                        (4.5, 5.2),
                        (6.2, 5.2),
                        (6.2, 8.2),
                        (6.2, 3.0),
                        (8.0, 3.0),
                        (8.0, 7.8),
                        (8.0, 2.5),
                        (9.8, 2.5),
                        (9.8, 8.0),
                        (9.8, 4.0),
                        (11.6, 4.0),
                        (11.6, 9.5),
                        (12.8, 7.2),
                        (14.1, 8.0),
                        (11.8, 13.5),
                        (6.2, 13.5),
                        (4.5, 11.5),
                    ],
                    true,
                    1.25,
                    bounds,
                    color,
                    window,
                );
            }
            ActiveTool::Select => {
                draw_fill_poly(
                    &[(3.4, 2.2), (3.4, 13.0), (6.7, 10.0), (9.9, 13.6), (11.5, 12.4), (8.4, 8.9), (12.4, 8.5)],
                    bounds,
                    color,
                    window,
                );
            }
            ActiveTool::Rectangle => {
                draw_stroke_poly(
                    &[
                        (4.0, 3.0),
                        (12.0, 3.0),
                        (13.2, 4.2),
                        (13.2, 11.8),
                        (12.0, 13.0),
                        (4.0, 13.0),
                        (2.8, 11.8),
                        (2.8, 4.2),
                    ],
                    true,
                    sw,
                    bounds,
                    color,
                    window,
                );
            }
            ActiveTool::Diamond => {
                draw_stroke_poly(
                    &[(8.0, 2.2), (13.8, 8.0), (8.0, 13.8), (2.2, 8.0)],
                    true,
                    sw,
                    bounds,
                    color,
                    window,
                );
            }
            ActiveTool::Ellipse => {
                let mut pts = Vec::with_capacity(24);
                for i in 0..24 {
                    let a = std::f32::consts::TAU * i as f32 / 24.0;
                    pts.push((8.0 + 5.6 * a.cos(), 8.0 + 5.6 * a.sin()));
                }
                draw_stroke_poly(&pts, true, sw, bounds, color, window);
            }
            ActiveTool::Arrow => {
                draw_stroke_poly(&[(2.4, 8.0), (13.4, 8.0)], false, sw, bounds, color, window);
                draw_stroke_poly(&[(9.4, 4.2), (13.4, 8.0), (9.4, 11.8)], false, sw, bounds, color, window);
            }
            ActiveTool::Line => {
                draw_stroke_poly(&[(2.8, 8.0), (13.2, 8.0)], false, sw, bounds, color, window);
            }
            ActiveTool::Pen => {
                draw_stroke_poly(
                    &[(2.8, 13.2), (4.0, 9.6), (11.0, 2.6), (13.4, 5.0), (6.4, 12.0)],
                    true,
                    1.35,
                    bounds,
                    color,
                    window,
                );
                draw_stroke_poly(&[(9.4, 4.2), (11.8, 6.6)], false, 1.2, bounds, color, window);
            }
            ActiveTool::Text => {
                draw_stroke_poly(&[(3.2, 13.0), (8.0, 2.8), (12.8, 13.0)], false, 1.5, bounds, color, window);
                draw_stroke_poly(&[(5.0, 9.6), (11.0, 9.6)], false, 1.35, bounds, color, window);
            }
            ActiveTool::Eraser => {
                draw_stroke_poly(
                    &[(4.2, 13.0), (1.8, 10.2), (8.8, 3.2), (13.8, 8.2), (9.0, 13.0)],
                    true,
                    1.35,
                    bounds,
                    color,
                    window,
                );
                draw_stroke_poly(&[(5.4, 6.6), (10.2, 11.4)], false, 1.2, bounds, color, window);
                draw_stroke_poly(&[(8.5, 13.0), (14.0, 13.0)], false, 1.25, bounds, color, window);
            }
        }
    })
}

/// Note card creation icon (matching Image 4's `N` tool).
pub fn note_tool_icon(color: Hsla) -> AnyElement {
    glyph_box(16.0, move |bounds, window| {
        draw_stroke_poly(
            &[(3.0, 2.6), (13.0, 2.6), (13.0, 9.8), (9.8, 13.2), (3.0, 13.2)],
            true,
            1.35,
            bounds,
            color,
            window,
        );
        draw_stroke_poly(&[(9.6, 13.0), (9.6, 9.6), (13.0, 9.6)], false, 1.2, bounds, color, window);
        draw_stroke_poly(&[(5.2, 5.8), (10.8, 5.8)], false, 1.25, bounds, color, window);
        draw_stroke_poly(&[(5.2, 8.5), (8.6, 8.5)], false, 1.25, bounds, color, window);
    })
}

/// Three vertical dots `⋮` icon for toolbar More menu.
pub fn more_dots_icon(color: Hsla) -> AnyElement {
    glyph_box(15.0, move |bounds, window| {
        draw_dot(8.0, 3.5, 1.15, bounds, color, window);
        draw_dot(8.0, 8.0, 1.15, bounds, color, window);
        draw_dot(8.0, 12.5, 1.15, bounds, color, window);
    })
}

/// Checkerboard transparent background swatch (matching Image 3).
pub fn checkerboard_swatch(size_px: f32, is_dark: bool) -> AnyElement {
    let light = if is_dark {
        gpui::rgba(0x3a3936ff).into()
    } else {
        gpui::rgba(0xf4f4f6ff).into()
    };
    let dark = if is_dark {
        gpui::rgba(0x52504cff).into()
    } else {
        gpui::rgba(0xd4d4d8ff).into()
    };
    div()
        .w(px(size_px))
        .h(px(size_px))
        .overflow_hidden()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let cells = 4usize;
                    let cw = bounds.size.width / cells as f32;
                    let ch = bounds.size.height / cells as f32;
                    for r in 0..cells {
                        for c in 0..cells {
                            let col: Hsla = if (r + c) % 2 == 0 { light } else { dark };
                            window.paint_quad(fill(
                                Bounds {
                                    origin: point(
                                        bounds.origin.x + cw * c as f32,
                                        bounds.origin.y + ch * r as f32,
                                    ),
                                    size: size(cw, ch),
                                },
                                col,
                            ));
                        }
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Diagonal slash icon for "no stroke".
pub fn no_fill_icon(color: Hsla) -> AnyElement {
    glyph_box(12.0, move |bounds, window| {
        draw_stroke_poly(&[(2.5, 13.5), (13.5, 2.5)], false, 1.5, bounds, color, window);
    })
}

/// Fill style icon matching Image 3: Hachure (条纹), CrossHatch (网格), Solid (实心).
pub fn fill_style_icon(fs: FillStyle, color: Hsla) -> AnyElement {
    glyph_box(15.0, move |bounds, window| {
        let box_pts = [
            (3.6, 2.5),
            (12.4, 2.5),
            (13.5, 3.6),
            (13.5, 12.4),
            (12.4, 13.5),
            (3.6, 13.5),
            (2.5, 12.4),
            (2.5, 3.6),
        ];
        match fs {
            FillStyle::Hachure => {
                draw_stroke_poly(&box_pts, true, 1.35, bounds, color, window);
                draw_stroke_poly(&[(3.2, 8.0), (8.0, 3.2)], false, 1.2, bounds, color, window);
                draw_stroke_poly(&[(3.2, 12.6), (12.6, 3.2)], false, 1.2, bounds, color, window);
                draw_stroke_poly(&[(8.0, 12.8), (12.8, 8.0)], false, 1.2, bounds, color, window);
            }
            FillStyle::CrossHatch => {
                draw_stroke_poly(&box_pts, true, 1.35, bounds, color, window);
                draw_stroke_poly(&[(3.2, 8.2), (8.2, 3.2)], false, 1.1, bounds, color, window);
                draw_stroke_poly(&[(3.2, 12.6), (12.6, 3.2)], false, 1.1, bounds, color, window);
                draw_stroke_poly(&[(8.0, 12.8), (12.8, 8.0)], false, 1.1, bounds, color, window);
                draw_stroke_poly(&[(7.8, 3.2), (12.8, 8.2)], false, 1.1, bounds, color, window);
                draw_stroke_poly(&[(3.2, 3.4), (12.6, 12.8)], false, 1.1, bounds, color, window);
                draw_stroke_poly(&[(3.2, 8.0), (8.0, 12.8)], false, 1.1, bounds, color, window);
            }
            FillStyle::Solid => {
                draw_fill_poly(&box_pts, bounds, color, window);
            }
        }
    })
}

/// Edges / corner rounding icon matching Image 2 & Image 3 (Sharp vs Rounded).
pub fn corner_style_icon(cs: CornerStyle, color: Hsla) -> AnyElement {
    glyph_box(15.0, move |bounds, window| {
        match cs {
            CornerStyle::Sharp => {
                draw_stroke_poly(&[(3.0, 8.4), (3.0, 3.0), (8.4, 3.0)], false, 1.65, bounds, color, window);
            }
            CornerStyle::Rounded => {
                draw_stroke_poly(
                    &[
                        (3.0, 8.4),
                        (3.0, 5.8),
                        (3.5, 4.3),
                        (4.5, 3.4),
                        (5.8, 3.0),
                        (8.4, 3.0),
                    ],
                    false,
                    1.65,
                    bounds,
                    color,
                    window,
                );
            }
        }
        // Dotted remainder of square (matching Image 2)
        for &(x, y) in &[
            (10.8, 3.0),
            (13.0, 3.0),
            (13.0, 5.5),
            (13.0, 8.0),
            (13.0, 10.5),
            (13.0, 13.0),
            (10.5, 13.0),
            (8.0, 13.0),
            (5.5, 13.0),
            (3.0, 13.0),
            (3.0, 10.8),
        ] {
            draw_dot(x, y, 0.72, bounds, color, window);
        }
    })
}

/// Text alignment icon (0 = Left, 1 = Center, 2 = Right).
pub fn align_icon(kind: usize, color: Hsla) -> AnyElement {
    glyph_box(14.0, move |bounds, window| {
        let lines: &[(f32, f32, f32)] = match kind {
            0 => &[(2.0, 14.0, 4.0), (2.0, 10.5, 8.0), (2.0, 13.0, 12.0)],
            1 => &[(2.0, 14.0, 4.0), (3.8, 12.2, 8.0), (2.5, 13.5, 12.0)],
            _ => &[(2.0, 14.0, 4.0), (5.5, 14.0, 8.0), (3.0, 14.0, 12.0)],
        };
        for &(x0, x1, y) in lines {
            draw_stroke_poly(&[(x0, y), (x1, y)], false, 1.5, bounds, color, window);
        }
    })
}

/// Sloppiness / roughness level icon matching Image 3 (0 = clean, 1 = artist, 2 = cartoonist).
pub fn roughness_icon(level: usize, color: Hsla) -> AnyElement {
    glyph_box(15.0, move |bounds, window| match level {
        0 => {
            draw_stroke_poly(&[(2.4, 9.6), (7.6, 6.4), (10.4, 8.2), (13.6, 6.4)], false, 1.5, bounds, color, window);
        }
        1 => {
            draw_stroke_poly(&[(2.2, 9.8), (6.6, 5.8), (9.0, 9.2), (13.6, 5.8)], false, 1.4, bounds, color, window);
            draw_stroke_poly(&[(2.6, 10.6), (7.2, 6.8), (9.6, 10.0), (13.8, 6.8)], false, 1.0, bounds, color.alpha(0.75), window);
        }
        _ => {
            draw_stroke_poly(&[(2.0, 10.0), (5.6, 4.8), (8.2, 10.6), (11.4, 5.0), (14.0, 9.4)], false, 1.4, bounds, color, window);
            draw_stroke_poly(&[(2.4, 11.2), (6.2, 6.0), (8.8, 11.4), (12.0, 6.2), (14.2, 10.4)], false, 1.0, bounds, color.alpha(0.75), window);
        }
    })
}

/// Stroke width preview bar icon.
pub fn stroke_width_icon(thickness_px: f32, color: Hsla) -> AnyElement {
    glyph_box(15.0, move |bounds, window| {
        draw_stroke_poly(
            &[(2.8, 8.0), (13.2, 8.0)],
            false,
            thickness_px.max(1.2),
            bounds,
            color,
            window,
        );
    })
}

/// Stroke style icon: Solid, Dashed, Dotted (matching Image 3).
pub fn stroke_style_icon(style: StrokeStyle, color: Hsla) -> AnyElement {
    glyph_box(15.0, move |bounds, window| match style {
        StrokeStyle::Solid => {
            draw_stroke_poly(&[(2.0, 8.0), (14.0, 8.0)], false, 1.5, bounds, color, window);
        }
        StrokeStyle::Dashed => {
            draw_stroke_poly(&[(1.8, 8.0), (5.0, 8.0)], false, 1.5, bounds, color, window);
            draw_stroke_poly(&[(6.6, 8.0), (9.8, 8.0)], false, 1.5, bounds, color, window);
            draw_stroke_poly(&[(11.4, 8.0), (14.2, 8.0)], false, 1.5, bounds, color, window);
        }
        StrokeStyle::Dotted => {
            for x in [2.6, 5.3, 8.0, 10.7, 13.4] {
                draw_dot(x, 8.0, 0.85, bounds, color, window);
            }
        }
    })
}

/// Straight polyline vs smooth curve icon.
pub fn line_type_icon(curved: bool, color: Hsla) -> AnyElement {
    glyph_box(15.0, move |bounds, window| {
        if curved {
            let pts: Vec<(f32, f32)> = (0..=12)
                .map(|i| {
                    let t = i as f32 / 12.0;
                    let x = 2.0 + 12.0 * t;
                    let y = 8.0 - 4.2 * (t * std::f32::consts::TAU).sin();
                    (x, y)
                })
                .collect();
            draw_stroke_poly(&pts, false, 1.45, bounds, color, window);
        } else {
            draw_stroke_poly(
                &[(2.0, 11.5), (7.5, 4.5), (14.0, 10.5)],
                false,
                1.45,
                bounds,
                color,
                window,
            );
        }
    })
}

/// Layer ordering icons matching Image 3: 0 = Send to back, 1 = Send backward, 2 = Bring forward, 3 = Bring to front.
pub fn layer_icon(kind: usize, color: Hsla) -> AnyElement {
    glyph_box(15.0, move |bounds, window| match kind {
        0 => {
            // Send to back (arrow down to bar)
            draw_stroke_poly(&[(8.0, 2.5), (8.0, 10.5)], false, 1.4, bounds, color, window);
            draw_stroke_poly(&[(5.0, 7.6), (8.0, 10.6), (11.0, 7.6)], false, 1.4, bounds, color, window);
            draw_stroke_poly(&[(3.5, 13.2), (12.5, 13.2)], false, 1.45, bounds, color, window);
        }
        1 => {
            // Send backward (arrow down)
            draw_stroke_poly(&[(8.0, 3.0), (8.0, 12.8)], false, 1.4, bounds, color, window);
            draw_stroke_poly(&[(4.8, 9.6), (8.0, 12.8), (11.2, 9.6)], false, 1.4, bounds, color, window);
        }
        2 => {
            // Bring forward (arrow up)
            draw_stroke_poly(&[(8.0, 13.0), (8.0, 3.2)], false, 1.4, bounds, color, window);
            draw_stroke_poly(&[(4.8, 6.4), (8.0, 3.2), (11.2, 6.4)], false, 1.4, bounds, color, window);
        }
        _ => {
            // Bring to front (arrow up to bar)
            draw_stroke_poly(&[(3.5, 2.8), (12.5, 2.8)], false, 1.45, bounds, color, window);
            draw_stroke_poly(&[(8.0, 13.5), (8.0, 5.5)], false, 1.4, bounds, color, window);
            draw_stroke_poly(&[(5.0, 8.4), (8.0, 5.4), (11.0, 8.4)], false, 1.4, bounds, color, window);
        }
    })
}

/// Action icons matching Image 3: 0 = Duplicate, 1 = Delete, 2 = Link.
pub fn action_icon(kind: usize, color: Hsla) -> AnyElement {
    glyph_box(15.0, move |bounds, window| match kind {
        0 => {
            // Duplicate (two overlapping rounded squares)
            draw_stroke_poly(
                &[(6.0, 5.6), (13.0, 5.6), (13.0, 13.0), (6.0, 13.0)],
                true,
                1.35,
                bounds,
                color,
                window,
            );
            draw_stroke_poly(
                &[(6.0, 10.4), (3.0, 10.4), (3.0, 3.0), (10.4, 3.0), (10.4, 5.6)],
                false,
                1.35,
                bounds,
                color,
                window,
            );
        }
        1 => {
            // Trash can
            draw_stroke_poly(&[(3.0, 4.8), (13.0, 4.8)], false, 1.35, bounds, color, window);
            draw_stroke_poly(&[(6.2, 4.8), (6.6, 2.8), (9.4, 2.8), (9.8, 4.8)], false, 1.3, bounds, color, window);
            draw_stroke_poly(
                &[(4.2, 4.8), (4.8, 13.2), (11.2, 13.2), (11.8, 4.8)],
                false,
                1.35,
                bounds,
                color,
                window,
            );
            draw_stroke_poly(&[(6.8, 7.2), (6.8, 11.0)], false, 1.2, bounds, color, window);
            draw_stroke_poly(&[(9.2, 7.2), (9.2, 11.0)], false, 1.2, bounds, color, window);
        }
        _ => {
            // Chain link
            draw_stroke_poly(
                &[(6.6, 9.4), (4.6, 11.4), (3.2, 11.4), (2.6, 10.4), (2.6, 9.2), (4.8, 7.0), (6.6, 7.0)],
                false,
                1.4,
                bounds,
                color,
                window,
            );
            draw_stroke_poly(
                &[(9.4, 6.6), (11.4, 4.6), (12.8, 4.6), (13.4, 5.6), (13.4, 6.8), (11.2, 9.0), (9.4, 9.0)],
                false,
                1.4,
                bounds,
                color,
                window,
            );
            draw_stroke_poly(&[(6.0, 10.0), (10.0, 6.0)], false, 1.4, bounds, color, window);
        }
    })
}

pub fn lock_icon(locked: bool, color: Hsla) -> AnyElement {
    glyph_box(15.0, move |bounds, window| {
        draw_stroke_poly(
            &[(3.5, 7.4), (12.5, 7.4), (12.5, 13.5), (3.5, 13.5)],
            true,
            1.35,
            bounds,
            color,
            window,
        );
        draw_dot(8.0, 10.4, 0.9, bounds, color, window);
        if locked {
            draw_stroke_poly(
                &[(5.4, 7.4), (5.4, 4.6), (6.6, 3.0), (9.4, 3.0), (10.6, 4.6), (10.6, 7.4)],
                false,
                1.35,
                bounds,
                color,
                window,
            );
        } else {
            draw_stroke_poly(
                &[(5.4, 7.4), (5.4, 4.4), (6.8, 2.8), (9.6, 2.8), (11.2, 4.4)],
                false,
                1.35,
                bounds,
                color,
                window,
            );
        }
    })
}
