//! Converts scene elements into GPUI paths with rough.js hand-drawn rendering (roughr / rough_piet).

use gpui::{
    Background, FillOptions, FillRule, Hsla, Path, PathBuilder, PathStyle, Pixels, Point, px,
};
use kurbo::Shape as _;
use rough_piet::KurboGenerator;
use roughr::Srgba;
use roughr::core::{FillStyle, LineCap, LineJoin, OpSetType, Options};

use crate::camera::Camera;
use crate::scene::{
    CornerStyle, Element, ElementKind, ElementStyle, FillStyle as SceneFillStyle, LineType,
    StrokeStyle, WBounds, WPoint, curve_samples, diamond_polygon,
};

#[derive(Clone)]
pub struct ReadyPath {
    pub path: Path,
    pub color: Background,
}

#[derive(Debug)]
pub struct RoughOpSet {
    pub op_set_type: OpSetType,
    pub ops: kurbo::BezPath,
    pub paint: Option<PaintOverride>,
}

#[derive(Debug, Clone, Copy)]
pub struct PaintOverride {
    pub color: Option<Hsla>,
    pub width: Option<f64>,
}

fn sets_of(drawable: &rough_piet::KurboDrawable<f64>) -> Vec<RoughOpSet> {
    drawable
        .sets
        .iter()
        .map(|s| RoughOpSet {
            op_set_type: s.op_set_type.clone(),
            ops: s.ops.clone(),
            paint: None,
        })
        .collect()
}

/// All but the last Catmull-Rom segment are stable when a sample arrives.
/// Dry-brush runs are ranges into the same samples as their undercoat.
#[derive(Debug, Default, PartialEq)]
pub struct SampledStroke {
    passes: Vec<Vec<WPoint>>,
    dry: Vec<std::ops::Range<usize>>,
    knots: usize,
}

impl SampledStroke {
    pub fn update(&mut self, points: &[WPoint], style: &ElementStyle, seed: u64, origin_x: f64) {
        const STEPS: usize = 12;
        let first = self.knots.saturating_sub(2);
        let context = first.saturating_sub(1);
        let samples = curve_samples(&points[context..], STEPS);
        let roughness = style.roughness.clamp(0., 3.) as f64;
        let count = if roughness >= 2. { 2 } else { 1 };
        self.passes.resize_with(count, Vec::new);
        for (pass, dst) in self.passes.iter_mut().enumerate() {
            dst.truncate(first * STEPS);
            let shift = pass as f64 * roughness;
            let amp = roughness * 3.;
            dst.extend(samples[(first-context)*STEPS..].iter().map(|p| {
                if roughness < 0.01 { return *p; }
                let phase = (p.x + origin_x) * 0.05 + seed as f64 * 0.1 + pass as f64 * 1.7;
                WPoint::new(p.x + (amp * phase.sin() + shift),
                    p.y + (amp * (phase * 1.3 + 1.5).cos() + shift))
            }));
        }
        if style.brush == Some(crate::scene::Brush::DryBrush) {
            let density = style.dry_density.map_or(6. / 9., |v| v.clamp(0.05, 0.95));
            let start = if self.knots == 0 { 0 } else { (self.knots - 1) * STEPS + 1 };
            for i in start..self.passes[0].len() {
                if i == 0 || (i.wrapping_add(seed as usize) % 9) as f64 / 9. < density {
                    if let Some(run) = self.dry.last_mut() && run.end == i {
                        run.end += 1;
                    } else {
                        self.dry.push(i..i+1);
                    }
                }
            }
        }
        self.knots = points.len();
    }

    pub(crate) fn runs(&self, style: &ElementStyle) -> impl Iterator<Item = SampledPass<'_>> {
        let paint = |alpha, width: f64| Some(PaintOverride {
            color: Some(color_u32(style.stroke, style.opacity * alpha)),
            width: Some(width),
        });
        let base = match style.brush {
            Some(crate::scene::Brush::Pencil) => paint(0.6, (style.stroke_width * 0.3).max(0.5)),
            Some(crate::scene::Brush::DryBrush) => paint(0.45, (style.stroke_width * 0.22).max(0.4)),
            _ => None,
        };
        let dry = paint(0.85, (style.dry_width.map_or(0.5, |v| v.clamp(0.2, 2.)) * style.stroke_width).max(0.6));
        self.passes.iter().flat_map(move |points| {
            std::iter::once(SampledPass { points, paint: base }).chain(
                self.dry.iter().filter(|r| r.len() > 1)
                    .map(move |r| SampledPass { points: &points[r.clone()], paint: dry }))
        })
    }
}

#[derive(Debug)]
pub enum WorldGeom {
    Empty,
    Rough(Vec<RoughOpSet>),
    Sampled(SampledStroke),
    Outline(Vec<WPoint>),
}

#[derive(Debug)]
pub(crate) struct SampledPass<'a> {
    pub points: &'a [WPoint],
    pub paint: Option<PaintOverride>,
}

pub fn color_u32(rgb: u32, opacity: f32) -> Hsla {
    let r = ((rgb >> 16) & 0xff) as f32 / 255.0;
    let g = ((rgb >> 8) & 0xff) as f32 / 255.0;
    let b = (rgb & 0xff) as f32 / 255.0;
    gpui::Rgba {
        r,
        g,
        b,
        a: opacity.clamp(0.0, 1.0),
    }
    .into()
}

fn srgba(rgb: u32, opacity: f32) -> Srgba {
    Srgba::new(
        ((rgb >> 16) & 0xff) as f32 / 255.0,
        ((rgb >> 8) & 0xff) as f32 / 255.0,
        (rgb & 0xff) as f32 / 255.0,
        opacity,
    )
}

fn to_euclid(p: WPoint) -> euclid::default::Point2D<f64> {
    euclid::default::Point2D::new(p.x, p.y)
}

fn options_for(style: &ElementStyle, seed: u64, is_freedraw: bool) -> Options {
    let mut options = Options::default();
    let roughness = style.roughness.clamp(0.0, 3.0);
    options.roughness = Some(roughness);
    options.seed = Some(seed);
    options.stroke = Some(srgba(style.stroke, style.opacity));
    options.stroke_width = Some(style.stroke_width as f32);
    options.disable_multi_stroke = Some(roughness <= 0.01);
    options.line_cap = Some(LineCap::Round);
    options.line_join = Some(LineJoin::Round);
    if is_freedraw {
        options.preserve_vertices = Some(true);
        options.max_randomness_offset = Some(0.6);
        options.bowing = Some(0.0);
    }
    if let Some(bg) = style.background {
        options.fill = Some(srgba(bg, style.opacity));
        match style.fill_style {
            SceneFillStyle::Solid => {
                options.fill_style = Some(FillStyle::Solid);
            }
            SceneFillStyle::Hachure => {
                let (gap, weight) = fill_params(style);
                options.fill_style = Some(FillStyle::Hachure);
                options.fill_weight = Some(weight);
                options.hachure_gap = Some(gap);
                if let Some(angle) = style.hachure_angle {
                    options.set_hachure_angle(Some(angle as f32));
                }
                options.disable_multi_stroke_fill = Some(true);
            }
            SceneFillStyle::CrossHatch => {
                let (gap, weight) = fill_params(style);
                options.fill_style = Some(FillStyle::CrossHatch);
                options.fill_weight = Some(weight);
                options.hachure_gap = Some(gap);
                if let Some(angle) = style.hachure_angle {
                    options.set_hachure_angle(Some(angle as f32));
                }
                options.disable_multi_stroke_fill = Some(true);
            }
        }
    }
    options
}

fn fill_params(style: &ElementStyle) -> (f32, f32) {
    let sw = style.stroke_width as f32;
    let (gap, weight) = match style.fill_style {
        SceneFillStyle::Hachure => ((sw * 4.0).max(5.0), (sw * 0.5).max(0.75)),
        SceneFillStyle::CrossHatch => ((sw * 4.5).max(6.0), (sw * 0.5).max(0.7)),
        SceneFillStyle::Solid => (0.0, 0.0),
    };
    (
        style.hachure_gap.map_or(gap, |v| v as f32),
        style.fill_weight.map_or(weight, |v| v as f32),
    )
}

fn adaptive_corner_radius(b: &WBounds) -> f64 {
    (b.w.min(b.h) * 0.25).min(32.0).max(0.0)
}

fn rounded_rect_bez(b: &WBounds) -> kurbo::BezPath {
    let r = adaptive_corner_radius(b);
    kurbo::RoundedRect::new(b.x, b.y, b.right(), b.bottom(), r).to_path(0.1)
}

fn rounded_diamond_bez(b: &WBounds) -> kurbo::BezPath {
    let pts = diamond_polygon(b);
    let r = (b.w.min(b.h) * 0.14).min(24.0);
    let mut bez = kurbo::BezPath::new();
    let n = pts.len();
    for i in 0..n {
        let prev = pts[(i + n - 1) % n];
        let curr = pts[i];
        let next = pts[(i + 1) % n];
        let d_in = curr.distance(prev).max(1e-6);
        let d_out = curr.distance(next).max(1e-6);
        let t_in = (r / d_in).min(0.25);
        let t_out = (r / d_out).min(0.25);
        let p_in = WPoint::new(
            curr.x + (prev.x - curr.x) * t_in,
            curr.y + (prev.y - curr.y) * t_in,
        );
        let p_out = WPoint::new(
            curr.x + (next.x - curr.x) * t_out,
            curr.y + (next.y - curr.y) * t_out,
        );
        if i == 0 {
            bez.move_to(kurbo::Point::new(p_in.x, p_in.y));
        } else {
            bez.line_to(kurbo::Point::new(p_in.x, p_in.y));
        }
        bez.quad_to(
            kurbo::Point::new(curr.x, curr.y),
            kurbo::Point::new(p_out.x, p_out.y),
        );
    }
    bez.close_path();
    bez
}

fn rounded_polyline_bez(points: &[WPoint]) -> kurbo::BezPath {
    let mut bez = kurbo::BezPath::new();
    if points.is_empty() {
        return bez;
    }
    bez.move_to(kurbo::Point::new(points[0].x, points[0].y));
    if points.len() == 2 {
        bez.line_to(kurbo::Point::new(points[1].x, points[1].y));
        return bez;
    }
    for i in 1..points.len() - 1 {
        let prev = points[i - 1];
        let curr = points[i];
        let next = points[i + 1];
        let d_in = curr.distance(prev).max(1e-6);
        let d_out = curr.distance(next).max(1e-6);
        let r = 16.0_f64.min(d_in * 0.35).min(d_out * 0.35);
        let p_in = WPoint::new(
            curr.x + (prev.x - curr.x) * (r / d_in),
            curr.y + (prev.y - curr.y) * (r / d_in),
        );
        let p_out = WPoint::new(
            curr.x + (next.x - curr.x) * (r / d_out),
            curr.y + (next.y - curr.y) * (r / d_out),
        );
        bez.line_to(kurbo::Point::new(p_in.x, p_in.y));
        bez.quad_to(
            kurbo::Point::new(curr.x, curr.y),
            kurbo::Point::new(p_out.x, p_out.y),
        );
    }
    let last = *points.last().unwrap();
    bez.line_to(kurbo::Point::new(last.x, last.y));
    bez
}

fn shadow_transform(
    bez: &kurbo::BezPath,
    center: WPoint,
    dx: f64,
    dy: f64,
    k: f64,
) -> kurbo::BezPath {
    bez.iter()
        .map(|el| match el {
            kurbo::PathEl::MoveTo(p) => kurbo::PathEl::MoveTo(kurbo::Point::new(
                center.x + (p.x - center.x) * k + dx,
                center.y + (p.y - center.y) * k + dy,
            )),
            kurbo::PathEl::LineTo(p) => kurbo::PathEl::LineTo(kurbo::Point::new(
                center.x + (p.x - center.x) * k + dx,
                center.y + (p.y - center.y) * k + dy,
            )),
            kurbo::PathEl::QuadTo(c, p) => kurbo::PathEl::QuadTo(
                kurbo::Point::new(
                    center.x + (c.x - center.x) * k + dx,
                    center.y + (c.y - center.y) * k + dy,
                ),
                kurbo::Point::new(
                    center.x + (p.x - center.x) * k + dx,
                    center.y + (p.y - center.y) * k + dy,
                ),
            ),
            kurbo::PathEl::CurveTo(c1, c2, p) => kurbo::PathEl::CurveTo(
                kurbo::Point::new(
                    center.x + (c1.x - center.x) * k + dx,
                    center.y + (c1.y - center.y) * k + dy,
                ),
                kurbo::Point::new(
                    center.x + (c2.x - center.x) * k + dx,
                    center.y + (c2.y - center.y) * k + dy,
                ),
                kurbo::Point::new(
                    center.x + (p.x - center.x) * k + dx,
                    center.y + (p.y - center.y) * k + dy,
                ),
            ),
            other => other,
        })
        .collect()
}

fn closed_catmull_rom_bez(pts: &[WPoint]) -> kurbo::BezPath {
    let n = pts.len();
    let mut bez = kurbo::BezPath::new();
    let at = |i: usize| {
        let p = pts[i % n];
        kurbo::Point::new(p.x, p.y)
    };
    bez.move_to(at(0));
    for i in 0..n {
        let p0 = at((i + n - 1) % n);
        let p1 = at(i);
        let p2 = at((i + 1) % n);
        let p3 = at((i + 2) % n);
        let c1 = kurbo::Point::new(p1.x + (p2.x - p0.x) / 6.0, p1.y + (p2.y - p0.y) / 6.0);
        let c2 = kurbo::Point::new(p2.x - (p3.x - p1.x) / 6.0, p2.y - (p3.y - p1.y) / 6.0);
        bez.curve_to(c1, c2, p2);
    }
    bez.close_path();
    bez
}

fn append_bez_path(
    builder: &mut PathBuilder,
    bez: &kurbo::BezPath,
    camera: &Camera,
    origin: Point<Pixels>,
) {
    let tol = (0.6 / camera.zoom).clamp(0.05, 1.0);
    kurbo::flatten(bez.elements().iter().copied(), tol, |el| match el {
        kurbo::PathEl::MoveTo(p) => {
            builder.move_to(camera.world_to_screen(WPoint::new(p.x, p.y), origin))
        }
        kurbo::PathEl::LineTo(p) => {
            builder.line_to(camera.world_to_screen(WPoint::new(p.x, p.y), origin))
        }
        kurbo::PathEl::ClosePath => builder.close(),
        _ => {}
    });
}

pub fn ops_for_element(
    el: &Element,
    camera: &Camera,
    canvas_origin: Point<Pixels>,
) -> Vec<ReadyPath> {
    paint_world_geom_with_opacity(&world_geometry(el), el, camera, canvas_origin, 1.0)
}

pub fn paint_world_geom(
    geom: &WorldGeom,
    el: &Element,
    camera: &Camera,
    canvas_origin: Point<Pixels>,
) -> Vec<ReadyPath> {
    paint_world_geom_with_opacity(geom, el, camera, canvas_origin, 1.0)
}

fn rough_shape(
    style: &ElementStyle,
    seed: u64,
    bounds: WBounds,
    draw: impl Fn(&KurboGenerator) -> rough_piet::KurboDrawable<f64>,
) -> WorldGeom {
    let fill_on = style.background.is_some();
    let sw = style.stroke_width as f32;
    let center = bounds.center();

    let generator = KurboGenerator::new(options_for(style, seed, false));
    let mut sets = sets_of(&draw(&generator));

    if let Some(sh) = &style.shadow {
        for (mult, alpha) in [(0.5, 0.09), (1.0, 0.13)] {
            let mut o = options_for(style, seed.wrapping_add(61), false);
            o.fill = Some(srgba(0x1e1e1e, alpha));
            o.fill_style = Some(FillStyle::Hachure);
            o.stroke = None;
            o.roughness = Some(0.0);
            o.bowing = Some(0.0);
            o.fill_weight = Some((sw * 0.8).max(0.7));
            o.hachure_gap = Some((sw * 1.1).max(1.0));
            let gen_sh = KurboGenerator::new(o);
            let mut sh_sets = sets_of(&draw(&gen_sh));
            let k = 1.0 - 0.06 * mult;
            for s in &mut sh_sets {
                s.ops =
                    shadow_transform(&s.ops, center, sh.dx * mult as f64, sh.dy * mult as f64, k);
                s.paint = Some(PaintOverride {
                    color: Some(color_u32(0x1e1e1e, alpha)),
                    width: Some((sw * 0.8).max(0.7) as f64),
                });
            }
            sets.splice(0..0, sh_sets);
        }
    }

    if fill_on {
        let (_, weight) = fill_params(style);
        let is_solid = style.fill_style == SceneFillStyle::Solid;
        for set in &mut sets {
            if set.op_set_type == OpSetType::FillSketch && (!is_solid || set.paint.is_none()) {
                set.paint = Some(PaintOverride {
                    color: None,
                    width: Some(weight as f64),
                });
            }
        }
    }
    WorldGeom::Rough(sets)
}

pub fn world_geometry(el: &Element) -> WorldGeom {
    let style = &el.style;
    let b = &WBounds::new(0., 0., el.bounds.w, el.bounds.h);
    match &el.kind {
        ElementKind::Image { .. }
        | ElementKind::Text { .. }
        | ElementKind::NoteCard { .. }
        | ElementKind::LinkCard { .. } => WorldGeom::Empty,
        ElementKind::Rectangle => {
            if b.w < 0.01 || b.h < 0.01 {
                return WorldGeom::Empty;
            }
            if style.corner_style == CornerStyle::Rounded {
                let bez = rounded_rect_bez(b);
                rough_shape(style, el.seed, *b, |g| g.bez_path(bez.clone()))
            } else {
                rough_shape(style, el.seed, *b, |g| g.rectangle(b.x, b.y, b.w, b.h))
            }
        }
        ElementKind::Ellipse => {
            if b.w < 0.01 || b.h < 0.01 {
                return WorldGeom::Empty;
            }
            let center = b.center();
            rough_shape(style, el.seed, *b, |g| {
                g.ellipse(center.x, center.y, b.w, b.h)
            })
        }
        ElementKind::Diamond => {
            if b.w < 0.01 || b.h < 0.01 {
                return WorldGeom::Empty;
            }
            if style.corner_style == CornerStyle::Rounded {
                let bez = rounded_diamond_bez(b);
                rough_shape(style, el.seed, *b, |g| g.bez_path(bez.clone()))
            } else {
                let points: Vec<_> = diamond_polygon(b).iter().map(|p| to_euclid(*p)).collect();
                rough_shape(style, el.seed, *b, |g: &KurboGenerator| g.polygon(&points))
            }
        }
        ElementKind::Polygon { smooth, points } => {
            if points.len() < 3 {
                return WorldGeom::Empty;
            }
            let pts: Vec<_> = points.iter().map(|p| to_euclid(*p)).collect();
            if *smooth {
                let bez = closed_catmull_rom_bez(&points);
                rough_shape(style, el.seed, *b, |g| g.bez_path(bez.clone()))
            } else {
                rough_shape(style, el.seed, *b, |g: &KurboGenerator| g.polygon(&pts))
            }
        }
        ElementKind::Freedraw { points, .. } if !el.ink_widths().is_empty() && style.brush.is_none() => {
            if points.is_empty() { return WorldGeom::Empty; }
            if points.len() < 2 {
                return dot_geometry(el, &points);
            }
            let widths: Vec<f64> = el
                .ink_widths()
                .iter()
                .map(|ratio| style.stroke_width * ratio)
                .collect();
            WorldGeom::Outline(crate::ink::ribbon_outline(&points, &widths))
        }
        ElementKind::Line { points, .. } | ElementKind::Arrow { points, .. } | ElementKind::Freedraw { points, .. } => {
            if points.len() == 1 {
                return dot_geometry(el, &points);
            }
            if points.len() < 2 {
                return WorldGeom::Empty;
            }
            let is_freedraw = matches!(el.kind, ElementKind::Freedraw { .. });
            let curved = !is_freedraw && style.line_type == LineType::Curved;

            if is_freedraw {
                let mut sampled = SampledStroke::default();
                sampled.update(points, style, el.seed, el.bounds.x);
                WorldGeom::Sampled(sampled)
            } else {
                let generator = KurboGenerator::new(options_for(style, el.seed, false));
                let euclid_points: Vec<_> = points.iter().map(|p| to_euclid(*p)).collect();
                let mut sets = if curved {
                    sets_of(&generator.curve(&euclid_points))
                } else if style.corner_style == CornerStyle::Rounded && points.len() >= 3 {
                    let bez = rounded_polyline_bez(&points);
                    sets_of(&generator.bez_path(bez))
                } else {
                    sets_of(&generator.linear_path(&euclid_points, false))
                };
                if let ElementKind::Arrow {
                    end_arrowhead,
                    start_arrowhead,
                    ..
                } = &el.kind
                {
                    let head_len = (16.0 + style.stroke_width * 3.0).max(20.0);
                    if *end_arrowhead && points.len() >= 2 {
                        push_arrowhead(&generator, &points, points.len() - 1, head_len, &mut sets);
                    }
                    if *start_arrowhead && points.len() >= 2 {
                        push_arrowhead(&generator, &points, 0, head_len, &mut sets);
                    }
                }
                WorldGeom::Rough(sets)
            }
        }
    }
}

fn dot_geometry(el: &Element, points: &[WPoint]) -> WorldGeom {
    let ratio = el.ink_widths().first().copied().unwrap_or(1.0);
    let diameter = (el.style.stroke_width * ratio).max(0.5);
    WorldGeom::Outline(crate::ink::dot_outline(points[0], diameter))
}

pub fn paint_world_geom_with_opacity(
    geom: &WorldGeom,
    el: &Element,
    camera: &Camera,
    canvas_origin: Point<Pixels>,
    opacity_scale: f32,
) -> Vec<ReadyPath> {
    paint_colored(geom, el, camera, canvas_origin, opacity_scale, el.style.stroke)
}

pub fn paint_colored(
    geom: &WorldGeom, el: &Element, camera: &Camera, canvas_origin: Point<Pixels>,
    opacity_scale: f32, stroke: u32,
) -> Vec<ReadyPath> {
    let camera = &Camera { x: camera.x - el.bounds.x, y: camera.y - el.bounds.y, zoom: camera.zoom };
    let style = &el.style;
    let mut out: Vec<ReadyPath> = Vec::new();
    let eff_opacity = (style.opacity * opacity_scale).clamp(0.0, 1.0);

    let stroke_color = color_u32(stroke, eff_opacity);
    let fill_color: Background = match style.background {
        Some(c) => color_u32(c, eff_opacity).into(),
        None => stroke_color.into(),
    };

    let stroke_width_px = camera.scale(style.stroke_width).max(px(0.5));
    let fill_weight_px = camera.scale(style.stroke_width * 0.5).max(px(0.5));
    let stroke_visible = !style.stroke_none;

    match geom {
        WorldGeom::Empty => {}
        WorldGeom::Rough(sets) => {
            for set in sets {
                match set.op_set_type {
                    OpSetType::FillPath => {
                        let mut builder =
                            PathBuilder::fill().with_style(PathStyle::Fill(FillOptions {
                                fill_rule: FillRule::NonZero,
                            }));
                        append_bez_path(&mut builder, &set.ops, camera, canvas_origin);
                        if let Ok(path) = builder.build() {
                            let color: Background = set
                                .paint
                                .as_ref()
                                .and_then(|p| p.color)
                                .map(|c| c.alpha(c.a * opacity_scale).into())
                                .unwrap_or(fill_color);
                            out.push(ReadyPath { path, color });
                        }
                    }
                    OpSetType::FillSketch => {
                        let mut width_px = fill_weight_px;
                        let mut color = fill_color;
                        if let Some(p) = &set.paint {
                            if let Some(w) = p.width {
                                width_px = camera.scale(w).max(px(0.5));
                            }
                            if let Some(c) = p.color {
                                color = c.alpha(c.a * opacity_scale).into();
                            }
                        }
                        let mut builder = PathBuilder::stroke(width_px);
                        append_bez_path(&mut builder, &set.ops, camera, canvas_origin);
                        if let Ok(path) = builder.build() {
                            out.push(ReadyPath { path, color });
                        }
                    }
                    OpSetType::Path => {
                        if !stroke_visible {
                            continue;
                        }
                        let mut width_px = stroke_width_px;
                        let mut color = stroke_color;
                        if let Some(p) = &set.paint {
                            if let Some(w) = p.width {
                                width_px = camera.scale(w).max(px(0.5));
                            }
                            if let Some(c) = p.color {
                                color = c.alpha(c.a * opacity_scale);
                            }
                        }
                        let mut builder = PathBuilder::stroke(width_px);
                        match style.stroke_style {
                            StrokeStyle::Solid => {}
                            StrokeStyle::Dashed => {
                                let dash = camera.scale(12.0).max(px(2.0));
                                let gap = camera.scale(8.0).max(px(2.0));
                                builder = builder.dash_array(&[dash, gap]);
                            }
                            StrokeStyle::Dotted => {
                                let dot = camera.scale(style.stroke_width.max(1.5)).max(px(1.5));
                                let gap = camera
                                    .scale((style.stroke_width * 2.5).max(5.0))
                                    .max(px(3.0));
                                builder = builder.dash_array(&[dot, gap]);
                            }
                        }
                        append_bez_path(&mut builder, &set.ops, camera, canvas_origin);
                        if let Ok(path) = builder.build() {
                            out.push(ReadyPath {
                                path,
                                color: color.into(),
                            });
                        }
                    }
                }
            }
        }
        WorldGeom::Sampled(passes) => {
            if !stroke_visible {
                return out;
            }
            let mut passes = passes.runs(style).peekable();
            while let Some(pass) = passes.next() {
                let Some(first) = pass.points.first() else {
                    continue;
                };
                let mut width_px = stroke_width_px;
                let mut color = stroke_color;
                if let Some(p) = &pass.paint {
                    if let Some(w) = p.width {
                        width_px = camera.scale(w).max(px(0.5));
                    }
                    if let Some(c) = p.color {
                        color = color_u32(stroke, c.a * opacity_scale);
                    }
                }
                let mut builder = PathBuilder::stroke(width_px);
                builder.move_to(camera.world_to_screen(*first, canvas_origin));
                for p in pass.points.iter().skip(1) {
                    builder.line_to(camera.world_to_screen(*p, canvas_origin));
                }
                // Overlapping translucent runs must composite separately, including the undercoat.
                if style.brush == Some(crate::scene::Brush::DryBrush) {
                    let margin = (f64::from(width_px) + 2.) / camera.zoom;
                    let mut covered = WBounds::from_points(&pass.points).inflate(margin, margin);
                    while let Some(next) = passes.peek() {
                        if next.paint.unwrap().width != pass.paint.unwrap().width
                            || next.paint.unwrap().color != pass.paint.unwrap().color {
                            break;
                        }
                        let b = WBounds::from_points(&next.points).inflate(margin, margin);
                        if covered.intersects(&b) { break; }
                        covered = covered.union(&b);
                        builder.move_to(camera.world_to_screen(next.points[0], canvas_origin));
                        for p in &next.points[1..] {
                            builder.line_to(camera.world_to_screen(*p, canvas_origin));
                        }
                        passes.next();
                    }
                }
                if let Ok(path) = builder.build() {
                    out.push(ReadyPath {
                        path,
                        color: color.into(),
                    });
                }
            }
        }
        WorldGeom::Outline(outline) => {
            if outline.len() < 2 || !stroke_visible {
                return out;
            }
            out.extend(paint_outline(outline.iter().copied(), camera, canvas_origin, stroke_color));
        }
    }

    out
}

pub fn paint_outline(points: impl Iterator<Item = WPoint>, camera: &Camera,
    origin: Point<Pixels>, color: Hsla) -> Option<ReadyPath> {
    // A ribbon is one closed polygon. Reserve its endpoints once and submit
    // directly through GPUI's lyon builder, without per-point SVG commands.
    let mut screen = points.map(|p| camera.world_to_screen(p, origin).into());
    let mut polygon = lyon_path::Path::builder();
    polygon.reserve(screen.size_hint().0 + 1, 0);
    polygon.begin(screen.next()?);
    for point in screen {
        polygon.line_to(point);
    }
    polygon.close();
    let builder = PathBuilder::from(polygon).with_style(PathStyle::Fill(FillOptions {
        fill_rule: FillRule::NonZero,
    }));
    builder.build().ok().map(|path| ReadyPath { path, color: color.into() })
}

fn push_arrowhead(
    generator: &KurboGenerator,
    points: &[WPoint],
    tip_index: usize,
    head_len: f64,
    out: &mut Vec<RoughOpSet>,
) {
    let tip = points[tip_index];
    let neighbor = if tip_index == 0 {
        points[1.min(points.len() - 1)]
    } else {
        points[tip_index - 1]
    };
    let dir = tip - neighbor;
    let len = (dir.x * dir.x + dir.y * dir.y).sqrt();
    if len < 1e-6 {
        return;
    }
    let ux = dir.x / len;
    let uy = dir.y / len;
    let angle = 30f64.to_radians();
    for sign in [1.0, -1.0] {
        let a = angle * sign;
        let (sin, cos) = a.sin_cos();
        let dx = ux * cos - uy * sin;
        let dy = ux * sin + uy * cos;
        let end = WPoint::new(tip.x - dx * head_len, tip.y - dy * head_len);
        out.extend(sets_of(&generator.line(tip.x, tip.y, end.x, end.y)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_dry_brush_matches_final_curves_and_gaps() {
        let style = ElementStyle { brush: Some(crate::Brush::DryBrush), roughness: 2., ..Default::default() };
        let p = [WPoint::new(1.,2.), WPoint::new(5.,8.), WPoint::new(9.,1.),
            WPoint::new(14.,3.), WPoint::new(12.,0.)];
        let mut live = SampledStroke::default();
        live.update(&p[..2], &style, 42, 0.);
        live.update(&p[..3], &style, 42, 0.);
        live.update(&p[..4], &style, 42, 0.);
        live.update(&p, &style, 42, 0.);
        let mut final_stroke = SampledStroke::default();
        final_stroke.update(&p, &style, 42, 0.);
        assert_eq!(live, final_stroke);
    }

    #[test]
    fn all_fill_and_corner_styles_generate_ops() {
        let camera = Camera::default();
        let origin = gpui::point(px(0.0), px(0.0));
        for fs in [
            SceneFillStyle::Hachure,
            SceneFillStyle::CrossHatch,
            SceneFillStyle::Solid,
        ] {
            for cs in [CornerStyle::Sharp, CornerStyle::Rounded] {
                for kind in [ElementKind::Rectangle, ElementKind::Diamond] {
                    let el = Element::new(
                        kind,
                        WBounds::new(0.0, 0.0, 120.0, 80.0),
                        ElementStyle {
                            background: Some(0xa5d8ff),
                            fill_style: fs,
                            corner_style: cs,
                            stroke_style: StrokeStyle::Dotted,
                            ..Default::default()
                        },
                    );
                    assert!(!ops_for_element(&el, &camera, origin).is_empty());
                }
            }
        }
    }
}
