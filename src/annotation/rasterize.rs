//! Shared high-precision offscreen rasterizer for vector annotations.
//!
//! Uses `resvg::tiny_skia` (vector paths, strokes, fills, 16-step Gaussian bubble shadows)
//! paired with `iced::advanced::graphics::text::cosmic_text` (exact system font shaping &
//! antialiased CJK/Latin glyph rasterization) so that:
//! - Image Export (PNG / JPG / Image-only PDF)
//! - Printing (Windows GDI / macOS spooler via PDFium)
//! - PDF `Ctrl+S` Save (tagged ReadOnly+Locked Stamp appearance layer)
//! all render pixel-for-pixel identically to the live interactive canvas.

use std::collections::HashMap;

use iced::advanced::graphics::text as iced_graphics_text;
use iced::advanced::graphics::text::cosmic_text;
use iced::advanced::text as iced_text;
use iced::{Color, Point, Rectangle, Size};
use image::RgbImage;
use resvg::tiny_skia::{
    self, FillRule, LineCap, LineJoin, Paint, Path as SkiaPath, PathBuilder, Pixmap, Stroke,
    Transform,
};

use super::bubble::{
    BubbleMetrics, BubblePalette, BubbleSide, BubbleTail, LaidOutItem, layout_bubble,
};
use super::geometry::{PageTransform, VisPoint};
use super::model::{Annotation, Shape, TextKind, layout_text_paragraphs, rgba_with_opacity};

/// Magic Bezier constant `(4/3) * tan(pi/8)` for quarter-circle corner arcs.
const KAPPA: f32 = 0.552_284_8;
/// Default DPI for PDF Stamp appearance bitmaps (3x PDF points = crisp on 4K/Retina & print).
pub const STAMP_DPI: f32 = 216.0;
/// Maximum pixel dimension for a single page's tight-bounds Stamp appearance bitmap.
const MAX_STAMP_SIDE_PX: f32 = 4096.0;

/// Slot-indexed snapshot of annotations prepared on the UI thread (with user rotations
/// baked in) for engine-thread export, printing, and PDF saving.
#[derive(Debug, Clone, Default)]
pub struct AnnotationExportSnapshot {
    /// Mirrors the toolbar Eye visibility toggle (`AnnotationState::visible`).
    pub visible: bool,
    /// Annotations keyed by current display slot (`0..page_count`), already rotated
    /// into each page's current visual orientation.
    pub pages: HashMap<u32, Vec<Annotation>>,
}

impl AnnotationExportSnapshot {
    pub fn has_any_annotations(&self) -> bool {
        self.pages.values().any(|list| !list.is_empty())
    }

    pub fn has_visible_annotations(&self) -> bool {
        self.visible && self.has_any_annotations()
    }

    pub fn page_visible(&self, slot: u32) -> Option<&[Annotation]> {
        if !self.visible {
            return None;
        }
        self.pages
            .get(&slot)
            .filter(|list| !list.is_empty())
            .map(Vec::as_slice)
    }
}

/// Composites `annotations` onto an exported page `RgbImage` at its exact pixel size.
pub fn composite_annotations_onto_rgb(
    image: &mut RgbImage,
    annotations: &[Annotation],
    page_points: Size,
) {
    if annotations.is_empty() {
        return;
    }
    let w = image.width();
    let h = image.height();
    let Some(mut pixmap) = Pixmap::new(w, h) else {
        return;
    };
    let tf = PageTransform::new(
        Rectangle::new(Point::ORIGIN, Size::new(w as f32, h as f32)),
        0,
    );
    draw_annotations_onto_pixmap(&mut pixmap, annotations, tf, page_points, 0.0, 0.0);

    // Blend premultiplied tiny-skia RGBA onto straight RgbImage.
    let src = pixmap.data();
    let dst = image.as_mut();
    for (src_px, dst_px) in src.chunks_exact(4).zip(dst.chunks_exact_mut(3)) {
        let sa = src_px[3] as u32;
        if sa == 0 {
            continue;
        }
        if sa == 255 {
            dst_px[0] = src_px[0];
            dst_px[1] = src_px[1];
            dst_px[2] = src_px[2];
        } else {
            let inv = 255 - sa;
            dst_px[0] = (src_px[0] as u32 + ((dst_px[0] as u32 * inv + 127) / 255)).min(255) as u8;
            dst_px[1] = (src_px[1] as u32 + ((dst_px[1] as u32 * inv + 127) / 255)).min(255) as u8;
            dst_px[2] = (src_px[2] as u32 + ((dst_px[2] as u32 * inv + 127) / 255)).min(255) as u8;
        }
    }
}

/// Renders all `annotations` on a page into a tight-bounds transparent `Pixmap` at `dpi`,
/// returning `(crop_rect_in_top_left_pdf_points, pixmap)` ready for embedding into a PDF
/// Stamp annotation.
pub fn render_annotations_tight_pixmap(
    annotations: &[Annotation],
    page_points: Size,
    dpi: f32,
) -> Option<(Rectangle, Pixmap)> {
    if annotations.is_empty() || page_points.width <= 0.0 || page_points.height <= 0.0 {
        return None;
    }

    // Compute tight union bounding box in top-left PDF points (1x = 72 DPI).
    let pt_tf = PageTransform::new(Rectangle::new(Point::ORIGIN, page_points), 0);
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for ann in annotations {
        let bounds = ann.visual_bounds(pt_tf, page_points);
        let tl = pt_tf.vis_to_screen(VisPoint::new(bounds.x0, bounds.y0));
        let br = pt_tf.vis_to_screen(VisPoint::new(bounds.x1, bounds.y1));
        let pad = match &ann.shape {
            Shape::Bubble { .. } => {
                let f = ann.style.font_size.max(8.0);
                // Generous margin for 16-step Gaussian shadow + concave beak.
                f * 1.15 + 10.0
            }
            Shape::Arrow { .. } => (ann.style.stroke_width * 4.0).max(16.0),
            Shape::Text { .. } => 6.0,
            _ => ann.style.stroke_width * 0.75 + 4.0,
        };
        min_x = min_x.min(tl.x - pad);
        min_y = min_y.min(tl.y - pad);
        max_x = max_x.max(br.x + pad);
        max_y = max_y.max(br.y + pad);
    }

    let x0 = min_x.clamp(0.0, page_points.width);
    let y0 = min_y.clamp(0.0, page_points.height);
    let x1 = max_x.clamp(0.0, page_points.width);
    let y1 = max_y.clamp(0.0, page_points.height);
    let crop_w = x1 - x0;
    let crop_h = y1 - y0;
    if crop_w < 1.0 || crop_h < 1.0 {
        return None;
    }

    let mut scale = (dpi / 72.0).clamp(1.0, 6.0);
    let max_dim = (crop_w * scale).max(crop_h * scale);
    if max_dim > MAX_STAMP_SIDE_PX {
        scale *= MAX_STAMP_SIDE_PX / max_dim;
    }

    let px_w = (crop_w * scale).ceil().max(1.0) as u32;
    let px_h = (crop_h * scale).ceil().max(1.0) as u32;
    let mut pixmap = Pixmap::new(px_w, px_h)?;

    let full_page_px = Size::new(page_points.width * scale, page_points.height * scale);
    let tf = PageTransform::new(Rectangle::new(Point::ORIGIN, full_page_px), 0);
    draw_annotations_onto_pixmap(
        &mut pixmap,
        annotations,
        tf,
        page_points,
        x0 * scale,
        y0 * scale,
    );

    Some((Rectangle::new(Point::new(x0, y0), Size::new(crop_w, crop_h)), pixmap))
}

fn draw_annotations_onto_pixmap(
    pixmap: &mut Pixmap,
    annotations: &[Annotation],
    tf: PageTransform,
    page_points: Size,
    origin_x: f32,
    origin_y: f32,
) {
    let mut swash_cache = cosmic_text::SwashCache::new();
    for ann in annotations {
        draw_single_annotation(
            pixmap,
            &mut swash_cache,
            ann,
            tf,
            page_points,
            origin_x,
            origin_y,
        );
    }
}

fn paint_for(color: Color) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(
        (color.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (color.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (color.b.clamp(0.0, 1.0) * 255.0).round() as u8,
        (color.a.clamp(0.0, 1.0) * 255.0).round() as u8,
    );
    paint.anti_alias = true;
    paint
}

fn draw_single_annotation(
    pixmap: &mut Pixmap,
    swash_cache: &mut cosmic_text::SwashCache,
    ann: &Annotation,
    tf: PageTransform,
    page_points: Size,
    ox: f32,
    oy: f32,
) {
    let style = ann.style;
    let stroke_color = rgba_with_opacity(style.color, style.opacity);
    let fill_color = rgba_with_opacity(style.fill_color, style.opacity);
    let stroke_px = tf.stroke_px(style.stroke_width, page_points);
    let xform = Transform::from_translate(-ox, -oy);

    match &ann.shape {
        Shape::Rect { a, b } => {
            let p0 = tf.norm_to_screen(*a);
            let p1 = tf.norm_to_screen(*b);
            let tl = Point::new(p0.x.min(p1.x), p0.y.min(p1.y));
            let size = Size::new((p1.x - p0.x).abs(), (p1.y - p0.y).abs());
            let radius = if style.corner_radius > 0.05 {
                tf.stroke_px(style.corner_radius, page_points)
            } else {
                0.0
            };
            let path = if radius > 0.25 {
                rounded_rect_skia_path(Rectangle::new(tl, size), radius)
            } else {
                rect_skia_path(Rectangle::new(tl, size))
            };
            if let Some(path) = path {
                if style.fill_enabled {
                    pixmap.fill_path(&path, &paint_for(fill_color), FillRule::Winding, xform, None);
                }
                if style.stroke_width > 0.05 {
                    let stroke = Stroke {
                        width: stroke_px,
                        line_join: if radius > 0.25 {
                            LineJoin::Round
                        } else {
                            LineJoin::Miter
                        },
                        ..Stroke::default()
                    };
                    pixmap.stroke_path(&path, &paint_for(stroke_color), &stroke, xform, None);
                }
            }
        }
        Shape::Ellipse { a, b } => {
            let p0 = tf.norm_to_screen(*a);
            let p1 = tf.norm_to_screen(*b);
            let cx = (p0.x + p1.x) * 0.5;
            let cy = (p0.y + p1.y) * 0.5;
            let rx = (p1.x - p0.x).abs() * 0.5;
            let ry = (p1.y - p0.y).abs() * 0.5;
            if rx < 0.25 || ry < 0.25 {
                return;
            }
            if let Some(path) = ellipse_skia_path(cx, cy, rx, ry) {
                if style.fill_enabled {
                    pixmap.fill_path(&path, &paint_for(fill_color), FillRule::Winding, xform, None);
                }
                if style.stroke_width > 0.05 {
                    let stroke = Stroke {
                        width: stroke_px,
                        ..Stroke::default()
                    };
                    pixmap.stroke_path(&path, &paint_for(stroke_color), &stroke, xform, None);
                }
            }
        }
        Shape::Line { start, end } => {
            let p0 = tf.norm_to_screen(*start);
            let p1 = tf.norm_to_screen(*end);
            let mut pb = PathBuilder::new();
            pb.move_to(p0.x, p0.y);
            pb.line_to(p1.x, p1.y);
            if let Some(path) = pb.finish() {
                let stroke = Stroke {
                    width: stroke_px,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint_for(stroke_color), &stroke, xform, None);
            }
        }
        Shape::Arrow { start, end } => {
            let p0 = tf.norm_to_screen(*start);
            let p1 = tf.norm_to_screen(*end);
            let dx = p1.x - p0.x;
            let dy = p1.y - p0.y;
            let len = dx.hypot(dy);
            if len < 0.5 {
                return;
            }
            let head_len = (stroke_px * 3.8).clamp(9.0, 26.0).min(len * 0.65);
            let ux = dx / len;
            let uy = dy / len;
            let shaft_end = Point::new(p1.x - ux * head_len * 0.72, p1.y - uy * head_len * 0.72);
            let mut shaft = PathBuilder::new();
            shaft.move_to(p0.x, p0.y);
            shaft.line_to(shaft_end.x, shaft_end.y);
            if let Some(path) = shaft.finish() {
                let stroke = Stroke {
                    width: stroke_px,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint_for(stroke_color), &stroke, xform, None);
            }
            let angle = dy.atan2(dx);
            let spread = 26.0_f32.to_radians();
            let left = Point::new(
                p1.x - head_len * (angle - spread).cos(),
                p1.y - head_len * (angle - spread).sin(),
            );
            let right = Point::new(
                p1.x - head_len * (angle + spread).cos(),
                p1.y - head_len * (angle + spread).sin(),
            );
            let mut head = PathBuilder::new();
            head.move_to(p1.x, p1.y);
            head.line_to(left.x, left.y);
            head.line_to(right.x, right.y);
            head.close();
            if let Some(path) = head.finish() {
                pixmap.fill_path(&path, &paint_for(stroke_color), FillRule::Winding, xform, None);
            }
        }
        Shape::Highlight { quads } => {
            let paint = paint_for(stroke_color);
            for (a, b) in quads {
                let p0 = tf.norm_to_screen(*a);
                let p1 = tf.norm_to_screen(*b);
                let tl = Point::new(p0.x.min(p1.x), p0.y.min(p1.y));
                let size = Size::new((p1.x - p0.x).abs(), (p1.y - p0.y).abs());
                if size.width < 0.5 || size.height < 0.5 {
                    continue;
                }
                let r = (2.5 * tf.px_per_unit() / page_points.height.max(1.0)).max(2.0);
                if let Some(path) = rounded_rect_skia_path(Rectangle::new(tl, size), r) {
                    pixmap.fill_path(&path, &paint, FillRule::Winding, xform, None);
                }
            }
        }
        Shape::Freehand { points } => {
            if points.is_empty() {
                return;
            }
            if points.len() == 1 {
                let p = tf.norm_to_screen(points[0].0);
                if let Some(path) = ellipse_skia_path(p.x, p.y, stroke_px * 0.5, stroke_px * 0.5) {
                    pixmap.fill_path(&path, &paint_for(stroke_color), FillRule::Winding, xform, None);
                }
                return;
            }
            let pts: Vec<Point> = points.iter().map(|(p, _)| tf.norm_to_screen(*p)).collect();
            let mut pb = PathBuilder::new();
            pb.move_to(pts[0].x, pts[0].y);
            if pts.len() == 2 {
                pb.line_to(pts[1].x, pts[1].y);
            } else {
                for i in 1..pts.len() - 1 {
                    let mid_x = (pts[i].x + pts[i + 1].x) * 0.5;
                    let mid_y = (pts[i].y + pts[i + 1].y) * 0.5;
                    pb.quad_to(pts[i].x, pts[i].y, mid_x, mid_y);
                }
                let last = pts[pts.len() - 1];
                pb.line_to(last.x, last.y);
            }
            if let Some(path) = pb.finish() {
                let stroke = Stroke {
                    width: stroke_px,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint_for(stroke_color), &stroke, xform, None);
            }
        }
        Shape::Text {
            anchor,
            kind,
            content,
        } => {
            if content.is_empty() {
                return;
            }
            let font_px = tf.stroke_px(style.font_size, page_points).max(6.0);
            let line_h = style.line_height.max(1.0);
            let font = crate::ui::font();
            match *kind {
                TextKind::Point => {
                    let pos = tf.norm_to_screen(*anchor);
                    let (paragraphs, _) = layout_text_paragraphs(
                        content,
                        font_px,
                        f32::INFINITY,
                        line_h,
                        style.paragraph_spacing,
                    );
                    for para in paragraphs {
                        if para.text.is_empty() {
                            continue;
                        }
                        draw_text_to_pixmap(
                            pixmap,
                            swash_cache,
                            para.text,
                            Point::new(pos.x - ox, pos.y + para.y_offset - oy),
                            None,
                            None,
                            font_px,
                            line_h,
                            font,
                            stroke_color,
                        );
                    }
                }
                TextKind::Area { end } => {
                    let p0 = tf.norm_to_screen(*anchor);
                    let p1 = tf.norm_to_screen(end);
                    let tl = Point::new(p0.x.min(p1.x), p0.y.min(p1.y));
                    let size = Size::new(
                        (p1.x - p0.x).abs().max(font_px),
                        (p1.y - p0.y).abs().max(font_px * line_h),
                    );
                    let (paragraphs, _) = layout_text_paragraphs(
                        content,
                        font_px,
                        size.width,
                        line_h,
                        style.paragraph_spacing,
                    );
                    let clip = Rectangle::new(Point::new(tl.x - ox, tl.y - oy), size);
                    for para in paragraphs {
                        if para.text.is_empty() {
                            continue;
                        }
                        draw_text_to_pixmap(
                            pixmap,
                            swash_cache,
                            para.text,
                            Point::new(tl.x - ox, tl.y + para.y_offset - oy),
                            Some(size.width),
                            Some(clip),
                            font_px,
                            line_h,
                            font,
                            stroke_color,
                        );
                    }
                }
            }
        }
        Shape::Bubble {
            kind,
            tail,
            content,
            ..
        } => {
            let font_px = tf.stroke_px(style.font_size, page_points).max(8.0);
            let bounds = ann.visual_bounds(tf, page_points);
            let tl = tf.vis_to_screen(VisPoint::new(bounds.x0, bounds.y0));
            let br = tf.vis_to_screen(VisPoint::new(bounds.x1, bounds.y1));
            let body = Rectangle::new(
                tl,
                Size::new((br.x - tl.x).max(1.0), (br.y - tl.y).max(1.0)),
            );
            let fixed_width = matches!(kind, TextKind::Area { .. });
            draw_bubble_to_pixmap(
                pixmap,
                swash_cache,
                body,
                *tail,
                content,
                font_px,
                fixed_width,
                style,
                ox,
                oy,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_bubble_to_pixmap(
    pixmap: &mut Pixmap,
    swash_cache: &mut cosmic_text::SwashCache,
    body: Rectangle,
    tail: BubbleTail,
    content: &str,
    font_px: f32,
    fixed_width: bool,
    style: super::model::AnnotationStyle,
    ox: f32,
    oy: f32,
) {
    let m = BubbleMetrics::for_font(font_px);
    let pal = BubblePalette::from_style(style);
    let layout = layout_bubble(
        content,
        font_px,
        fixed_width.then_some(body.width),
        body.height,
    );
    let render_body = Rectangle::new(
        body.position(),
        Size::new(
            if fixed_width {
                body.width
            } else {
                layout.body_size.width
            },
            layout.body_size.height.max(body.height),
        ),
    );
    let xform = Transform::from_translate(-ox, -oy);
    let op = style.opacity.clamp(0.1, 1.0);

    // 16-step analytical Gaussian ambient shadow (exact match with `bubble.rs`).
    const SHADOW_STEPS: usize = 16;
    let blur_r = (m.font_px * 0.78).clamp(6.0, 22.0);
    let offset_y = (m.font_px * 0.22).clamp(1.5, 6.0);
    let peak_alpha = if pal.is_light { 0.14 } else { 0.20 } * op;
    let base_r = (render_body.width.min(render_body.height) * 0.5).min(m.max_corner_r);

    let gaussian = |u: f32| -> f32 {
        let fade = 1.0 - u;
        peak_alpha * (-3.2 * u * u).exp() * fade * fade
    };

    let mut prev_cum = 0.0_f32;
    for i in 0..SHADOW_STEPS {
        let u = 1.0 - (i + 1) as f32 / SHADOW_STEPS as f32;
        let target_cum = gaussian(u);
        let step_alpha = ((target_cum - prev_cum) / (1.0 - prev_cum).max(1e-4)).clamp(0.0, 1.0);
        prev_cum = target_cum;
        if step_alpha < 0.0005 {
            continue;
        }
        let expand = u * blur_r;
        let dy = (0.30 + 0.70 * u) * offset_y;
        let shadow_rect = Rectangle::new(
            Point::new(render_body.x - expand, render_body.y - expand + dy),
            Size::new(
                render_body.width + expand * 2.0,
                render_body.height + expand * 2.0,
            ),
        );
        if let Some(shadow_path) = rounded_rect_skia_path(shadow_rect, base_r + expand * 0.65) {
            pixmap.fill_path(
                &shadow_path,
                &paint_for(Color::from_rgba(0.0, 0.0, 0.0, step_alpha)),
                FillRule::Winding,
                xform,
                None,
            );
        }
    }

    // Unified single-path concave-beak bubble fill + hairline border.
    if let Some(main_path) = bubble_skia_path(render_body, tail, m) {
        pixmap.fill_path(&main_path, &paint_for(pal.bg), FillRule::Winding, xform, None);
        let stroke = Stroke {
            width: 0.8 * (m.font_px / 14.0).max(0.8),
            ..Stroke::default()
        };
        pixmap.stroke_path(&main_path, &paint_for(pal.border), &stroke, xform, None);
    }

    let regular_font = crate::ui::font();
    let strong_font = crate::ui::strong();
    for item in layout.items {
        match item {
            LaidOutItem::Text { text, pos } => {
                draw_text_to_pixmap(
                    pixmap,
                    swash_cache,
                    &text,
                    Point::new(render_body.x + pos.x - ox, render_body.y + pos.y - oy),
                    None,
                    None,
                    m.font_px,
                    1.2,
                    regular_font,
                    pal.text,
                );
            }
            LaidOutItem::Pill {
                text,
                rect,
                solid,
                text_pos,
            } => {
                let pill_rect = Rectangle::new(
                    Point::new(render_body.x + rect.x, render_body.y + rect.y),
                    rect.size(),
                );
                let (bg, fg, font) = if solid {
                    (pal.solid_pill_bg, pal.solid_pill_text, strong_font)
                } else {
                    (pal.soft_pill_bg, pal.soft_pill_text, regular_font)
                };
                if let Some(pill_path) = rounded_rect_skia_path(pill_rect, m.pill_radius) {
                    pixmap.fill_path(&pill_path, &paint_for(bg), FillRule::Winding, xform, None);
                }
                draw_text_to_pixmap(
                    pixmap,
                    swash_cache,
                    &text,
                    Point::new(
                        render_body.x + text_pos.x - ox,
                        render_body.y + text_pos.y - oy,
                    ),
                    None,
                    None,
                    m.pill_font_px,
                    1.2,
                    font,
                    fg,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text_to_pixmap(
    pixmap: &mut Pixmap,
    swash_cache: &mut cosmic_text::SwashCache,
    content: &str,
    origin: Point,
    max_width: Option<f32>,
    clip: Option<Rectangle>,
    font_px: f32,
    line_height: f32,
    font: iced::Font,
    color: Color,
) {
    if content.is_empty() || color.a <= 0.001 {
        return;
    }
    let font_px = font_px.max(6.0);
    let metrics = cosmic_text::Metrics::new(font_px, font_px * line_height.max(1.0));
    let Ok(mut font_system) = iced_graphics_text::font_system().write() else {
        return;
    };
    let mut buffer = cosmic_text::Buffer::new(font_system.raw(), metrics);
    let wrapping = if max_width.is_some() {
        iced_text::Wrapping::WordOrGlyph
    } else {
        iced_text::Wrapping::None
    };
    buffer.set_wrap(font_system.raw(), iced_graphics_text::to_wrap(wrapping));
    buffer.set_size(font_system.raw(), max_width, None);
    buffer.set_text(
        font_system.raw(),
        content,
        &iced_graphics_text::to_attributes(font),
        iced_graphics_text::to_shaping(iced_text::Shaping::Advanced, content),
        None,
    );
    buffer.shape_until_scroll(font_system.raw(), true);

    let pw = pixmap.width() as i32;
    let ph = pixmap.height() as i32;
    let ox = origin.x.round() as i32;
    let oy = origin.y.round() as i32;
    let clip_bounds = clip.map(|c| {
        (
            c.x.floor() as i32,
            c.y.floor() as i32,
            (c.x + c.width).ceil() as i32,
            (c.y + c.height).ceil() as i32,
        )
    });
    let data = pixmap.data_mut();
    let base_color = iced_graphics_text::to_color(color);

    buffer.draw(font_system.raw(), swash_cache, base_color, |gx, gy, gw, gh, px_col| {
        let sa = px_col.a() as u32;
        if sa == 0 {
            return;
        }
        let sr_pre = (px_col.r() as u32 * sa + 127) / 255;
        let sg_pre = (px_col.g() as u32 * sa + 127) / 255;
        let sb_pre = (px_col.b() as u32 * sa + 127) / 255;
        let inv = 255 - sa;

        for dy in 0..gh as i32 {
            let y = oy + gy + dy;
            if y < 0 || y >= ph {
                continue;
            }
            if let Some((_, cy0, _, cy1)) = clip_bounds
                && (y < cy0 || y >= cy1)
            {
                continue;
            }
            for dx in 0..gw as i32 {
                let x = ox + gx + dx;
                if x < 0 || x >= pw {
                    continue;
                }
                if let Some((cx0, _, cx1, _)) = clip_bounds
                    && (x < cx0 || x >= cx1)
                {
                    continue;
                }
                let idx = ((y * pw + x) * 4) as usize;
                // Porter-Duff source-over in premultiplied RGBA8.
                data[idx] = (sr_pre + (data[idx] as u32 * inv + 127) / 255).min(255) as u8;
                data[idx + 1] =
                    (sg_pre + (data[idx + 1] as u32 * inv + 127) / 255).min(255) as u8;
                data[idx + 2] =
                    (sb_pre + (data[idx + 2] as u32 * inv + 127) / 255).min(255) as u8;
                data[idx + 3] =
                    (sa + (data[idx + 3] as u32 * inv + 127) / 255).min(255) as u8;
            }
        }
    });
}

fn rect_skia_path(rect: Rectangle) -> Option<SkiaPath> {
    tiny_skia::Rect::from_xywh(rect.x, rect.y, rect.width, rect.height)
        .map(PathBuilder::from_rect)
}

fn rounded_rect_skia_path(rect: Rectangle, radius: f32) -> Option<SkiaPath> {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    let r = radius.min(rect.width * 0.5).min(rect.height * 0.5);
    let k = r * KAPPA;
    let x0 = rect.x;
    let y0 = rect.y;
    let x1 = rect.x + rect.width;
    let y1 = rect.y + rect.height;
    let mut pb = PathBuilder::new();
    pb.move_to(x0 + r, y0);
    pb.line_to(x1 - r, y0);
    pb.cubic_to(x1 - r + k, y0, x1, y0 + r - k, x1, y0 + r);
    pb.line_to(x1, y1 - r);
    pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    pb.line_to(x0 + r, y1);
    pb.cubic_to(x0 + r - k, y1, x0, y1 - r + k, x0, y1 - r);
    pb.line_to(x0, y0 + r);
    pb.cubic_to(x0, y0 + r - k, x0 + r - k, y0, x0 + r, y0);
    pb.close();
    pb.finish()
}

fn ellipse_skia_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<SkiaPath> {
    let kx = rx * KAPPA;
    let ky = ry * KAPPA;
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - ry);
    pb.cubic_to(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy);
    pb.cubic_to(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry);
    pb.cubic_to(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy);
    pb.cubic_to(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry);
    pb.close();
    pb.finish()
}

fn bubble_skia_path(rect: Rectangle, tail: BubbleTail, m: BubbleMetrics) -> Option<SkiaPath> {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    let x0 = rect.x;
    let y0 = rect.y;
    let x1 = rect.x + rect.width;
    let y1 = rect.y + rect.height;
    let r = (rect.width.min(rect.height) * 0.5).min(m.max_corner_r);
    let k = r * KAPPA;

    let (span_lo, span_hi) = match tail.side {
        BubbleSide::Bottom | BubbleSide::Top => (x0 + r, x1 - r),
        BubbleSide::Left | BubbleSide::Right => (y0 + r, y1 - r),
    };
    let straight = (span_hi - span_lo).max(0.0);
    let hw = m.beak_half_w.min(straight * 0.45);
    let lo = span_lo + hw;
    let hi = span_hi - hw;
    let t = tail.offset.clamp(0.0, 1.0);
    let raw = match tail.side {
        BubbleSide::Bottom | BubbleSide::Top => x0 + rect.width * t,
        BubbleSide::Left | BubbleSide::Right => y0 + rect.height * t,
    };
    let tc = if lo <= hi {
        raw.clamp(lo, hi)
    } else {
        (span_lo + span_hi) * 0.5
    };
    let bh = m.beak_h;
    let draw_beak = hw >= 1.5 && bh >= 1.5;

    let mut pb = PathBuilder::new();
    pb.move_to(x0 + r, y0);
    if draw_beak && tail.side == BubbleSide::Top {
        pb.line_to(tc - hw, y0);
        pb.cubic_to(tc - hw * 0.42, y0, tc - hw * 0.10, y0 - bh * 0.72, tc, y0 - bh);
        pb.cubic_to(tc + hw * 0.10, y0 - bh * 0.72, tc + hw * 0.42, y0, tc + hw, y0);
    }
    pb.line_to(x1 - r, y0);
    pb.cubic_to(x1 - r + k, y0, x1, y0 + r - k, x1, y0 + r);

    if draw_beak && tail.side == BubbleSide::Right {
        pb.line_to(x1, tc - hw);
        pb.cubic_to(x1, tc - hw * 0.42, x1 + bh * 0.72, tc - hw * 0.10, x1 + bh, tc);
        pb.cubic_to(x1 + bh * 0.72, tc + hw * 0.10, x1, tc + hw * 0.42, x1, tc + hw);
    }
    pb.line_to(x1, y1 - r);
    pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);

    if draw_beak && tail.side == BubbleSide::Bottom {
        pb.line_to(tc + hw, y1);
        pb.cubic_to(tc + hw * 0.42, y1, tc + hw * 0.10, y1 + bh * 0.72, tc, y1 + bh);
        pb.cubic_to(tc - hw * 0.10, y1 + bh * 0.72, tc - hw * 0.42, y1, tc - hw, y1);
    }
    pb.line_to(x0 + r, y1);
    pb.cubic_to(x0 + r - k, y1, x0, y1 - r + k, x0, y1 - r);

    if draw_beak && tail.side == BubbleSide::Left {
        pb.line_to(x0, tc + hw);
        pb.cubic_to(x0, tc + hw * 0.42, x0 - bh * 0.72, tc + hw * 0.10, x0 - bh, tc);
        pb.cubic_to(x0 - bh * 0.72, tc - hw * 0.10, x0, tc - hw * 0.42, x0, tc - hw);
    }
    pb.line_to(x0, y0 + r);
    pb.cubic_to(x0, y0 + r - k, x0 + r - k, y0, x0 + r, y0);
    pb.close();
    pb.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::geometry::NormPoint;
    use crate::annotation::model::{AnnotationId, AnnotationStyle};

    #[test]
    fn offscreen_rasterizer_burns_bubble_and_rounded_rect_pixels_cleanly() {
        let page = Size::new(612.0, 792.0);
        let anns = vec![
            Annotation {
                id: AnnotationId(1),
                shape: Shape::Rect {
                    a: NormPoint::new(0.1, 0.1),
                    b: NormPoint::new(0.4, 0.25),
                },
                style: AnnotationStyle {
                    corner_radius: 12.0,
                    fill_enabled: true,
                    stroke_width: 0.0,
                    ..AnnotationStyle::default_shape()
                },
            },
            Annotation {
                id: AnnotationId(2),
                shape: Shape::Bubble {
                    anchor: NormPoint::new(0.25, 0.45),
                    kind: TextKind::Point,
                    tail: BubbleTail::default(),
                    content: "核心批注 [注意] [[P0]]".into(),
                },
                style: AnnotationStyle::default_bubble(),
            },
        ];

        let mut img = RgbImage::from_pixel(612, 792, image::Rgb([255, 255, 255]));
        composite_annotations_onto_rgb(&mut img, &anns, page);
        let non_white = img
            .pixels()
            .filter(|p| p[0] < 250 || p[1] < 250 || p[2] < 250)
            .count();
        assert!(non_white > 5_000, "expected visible annotation pixels, got {non_white}");

        let (crop, pixmap) = render_annotations_tight_pixmap(&anns, page, STAMP_DPI).unwrap();
        assert!(crop.width > 50.0 && crop.height > 50.0);
        assert!(pixmap.width() > 100 && pixmap.height() > 100);
        assert!(pixmap.data().chunks_exact(4).any(|p| p[3] > 200));
    }
}
