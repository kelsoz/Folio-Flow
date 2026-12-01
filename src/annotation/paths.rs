//! Shared vector path builders and DPI-invariant geometry shared by both the
//! live `iced::widget::canvas` renderer (`render.rs` / `bubble.rs`) and the
//! offscreen `tiny_skia` rasterizer (`rasterize.rs`).
//!
//! Centralising path emission here guarantees zero visual drift between the
//! interactive canvas, PDF `Stamp` appearance bitmaps, printed pages, and
//! exported PNG/JPG images across any zoom factor or target DPI.

use iced::widget::canvas::{Path as CanvasPath, path::Builder as CanvasBuilder};
use iced::{Point, Rectangle, Size};
use resvg::tiny_skia::{Path as SkiaPath, PathBuilder as SkiaBuilder};

use super::bubble::{BubbleMetrics, BubbleSide, BubbleTail, beak_geometry};
use super::geometry::{NormPoint, PageTransform};

/// Magic Bezier constant `(4/3) * tan(pi/8)` for quarter-circle / ellipse arcs.
pub const KAPPA: f32 = 0.552_284_8;

/// Backend-agnostic 2D vector path sink implemented for Iced Canvas and `tiny-skia`.
pub trait PathSink {
    fn move_to(&mut self, x: f32, y: f32);
    fn line_to(&mut self, x: f32, y: f32);
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32);
    fn cubic_to(&mut self, c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32);
    fn close(&mut self);
}

impl PathSink for CanvasBuilder {
    #[inline]
    fn move_to(&mut self, x: f32, y: f32) {
        CanvasBuilder::move_to(self, Point::new(x, y));
    }

    #[inline]
    fn line_to(&mut self, x: f32, y: f32) {
        CanvasBuilder::line_to(self, Point::new(x, y));
    }

    #[inline]
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        CanvasBuilder::quadratic_curve_to(self, Point::new(cx, cy), Point::new(x, y));
    }

    #[inline]
    fn cubic_to(&mut self, c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32) {
        CanvasBuilder::bezier_curve_to(
            self,
            Point::new(c1x, c1y),
            Point::new(c2x, c2y),
            Point::new(x, y),
        );
    }

    #[inline]
    fn close(&mut self) {
        CanvasBuilder::close(self);
    }
}

impl PathSink for SkiaBuilder {
    #[inline]
    fn move_to(&mut self, x: f32, y: f32) {
        SkiaBuilder::move_to(self, x, y);
    }

    #[inline]
    fn line_to(&mut self, x: f32, y: f32) {
        SkiaBuilder::line_to(self, x, y);
    }

    #[inline]
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        SkiaBuilder::quad_to(self, cx, cy, x, y);
    }

    #[inline]
    fn cubic_to(&mut self, c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32) {
        SkiaBuilder::cubic_to(self, c1x, c1y, c2x, c2y, x, y);
    }

    #[inline]
    fn close(&mut self) {
        SkiaBuilder::close(self);
    }
}

/// Builds an `iced::widget::canvas::Path` from a shared path emitter.
#[inline]
pub fn canvas_path(emit: impl FnOnce(&mut CanvasBuilder)) -> CanvasPath {
    CanvasPath::new(emit)
}

/// Builds a `tiny_skia::Path` from a shared path emitter.
#[inline]
pub fn skia_path(emit: impl FnOnce(&mut SkiaBuilder)) -> Option<SkiaPath> {
    let mut pb = SkiaBuilder::new();
    emit(&mut pb);
    pb.finish()
}

/// Emits a closed rounded rectangle with cubic Bezier corner arcs.
pub fn emit_rounded_rect<S: PathSink>(sink: &mut S, rect: Rectangle, radius: f32) {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let r = radius.min(rect.width * 0.5).min(rect.height * 0.5).max(0.0);
    let k = r * KAPPA;
    let x0 = rect.x;
    let y0 = rect.y;
    let x1 = rect.x + rect.width;
    let y1 = rect.y + rect.height;

    sink.move_to(x0 + r, y0);
    sink.line_to(x1 - r, y0);
    sink.cubic_to(x1 - r + k, y0, x1, y0 + r - k, x1, y0 + r);
    sink.line_to(x1, y1 - r);
    sink.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    sink.line_to(x0 + r, y1);
    sink.cubic_to(x0 + r - k, y1, x0, y1 - r + k, x0, y1 - r);
    sink.line_to(x0, y0 + r);
    sink.cubic_to(x0, y0 + r - k, x0 + r - k, y0, x0 + r, y0);
    sink.close();
}

/// Emits a closed axis-aligned ellipse centered at `(cx, cy)` with radii `(rx, ry)`.
pub fn emit_ellipse<S: PathSink>(sink: &mut S, cx: f32, cy: f32, rx: f32, ry: f32) {
    if rx <= 0.0 || ry <= 0.0 {
        return;
    }
    let kx = rx * KAPPA;
    let ky = ry * KAPPA;
    sink.move_to(cx, cy - ry);
    sink.cubic_to(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy);
    sink.cubic_to(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry);
    sink.cubic_to(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy);
    sink.cubic_to(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry);
    sink.close();
}

/// Emits a smooth quadratic midpoint curve through sampled freehand points (`pts.len() >= 2`).
pub fn emit_smooth_freehand<S: PathSink>(sink: &mut S, pts: &[Point]) {
    if pts.len() < 2 {
        return;
    }
    sink.move_to(pts[0].x, pts[0].y);
    if pts.len() == 2 {
        sink.line_to(pts[1].x, pts[1].y);
        return;
    }
    for i in 1..pts.len() - 1 {
        let mid_x = (pts[i].x + pts[i + 1].x) * 0.5;
        let mid_y = (pts[i].y + pts[i + 1].y) * 0.5;
        sink.quad_to(pts[i].x, pts[i].y, mid_x, mid_y);
    }
    if let Some(&last) = pts.last() {
        sink.line_to(last.x, last.y);
    }
}

/// Emits a single closed Bezier path combining a rounded bubble card/capsule
/// with its C1-continuous concave pointer beak (zero overlap seam).
pub fn emit_bubble<S: PathSink>(
    sink: &mut S,
    body: Rectangle,
    tail: BubbleTail,
    m: BubbleMetrics,
    expand: f32,
) {
    let rect = Rectangle::new(
        Point::new(body.x - expand, body.y - expand),
        Size::new(
            (body.width + expand * 2.0).max(2.0),
            (body.height + expand * 2.0).max(2.0),
        ),
    );
    let x0 = rect.x;
    let y0 = rect.y;
    let x1 = rect.x + rect.width;
    let y1 = rect.y + rect.height;
    let r = (rect.width.min(rect.height) * 0.5).min(m.max_corner_r + expand);
    let k = r * KAPPA;
    let (tc, hw) = beak_geometry(rect, tail, m, r);
    let bh = m.beak_h + expand * 0.35;
    let draw_beak = hw >= 1.5 && bh >= 1.5;

    sink.move_to(x0 + r, y0);

    // Top edge (left -> right)
    if draw_beak && tail.side == BubbleSide::Top {
        sink.line_to(tc - hw, y0);
        sink.cubic_to(
            tc - hw * 0.42,
            y0,
            tc - hw * 0.10,
            y0 - bh * 0.72,
            tc,
            y0 - bh,
        );
        sink.cubic_to(
            tc + hw * 0.10,
            y0 - bh * 0.72,
            tc + hw * 0.42,
            y0,
            tc + hw,
            y0,
        );
    }
    sink.line_to(x1 - r, y0);
    sink.cubic_to(x1 - r + k, y0, x1, y0 + r - k, x1, y0 + r);

    // Right edge (top -> bottom)
    if draw_beak && tail.side == BubbleSide::Right {
        sink.line_to(x1, tc - hw);
        sink.cubic_to(
            x1,
            tc - hw * 0.42,
            x1 + bh * 0.72,
            tc - hw * 0.10,
            x1 + bh,
            tc,
        );
        sink.cubic_to(
            x1 + bh * 0.72,
            tc + hw * 0.10,
            x1,
            tc + hw * 0.42,
            x1,
            tc + hw,
        );
    }
    sink.line_to(x1, y1 - r);
    sink.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);

    // Bottom edge (right -> left)
    if draw_beak && tail.side == BubbleSide::Bottom {
        sink.line_to(tc + hw, y1);
        sink.cubic_to(
            tc + hw * 0.42,
            y1,
            tc + hw * 0.10,
            y1 + bh * 0.72,
            tc,
            y1 + bh,
        );
        sink.cubic_to(
            tc - hw * 0.10,
            y1 + bh * 0.72,
            tc - hw * 0.42,
            y1,
            tc - hw,
            y1,
        );
    }
    sink.line_to(x0 + r, y1);
    sink.cubic_to(x0 + r - k, y1, x0, y1 - r + k, x0, y1 - r);

    // Left edge (bottom -> top)
    if draw_beak && tail.side == BubbleSide::Left {
        sink.line_to(x0, tc + hw);
        sink.cubic_to(
            x0,
            tc + hw * 0.42,
            x0 - bh * 0.72,
            tc + hw * 0.10,
            x0 - bh,
            tc,
        );
        sink.cubic_to(
            x0 - bh * 0.72,
            tc - hw * 0.10,
            x0,
            tc - hw * 0.42,
            x0,
            tc - hw,
        );
    }
    sink.line_to(x0, y0 + r);
    sink.cubic_to(x0, y0 + r - k, x0 + r - k, y0, x0 + r, y0);
    sink.close();
}

/// DPI-invariant geometry for a directional arrow (`Shape::Arrow`).
#[derive(Debug, Clone, Copy)]
pub struct ArrowGeometry {
    pub shaft_start: Point,
    pub shaft_end: Point,
    pub tip: Point,
    pub left: Point,
    pub right: Point,
}

/// Computes arrow shaft & head triangle points scaled proportionally by `unit_px`
/// (`tf.stroke_px(1.0, page_points)`), keeping arrowhead proportions identical across
/// screen zoom levels, 216 DPI PDF Stamps, and high-DPI image exports.
pub fn compute_arrow(
    start: Point,
    end: Point,
    stroke_px: f32,
    unit_px: f32,
) -> Option<ArrowGeometry> {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let len = dx.hypot(dy);
    if len < 0.5 {
        return None;
    }
    let ux = dx / len;
    let uy = dy / len;
    let px = -uy;
    let py = ux;

    let min_head = (10.0 * unit_px).max(3.0);
    let max_head = (38.0 * unit_px).max(min_head);
    let head_len = (stroke_px * 4.4).clamp(min_head, max_head).min(len * 0.75);
    let head_half_w = head_len * 0.42;
    let shaft_end = Point::new(end.x - ux * head_len * 0.65, end.y - uy * head_len * 0.65);

    let base = Point::new(end.x - ux * head_len, end.y - uy * head_len);
    let left = Point::new(base.x + px * head_half_w, base.y + py * head_half_w);
    let right = Point::new(base.x - px * head_half_w, base.y - py * head_half_w);

    Some(ArrowGeometry {
        shaft_start: start,
        shaft_end,
        tip: end,
        left,
        right,
    })
}

/// Computes the screen-space rectangle and corner radius for a single highlight quad,
/// scaling optical vertical padding and corner rounding proportionally with `unit_px`.
pub fn highlight_quad_screen(
    a: NormPoint,
    b: NormPoint,
    tf: PageTransform,
    unit_px: f32,
) -> (Rectangle, f32) {
    let p0 = tf.norm_to_screen(a);
    let p1 = tf.norm_to_screen(b);
    let pad_y = unit_px;
    let tl = Point::new(p0.x.min(p1.x), p0.y.min(p1.y) - pad_y);
    let size = Size::new((p1.x - p0.x).abs(), (p1.y - p0.y).abs() + pad_y * 2.0);
    let radius = (2.5 * unit_px).max(1.0);
    (Rectangle::new(tl, size), radius)
}

/// Single concentric layer of the 16-step analytical Gaussian bubble drop shadow.
#[derive(Debug, Clone, Copy)]
pub struct BubbleShadowStep {
    pub rect: Rectangle,
    pub radius: f32,
    pub alpha: f32,
}

/// Generates the 16-step analytical Gaussian ambient shadow layers for a bubble body.
/// All radii and vertical offsets scale linearly with `m.font_px` so screen rendering,
/// 216 DPI PDF Stamps, and 300 DPI PNG exports produce identical shadow falloff.
pub fn bubble_shadow_steps(
    body: Rectangle,
    m: BubbleMetrics,
    is_light: bool,
    opacity: f32,
) -> Vec<BubbleShadowStep> {
    const SHADOW_STEPS: usize = 16;
    let op = opacity.clamp(0.1, 1.0);
    let blur_r = (m.font_px * 0.78).max(3.0);
    let offset_y = (m.font_px * 0.22).max(0.75);
    let peak_alpha = if is_light { 0.14 } else { 0.20 } * op;
    let base_r = (body.width.min(body.height) * 0.5).min(m.max_corner_r);

    let gaussian = |u: f32| -> f32 {
        let fade = 1.0 - u;
        peak_alpha * (-3.2 * u * u).exp() * fade * fade
    };

    let mut out = Vec::with_capacity(SHADOW_STEPS);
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
        let rect = Rectangle::new(
            Point::new(body.x - expand, body.y - expand + dy),
            Size::new(body.width + expand * 2.0, body.height + expand * 2.0),
        );
        out.push(BubbleShadowStep {
            rect,
            radius: base_r + expand * 0.65,
            alpha: step_alpha,
        });
    }
    out
}
