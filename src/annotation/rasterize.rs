//! Shared high-precision offscreen rasterizer for vector annotations.
//!
//! Uses `resvg::tiny_skia` (vector paths, strokes, fills, 16-step Gaussian bubble shadows)
//! paired with `iced::advanced::graphics::text::cosmic_text` (exact system font shaping &
//! antialiased CJK/Latin glyph rasterization) so that:
//! - Image Export (PNG / JPG / Image-only PDF)
//! - Printing (Windows GDI / macOS spooler via PDFium)
//! - PDF `Ctrl+S` Save (tagged ReadOnly+Locked Stamp appearance layer)
//!
//! All render pixel-for-pixel identically to the live interactive canvas.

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

use super::bubble::{BubbleMetrics, BubblePalette, BubbleTail, LaidOutItem, layout_bubble_cached};
use super::geometry::{PageView, PaperFrame, VisPoint};
use super::model::{Annotation, Shape, TextKind, layout_text_paragraphs, rgba_with_opacity};
use super::paths;

/// Default DPI for PDF Stamp appearance bitmaps (3x PDF points = crisp on 4K/Retina & print).
pub const STAMP_DPI: f32 = 216.0;
/// Maximum pixel dimension for a single page's tight-bounds Stamp appearance bitmap.
const MAX_STAMP_SIDE_PX: f32 = 4096.0;
/// Longest side of a live animation ink snapshot. The PDF is already a bitmap
/// for that interval, so this only has to stay sharp for the motion.
const MAX_PLATE_SIDE_PX: f32 = 1600.0;

/// Slot-indexed snapshot of annotations prepared on the UI thread (with user rotations
/// baked in) for engine-thread export, printing, and PDF saving.
#[derive(Debug, Clone, Default, PartialEq)]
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
    let tf = PaperFrame::identity(
        Rectangle::new(Point::ORIGIN, Size::new(w as f32, h as f32)),
        page_points,
    );
    draw_annotations_onto_pixmap(&mut pixmap, annotations, tf, page_points, 0.0, 0.0);

    // Blend premultiplied tiny-skia RGBA onto straight RgbImage.
    let src = pixmap.data().as_chunks::<4>().0;
    let dst = image.as_mut().as_chunks_mut::<3>().0;
    for (src_px, dst_px) in src.iter().zip(dst.iter_mut()) {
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
    let pt_tf = PaperFrame::identity(Rectangle::new(Point::ORIGIN, page_points), page_points);
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for ann in annotations {
        let bounds = ann.rotated_visual_bounds(pt_tf, page_points);
        let tl = pt_tf.vis_to_screen(VisPoint::new(bounds.x0, bounds.y0));
        let br = pt_tf.vis_to_screen(VisPoint::new(bounds.x1, bounds.y1));
        let pad = match &ann.shape {
            Shape::Bubble { .. } => {
                let f = ann.style.font_size.max(8.0);
                // Generous margin for 16-step Gaussian shadow + vertical offset + concave beak.
                f * 1.55 + 10.0
            }
            Shape::Arrow { .. } => (ann.style.stroke_width * 4.5).max(20.0),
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
    let tf = PaperFrame::identity(Rectangle::new(Point::ORIGIN, full_page_px), page_points);
    draw_annotations_onto_pixmap(
        &mut pixmap,
        annotations,
        tf,
        page_points,
        x0 * scale,
        y0 * scale,
    );

    Some((
        Rectangle::new(Point::new(x0, y0), Size::new(crop_w, crop_h)),
        pixmap,
    ))
}

fn draw_annotations_onto_pixmap(
    pixmap: &mut Pixmap,
    annotations: &[Annotation],
    tf: PaperFrame,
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

/// Rasterizes `annotations` into the page picture `view.rect`.
///
/// The pixmap is the visible page after rotation and crop, so drawing it with
/// the picture's transform cannot reveal ink that sits outside the paper.
pub fn page_ink_image(
    annotations: &[Annotation],
    view: PageView,
) -> Option<iced::widget::image::Handle> {
    let (width, height, rgba) = page_ink_rgba(annotations, view)?;
    Some(iced::widget::image::Handle::from_rgba(width, height, rgba))
}

pub(crate) fn page_ink_rgba(
    annotations: &[Annotation],
    view: PageView,
) -> Option<(u32, u32, Vec<u8>)> {
    if annotations.is_empty() || view.rect.width < 1.0 || view.rect.height < 1.0 {
        return None;
    }
    let visible = view.visible_paper_rect();
    if visible.width < 1.0 || visible.height < 1.0 {
        return None;
    }

    let long_side = visible
        .width
        .max(visible.height)
        .max(view.rect.width)
        .max(view.rect.height);
    let scale = if long_side > MAX_PLATE_SIDE_PX {
        MAX_PLATE_SIDE_PX / long_side
    } else {
        1.0
    };

    let src_w = (visible.width * scale).round().max(1.0) as u32;
    let src_h = (visible.height * scale).round().max(1.0) as u32;
    let mut src = Pixmap::new(src_w, src_h)?;
    let paper = view.paper_frame();
    let scaled_paper = PaperFrame {
        rect: Rectangle {
            x: paper.rect.x * scale,
            y: paper.rect.y * scale,
            width: paper.rect.width * scale,
            height: paper.rect.height * scale,
        },
        page_points: paper.page_points,
    };
    draw_annotations_onto_pixmap(
        &mut src,
        annotations,
        scaled_paper,
        paper.page_points,
        visible.x * scale,
        visible.y * scale,
    );

    let out_w = (view.rect.width * scale).round().max(1.0) as u32;
    let out_h = (view.rect.height * scale).round().max(1.0) as u32;
    let pixmap = if view.rotation.is_multiple_of(4) && src_w == out_w && src_h == out_h {
        src
    } else {
        let mut dest = Pixmap::new(out_w, out_h)?;
        let center = view.center();
        let xform = Transform::from_translate(
            (visible.x - view.rect.x) * scale,
            (visible.y - view.rect.y) * scale,
        )
        .post_rotate_at(
            (view.rotation % 4) as f32 * 90.0,
            (center.x - view.rect.x) * scale,
            (center.y - view.rect.y) * scale,
        );
        dest.draw_pixmap(
            0,
            0,
            src.as_ref(),
            &tiny_skia::PixmapPaint {
                opacity: 1.0,
                blend_mode: tiny_skia::BlendMode::SourceOver,
                quality: tiny_skia::FilterQuality::Bilinear,
            },
            xform,
            None,
        );
        dest
    };

    Some((
        pixmap.width(),
        pixmap.height(),
        straight_rgba(pixmap.data()),
    ))
}

fn straight_rgba(premultiplied: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(premultiplied.len());
    for px in premultiplied.as_chunks::<4>().0 {
        let alpha = px[3];
        if alpha == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else if alpha == 255 {
            out.extend_from_slice(px);
        } else {
            out.push(((px[0] as u16 * 255) / alpha as u16) as u8);
            out.push(((px[1] as u16 * 255) / alpha as u16) as u8);
            out.push(((px[2] as u16 * 255) / alpha as u16) as u8);
            out.push(alpha);
        }
    }
    out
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
    tf: PaperFrame,
    page_points: Size,
    ox: f32,
    oy: f32,
) {
    let has_rot = ann.rotation.abs() > 1e-5 && ann.supports_rotation();
    let rot_center = has_rot.then(|| tf.vis_to_screen(ann.visual_bounds(tf, page_points).center()));

    // Text and Bubble draw glyphs directly into pixmap pixels; when rotated,
    // render unrotated into a tight temporary pixmap and blit with rotation.
    if let Some(center) = rot_center
        && matches!(ann.shape, Shape::Text { .. } | Shape::Bubble { .. })
    {
        let local = ann.visual_bounds(tf, page_points);
        let tl = tf.vis_to_screen(VisPoint::new(local.x0, local.y0));
        let br = tf.vis_to_screen(VisPoint::new(local.x1, local.y1));
        let pad = match &ann.shape {
            Shape::Bubble { .. } => tf.stroke_px(ann.style.font_size.max(8.0)) * 1.6 + 12.0,
            _ => 10.0,
        };
        let tmp_x = (tl.x - pad).floor();
        let tmp_y = (tl.y - pad).floor();
        let tmp_w = ((br.x + pad).ceil() - tmp_x).max(1.0) as u32;
        let tmp_h = ((br.y + pad).ceil() - tmp_y).max(1.0) as u32;
        if let Some(mut tmp) = Pixmap::new(tmp_w, tmp_h) {
            let mut unrotated = ann.clone();
            unrotated.rotation = 0.0;
            draw_single_annotation(
                &mut tmp,
                swash_cache,
                &unrotated,
                tf,
                page_points,
                tmp_x,
                tmp_y,
            );
            let blit_xform = Transform::from_translate(tmp_x - ox, tmp_y - oy).post_rotate_at(
                ann.rotation.to_degrees(),
                center.x - ox,
                center.y - oy,
            );
            pixmap.draw_pixmap(
                0,
                0,
                tmp.as_ref(),
                &tiny_skia::PixmapPaint {
                    opacity: 1.0,
                    blend_mode: tiny_skia::BlendMode::SourceOver,
                    quality: tiny_skia::FilterQuality::Bilinear,
                },
                blit_xform,
                None,
            );
        }
        return;
    }

    let style = ann.style;
    let stroke_color = rgba_with_opacity(style.color, style.opacity);
    let fill_color = rgba_with_opacity(style.fill_color, style.opacity);
    let stroke_px = tf.stroke_px(style.stroke_width);
    let unit_px = tf.stroke_px(1.0);
    let xform = if let Some(center) = rot_center {
        Transform::from_translate(-ox, -oy).post_rotate_at(
            ann.rotation.to_degrees(),
            center.x - ox,
            center.y - oy,
        )
    } else {
        Transform::from_translate(-ox, -oy)
    };

    match &ann.shape {
        Shape::Image { a, b, png, .. } => {
            let p0 = tf.norm_to_screen(*a);
            let p1 = tf.norm_to_screen(*b);
            let tl = Point::new(p0.x.min(p1.x), p0.y.min(p1.y));
            let dst_w = (p1.x - p0.x).abs();
            let dst_h = (p1.y - p0.y).abs();
            if dst_w >= 0.5
                && dst_h >= 0.5
                && let Some(cached) = super::image_store::cached_image(png, 0)
                && let Some(mut src_pm) = Pixmap::new(cached.width, cached.height)
            {
                // Convert straight RGBA8 -> premultiplied RGBA8 expected by tiny-skia.
                let dst_bytes = src_pm.data_mut();
                for (src_px, dst_px) in cached
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst_bytes.as_chunks_mut::<4>().0.iter_mut())
                {
                    let a = u32::from(src_px[3]);
                    if a == 255 {
                        *dst_px = *src_px;
                    } else if a == 0 {
                        *dst_px = [0, 0, 0, 0];
                    } else {
                        dst_px[0] = ((u32::from(src_px[0]) * a + 127) / 255) as u8;
                        dst_px[1] = ((u32::from(src_px[1]) * a + 127) / 255) as u8;
                        dst_px[2] = ((u32::from(src_px[2]) * a + 127) / 255) as u8;
                        dst_px[3] = src_px[3];
                    }
                }
                let sx = dst_w / cached.width as f32;
                let sy = dst_h / cached.height as f32;
                let img_xform = Transform::from_scale(sx, sy)
                    .post_translate(tl.x, tl.y)
                    .post_concat(xform);
                pixmap.draw_pixmap(
                    0,
                    0,
                    src_pm.as_ref(),
                    &tiny_skia::PixmapPaint {
                        opacity: style.opacity,
                        blend_mode: tiny_skia::BlendMode::SourceOver,
                        quality: tiny_skia::FilterQuality::Bilinear,
                    },
                    img_xform,
                    None,
                );
            }
        }
        Shape::Rect { a, b } => {
            let p0 = tf.norm_to_screen(*a);
            let p1 = tf.norm_to_screen(*b);
            let tl = Point::new(p0.x.min(p1.x), p0.y.min(p1.y));
            let size = Size::new((p1.x - p0.x).abs(), (p1.y - p0.y).abs());
            let radius = if style.corner_radius > 0.05 {
                tf.stroke_px(style.corner_radius)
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
                    pixmap.fill_path(
                        &path,
                        &paint_for(fill_color),
                        FillRule::Winding,
                        xform,
                        None,
                    );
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
                    pixmap.fill_path(
                        &path,
                        &paint_for(fill_color),
                        FillRule::Winding,
                        xform,
                        None,
                    );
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
            let Some(arrow) = paths::compute_arrow(p0, p1, stroke_px, unit_px) else {
                return;
            };
            let mut shaft = PathBuilder::new();
            shaft.move_to(arrow.shaft_start.x, arrow.shaft_start.y);
            shaft.line_to(arrow.shaft_end.x, arrow.shaft_end.y);
            if let Some(path) = shaft.finish() {
                let stroke = Stroke {
                    width: stroke_px,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint_for(stroke_color), &stroke, xform, None);
            }
            let mut head = PathBuilder::new();
            head.move_to(arrow.tip.x, arrow.tip.y);
            head.line_to(arrow.left.x, arrow.left.y);
            head.line_to(arrow.right.x, arrow.right.y);
            head.close();
            if let Some(path) = head.finish() {
                pixmap.fill_path(
                    &path,
                    &paint_for(stroke_color),
                    FillRule::Winding,
                    xform,
                    None,
                );
            }
        }
        Shape::Highlight { quads } => {
            let paint = paint_for(stroke_color);
            for (a, b) in quads {
                let (rect, radius) = paths::highlight_quad_screen(*a, *b, tf, unit_px);
                if rect.width < 0.5 || rect.height < 0.5 {
                    continue;
                }
                if let Some(path) = rounded_rect_skia_path(rect, radius) {
                    pixmap.fill_path(&path, &paint, FillRule::Winding, xform, None);
                }
            }
        }
        Shape::Freehand { points } => {
            if points.is_empty() {
                return;
            }
            if !paths::freehand_is_uniform(points) {
                let ribbon: Vec<paths::RibbonPoint> = points
                    .iter()
                    .map(|(point, pressure)| paths::RibbonPoint {
                        at: tf.norm_to_screen(*point),
                        radius: paths::ribbon_radius(stroke_px, *pressure),
                    })
                    .collect();
                if let Some(path) =
                    paths::skia_path(|sink| paths::emit_pressure_ribbon(sink, &ribbon))
                {
                    pixmap.fill_path(
                        &path,
                        &paint_for(stroke_color),
                        FillRule::Winding,
                        xform,
                        None,
                    );
                }
                return;
            }
            if points.len() == 1 {
                let p = tf.norm_to_screen(points[0].0);
                if let Some(path) = ellipse_skia_path(p.x, p.y, stroke_px * 0.5, stroke_px * 0.5) {
                    pixmap.fill_path(
                        &path,
                        &paint_for(stroke_color),
                        FillRule::Winding,
                        xform,
                        None,
                    );
                }
                return;
            }
            let pts: Vec<Point> = points.iter().map(|(p, _)| tf.norm_to_screen(*p)).collect();
            if let Some(path) = paths::skia_path(|sink| paths::emit_smooth_freehand(sink, &pts)) {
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
            let font_px = tf.stroke_px(style.font_size).max(1.0);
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
            let font_px = tf.stroke_px(style.font_size).max(1.0);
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
    let layout = layout_bubble_cached(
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

    // 16-step analytical Gaussian ambient shadow shared with `bubble.rs`.
    for step in paths::bubble_shadow_steps(render_body, m, pal.is_light, style.opacity) {
        if let Some(shadow_path) = rounded_rect_skia_path(step.rect, step.radius) {
            pixmap.fill_path(
                &shadow_path,
                &paint_for(Color::from_rgba(0.0, 0.0, 0.0, step.alpha)),
                FillRule::Winding,
                xform,
                None,
            );
        }
    }

    // Unified single-path concave-beak bubble fill + hairline border.
    if let Some(main_path) = bubble_skia_path(render_body, tail, m) {
        pixmap.fill_path(
            &main_path,
            &paint_for(pal.bg),
            FillRule::Winding,
            xform,
            None,
        );
        let stroke = Stroke {
            width: 1.0 * (m.font_px / 14.0).max(0.8),
            ..Stroke::default()
        };
        pixmap.stroke_path(&main_path, &paint_for(pal.border), &stroke, xform, None);
    }

    let regular_font = crate::ui::font();
    let strong_font = crate::ui::strong();
    for item in &layout.items {
        match item {
            LaidOutItem::Text { text, pos } => {
                draw_text_to_pixmap(
                    pixmap,
                    swash_cache,
                    text,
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
                let (bg, fg, font) = if *solid {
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
                    text,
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
pub(crate) fn draw_text_to_pixmap(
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
    let font_px = font_px.max(1.0);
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

    buffer.draw(
        font_system.raw(),
        swash_cache,
        base_color,
        |gx, gy, gw, gh, px_col| {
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
                    data[idx + 3] = (sa + (data[idx + 3] as u32 * inv + 127) / 255).min(255) as u8;
                }
            }
        },
    );
}

fn rect_skia_path(rect: Rectangle) -> Option<SkiaPath> {
    tiny_skia::Rect::from_xywh(rect.x, rect.y, rect.width, rect.height).map(PathBuilder::from_rect)
}

fn rounded_rect_skia_path(rect: Rectangle, radius: f32) -> Option<SkiaPath> {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    paths::skia_path(|sink| paths::emit_rounded_rect(sink, rect, radius))
}

fn ellipse_skia_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<SkiaPath> {
    if rx <= 0.0 || ry <= 0.0 {
        return None;
    }
    paths::skia_path(|sink| paths::emit_ellipse(sink, cx, cy, rx, ry))
}

fn bubble_skia_path(rect: Rectangle, tail: BubbleTail, m: BubbleMetrics) -> Option<SkiaPath> {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    paths::skia_path(|sink| paths::emit_bubble(sink, rect, tail, m, 0.0))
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
                rotation: 0.0,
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
                rotation: 0.0,
            },
        ];

        let mut img = RgbImage::from_pixel(612, 792, image::Rgb([255, 255, 255]));
        composite_annotations_onto_rgb(&mut img, &anns, page);
        let non_white = img
            .pixels()
            .filter(|p| p[0] < 250 || p[1] < 250 || p[2] < 250)
            .count();
        assert!(
            non_white > 5_000,
            "expected visible annotation pixels, got {non_white}"
        );

        let (crop, pixmap) = render_annotations_tight_pixmap(&anns, page, STAMP_DPI).unwrap();
        assert!(crop.width > 50.0 && crop.height > 50.0);
        assert!(pixmap.width() > 100 && pixmap.height() > 100);
        assert!(pixmap.data().as_chunks::<4>().0.iter().any(|p| p[3] > 200));
    }

    #[test]
    fn page_ink_snapshot_clips_to_the_page_and_rotates_with_it() {
        use crate::annotation::geometry::PageView;
        use crate::engine::NormalizedCrop;

        let line = Annotation {
            id: AnnotationId(7),
            shape: Shape::Line {
                start: NormPoint::new(-0.4, 0.5),
                end: NormPoint::new(0.2, 0.5),
            },
            style: AnnotationStyle {
                stroke_width: 6.0,
                ..AnnotationStyle::default_shape()
            },
            rotation: 0.0,
        };
        let portrait = PageView::new(
            Rectangle::new(Point::new(10.0, 30.0), Size::new(40.0, 80.0)),
            Size::new(40.0, 80.0),
            0,
            NormalizedCrop::FULL,
        );
        let (width, height, rgba) = page_ink_rgba(std::slice::from_ref(&line), portrait).unwrap();
        assert_eq!((width, height), (40, 80));
        let alpha_at = |x: u32, y: u32| rgba[((y * width + x) * 4 + 3) as usize];
        assert!(alpha_at(4, 40) > 200, "inside portion stays");
        assert_eq!(
            alpha_at(30, 40),
            0,
            "the half outside the page is not in the snapshot"
        );

        let landscape = PageView::new(
            Rectangle::new(Point::new(10.0, 30.0), Size::new(80.0, 40.0)),
            Size::new(80.0, 40.0),
            1,
            NormalizedCrop::FULL,
        );
        let (width, height, rgba) = page_ink_rgba(std::slice::from_ref(&line), landscape).unwrap();
        assert_eq!((width, height), (80, 40));
        let alpha_at = |x: u32, y: u32| rgba[((y * width + x) * 4 + 3) as usize];
        // 90° clockwise: the left side of the portrait paper lands on the top of the view.
        assert!(
            alpha_at(40, 4) > 200,
            "rotated ink follows the page, alpha={}",
            alpha_at(40, 4)
        );
        assert_eq!(alpha_at(40, 30), 0);
        assert_eq!(alpha_at(8, 20), 0);
    }
}
