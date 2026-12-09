//! Screen-tolerance hit testing for vector annotations.
//!
//! Mirrors Illustrator / VectorCraft semantics:
//! - Filled closed shapes (`Rect` / `Ellipse` with `fill_enabled`) hit anywhere inside;
//! - Unfilled closed shapes only hit on their stroke perimeter so PDF text inside
//!   a frame remains directly selectable (1B Smart Unified Select);
//! - `Line`, `Arrow`, and `Highlight` use exact point-to-segment distance.

use iced::Size;

use super::geometry::{PaperFrame, VisPoint, VisRect};
use super::model::{Annotation, Shape};
use super::paths;

/// Base screen-pixel hit tolerance around thin strokes.
pub const HIT_TOLERANCE_PX: f32 = 6.0;

/// Returns `true` if `point` (in visual page space) hits `ann`.
pub fn hit_annotation(
    ann: &Annotation,
    point: VisPoint,
    tf: PaperFrame,
    page_points: Size,
) -> bool {
    let point = if ann.rotation.abs() > 1e-5 && ann.supports_rotation() {
        let center = ann.visual_bounds(tf, page_points).center();
        super::geometry::rotate_vis(point, center, -ann.rotation)
    } else {
        point
    };
    let stroke_px = tf.stroke_px(ann.style.stroke_width);
    let tol = tf.px_to_vis(stroke_px * 0.5 + HIT_TOLERANCE_PX);

    match &ann.shape {
        Shape::Rect { a, b } => {
            let r = VisRect::from_points(tf.norm_to_vis(*a), tf.norm_to_vis(*b));
            if !r.inflate(tol, tol).contains(point) {
                return false;
            }
            if ann.style.fill_enabled {
                return true;
            }
            // Unfilled rectangle: hit any of the 4 edges within `tol`.
            let inner = r.inflate(-tol, -tol);
            let inside_hole = inner.x0 < inner.x1 && inner.y0 < inner.y1 && inner.contains(point);
            !inside_hole
        }
        Shape::Image { a, b, .. } => {
            let r = VisRect::from_points(tf.norm_to_vis(*a), tf.norm_to_vis(*b));
            r.inflate(tol, tol).contains(point)
        }
        Shape::Ellipse { a, b } => {
            let r = VisRect::from_points(tf.norm_to_vis(*a), tf.norm_to_vis(*b));
            if !r.inflate(tol, tol).contains(point) {
                return false;
            }
            let c = r.center();
            let rx = (r.width() * 0.5).max(1e-5);
            let ry = (r.height() * 0.5).max(1e-5);
            let dx = point.x - c.x;
            let dy = point.y - c.y;
            let outer_rx = rx + tol;
            let outer_ry = ry + tol;
            let outer = (dx / outer_rx).powi(2) + (dy / outer_ry).powi(2);
            if outer > 1.0 {
                return false;
            }
            if ann.style.fill_enabled {
                return true;
            }
            let inner_rx = rx - tol;
            let inner_ry = ry - tol;
            if inner_rx <= 0.0 || inner_ry <= 0.0 {
                return true;
            }
            let inner = (dx / inner_rx).powi(2) + (dy / inner_ry).powi(2);
            inner >= 1.0
        }
        Shape::Line { start, end } | Shape::Arrow { start, end } => {
            let a = tf.norm_to_vis(*start);
            let b = tf.norm_to_vis(*end);
            point_to_segment_distance(point, a, b) <= tol
        }
        Shape::Highlight { quads } => {
            let pad = tf.px_to_vis(2.0);
            quads.iter().any(|(a, b)| {
                let r = VisRect::from_points(tf.norm_to_vis(*a), tf.norm_to_vis(*b));
                r.inflate(pad, pad).contains(point)
            })
        }
        Shape::Freehand { points } => {
            if points.is_empty() {
                return false;
            }
            // Widen to the thickest sample. Never tighter than the nominal
            // stroke, so a light pen stroke stays as easy to grab as a mouse stroke.
            let max_factor = points
                .iter()
                .map(|(_, pressure)| paths::pressure_width_factor(*pressure))
                .fold(1.0, f32::max);
            let tol = tf.px_to_vis(stroke_px * 0.5 * max_factor + HIT_TOLERANCE_PX);
            if points.len() == 1 {
                return point.distance(tf.norm_to_vis(points[0].0)) <= tol;
            }
            for pair in points.windows(2) {
                let a = tf.norm_to_vis(pair[0].0);
                let b = tf.norm_to_vis(pair[1].0);
                if point_to_segment_distance(point, a, b) <= tol {
                    return true;
                }
            }
            false
        }
        Shape::Text { .. } | Shape::Bubble { .. } => {
            let pad = tf.px_to_vis(4.0);
            ann.visual_bounds(tf, page_points)
                .inflate(pad, pad)
                .contains(point)
        }
    }
}

/// Shortest Euclidean distance from point `p` to line segment `a..=b`.
pub fn point_to_segment_distance(p: VisPoint, a: VisPoint, b: VisPoint) -> f32 {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let len_sq = abx * abx + aby * aby;
    if len_sq < 1e-10 {
        return p.distance(a);
    }
    let t = (((p.x - a.x) * abx + (p.y - a.y) * aby) / len_sq).clamp(0.0, 1.0);
    let proj = VisPoint::new(a.x + t * abx, a.y + t * aby);
    p.distance(proj)
}

#[cfg(test)]
mod tests {
    use iced::{Point, Rectangle};

    use super::*;
    use crate::annotation::geometry::{NormPoint, VisPoint};
    use crate::annotation::model::{AnnotationId, AnnotationStyle};

    fn tf() -> PaperFrame {
        PaperFrame::identity(
            Rectangle::new(Point::ORIGIN, Size::new(600.0, 800.0)),
            Size::new(600.0, 800.0),
        )
    }

    #[test]
    fn unfilled_rect_hits_edges_but_leaves_center_for_text_selection() {
        let tf = tf();
        let page = Size::new(612.0, 792.0);
        let ann = Annotation {
            id: AnnotationId(1),
            shape: Shape::Rect {
                a: NormPoint::new(0.2, 0.2),
                b: NormPoint::new(0.8, 0.8),
            },
            style: AnnotationStyle::default_shape(),
            rotation: 0.0,
        };

        // Edge hit succeeds.
        assert!(hit_annotation(
            &ann,
            tf.norm_to_vis(NormPoint::new(0.2, 0.5)),
            tf,
            page
        ));
        // Interior of unfilled rect does NOT hijack clicks (1B Smart Select).
        assert!(!hit_annotation(
            &ann,
            tf.norm_to_vis(NormPoint::new(0.5, 0.5)),
            tf,
            page
        ));

        // When fill is enabled, interior hits.
        let mut filled = ann;
        filled.style.fill_enabled = true;
        assert!(hit_annotation(
            &filled,
            tf.norm_to_vis(NormPoint::new(0.5, 0.5)),
            tf,
            page
        ));
    }

    #[test]
    fn diagonal_line_rejects_far_points_inside_bbox() {
        let tf = tf();
        let page = Size::new(612.0, 792.0);
        let line = Annotation {
            id: AnnotationId(2),
            shape: Shape::Line {
                start: NormPoint::new(0.1, 0.1),
                end: NormPoint::new(0.9, 0.9),
            },
            style: AnnotationStyle::default_shape(),
            rotation: 0.0,
        };
        assert!(hit_annotation(
            &line,
            tf.norm_to_vis(NormPoint::new(0.5, 0.5)),
            tf,
            page
        ));
        assert!(!hit_annotation(
            &line,
            tf.norm_to_vis(NormPoint::new(0.9, 0.1)),
            tf,
            page
        ));
    }

    #[test]
    fn heavy_pen_pressure_widens_the_freehand_hit_area() {
        let tf = tf();
        let page = Size::new(600.0, 800.0);
        let style = AnnotationStyle {
            stroke_width: 40.0,
            ..AnnotationStyle::default_shape()
        };
        let stroke = |pressure: f32| Annotation {
            id: AnnotationId(3),
            shape: Shape::Freehand {
                points: vec![
                    (NormPoint::new(0.2, 0.5), pressure),
                    (NormPoint::new(0.8, 0.5), pressure),
                ],
            },
            style,
            rotation: 0.0,
        };
        // 28px off the stroke: outside the nominal radius, inside the 2x heavy radius.
        let beside = VisPoint::new(0.375, 0.5 + 28.0 / 800.0);
        assert!(hit_annotation(&stroke(1.0), beside, tf, page));
        assert!(!hit_annotation(&stroke(0.5), beside, tf, page));
    }
}
