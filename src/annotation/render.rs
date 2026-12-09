//! Vector annotation renderer drawn onto an `iced::widget::canvas::Frame`.
//!
//! Renders committed annotations per visible page, live in-flight draw previews,
//! Area Type box previews, and Illustrator-style selection bounding boxes, 8 handles,
//! and VectorCraft's Point/Area Type conversion widget circle.

use iced::widget::canvas::{Frame, LineCap, LineJoin, Path, Stroke, Text as CanvasText};
use iced::{Color, Point, Rectangle, Size};

use super::bbox::Handle;
use super::bubble;
use super::geometry::{PageView, PaperFrame, VisPoint};
use super::interaction::{bubble_tail_info, live_bubble_edit_rect, type_widget_info};
use super::model::{
    Annotation, PageSourceId, Shape, TextKind, area_text_lines, layout_text_paragraphs,
    rgba_with_opacity,
};
use super::paths;
use super::state::AnnotationState;

/// Canonical PDF-canvas selection blue (`#007AFF`), shared with the UI theme.
const SELECTION_BLUE: Color = crate::ui::theme::SYSTEM_BLUE_LIGHT;
/// Keynote/Figma-style callout tail handle amber (`#F59E0B`).
const TAIL_HANDLE_AMBER: Color = Color::from_rgb(0.961, 0.620, 0.043);
const HANDLE_SIZE: f32 = 6.5;
const TYPE_WIDGET_RADIUS: f32 = 4.0;

/// Returns `true` when `source` has at least one annotation, live preview, or
/// active bubble backdrop to render on screen.
pub fn page_has_content(state: &AnnotationState, source: PageSourceId) -> bool {
    if !state.visible {
        return false;
    }
    state
        .page_annotations(source)
        .is_some_and(|list| !list.is_empty())
        || state.preview_on(source).is_some()
        || state.area_text_preview_on(source).is_some()
        || state
            .active_text_edit()
            .is_some_and(|edit| edit.source == source)
}

/// Draws all visible annotations for a single page inside `frame` without
/// installing an inner `with_clip`, so callers driving a rotation/delete
/// animation can inherit their outer transform matrix intact.
pub fn draw_page_annotations_unclipped<'a>(
    frame: &mut Frame,
    state: &'a AnnotationState,
    source: PageSourceId,
    view: PageView,
    show_selection: bool,
) -> Option<&'a Annotation> {
    if !state.visible {
        return None;
    }

    let editing_text_id = state.active_text_edit().and_then(|e| e.editing_id);
    let selected_id = show_selection.then(|| state.selected_on(source)).flatten();
    let mut selected_ann = None;

    view.with_canvas_transform(frame, |frame, paper| {
        if let Some(list) = state.page_annotations(source) {
            for ann in list {
                // Skip static text currently shadowed by the live inline IME editor.
                if editing_text_id == Some(ann.id) {
                    continue;
                }
                draw_annotation(frame, ann, paper);
                if selected_id == Some(ann.id) {
                    selected_ann = Some(ann);
                }
            }
        }
        if let Some(preview) = state.preview_on(source) {
            draw_annotation(frame, preview, paper);
        }
        if let Some(area_rect) = state.area_text_preview_on(source) {
            let tl = paper.vis_to_screen(VisPoint::new(area_rect.x0, area_rect.y0));
            let br = paper.vis_to_screen(VisPoint::new(area_rect.x1, area_rect.y1));
            let size = Size::new((br.x - tl.x).max(1.0), (br.y - tl.y).max(1.0));
            frame.fill_rectangle(
                tl,
                size,
                Color {
                    a: 0.06,
                    ..SELECTION_BLUE
                },
            );
            frame.stroke(
                &Path::rectangle(tl, size),
                Stroke::default()
                    .with_width(1.25)
                    .with_color(SELECTION_BLUE),
            );
        }
    });

    selected_ann
}

/// Draws all visible annotations for a single page inside `frame`, clipped to
/// `view.rect`, and returns the selected annotation on this page (if any) so its
/// selection box & handles can be painted cleanly above the page clip.
pub fn draw_page_annotations<'a>(
    frame: &mut Frame,
    state: &'a AnnotationState,
    source: PageSourceId,
    view: PageView,
    show_selection: bool,
) -> Option<&'a Annotation> {
    if !state.visible {
        return None;
    }

    let mut selected_ann = None;
    frame.with_clip(view.rect, |frame| {
        selected_ann = draw_page_annotations_unclipped(frame, state, source, view, show_selection);
        // Live breathing bubble card & concave tail drawn beneath the transparent `text_editor`
        // in upright screen space so it aligns with the horizontal IME overlay.
        if let Some(edit) = state.active_text_edit()
            && edit.source == source
            && let Some((body_rect, tail, metrics)) = live_bubble_edit_rect(edit, view)
        {
            bubble::draw_bubble_backdrop(frame, body_rect, tail, metrics.font_px, edit.style);
        }
    });

    selected_ann
}

/// Draws committed annotations for `source` directly in thumbnail `view`
/// coordinates without an inner `with_clip` (for animated thumbnails whose
/// outer `frame` carries a rotation/scale transform).
pub fn draw_thumbnail_annotations_unclipped(
    frame: &mut Frame,
    state: &AnnotationState,
    source: PageSourceId,
    view: PageView,
) -> bool {
    if !state.visible
        || view.rect.width < 1.0
        || view.rect.height < 1.0
        || view.page_points.width <= 0.0
        || view.page_points.height <= 0.0
    {
        return false;
    }
    let Some(list) = state.page_annotations(source) else {
        return false;
    };
    if list.is_empty() {
        return false;
    }
    view.with_canvas_transform(frame, |frame, paper| {
        for ann in list {
            draw_thumbnail_annotation(frame, ann, paper);
        }
    });
    true
}

/// Draws committed annotations for `source` directly in thumbnail `view`
/// coordinates, clipped strictly to `view.rect` (used by Sidebar & Organizer).
///
/// Must be submitted inside a dedicated `renderer.with_layer` above the base
/// PDF thumbnail images so vector meshes render on top of `draw_image`.
pub fn draw_thumbnail_annotations(
    frame: &mut Frame,
    state: &AnnotationState,
    source: PageSourceId,
    view: PageView,
) -> bool {
    if !state.visible
        || view.rect.width < 1.0
        || view.rect.height < 1.0
        || view.page_points.width <= 0.0
        || view.page_points.height <= 0.0
    {
        return false;
    }
    let Some(list) = state.page_annotations(source) else {
        return false;
    };
    if list.is_empty() {
        return false;
    }
    frame.with_clip(view.rect, |frame| {
        let _ = draw_thumbnail_annotations_unclipped(frame, state, source, view);
    });
    true
}

fn draw_thumbnail_annotation(frame: &mut Frame, ann: &Annotation, paper: PaperFrame) {
    if ann.rotation.abs() > 1e-5 && ann.supports_rotation() {
        let center = if matches!(ann.shape, Shape::Bubble { .. }) {
            let page_tf = PaperFrame::identity(
                Rectangle::new(Point::ORIGIN, paper.page_points),
                paper.page_points,
            );
            let b = ann.visual_bounds(page_tf, paper.page_points);
            let sx = paper.rect.width / paper.page_points.width;
            let sy = paper.rect.height / paper.page_points.height;
            let c = page_tf.vis_to_screen(b.center());
            Point::new(paper.rect.x + c.x * sx, paper.rect.y + c.y * sy)
        } else {
            paper.vis_to_screen(ann.visual_bounds(paper, paper.page_points).center())
        };
        frame.with_save(|frame| {
            frame.translate(iced::Vector::new(center.x, center.y));
            frame.rotate(ann.rotation);
            frame.translate(iced::Vector::new(-center.x, -center.y));
            draw_thumbnail_annotation_local(frame, ann, paper);
        });
    } else {
        draw_thumbnail_annotation_local(frame, ann, paper);
    }
}

fn draw_thumbnail_annotation_local(frame: &mut Frame, ann: &Annotation, paper: PaperFrame) {
    let style = ann.style;
    let picture = paper.rect;
    let page_points = paper.page_points;
    match &ann.shape {
        Shape::Text {
            anchor,
            kind,
            content,
        } => {
            if content.is_empty() {
                return;
            }
            let stroke_color = rgba_with_opacity(style.color, style.opacity);
            let font_px = paper.stroke_px(style.font_size).max(2.0);
            let line_h = style.line_height.max(1.0);
            match *kind {
                TextKind::Point => {
                    let pos = paper.norm_to_screen(*anchor);
                    let max_w = (picture.x + picture.width - pos.x).max(font_px);
                    frame.fill_text(CanvasText {
                        content: content.clone(),
                        position: pos,
                        max_width: max_w,
                        color: stroke_color,
                        size: font_px.into(),
                        line_height: iced::widget::text::LineHeight::Relative(line_h),
                        font: crate::ui::font(),
                        shaping: iced::widget::text::Shaping::Advanced,
                        ..CanvasText::default()
                    });
                }
                TextKind::Area { end } => {
                    let p0 = paper.norm_to_screen(*anchor);
                    let p1 = paper.norm_to_screen(end);
                    let tl = Point::new(p0.x.min(p1.x), p0.y.min(p1.y));
                    let size = Size::new(
                        (p1.x - p0.x).abs().max(font_px),
                        (p1.y - p0.y).abs().max(font_px * line_h),
                    );
                    if Rectangle::new(tl, size).intersection(&picture).is_none() {
                        return;
                    }
                    draw_area_text(
                        frame,
                        content,
                        AreaTextPaint {
                            origin: tl,
                            size,
                            font_px,
                            line_height: line_h,
                            paragraph_spacing: style.paragraph_spacing,
                            color: stroke_color,
                        },
                    );
                }
            }
        }
        Shape::Bubble { tail, content, .. } => {
            let page_tf =
                PaperFrame::identity(Rectangle::new(Point::ORIGIN, page_points), page_points);
            let b = ann.visual_bounds(page_tf, page_points);
            let p0 = page_tf.vis_to_screen(VisPoint::new(b.x0, b.y0));
            let p1 = page_tf.vis_to_screen(VisPoint::new(b.x1, b.y1));
            let sx = picture.width / page_points.width;
            let sy = picture.height / page_points.height;
            let body = Rectangle::new(
                Point::new(picture.x + p0.x * sx, picture.y + p0.y * sy),
                Size::new(((p1.x - p0.x) * sx).max(4.0), ((p1.y - p0.y) * sy).max(4.0)),
            );
            let font_px = paper.stroke_px(style.font_size);
            let metrics = bubble::BubbleMetrics::for_font(font_px.max(1.0));
            let bp = bubble::BubblePalette::from_style(style);
            let path = bubble::build_bubble_path(body, *tail, metrics, 0.0);
            frame.fill(&path, bp.bg);
            frame.stroke(
                &path,
                Stroke::default().with_width(0.75).with_color(bp.border),
            );
            if !content.is_empty() && font_px >= 2.0 && body.width > 6.0 && body.height > 4.0 {
                let pad_x = (body.width * 0.12).min(4.0);
                let pad_y = (body.height * 0.14).min(3.0);
                let text_rect = Rectangle::new(
                    Point::new(body.x + pad_x, body.y + pad_y),
                    Size::new(
                        (body.width - pad_x * 2.0).max(1.0),
                        (body.height - pad_y * 2.0).max(1.0),
                    ),
                );
                if text_rect.intersection(&picture).is_some() {
                    frame.fill_text(CanvasText {
                        content: content.clone(),
                        position: text_rect.position(),
                        max_width: text_rect.width,
                        color: bp.text,
                        size: font_px.into(),
                        line_height: iced::widget::text::LineHeight::Relative(1.35),
                        font: crate::ui::font(),
                        shaping: iced::widget::text::Shaping::Advanced,
                        ..CanvasText::default()
                    });
                }
            }
        }
        _ => {
            draw_annotation_local(frame, ann, paper);
        }
    }
}

/// Draws the Illustrator selection bounding box, 8 handles, and VectorCraft's
/// Point/Area Type conversion widget circle unclipped over the page.
/// When `allow_point_text_box` is `true` (`ToolId::Scale`), Point Type also
/// displays its 8 resize handles so its font size can be scaled interactively.
pub fn draw_selection_overlay(
    frame: &mut Frame,
    ann: &Annotation,
    view: PageView,
    allow_point_text_box: bool,
) {
    view.with_canvas_transform(frame, |frame, paper| {
        if ann.rotation.abs() > 1e-5 && ann.supports_rotation() {
            let center = paper.vis_to_screen(ann.visual_bounds(paper, paper.page_points).center());
            frame.with_save(|frame| {
                frame.translate(iced::Vector::new(center.x, center.y));
                frame.rotate(ann.rotation);
                frame.translate(iced::Vector::new(-center.x, -center.y));
                draw_selection_overlay_local(frame, ann, paper, allow_point_text_box);
            });
        } else {
            draw_selection_overlay_local(frame, ann, paper, allow_point_text_box);
        }
    });
}

fn draw_selection_overlay_local(
    frame: &mut Frame,
    ann: &Annotation,
    tf: PaperFrame,
    allow_point_text_box: bool,
) {
    let page_points = tf.page_points;
    let outline_stroke = Stroke::default().with_width(1.0).with_color(SELECTION_BLUE);

    match &ann.shape {
        Shape::Line { start, end } | Shape::Arrow { start, end } => {
            let p0 = tf.norm_to_screen(*start);
            let p1 = tf.norm_to_screen(*end);
            frame.stroke(&Path::line(p0, p1), outline_stroke);
            draw_handle_square(frame, p0);
            draw_handle_square(frame, p1);
        }
        Shape::Rect { .. }
        | Shape::Ellipse { .. }
        | Shape::Freehand { .. }
        | Shape::Image { .. } => {
            let bounds = ann.visual_bounds(tf, page_points);
            draw_eight_handle_box(frame, bounds, tf, outline_stroke);
        }
        Shape::Highlight { quads } => {
            let unit_px = tf.stroke_px(1.0);
            for (a, b) in quads {
                let (rect, radius) = paths::highlight_quad_screen(*a, *b, tf, unit_px);
                frame.stroke(&rounded_rect_path(rect, radius), outline_stroke);
            }
        }
        Shape::Text { kind, .. } => {
            let bounds = ann.visual_bounds(tf, page_points);
            match kind {
                TextKind::Area { .. } => {
                    draw_eight_handle_box(frame, bounds, tf, outline_stroke);
                }
                TextKind::Point if allow_point_text_box => {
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
                frame.fill(
                    &circle,
                    if is_area {
                        SELECTION_BLUE
                    } else {
                        Color::WHITE
                    },
                );
                frame.stroke(
                    &circle,
                    Stroke::default()
                        .with_width(1.25)
                        .with_color(SELECTION_BLUE),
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
    tf: PaperFrame,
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
        Stroke::default()
            .with_width(1.25)
            .with_color(SELECTION_BLUE),
    );
}

fn draw_annotation(frame: &mut Frame, ann: &Annotation, tf: PaperFrame) {
    if ann.rotation.abs() > 1e-5 && ann.supports_rotation() {
        let center = tf.vis_to_screen(ann.visual_bounds(tf, tf.page_points).center());
        frame.with_save(|frame| {
            frame.translate(iced::Vector::new(center.x, center.y));
            frame.rotate(ann.rotation);
            frame.translate(iced::Vector::new(-center.x, -center.y));
            draw_annotation_local(frame, ann, tf);
        });
    } else {
        draw_annotation_local(frame, ann, tf);
    }
}

fn draw_annotation_local(frame: &mut Frame, ann: &Annotation, tf: PaperFrame) {
    let page_points = tf.page_points;
    let style = ann.style;
    let stroke_color = rgba_with_opacity(style.color, style.opacity);
    let fill_color = rgba_with_opacity(style.fill_color, style.opacity);
    let stroke_px = tf.stroke_px(style.stroke_width);
    let unit_px = tf.stroke_px(1.0);

    match &ann.shape {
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
            if radius > 0.25 {
                let path = rounded_rect_path(Rectangle::new(tl, size), radius);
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
        Shape::Image { a, b, png, .. } => {
            let p0 = tf.norm_to_screen(*a);
            let p1 = tf.norm_to_screen(*b);
            let tl = Point::new(p0.x.min(p1.x), p0.y.min(p1.y));
            let size = Size::new((p1.x - p0.x).abs(), (p1.y - p0.y).abs());
            if size.width >= 0.5
                && size.height >= 0.5
                && let Some(cached) = super::image_store::cached_image(png, 0)
            {
                frame.draw_image(
                    Rectangle::new(tl, size),
                    iced::advanced::image::Image::new(cached.handle).opacity(style.opacity),
                );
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
            let Some(arrow) = paths::compute_arrow(p0, p1, stroke_px, unit_px) else {
                return;
            };

            frame.stroke(
                &Path::line(arrow.shaft_start, arrow.shaft_end),
                Stroke::default()
                    .with_width(stroke_px)
                    .with_color(stroke_color)
                    .with_line_cap(LineCap::Round),
            );

            let head = Path::new(|b| {
                b.move_to(arrow.tip);
                b.line_to(arrow.left);
                b.line_to(arrow.right);
                b.close();
            });
            frame.fill(&head, stroke_color);
        }
        Shape::Highlight { quads } => {
            for (a, b) in quads {
                let (rect, radius) = paths::highlight_quad_screen(*a, *b, tf, unit_px);
                if rect.width < 0.5 || rect.height < 0.5 {
                    continue;
                }
                frame.fill(&rounded_rect_path(rect, radius), stroke_color);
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
                let path = paths::canvas_path(|sink| paths::emit_pressure_ribbon(sink, &ribbon));
                frame.fill(&path, stroke_color);
                return;
            }
            if points.len() == 1 {
                let p = tf.norm_to_screen(points[0].0);
                frame.fill(&Path::circle(p, stroke_px * 0.5), stroke_color);
                return;
            }
            let screen_pts: Vec<Point> =
                points.iter().map(|(p, _)| tf.norm_to_screen(*p)).collect();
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
            let font_px = tf.stroke_px(style.font_size).max(1.0);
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
                    draw_area_text(
                        frame,
                        content,
                        AreaTextPaint {
                            origin: tl,
                            size,
                            font_px,
                            line_height: line_h,
                            paragraph_spacing: style.paragraph_spacing,
                            color: stroke_color,
                        },
                    );
                }
            }
        }
        Shape::Bubble {
            anchor,
            kind,
            tail,
            content,
        } => {
            let font_px = tf.stroke_px(style.font_size).max(1.0);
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

struct AreaTextPaint {
    origin: Point,
    size: Size,
    font_px: f32,
    line_height: f32,
    paragraph_spacing: f32,
    color: Color,
}

/// Draws Area Type text that fits in `paint.size`. Lines past the frame are not
/// emitted, so a page rotation can transform the same ink without a clip.
fn draw_area_text(frame: &mut Frame, content: &str, paint: AreaTextPaint) {
    for line in area_text_lines(
        content,
        paint.font_px,
        paint.size.width,
        paint.size.height,
        paint.line_height,
        paint.paragraph_spacing,
    ) {
        frame.fill_text(CanvasText {
            content: line.text,
            position: Point::new(paint.origin.x, paint.origin.y + line.y),
            max_width: f32::INFINITY,
            color: paint.color,
            size: paint.font_px.into(),
            line_height: iced::widget::text::LineHeight::Relative(paint.line_height),
            font: crate::ui::font(),
            shaping: iced::widget::text::Shaping::Advanced,
            ..CanvasText::default()
        });
    }
}

/// Builds a smooth quadratic midpoint curve through sampled freehand points.
fn smooth_freehand_path(pts: &[Point]) -> Path {
    paths::canvas_path(|sink| paths::emit_smooth_freehand(sink, pts))
}

fn rounded_rect_path(rect: Rectangle, radius: f32) -> Path {
    paths::canvas_path(|sink| paths::emit_rounded_rect(sink, rect, radius))
}

fn ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Path {
    paths::canvas_path(|sink| paths::emit_ellipse(sink, cx, cy, rx, ry))
}
