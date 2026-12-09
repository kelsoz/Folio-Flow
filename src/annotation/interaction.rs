//! Illustrator-style pointer interaction engine for annotations.

use iced::widget::text_editor;
use iced::{Point, Rectangle, Size, mouse};

use crate::engine::Granularity;

use super::bbox::{self, Handle};
use super::bubble::{
    BubbleMetrics, BubbleTail, body_tl_for_tip, project_tail_from_point, tail_tip_screen,
};
use super::geometry::{
    NormPoint, PageView, PaperFrame, VisPoint, VisRect, constrain_angle_45, drag_line, drag_rect,
    rotate_vis,
};
use super::hit_test::hit_annotation;
use super::model::{
    Annotation, AnnotationId, AnnotationStyle, PageSourceId, Shape, TextKind, measure_text_px,
};
use super::paths::NOMINAL_PRESSURE;
use super::tool::ToolId;

/// Handle hit radius in logical screen pixels (matches VectorCraft `select.rs`).
pub const HANDLE_HIT_PX: f32 = 6.0;
/// Outer reach (logical screen pixels) outside each of the 4 corners for Figma-style rotation.
pub const ROTATE_HIT_PX: f32 = 18.0;
/// Minimum drag distance (logical px) before a move begins.
const MOVE_THRESHOLD_PX: f32 = 3.0;
/// Minimum shape size (logical px) to commit a newly drawn annotation.
const MIN_DRAW_PX: f32 = 2.0;
/// Drag distance (logical px) that upgrades a Text click into an Area Type box drag.
pub const AREA_TEXT_DRAG_PX: f32 = 8.0;
/// Minimum spacing (logical px) between sampled freehand pen points.
const FREEHAND_SAMPLE_PX: f32 = 2.0;
/// Pressure change that records a sample even when the pen barely moved.
const FREEHAND_PRESSURE_STEP: f32 = 0.08;
/// VectorCraft `typewidget.rs` offset (screen px) outside the right side of a text box.
pub const TYPE_WIDGET_OFFSET_PX: f32 = 14.0;
/// VectorCraft `typewidget.rs` hit radius (screen px).
const TYPE_WIDGET_HIT_PX: f32 = 6.5;

/// Keyboard modifiers relevant to Illustrator-style gestures.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PointerMods {
    pub shift: bool,
    pub alt: bool,
    pub space: bool,
}

/// Page context under a pointer event.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageHit {
    pub source: PageSourceId,
    pub view: PageView,
    pub point_vis: VisPoint,
    pub point_screen: Point,
}

/// Which handle of a selected annotation was grabbed or hovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionHandle {
    Box(Handle),
    /// Figma-style rotation hotspot just outside one of the 4 corner handles.
    Rotate(Handle),
    LineStart,
    LineEnd,
    BubbleTail,
}

impl SelectionHandle {
    pub fn cursor(self) -> mouse::Interaction {
        match self {
            Self::Box(h) => h.cursor(),
            Self::Rotate(_) => mouse::Interaction::Grab,
            Self::LineStart | Self::LineEnd => mouse::Interaction::Crosshair,
            Self::BubbleTail => mouse::Interaction::Pointer,
        }
    }
}

/// Distinguishes plain text inline editing from speech-bubble inline editing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TextEditTarget {
    Text,
    Bubble {
        tail: BubbleTail,
        /// When placing or editing an auto-sized bubble, keeps the tail tip pinned
        /// to this page-normalized coordinate as the bubble width grows/shrinks.
        pinned_tip: Option<NormPoint>,
        /// Paper frame captured when editing started (zoom-invariant when
        /// converting pixel bubble dimensions back to normalized page coordinates).
        paper: PaperFrame,
    },
}

/// Active inline native-IME multiline text editing session mounted above the page canvas.
#[derive(Debug)]
pub struct ActiveTextEdit {
    pub source: PageSourceId,
    pub anchor: NormPoint,
    pub kind: TextKind,
    pub target: TextEditTarget,
    /// `Some(id)` when editing an existing text/bubble annotation; `None` for a new one.
    pub editing_id: Option<AnnotationId>,
    pub content: text_editor::Content,
    pub style: AnnotationStyle,
    #[allow(dead_code)]
    pub page_rotation: u8,
    pub initial_rotation: f32,
}

/// Computes the live on-screen bubble body rect, tail, and metrics while editing a
/// bubble annotation, shared by `render.rs` (backdrop) and `app.rs`/`ui.rs` (editor overlay).
pub fn live_bubble_edit_rect(
    edit: &ActiveTextEdit,
    view: PageView,
) -> Option<(Rectangle, BubbleTail, BubbleMetrics)> {
    let TextEditTarget::Bubble {
        tail, pinned_tip, ..
    } = edit.target
    else {
        return None;
    };
    let paper = view.paper_frame();
    let font_px = paper.stroke_px(edit.style.font_size).max(1.0);
    let m = BubbleMetrics::for_font(font_px);
    let raw_text = edit.content.text();

    let (tl, body_size) = match edit.kind {
        TextKind::Point => {
            let raw_sz = measure_text_px(&raw_text, font_px, f32::INFINITY, 1.4, 1.4);
            let inner_w = (raw_sz.width + font_px * 1.4).max(120.0);
            let inner_h = raw_sz.height.max(m.row_h);
            let sz = Size::new(inner_w + m.pad_x * 2.0, inner_h + m.pad_y * 2.0);
            let tl = if let Some(tip) = pinned_tip {
                body_tl_for_tip(view.paper_norm_to_screen(tip), sz, tail, m)
            } else {
                view.paper_norm_to_screen(edit.anchor)
            };
            (tl, sz)
        }
        TextKind::Area { end } => {
            let p0 = view.paper_norm_to_screen(edit.anchor);
            let p1 = view.paper_norm_to_screen(end);
            let tl = Point::new(p0.x.min(p1.x), p0.y.min(p1.y));
            let box_w = (p1.x - p0.x).abs().max(m.font_px * 4.0 + m.pad_x * 2.0);
            let inner_w = (box_w - m.pad_x * 2.0).max(m.font_px * 3.0);
            let raw_sz = measure_text_px(&raw_text, font_px, inner_w, 1.4, 1.4);
            let box_h = (p1.y - p0.y)
                .abs()
                .max(raw_sz.height + m.pad_y * 2.0)
                .max(m.row_h + m.pad_y * 2.0);
            (tl, Size::new(box_w, box_h))
        }
    };

    Some((Rectangle::new(tl, body_size), tail, m))
}

/// In-flight pointer gesture.
#[derive(Debug, Clone)]
pub enum ActiveDrag {
    Draw {
        source: PageSourceId,
        tool: ToolId,
        start_vis: VisPoint,
        last_vis: VisPoint,
        current_vis: VisPoint,
        style: AnnotationStyle,
        /// Sampled visual-space points for `Freehand`, with stylus pressure.
        /// Mouse input stores [`NOMINAL_PRESSURE`].
        points_vis: Vec<(VisPoint, f32)>,
        /// Live preview annotation rendered on top of committed annotations.
        preview: Option<Annotation>,
    },
    /// Click-or-drag with the Text or Bubble tool: short click creates an auto-sized
    /// Point Text / Capsule Bubble; drag >= [`AREA_TEXT_DRAG_PX`] draws a fixed-width box.
    TextPlace {
        source: PageSourceId,
        is_bubble: bool,
        start_vis: VisPoint,
        current_vis: VisPoint,
        rect_vis: VisRect,
        anchor: NormPoint,
        end: NormPoint,
        began_area: bool,
        view: PageView,
    },
    /// Brushing PDF text with the text-snapping highlighter (can span multiple pages).
    TextHighlight {
        start_screen: Point,
        granularity: Granularity,
        style: AnnotationStyle,
        previews: Vec<(PageSourceId, Annotation)>,
    },
    Move {
        /// Page where the annotation lived when the move drag started.
        source: PageSourceId,
        /// Original index in `annotations[source]` (restored on Undo or Escape cancel).
        orig_index: usize,
        /// Page currently holding the live moved/cloned annotation (may differ on cross-page drags).
        current_source: PageSourceId,
        origin_view: PageView,
        current_view: PageView,
        id: AnnotationId,
        original: Annotation,
        start_screen: Point,
        start_vis: VisPoint,
        began: bool,
        /// When `Alt` is held during a move, this holds the live cloned annotation ID.
        clone_id: Option<AnnotationId>,
        /// When pressed with `ToolId::Text` or `ToolId::Bubble` on a matching annotation,
        /// a drag moves it while a clean click (`!began`) opens inline editing on release.
        open_text_on_click: bool,
    },
    ResizeBox {
        source: PageSourceId,
        id: AnnotationId,
        /// Pre-drag snapshot preserved verbatim for Undo/Cancel.
        original: Annotation,
        /// Base geometry used for live scaling (converts Auto bubble -> Area seamlessly).
        scale_base: Annotation,
        handle: Handle,
        orig_bounds: VisRect,
        /// When `true` (`ToolId::Scale`), dimensional style properties scale with the box.
        scale_properties: bool,
        view: PageView,
    },
    ResizeEndpoint {
        source: PageSourceId,
        id: AnnotationId,
        original: Annotation,
        is_end: bool,
        /// When `true` (`ToolId::Scale`), stroke width scales with segment length.
        scale_properties: bool,
    },
    ResizeBubbleTail {
        source: PageSourceId,
        id: AnnotationId,
        original: Annotation,
        body_rect_screen: Rectangle,
        metrics: BubbleMetrics,
    },
    Rotate {
        source: PageSourceId,
        id: AnnotationId,
        original: Annotation,
        center_vis: VisPoint,
        start_angle: f32,
        corner: Handle,
        view: PageView,
    },
}

/// Position and kind of VectorCraft's Point/Area Type conversion widget circle
/// beside the right edge of a selected text box (`typewidget.rs`).
pub fn type_widget_info(
    ann: &Annotation,
    tf: PaperFrame,
    page_points: Size,
) -> Option<(VisPoint, bool)> {
    let Shape::Text { kind, .. } = &ann.shape else {
        return None;
    };
    let bounds = ann.visual_bounds(tf, page_points);
    let at = VisPoint::new(
        bounds.x1 + tf.px_to_vis(TYPE_WIDGET_OFFSET_PX),
        bounds.center().y,
    );
    Some((at, matches!(kind, TextKind::Area { .. })))
}

/// Returns `true` when `point` hits the selected text object's Point/Area conversion widget.
pub fn hit_type_widget(
    ann: &Annotation,
    point: VisPoint,
    tf: PaperFrame,
    page_points: Size,
) -> bool {
    let Some((center, _)) = type_widget_info(ann, tf, page_points) else {
        return false;
    };
    let local_point = if ann.rotation.abs() > 1e-5 && ann.supports_rotation() {
        let box_center = ann.visual_bounds(tf, page_points).center();
        rotate_vis(point, box_center, -ann.rotation)
    } else {
        point
    };
    local_point.distance(center) <= tf.px_to_vis(TYPE_WIDGET_HIT_PX)
}

/// Returns the screen body rectangle, tail tip in visual coordinates, and metrics
/// for a `Shape::Bubble` annotation.
pub fn bubble_tail_info(
    ann: &Annotation,
    tf: PaperFrame,
    page_points: Size,
) -> Option<(Rectangle, VisPoint, BubbleMetrics)> {
    let Shape::Bubble { tail, .. } = &ann.shape else {
        return None;
    };
    let bounds = ann.visual_bounds(tf, page_points);
    let tl = tf.vis_to_screen(VisPoint::new(bounds.x0, bounds.y0));
    let br = tf.vis_to_screen(VisPoint::new(bounds.x1, bounds.y1));
    let body = Rectangle::new(
        tl,
        Size::new((br.x - tl.x).max(1.0), (br.y - tl.y).max(1.0)),
    );
    let font_px = tf.stroke_px(ann.style.font_size).max(1.0);
    let m = BubbleMetrics::for_font(font_px);
    let tip_screen = tail_tip_screen(body, *tail, m);
    Some((body, tf.screen_to_vis(tip_screen), m))
}

/// Applies an interactive tail-handle drag to a `Shape::Bubble` annotation.
/// When the bubble is rotated, `target_screen` is first un-rotated into the
/// bubble's local (unrotated) screen coordinate frame around `body_rect_screen.center()`.
pub fn drag_bubble_tail(
    original: &Annotation,
    body_rect_screen: Rectangle,
    metrics: BubbleMetrics,
    target_screen: Point,
) -> Annotation {
    let mut updated = original.clone();
    let local_target = if original.rotation.abs() > 1e-5 && original.supports_rotation() {
        let center = body_rect_screen.center();
        let (sin, cos) = (-original.rotation).sin_cos();
        let dx = target_screen.x - center.x;
        let dy = target_screen.y - center.y;
        Point::new(
            center.x + dx * cos - dy * sin,
            center.y + dx * sin + dy * cos,
        )
    } else {
        target_screen
    };
    if let Shape::Bubble { tail, .. } = &mut updated.shape {
        *tail = project_tail_from_point(body_rect_screen, local_target, metrics);
    }
    updated
}

/// Hit-tests the active selection's handles (`Line`/`Arrow` endpoints, bubble tail handle,
/// 8-point box, or Figma-style outer corner rotation zones). Area Type and Bubble expose all
/// 8 handles; Point Type also exposes all 8 handles when `allow_point_text_box` is `true`
/// (`ToolId::Scale`).
pub fn hit_selection_handle(
    ann: &Annotation,
    point: VisPoint,
    tf: PaperFrame,
    page_points: Size,
    allow_point_text_box: bool,
) -> Option<SelectionHandle> {
    let tol = tf.px_to_vis(HANDLE_HIT_PX);
    let bounds = ann.visual_bounds(tf, page_points);
    let local_point = if ann.rotation.abs() > 1e-5 && ann.supports_rotation() {
        rotate_vis(point, bounds.center(), -ann.rotation)
    } else {
        point
    };
    if let Some((_, tip_vis, _)) = bubble_tail_info(ann, tf, page_points)
        && local_point.distance(tip_vis) <= tf.px_to_vis(HANDLE_HIT_PX + 2.5)
    {
        return Some(SelectionHandle::BubbleTail);
    }
    let direct = match &ann.shape {
        Shape::Line { start, end } | Shape::Arrow { start, end } => {
            let p_end = tf.norm_to_vis(*end);
            if (p_end.x - local_point.x).abs() <= tol && (p_end.y - local_point.y).abs() <= tol {
                return Some(SelectionHandle::LineEnd);
            }
            let p_start = tf.norm_to_vis(*start);
            if (p_start.x - local_point.x).abs() <= tol && (p_start.y - local_point.y).abs() <= tol
            {
                return Some(SelectionHandle::LineStart);
            }
            None
        }
        Shape::Rect { .. }
        | Shape::Ellipse { .. }
        | Shape::Freehand { .. }
        | Shape::Bubble { .. }
        | Shape::Image { .. }
        | Shape::Text {
            kind: TextKind::Area { .. },
            ..
        } => bbox::hit_handle(bounds, local_point, tol).map(SelectionHandle::Box),
        Shape::Text {
            kind: TextKind::Point,
            ..
        } if allow_point_text_box => {
            bbox::hit_handle(bounds, local_point, tol).map(SelectionHandle::Box)
        }
        Shape::Highlight { .. }
        | Shape::Text {
            kind: TextKind::Point,
            ..
        } => None,
    };
    if direct.is_some() {
        return direct;
    }

    // Figma-style outer corner rotation zone: outside the bounding box, within
    // `ROTATE_HIT_PX` of any of the 4 corners.
    if ann.supports_rotation() && !bounds.contains(local_point) {
        let outer = tf.px_to_vis(ROTATE_HIT_PX);
        let corners = [
            Handle::TopLeft,
            Handle::TopRight,
            Handle::BottomRight,
            Handle::BottomLeft,
        ];
        if let Some(corner) = corners
            .into_iter()
            .find(|h| local_point.distance(h.pos(bounds)) <= outer)
        {
            return Some(SelectionHandle::Rotate(corner));
        }
    }
    None
}

/// Finds the topmost annotation on a page hit by `point`.
pub fn hit_topmost_annotation(
    list: &[Annotation],
    point: VisPoint,
    tf: PaperFrame,
    page_points: Size,
) -> Option<AnnotationId> {
    list.iter()
        .rev()
        .find(|ann| hit_annotation(ann, point, tf, page_points))
        .map(|ann| ann.id)
}

/// Builds a preview/committed [`Annotation`] for an in-flight draw drag.
#[allow(clippy::too_many_arguments)]
pub fn build_draw_annotation(
    id: AnnotationId,
    tool: ToolId,
    start_vis: VisPoint,
    current_vis: VisPoint,
    points_vis: &[(VisPoint, f32)],
    style: AnnotationStyle,
    tf: PaperFrame,
    mods: PointerMods,
) -> Option<Annotation> {
    let min_vis = tf.px_to_vis(MIN_DRAW_PX);
    let shape = match tool {
        ToolId::Rect => {
            let r = drag_rect(start_vis, current_vis, mods.shift, mods.alt);
            if r.width() < min_vis && r.height() < min_vis {
                return None;
            }
            Shape::Rect {
                a: tf.vis_to_norm(VisPoint::new(r.x0, r.y0)),
                b: tf.vis_to_norm(VisPoint::new(r.x1, r.y1)),
            }
        }
        ToolId::Ellipse => {
            let r = drag_rect(start_vis, current_vis, mods.shift, mods.alt);
            if r.width() < min_vis && r.height() < min_vis {
                return None;
            }
            Shape::Ellipse {
                a: tf.vis_to_norm(VisPoint::new(r.x0, r.y0)),
                b: tf.vis_to_norm(VisPoint::new(r.x1, r.y1)),
            }
        }
        ToolId::Line => {
            let (a, b) = drag_line(start_vis, current_vis, mods.shift, mods.alt);
            if a.distance(b) < min_vis {
                return None;
            }
            Shape::Line {
                start: tf.vis_to_norm(a),
                end: tf.vis_to_norm(b),
            }
        }
        ToolId::Arrow => {
            let (a, b) = drag_line(start_vis, current_vis, mods.shift, mods.alt);
            if a.distance(b) < min_vis {
                return None;
            }
            Shape::Arrow {
                start: tf.vis_to_norm(a),
                end: tf.vis_to_norm(b),
            }
        }
        ToolId::Freehand | ToolId::Highlight => {
            let pts: Vec<(NormPoint, f32)> = if mods.shift {
                let (dx, dy) =
                    constrain_angle_45(current_vis.x - start_vis.x, current_vis.y - start_vis.y);
                let end = VisPoint::new(start_vis.x + dx, start_vis.y + dy);
                if start_vis.distance(end) < min_vis {
                    return None;
                }
                vec![
                    (tf.vis_to_norm(start_vis), NOMINAL_PRESSURE),
                    (tf.vis_to_norm(end), NOMINAL_PRESSURE),
                ]
            } else {
                if points_vis.len() < 2 {
                    return None;
                }
                points_vis
                    .iter()
                    .map(|(point, pressure)| (tf.vis_to_norm(*point), *pressure))
                    .collect()
            };
            Shape::Freehand { points: pts }
        }
        _ => return None,
    };

    Some(Annotation {
        id,
        shape,
        style,
        rotation: 0.0,
    })
}

/// Applies an endpoint drag to a `Line` or `Arrow` annotation.
/// When `scale_properties` is `true` (`ToolId::Scale`), scales `stroke_width`
/// proportionally to the length ratio.
pub fn drag_endpoint(
    original: &Annotation,
    is_end: bool,
    target_vis: VisPoint,
    tf: PaperFrame,
    shift: bool,
    scale_properties: bool,
) -> Annotation {
    let mut updated = original.clone();
    match &mut updated.shape {
        Shape::Line { start, end } | Shape::Arrow { start, end } => {
            let orig_start_vis = tf.norm_to_vis(*start);
            let orig_end_vis = tf.norm_to_vis(*end);
            let orig_len = orig_start_vis.distance(orig_end_vis);
            let anchor_vis = if is_end { orig_start_vis } else { orig_end_vis };
            let moved_vis = if shift {
                let (dx, dy) =
                    constrain_angle_45(target_vis.x - anchor_vis.x, target_vis.y - anchor_vis.y);
                VisPoint::new(anchor_vis.x + dx, anchor_vis.y + dy)
            } else {
                target_vis
            };
            let moved_norm = tf.vis_to_norm(moved_vis);
            if is_end {
                *end = moved_norm;
            } else {
                *start = moved_norm;
            }
            if scale_properties && orig_len > 1e-6 && original.style.stroke_width > 0.0 {
                let new_len = anchor_vis.distance(moved_vis);
                let factor = new_len / orig_len;
                if factor.is_finite() && factor > 1e-4 {
                    updated.style.stroke_width =
                        (original.style.stroke_width * factor).clamp(0.5, 64.0);
                }
            }
        }
        _ => {}
    }
    updated
}

/// Pressure written into a freehand sample. Only [`ToolId::Freehand`] keeps a
/// reported stylus value; every other tool, and the mouse, stays nominal.
pub fn stored_freehand_pressure(tool: ToolId, pressure: Option<f32>) -> f32 {
    if tool == ToolId::Freehand {
        pressure.unwrap_or(NOMINAL_PRESSURE)
    } else {
        NOMINAL_PRESSURE
    }
}

/// Appends a sampled freehand point when the pointer travels
/// [`FREEHAND_SAMPLE_PX`] or the pressure changes by [`FREEHAND_PRESSURE_STEP`].
pub fn push_freehand_sample(
    points: &mut Vec<(VisPoint, f32)>,
    next: VisPoint,
    pressure: f32,
    tf: PaperFrame,
) {
    let min_step = tf.px_to_vis(FREEHAND_SAMPLE_PX);
    let pressure_changed = points
        .last()
        .is_some_and(|(_, previous)| (previous - pressure).abs() >= FREEHAND_PRESSURE_STEP);
    if points
        .last()
        .is_none_or(|(previous, _)| previous.distance(next) >= min_step || pressure_changed)
    {
        points.push((next, pressure));
    }
}

/// Returns whether a pointer move exceeded the Illustrator drag start threshold.
pub fn exceeded_move_threshold(start: VisPoint, current: VisPoint, tf: PaperFrame) -> bool {
    start.distance(current) >= tf.px_to_vis(MOVE_THRESHOLD_PX)
}
