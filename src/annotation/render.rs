//! Vector annotation renderer drawn onto an `iced::widget::canvas::Frame`.
//!
//! Renders committed annotations per visible page, live in-flight draw previews,
//! Area Type box previews, and Illustrator-style selection bounding boxes, 8 handles,
//! and VectorCraft's Point/Area Type conversion widget circle.

use iced::widget::canvas::{Frame, LineCap, LineJoin, Path, Stroke, Text as CanvasText};
use iced::{Color, Point, Rectangle, Size};

use super::bbox::Handle;
use super::bubble;
use super::geometry::{PageTransform, VisPoint};
use super::interaction::{bubble_tail_info, live_bubble_edit_rect, type_widget_info};
use super::model::{
    Annotation, PageSourceId, Shape, TextKind, layout_text_paragraphs, rgba_with_opacity,
};
use super::state::AnnotationState;

/// Classic Illustrator selection blue (`#2680EB`).
const SELECTION_BLUE: Color = Color::from_rgb(0.149, 0.502, 0.922);
/// Keynote/Figma-style callout tail handle amber (`#F59E0B`).
const TAIL_HANDLE_AMBER: Color = Color::from_rgb(0.961, 0.620, 0.043);
const HANDLE_SIZE: f32 = 6.5;
const TYPE_WIDGET_RADIUS: f32 = 4.0;
/// Magic Bezier constant `(4/3) * tan(pi/8)` for quarter-ellipse arcs.
const KAPPA: f32 = 0.552_284_8;

/// Draws all visible annotations for a single page inside `frame`, clipped to
/// `rect`, and returns the selected annotation on this page (if any) so its
/// selection box & handles can be painted cleanly above the page clip.
pub fn draw_page_annotations<'a>(
    frame: &mut Frame,
    state: &'a AnnotationState,
    source: PageSourceId,
    tf: PageTransform,
    page_points: Size,
    show_selection: bool,
) -> Option<&'a Annotation> {
    if !state.visible {
        return None;
    }

    let editing_text_id = state.active_text_edit().and_then(|e| e.editing_id);
    let selected_id = show_selection
        .then(|| state.selected_on(source))
        .flatten();
    let mut selected_ann = None;

    frame.with_clip(tf.rect, |frame| {
        if let Some(list) = state.page_annotations(source) {
            for ann in list {
                // Skip static text currently shadowed by the live inline IME editor.
                if editing_text_id == Some(ann.id) {
                    continue;
                }
                draw_annotation(frame, ann, tf, page_points);
                if selected_id == Some(ann.id) {
                    selected_ann = Some(ann);
                }
            }
        }
        if let Some(preview) = state.preview_on(source) {
            draw_annotation(frame, preview, tf, page_points);
        }
        if let Some(area_rect) = state.area_text_preview_on(source) {
            let tl = tf.vis_to_screen(VisPoint::new(area_rect.x0, area_rect.y0));
            let br = tf.vis_to_screen(VisPoint::new(area_rect.x1, area_rect.y1));
            let size = Size::new((br.x - tl.x).max(1.0), (br.y - tl.y).max(1.0));
            frame.fill_rectangle(
                tl,
                size,
                Color::from_rgba(0.149, 0.502, 0.922, 0.06),
            );
            frame.stroke(
                &Path::rectangle(tl, size),
                Stroke::default().with_width(1.25).with_color(SELECTION_BLUE),
            );
        }
        // Live breathing bubble card & concave tail drawn beneath the transparent `text_editor`.
        if let Some(edit) = state.active_text_edit()
            && edit.source == source
            && let Some((body_rect, tail, metrics)) = live_bubble_edit_rect(edit, tf, page_points)
        {
            bubble::draw_bubble_backdrop(frame, body_rect, tail, metrics.font_px, edit.style);
        }
    });

    selected_ann
}

/// Draws the Illustrator selection bounding box, 8 handles, and VectorCraft's
/// Point/Area Type conversion widget circle unclipped over the page.
pub fn draw_selection_overlay(
    frame: &mut Frame,
    ann: &Annotation,
    tf: PageTransform,
    page_points: Size,
) {
    let outline_stroke = Stroke::default()
        .with_width(1.0)
        .with_color(SELECTION_BLUE);

    match &ann.shape {
        Shape::Line { start, end } | Shape::Arrow { start, end } => {
            let p0 = tf.norm_to_screen(*start);
            let p1 = tf.norm_to_screen(*end);
            frame.stroke(&Path::line(p0, p1), outline_stroke);
            draw_handle_square(frame, p0);
            draw_handle_square(frame, p1);
        }
        Shape::Rect { .. } | Shape::Ellipse { .. } | Shape::Freehand { .. } => {
            let bounds = ann.visual_bounds(tf, page_points);
            draw_eight_handle_box(frame, bounds, tf, outline_stroke);
        }
        Shape::Highlight { quads } => {
            for (a, b) in quads {
                let (tl, size) = highlight_screen_rect(*a, *b, tf);
                frame.stroke(&rounded_rect_path(tl, size, 2.5), outline_stroke);
            }
        }
        Shape::Text { kind, .. } => {
            let bounds = ann.visual_bounds(tf, page_points);
            match kind {
                TextKind::Area { .. } => {
                    draw_eight_handle_box(frame, bounds, tf, outline_stroke);
                }
                TextKind::Point => {
                    let tl = tf.vis_to_screen(VisPoint::new(bounds.x0, bounds.y0));
                    let br = tf.vis_to_screen(VisPoint::new(bounds.x1, bounds.y1));
                    let pad = 2.0;
                    let padded_tl = Point::new(tl.x - pad, tl.y - pad);
                    let padded_size = Size::new(
                        (br.x - tl.x).max(10.0) + pad * 2.0,
                        (br.y - tl.y).max(10.0) + pad * 2.0,
                    );
                    frame.stroke(&Path::rectangle(padded_tl, padded_size), outline_stroke);
                }
            }
            // VectorCraft `typewidget.rs`: hollow circle for Point Type, filled blue for Area Type.
            if let Some((widget_vis, is_area)) = type_widget_info(ann, tf, page_points) {
                let edge_mid = tf.vis_to_screen(VisPoint::new(bounds.x1, bounds.center().y));
                let center = tf.vis_to_screen(widget_vis);
                frame.stroke(&Path::line(edge_mid, center), outline_stroke);
                let circle = Path::circle(center, TYPE_WIDGET_RADIUS);
                frame.fill(&circle, if is_area { SELECTION_BLUE } else { Color::WHITE });
                frame.stroke(
                    &circle,
                    Stroke::default().with_width(1.25).with_color(SELECTION_BLUE),
                );
            }
        }
        Shape::Bubble { .. } => {
            let bounds = ann.visual_bounds(tf, page_points);
            draw_eight_handle_box(frame, bounds, tf, outline_stroke);
            if let Some((_, tip_vis, _)) = bubble_tail_info(ann, tf, page_points) {
                let tip = tf.vis_to_screen(tip_vis);
                draw_tail_diamond(frame, tip);
            }
        }
    }
}

fn draw_tail_diamond(frame: &mut Frame, center: Point) {
    let r = 5.0;
    let diamond = Path::new(|b| {
        b.move_to(Point::new(center.x, center.y - r));
        b.line_to(Point::new(center.x + r, center.y));
        b.line_to(Point::new(center.x, center.y + r));
        b.line_to(Point::new(center.x - r, center.y));
        b.close();
    });
    frame.fill(&diamond, TAIL_HANDLE_AMBER);
    frame.stroke(
        &diamond,
        Stroke::default().with_width(1.4).with_color(Color::WHITE),
    );
}

fn draw_eight_handle_box(
    frame: &mut Frame,
    bounds: super::geometry::VisRect,
    tf: PageTransform,
    outline_stroke: Stroke<'_>,
) {
    let tl = tf.vis_to_screen(VisPoint::new(bounds.x0, bounds.y0));
    let br = tf.vis_to_screen(VisPoint::new(bounds.x1, bounds.y1));
    let size = Size::new((br.x - tl.x).max(0.5), (br.y - tl.y).max(0.5));
    frame.stroke(&Path::rectangle(tl, size), outline_stroke);

    for handle in Handle::ALL {
        let p = tf.vis_to_screen(handle.pos(bounds));
        draw_handle_square(frame, p);
    }
}

fn draw_handle_square(frame: &mut Frame, center: Point) {
    let half = HANDLE_SIZE * 0.5;
    let rect = Rectangle::new(
        Point::new(center.x - half, center.y - half),
        Size::new(HANDLE_SIZE, HANDLE_SIZE),
    );
    frame.fill_rectangle(rect.position(), rect.size(), Color::WHITE);
    frame.stroke(
        &Path::rectangle(rect.position(), rect.size()),
        Stroke::default().with_width(1.25).with_color(SELECTION_BLUE),
    );
}

fn draw_annotation(frame: &mut Frame, ann: &Annotation, tf: PageTransform, page_points: Size) {
    let style = ann.style;
    let stroke_color = rgba_with_opacity(style.color, style.opacity);
    let fill_color = rgba_with_opacity(style.fill_color, style.opacity);
    let stroke_px = tf.stroke_px(style.stroke_width, page_points);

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
            if radius > 0.25 {
                let path = rounded_rect_path(tl, size, radius);
                if style.fill_enabled {
                    frame.fill(&path, fill_color);
                }
                if style.stroke_width > 0.05 {
                    frame.stroke(
                        &path,
                        Stroke::default()
                            .with_width(stroke_px)
                            .with_color(stroke_color)
                            .with_line_join(LineJoin::Round),
                    );
                }
            } else {
                if style.fill_enabled {
                    frame.fill_rectangle(tl, size, fill_color);
                }
                if style.stroke_width > 0.05 {
                    frame.stroke(
                        &Path::rectangle(tl, size),
                        Stroke::default()
                            .with_width(stroke_px)
                            .with_color(stroke_color)
                            .with_line_join(LineJoin::Miter),
                    );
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
            let path = ellipse_path(cx, cy, rx, ry);
            if style.fill_enabled {
                frame.fill(&path, fill_color);
            }
            if style.stroke_width > 0.05 {
                frame.stroke(
                    &path,
                    Stroke::default()
                        .with_width(stroke_px)
                        .with_color(stroke_color),
                );
            }
        }
        Shape::Line { start, end } => {
            let p0 = tf.norm_to_screen(*start);
            let p1 = tf.norm_to_screen(*end);
            frame.stroke(
                &Path::line(p0, p1),
                Stroke::default()
                    .with_width(stroke_px)
                    .with_color(stroke_color)
                    .with_line_cap(LineCap::Round),
            );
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
            let ux = dx / len;
            let uy = dy / len;
            let px = -uy;
            let py = ux;

            let head_len = (stroke_px * 4.4).clamp(10.0, 38.0).min(len * 0.75);
            let head_half_w = head_len * 0.42;
            let shaft_end = Point::new(p1.x - ux * head_len * 0.65, p1.y - uy * head_len * 0.65);

            frame.stroke(
                &Path::line(p0, shaft_end),
                Stroke::default()
                    .with_width(stroke_px)
                    .with_color(stroke_color)
                    .with_line_cap(LineCap::Round),
            );

            let base = Point::new(p1.x - ux * head_len, p1.y - uy * head_len);
            let left = Point::new(base.x + px * head_half_w, base.y + py * head_half_w);
            let right = Point::new(base.x - px * head_half_w, base.y - py * head_half_w);
            let head = Path::new(|b| {
                b.move_to(p1);
                b.line_to(left);
                b.line_to(right);
                b.close();
            });
            frame.fill(&head, stroke_color);
        }
        Shape::Highlight { quads } => {
            for (a, b) in quads {
                let (tl, size) = highlight_screen_rect(*a, *b, tf);
                if size.width < 0.5 || size.height < 0.5 {
                    continue;
                }
                frame.fill(&rounded_rect_path(tl, size, 2.5), stroke_color);
            }
        }
        Shape::Freehand { points } => {
            if points.is_empty() {
                return;
            }
            if points.len() == 1 {
                let p = tf.norm_to_screen(points[0].0);
                frame.fill(&Path::circle(p, stroke_px * 0.5), stroke_color);
                return;
            }
            let screen_pts: Vec<Point> = points.iter().map(|(p, _)| tf.norm_to_screen(*p)).collect();
            let path = smooth_freehand_path(&screen_pts);
            frame.stroke(
                &path,
                Stroke::default()
                    .with_width(stroke_px)
                    .with_color(stroke_color)
                    .with_line_cap(LineCap::Round)
                    .with_line_join(LineJoin::Round),
            );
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
                        frame.fill_text(CanvasText {
                            content: para.text.to_string(),
                            position: Point::new(pos.x, pos.y + para.y_offset),
                            max_width: f32::INFINITY,
                            color: stroke_color,
                            size: font_px.into(),
                            line_height: iced::widget::text::LineHeight::Relative(line_h),
                            font: crate::ui::font(),
                            shaping: iced::widget::text::Shaping::Advanced,
                            ..CanvasText::default()
                        });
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
                    let clip = Rectangle::new(tl, size);
                    frame.with_clip(clip, |frame| {
                        for para in paragraphs {
                            if para.text.is_empty() {
                                continue;
                            }
                            frame.fill_text(CanvasText {
                                content: para.text.to_string(),
                                position: Point::new(tl.x, tl.y + para.y_offset),
                                max_width: size.width,
                                color: stroke_color,
                                size: font_px.into(),
                                line_height: iced::widget::text::LineHeight::Relative(line_h),
                                font: crate::ui::font(),
                                shaping: iced::widget::text::Shaping::Advanced,
                                ..CanvasText::default()
                            });
                        }
                    });
                }
            }
        }
        Shape::Bubble {
            anchor,
            kind,
            tail,
            content,
        } => {
            let font_px = tf.stroke_px(style.font_size, page_points).max(8.0);
            let bounds = ann.visual_bounds(tf, page_points);
            let tl = tf.vis_to_screen(VisPoint::new(bounds.x0, bounds.y0));
            let br = tf.vis_to_screen(VisPoint::new(bounds.x1, bounds.y1));
            let body = Rectangle::new(
                tl,
                Size::new((br.x - tl.x).max(1.0), (br.y - tl.y).max(1.0)),
            );
            let _ = anchor;
            let fixed_width = matches!(kind, TextKind::Area { .. });
            bubble::draw_bubble(frame, body, *tail, content, font_px, fixed_width, style);
        }
    }
}

/// Builds a smooth quadratic midpoint curve through sampled freehand points.
fn smooth_freehand_path(pts: &[Point]) -> Path {
    Path::new(|b| {
        b.move_to(pts[0]);
        if pts.len() == 2 {
            b.line_to(pts[1]);
            return;
        }
        for i in 1..pts.len() - 1 {
            let mid = Point::new(
                (pts[i].x + pts[i + 1].x) * 0.5,
                (pts[i].y + pts[i + 1].y) * 0.5,
            );
            b.quadratic_curve_to(pts[i], mid);
        }
        if let Some(&last) = pts.last() {
            b.line_to(last);
        }
    })
}

fn highlight_screen_rect(
    a: super::geometry::NormPoint,
    b: super::geometry::NormPoint,
    tf: PageTransform,
) -> (Point, Size) {
    let p0 = tf.norm_to_screen(a);
    let p1 = tf.norm_to_screen(b);
    let pad_y = 1.0;
    let tl = Point::new(p0.x.min(p1.x), p0.y.min(p1.y) - pad_y);
    let size = Size::new((p1.x - p0.x).abs(), (p1.y - p0.y).abs() + pad_y * 2.0);
    (tl, size)
}

fn rounded_rect_path(tl: Point, size: Size, radius: f32) -> Path {
    let r = radius.min(size.width * 0.5).min(size.height * 0.5).max(0.0);
    let x0 = tl.x;
    let y0 = tl.y;
    let x1 = tl.x + size.width;
    let y1 = tl.y + size.height;
    let k = r * KAPPA;
    Path::new(|b| {
        b.move_to(Point::new(x0 + r, y0));
        b.line_to(Point::new(x1 - r, y0));
        b.bezier_curve_to(
            Point::new(x1 - r + k, y0),
            Point::new(x1, y0 + r - k),
            Point::new(x1, y0 + r),
        );
        b.line_to(Point::new(x1, y1 - r));
        b.bezier_curve_to(
            Point::new(x1, y1 - r + k),
            Point::new(x1 - r + k, y1),
            Point::new(x1 - r, y1),
        );
        b.line_to(Point::new(x0 + r, y1));
        b.bezier_curve_to(
            Point::new(x0 + r - k, y1),
            Point::new(x0, y1 - r + k),
            Point::new(x0, y1 - r),
        );
        b.line_to(Point::new(x0, y0 + r));
        b.bezier_curve_to(
            Point::new(x0, y0 + r - k),
            Point::new(x0 + r - k, y0),
            Point::new(x0 + r, y0),
        );
        b.close();
    })
}

fn ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Path {
    let kx = rx * KAPPA;
    let ky = ry * KAPPA;
    Path::new(|b| {
        b.move_to(Point::new(cx, cy - ry));
        b.bezier_curve_to(
            Point::new(cx + kx, cy - ry),
            Point::new(cx + rx, cy - ky),
            Point::new(cx + rx, cy),
        );
        b.bezier_curve_to(
            Point::new(cx + rx, cy + ky),
            Point::new(cx + kx, cy + ry),
            Point::new(cx, cy + ry),
        );
        b.bezier_curve_to(
            Point::new(cx - kx, cy + ry),
            Point::new(cx - rx, cy + ky),
            Point::new(cx - rx, cy),
        );
        b.bezier_curve_to(
            Point::new(cx - rx, cy - ky),
            Point::new(cx - kx, cy - ry),
            Point::new(cx, cy - ry),
        );
        b.close();
    })
}
