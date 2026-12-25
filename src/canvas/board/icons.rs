//! Crisp vector glyphs drawn via GPUI `canvas()` for whiteboard tools and style controls.

use folio_canvas::ActiveTool;
use gpui::{AnyElement, Bounds, Hsla, PathBuilder, Pixels, canvas, point, px};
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
    glyph_box(15.0, move |bounds, window| {
        let sw = 1.45;
        match tool {
            ActiveTool::Select => {
                draw_stroke_poly(
                    &[(3.5, 2.2), (3.5, 13.2), (6.8, 10.2), (10.2, 13.8), (11.8, 12.6), (8.6, 9.2), (12.6, 8.8)],
                    true,
                    1.3,
                    bounds,
                    color,
                    window,
                );
            }
            ActiveTool::Rectangle => {
                draw_stroke_poly(
                    &[(2.5, 3.5), (13.5, 3.5), (13.5, 12.5), (2.5, 12.5)],
                    true,
                    sw,
                    bounds,
                    color,
                    window,
                );
            }
            ActiveTool::Diamond => {
                draw_stroke_poly(
                    &[(8.0, 2.0), (14.0, 8.0), (8.0, 14.0), (2.0, 8.0)],
                    true,
                    sw,
                    bounds,
                    color,
                    window,
                );
            }
            ActiveTool::Ellipse => {
                let mut pts = Vec::with_capacity(20);
                for i in 0..20 {
                    let a = std::f32::consts::TAU * i as f32 / 20.0;
                    pts.push((8.0 + 5.6 * a.cos(), 8.0 + 4.8 * a.sin()));
                }
                draw_stroke_poly(&pts, true, sw, bounds, color, window);
            }
            ActiveTool::Arrow => {
                draw_stroke_poly(&[(2.5, 13.2), (13.2, 2.8)], false, sw, bounds, color, window);
                draw_stroke_poly(&[(8.0, 2.8), (13.2, 2.8), (13.2, 8.0)], false, sw, bounds, color, window);
            }
            ActiveTool::Line => {
                draw_stroke_poly(&[(2.5, 13.0), (13.5, 3.0)], false, sw, bounds, color, window);
            }
            ActiveTool::Pen => {
                draw_stroke_poly(
                    &[(3.0, 13.2), (4.2, 9.6), (11.2, 2.6), (13.4, 4.8), (6.4, 11.8)],
                    true,
                    1.35,
                    bounds,
                    color,
                    window,
                );
                draw_stroke_poly(&[(9.6, 4.2), (11.8, 6.4)], false, 1.2, bounds, color, window);
            }
            ActiveTool::Text => {
                draw_stroke_poly(&[(3.2, 3.2), (12.8, 3.2)], false, 1.5, bounds, color, window);
                draw_stroke_poly(&[(8.0, 3.2), (8.0, 13.2)], false, 1.5, bounds, color, window);
                draw_stroke_poly(&[(5.8, 13.2), (10.2, 13.2)], false, 1.35, bounds, color, window);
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

/// Diagonal slash icon for "no stroke" / "no fill" swatches.
pub fn no_fill_icon(color: Hsla) -> AnyElement {
    glyph_box(12.0, move |bounds, window| {
        draw_stroke_poly(&[(2.5, 13.5), (13.5, 2.5)], false, 1.5, bounds, color, window);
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

/// Roughness level icon (0 = straight clean line, 1 = subtle wave, 2 = expressive zigzag).
pub fn roughness_icon(level: usize, color: Hsla) -> AnyElement {
    glyph_box(15.0, move |bounds, window| match level {
        0 => {
            draw_stroke_poly(&[(2.0, 8.0), (14.0, 8.0)], false, 1.5, bounds, color, window);
        }
        1 => {
            draw_stroke_poly(
                &[(1.8, 9.2), (4.8, 6.2), (8.0, 9.8), (11.2, 6.2), (14.2, 8.8)],
                false,
                1.45,
                bounds,
                color,
                window,
            );
        }
        _ => {
            draw_stroke_poly(
                &[(1.8, 10.5), (4.4, 4.0), (7.6, 12.0), (10.8, 4.0), (14.2, 10.5)],
                false,
                1.45,
                bounds,
                color,
                window,
            );
        }
    })
}

/// Stroke width preview bar icon.
pub fn stroke_width_icon(thickness_px: f32, color: Hsla) -> AnyElement {
    glyph_box(15.0, move |bounds, window| {
        draw_stroke_poly(
            &[(2.0, 8.0), (14.0, 8.0)],
            false,
            thickness_px.max(1.0),
            bounds,
            color,
            window,
        );
    })
}

/// Dashed vs solid line icon.
pub fn stroke_style_icon(dashed: bool, color: Hsla) -> AnyElement {
    glyph_box(15.0, move |bounds, window| {
        if dashed {
            draw_stroke_poly(&[(1.5, 8.0), (5.0, 8.0)], false, 1.5, bounds, color, window);
            draw_stroke_poly(&[(7.0, 8.0), (10.2, 8.0)], false, 1.5, bounds, color, window);
            draw_stroke_poly(&[(12.2, 8.0), (14.8, 8.0)], false, 1.5, bounds, color, window);
        } else {
            draw_stroke_poly(&[(1.5, 8.0), (14.5, 8.0)], false, 1.5, bounds, color, window);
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

pub fn lock_icon(locked: bool, color: Hsla) -> AnyElement {
    glyph_box(14.0, move |bounds, window| {
        // Lock body
        draw_stroke_poly(
            &[(3.5, 7.2), (12.5, 7.2), (12.5, 13.5), (3.5, 13.5)],
            true,
            1.35,
            bounds,
            color,
            window,
        );
        // Shackle
        if locked {
            draw_stroke_poly(
                &[(5.4, 7.2), (5.4, 4.6), (6.6, 3.0), (9.4, 3.0), (10.6, 4.6), (10.6, 7.2)],
                false,
                1.35,
                bounds,
                color,
                window,
            );
        } else {
            draw_stroke_poly(
                &[(5.4, 7.2), (5.4, 4.4), (6.8, 2.8), (9.6, 2.8), (11.2, 4.2)],
                false,
                1.35,
                bounds,
                color,
                window,
            );
        }
    })
}
