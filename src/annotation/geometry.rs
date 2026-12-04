//! Coordinate space conversions and Illustrator-style drag geometry helpers.
//!
//! Annotations are stored in unrotated page-normalized coordinates (`0.0..=1.0`)
//! so they stay pinned across zoom, DPI, single/double-page layout switches, and
//! 90°/180°/270° page rotations. Visual-space calculations use aspect-corrected
//! coordinates (`0..aspect` x `0..1`) so Shift-constrained squares, circles, and
//! 45° lines are always visually exact on any page ratio.

use iced::{Point, Rectangle, Size};

use crate::engine::NormalizedCrop;

/// Normalized point on an unrotated page (`[0, 1] x [0, 1]`).
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct NormPoint {
    pub x: f32,
    pub y: f32,
}

impl NormPoint {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// Visual-space point on a rendered page (`[0, aspect] x [0, 1]`), where visual
/// X and Y share the exact same scale (1 unit = page height) so angles and
/// aspect ratios match what the user sees on screen.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VisPoint {
    pub x: f32,
    pub y: f32,
}

impl VisPoint {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn distance(self, other: Self) -> f32 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

/// Axis-aligned rectangle in visual page space (`[0, aspect] x [0, 1]`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VisRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl VisRect {
    pub fn from_points(a: VisPoint, b: VisPoint) -> Self {
        Self {
            x0: a.x.min(b.x),
            y0: a.y.min(b.y),
            x1: a.x.max(b.x),
            y1: a.y.max(b.y),
        }
    }

    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    pub fn width(self) -> f32 {
        (self.x1 - self.x0).abs()
    }

    pub fn height(self) -> f32 {
        (self.y1 - self.y0).abs()
    }

    pub fn center(self) -> VisPoint {
        VisPoint::new((self.x0 + self.x1) * 0.5, (self.y0 + self.y1) * 0.5)
    }

    pub fn contains(self, p: VisPoint) -> bool {
        p.x >= self.x0 && p.x <= self.x1 && p.y >= self.y0 && p.y <= self.y1
    }

    pub fn inflate(self, dx: f32, dy: f32) -> Self {
        Self {
            x0: self.x0 - dx,
            y0: self.y0 - dy,
            x1: self.x1 + dx,
            y1: self.y1 + dy,
        }
    }
}

/// Normalizes an angle in radians into `(-PI, PI]`.
pub fn wrap_radians(angle: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    let mut a = (angle + std::f32::consts::PI).rem_euclid(tau) - std::f32::consts::PI;
    if a <= -std::f32::consts::PI {
        a += tau;
    }
    if a.abs() < 1e-6 { 0.0 } else { a }
}

/// Exact clockwise rotation by `turns * 90°` around `center` in Y-down screen coordinates.
pub fn rotate_point_cw_quarters(pt: Point, center: Point, turns: u8) -> Point {
    let dx = pt.x - center.x;
    let dy = pt.y - center.y;
    match turns % 4 {
        0 => pt,
        1 => Point::new(center.x - dy, center.y + dx),
        2 => Point::new(center.x - dx, center.y - dy),
        _ => Point::new(center.x + dy, center.y - dx),
    }
}

/// Inverse of `rotate_point_cw_quarters`.
pub fn rotate_point_ccw_quarters(pt: Point, center: Point, turns: u8) -> Point {
    rotate_point_cw_quarters(pt, center, (4 - (turns % 4)) % 4)
}

/// Unrotated, uncropped full-paper coordinate frame (`rotation == 0`, `crop == FULL`).
///
/// Only produced via [`PageView::paper_frame`] (or [`PaperFrame::identity`] for
/// unrotated, uncropped rasterization / unit tests). Internal annotation geometry,
/// hit testing, and drawing accept ONLY `PaperFrame`, never `PageView`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaperFrame {
    /// Full unrotated, uncropped paper rectangle in canvas logical pixels.
    pub rect: Rectangle,
    /// Full unrotated, uncropped paper dimensions in PDF points.
    pub page_points: Size,
}

impl PaperFrame {
    /// Constructs an identity paper frame for unrotated, uncropped pages (rasterization / tests).
    pub fn identity(rect: Rectangle, page_points: Size) -> Self {
        Self { rect, page_points }
    }

    /// Visual aspect ratio (`width / height`).
    pub fn aspect(self) -> f32 {
        if self.rect.height > 1e-4 {
            self.rect.width / self.rect.height
        } else {
            1.0
        }
    }

    /// Logical pixels per 1.0 unit of visual space (equals full paper height in logical px).
    pub fn px_per_unit(self) -> f32 {
        self.rect.height.max(1.0)
    }

    /// Converts a paper-space pixel tolerance to visual-space units.
    pub fn px_to_vis(self, px: f32) -> f32 {
        px / self.px_per_unit()
    }

    /// Converts a paper-space logical pixel point to visual paper space.
    pub fn screen_to_vis(self, pt: Point) -> VisPoint {
        let h = self.px_per_unit();
        VisPoint::new((pt.x - self.rect.x) / h, (pt.y - self.rect.y) / h)
    }

    /// Converts a paper-space logical pixel point to unrotated normalized paper space.
    pub fn screen_to_norm(self, pt: Point) -> NormPoint {
        self.vis_to_norm(self.screen_to_vis(pt))
    }

    /// Converts visual paper space to paper-space logical pixels.
    pub fn vis_to_screen(self, vis: VisPoint) -> Point {
        let h = self.px_per_unit();
        Point::new(self.rect.x + vis.x * h, self.rect.y + vis.y * h)
    }

    /// Converts an unrotated normalized point to visual paper space.
    pub fn norm_to_vis(self, norm: NormPoint) -> VisPoint {
        VisPoint::new(norm.x * self.aspect(), norm.y)
    }

    /// Converts visual paper space back to unrotated normalized paper space.
    pub fn vis_to_norm(self, vis: VisPoint) -> NormPoint {
        let aspect = self.aspect().max(1e-4);
        NormPoint::new(vis.x / aspect, vis.y)
    }

    /// Converts unrotated normalized coordinates directly to paper-space logical pixels.
    pub fn norm_to_screen(self, norm: NormPoint) -> Point {
        self.vis_to_screen(self.norm_to_vis(norm))
    }

    /// Converts a logical stroke width (defined at 100% zoom) to logical pixels
    /// scaled proportionally with the full uncropped paper height.
    pub fn stroke_px(self, logical_width: f32) -> f32 {
        let base_height = self.page_points.height.max(1.0);
        let zoom_scale = self.rect.height / (base_height * (96.0 / 72.0));
        (logical_width * zoom_scale).max(0.75)
    }
}

/// Viewport-space geometry of a rendered PDF page (after zoom, rotation, and crop).
///
/// External callers (`App`, `Viewer`, `Sidebar`, `Organizer`, `EditAnimation`)
/// construct ONLY `PageView`. All screen <-> paper coordinate conversions,
/// canvas rotation transforms, cursor angle offsets, and upright angles are
/// centralized on this struct.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageView {
    /// Visible (rotated + cropped) page rectangle in viewport-local logical px.
    pub rect: Rectangle,
    /// Visible (rotated + cropped) page dimensions in PDF points.
    pub page_points: Size,
    /// Clockwise quarter-turns (`0..4`).
    pub rotation: u8,
    /// Active crop rectangle in unrotated baseline source-page space.
    pub crop: NormalizedCrop,
}

impl PageView {
    pub fn new(rect: Rectangle, page_points: Size, rotation: u8, crop: NormalizedCrop) -> Self {
        Self {
            rect,
            page_points,
            rotation: rotation % 4,
            crop: if crop.is_valid() {
                crop
            } else {
                NormalizedCrop::FULL
            },
        }
    }

    pub fn center(self) -> Point {
        Point::new(self.rect.center_x(), self.rect.center_y())
    }

    pub fn angle(self) -> f32 {
        (self.rotation % 4) as f32 * std::f32::consts::FRAC_PI_2
    }

    /// Visible page bounds in paper-pixel space, before [`Self::angle`] is applied.
    ///
    /// This is the rectangle `with_canvas_transform` rotates onto [`Self::rect`].
    /// Ink clipped to it stays on the page after that rotation.
    pub fn visible_paper_rect(self) -> Rectangle {
        let center = self.center();
        let (width, height) = if self.rotation % 2 == 1 {
            (self.rect.height, self.rect.width)
        } else {
            (self.rect.width, self.rect.height)
        };
        Rectangle {
            x: center.x - width * 0.5,
            y: center.y - height * 0.5,
            width,
            height,
        }
    }

    /// Unwinds both rotation and crop to recover the full unrotated, uncropped [`PaperFrame`].
    pub fn paper_frame(self) -> PaperFrame {
        let center = self.center();
        let (crop_w_px, crop_h_px, crop_pts_w, crop_pts_h) = if self.rotation % 2 == 1 {
            (
                self.rect.height,
                self.rect.width,
                self.page_points.height,
                self.page_points.width,
            )
        } else {
            (
                self.rect.width,
                self.rect.height,
                self.page_points.width,
                self.page_points.height,
            )
        };
        let crop_rect_x = center.x - crop_w_px * 0.5;
        let crop_rect_y = center.y - crop_h_px * 0.5;

        let cw = (self.crop.x1 - self.crop.x0).max(NormalizedCrop::MIN_SPAN);
        let ch = (self.crop.y1 - self.crop.y0).max(NormalizedCrop::MIN_SPAN);
        let full_w_px = crop_w_px / cw;
        let full_h_px = crop_h_px / ch;
        let full_x = crop_rect_x - self.crop.x0 * full_w_px;
        let full_y = crop_rect_y - self.crop.y0 * full_h_px;
        let full_pts = Size::new(crop_pts_w / cw, crop_pts_h / ch);

        PaperFrame {
            rect: Rectangle::new(Point::new(full_x, full_y), Size::new(full_w_px, full_h_px)),
            page_points: full_pts,
        }
    }

    pub fn screen_to_paper_screen(self, pt: Point) -> Point {
        rotate_point_ccw_quarters(pt, self.center(), self.rotation)
    }

    pub fn paper_screen_to_screen(self, pt: Point) -> Point {
        rotate_point_cw_quarters(pt, self.center(), self.rotation)
    }

    pub fn screen_to_paper_vis(self, pt: Point) -> VisPoint {
        self.paper_frame()
            .screen_to_vis(self.screen_to_paper_screen(pt))
    }

    pub fn paper_vis_to_screen(self, vis: VisPoint) -> Point {
        self.paper_screen_to_screen(self.paper_frame().vis_to_screen(vis))
    }

    pub fn screen_to_paper_norm(self, pt: Point) -> NormPoint {
        self.paper_frame().vis_to_norm(self.screen_to_paper_vis(pt))
    }

    pub fn paper_norm_to_screen(self, norm: NormPoint) -> Point {
        self.paper_vis_to_screen(self.paper_frame().norm_to_vis(norm))
    }

    /// Converts a screen-space pixel delta into a paper-space visual delta.
    pub fn screen_delta_to_paper_vis(self, dx_px: f32, dy_px: f32) -> (f32, f32) {
        let paper = self.paper_frame();
        let (pdx, pdy) = match self.rotation % 4 {
            0 => (dx_px, dy_px),
            1 => (dy_px, -dx_px),
            2 => (-dx_px, -dy_px),
            _ => (-dy_px, dx_px),
        };
        let unit = paper.px_per_unit();
        (pdx / unit, pdy / unit)
    }

    /// Maps an annotation's paper-space angle to its visual screen-space angle.
    pub fn screen_angle(self, paper_angle: f32) -> f32 {
        paper_angle + self.angle()
    }

    /// Paper-space rotation angle that appears upright (`0°`) on this rotated page.
    pub fn upright_paper_angle(self) -> f32 {
        wrap_radians(-self.angle())
    }

    /// Applies the page's rigid canvas rotation around `self.center()` and invokes
    /// `draw` with the corresponding [`PaperFrame`]. Never calls `frame.with_clip`.
    pub fn with_canvas_transform<R>(
        self,
        frame: &mut iced::widget::canvas::Frame,
        draw: impl FnOnce(&mut iced::widget::canvas::Frame, PaperFrame) -> R,
    ) -> R {
        let paper = self.paper_frame();
        let angle = self.angle();
        let center = self.center();
        let mut out = None;
        frame.with_save(|frame| {
            if angle != 0.0 {
                frame.translate(iced::Vector::new(center.x, center.y));
                frame.rotate(angle);
                frame.translate(iced::Vector::new(-center.x, -center.y));
            }
            out = Some(draw(frame, paper));
        });
        out.unwrap()
    }
}

/// Rotates `point` clockwise around `center` by `radians` in visual space (y-down).
pub fn rotate_vis(point: VisPoint, center: VisPoint, radians: f32) -> VisPoint {
    if radians.abs() <= 1e-6 {
        return point;
    }
    let (sin, cos) = radians.sin_cos();
    let dx = point.x - center.x;
    let dy = point.y - center.y;
    VisPoint::new(
        center.x + dx * cos - dy * sin,
        center.y + dx * sin + dy * cos,
    )
}

/// Normalizes an angle in radians to `(-PI, PI]`, clamping near-zero values to `0.0`.
pub fn normalize_radians(radians: f32) -> f32 {
    if !radians.is_finite() {
        return 0.0;
    }
    let tau = std::f32::consts::TAU;
    let mut r = (radians + std::f32::consts::PI).rem_euclid(tau) - std::f32::consts::PI;
    if r <= -std::f32::consts::PI {
        r = std::f32::consts::PI;
    }
    if r.abs() < 1e-4 { 0.0 } else { r }
}

/// Snaps an angle in radians to the nearest 15° increment (Figma / Illustrator Shift-rotate).
pub fn snap_angle_15(radians: f32) -> f32 {
    let step = std::f32::consts::FRAC_PI_6 * 0.5; // 15 deg
    normalize_radians((radians / step).round() * step)
}

/// Snaps vector `(dx, dy)` to the nearest multiple of 45° (VectorCraft `constrain_angle`).
pub fn constrain_angle_45(dx: f32, dy: f32) -> (f32, f32) {
    let len = dx.hypot(dy);
    if len < 1e-6 {
        return (0.0, 0.0);
    }
    let step = std::f32::consts::FRAC_PI_4;
    let angle = (dy.atan2(dx) / step).round() * step;
    (len * angle.cos(), len * angle.sin())
}

/// Illustrator Shift-square helper (matches VectorCraft `guides::square`).
pub fn square_delta(dx: f32, dy: f32) -> (f32, f32) {
    let side = dx.abs().max(dy.abs());
    let sx = if dx < 0.0 { -1.0 } else { 1.0 };
    let sy = if dy < 0.0 { -1.0 } else { 1.0 };
    (side * sx, side * sy)
}

/// Illustrator drag-rectangle math (ported from VectorCraft `shape::drag_rect`):
/// - `shift`: constrains to a visually exact square/circle;
/// - `alt`: draws symmetrically from `start` as center.
pub fn drag_rect(start: VisPoint, current: VisPoint, shift: bool, alt: bool) -> VisRect {
    let (dx, dy) = if shift {
        square_delta(current.x - start.x, current.y - start.y)
    } else {
        (current.x - start.x, current.y - start.y)
    };
    if alt {
        VisRect::from_points(
            VisPoint::new(start.x - dx, start.y - dy),
            VisPoint::new(start.x + dx, start.y + dy),
        )
    } else {
        VisRect::from_points(start, VisPoint::new(start.x + dx, start.y + dy))
    }
}

/// Illustrator drag-line math (ported from VectorCraft `shape::command_at` for lineSegment):
/// - `shift`: snaps angle to 45° increments;
/// - `alt`: draws symmetrically from `start` as midpoint.
pub fn drag_line(
    start: VisPoint,
    current: VisPoint,
    shift: bool,
    alt: bool,
) -> (VisPoint, VisPoint) {
    let (dx, dy) = if shift {
        constrain_angle_45(current.x - start.x, current.y - start.y)
    } else {
        (current.x - start.x, current.y - start.y)
    };
    let end = VisPoint::new(start.x + dx, start.y + dy);
    if alt {
        (VisPoint::new(start.x - dx, start.y - dy), end)
    } else {
        (start, end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_round_trips_for_all_quarter_turns() {
        let rect = Rectangle::new(Point::new(100.0, 50.0), Size::new(600.0, 800.0));
        let norm = NormPoint::new(0.25, 0.7);
        for turns in 0..4 {
            let view = PageView::new(rect, rect.size(), turns, NormalizedCrop::FULL);
            let screen = view.paper_norm_to_screen(norm);
            let back = view.screen_to_paper_norm(screen);
            assert!((back.x - norm.x).abs() < 1e-5, "turns={turns}");
            assert!((back.y - norm.y).abs() < 1e-5, "turns={turns}");
        }
    }

    #[test]
    fn page_view_paper_frame_roundtrip_with_crop_and_rotation() {
        let full_pts = Size::new(600.0, 800.0);
        let zoom = 1.25;
        let crop = NormalizedCrop::new(0.1, 0.2, 0.7, 0.8);
        let cw = crop.x1 - crop.x0;
        let ch = crop.y1 - crop.y0;
        let uncropped_view = PageView::new(
            Rectangle::new(
                Point::new(20.0, 30.0),
                Size::new(full_pts.width * zoom, full_pts.height * zoom),
            ),
            full_pts,
            0,
            NormalizedCrop::FULL,
        );
        let base_stroke = uncropped_view.paper_frame().stroke_px(4.0);

        for turns in 0..4u8 {
            let (vis_pts_w, vis_pts_h) = if turns % 2 == 1 {
                (full_pts.height * ch, full_pts.width * cw)
            } else {
                (full_pts.width * cw, full_pts.height * ch)
            };
            let rect = Rectangle::new(
                Point::new(40.0, 60.0),
                Size::new(vis_pts_w * zoom, vis_pts_h * zoom),
            );
            let view = PageView::new(rect, Size::new(vis_pts_w, vis_pts_h), turns, crop);

            // Round-trip arbitrary point.
            let sample = NormPoint::new(0.35, 0.62);
            let screen = view.paper_norm_to_screen(sample);
            let back = view.screen_to_paper_norm(screen);
            assert!((back.x - sample.x).abs() < 1e-4, "turns={turns}");
            assert!((back.y - sample.y).abs() < 1e-4, "turns={turns}");

            // Crop corners must map onto the 4 corners of `view.rect`.
            let corners = [
                NormPoint::new(crop.x0, crop.y0),
                NormPoint::new(crop.x1, crop.y0),
                NormPoint::new(crop.x1, crop.y1),
                NormPoint::new(crop.x0, crop.y1),
            ];
            let mut min_x = f32::INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            for c in corners {
                let p = view.paper_norm_to_screen(c);
                min_x = min_x.min(p.x);
                min_y = min_y.min(p.y);
                max_x = max_x.max(p.x);
                max_y = max_y.max(p.y);
            }
            assert!((min_x - rect.x).abs() < 1e-3, "turns={turns}");
            assert!((min_y - rect.y).abs() < 1e-3, "turns={turns}");
            assert!(
                (max_x - (rect.x + rect.width)).abs() < 1e-3,
                "turns={turns}"
            );
            assert!(
                (max_y - (rect.y + rect.height)).abs() < 1e-3,
                "turns={turns}"
            );

            // Stroke width must remain invariant across crop and rotation.
            let stroke = view.paper_frame().stroke_px(4.0);
            assert!(
                (stroke - base_stroke).abs() < 1e-3,
                "turns={turns} stroke={stroke} base={base_stroke}"
            );
        }
    }

    #[test]
    fn visible_paper_rect_is_the_preimage_of_the_view() {
        let view = PageView::new(
            Rectangle::new(Point::new(10.0, 20.0), Size::new(80.0, 40.0)),
            Size::new(200.0, 100.0),
            1,
            crate::engine::NormalizedCrop::FULL,
        );
        let paper = view.visible_paper_rect();
        assert!((paper.width - 40.0).abs() < 1e-3);
        assert!((paper.height - 80.0).abs() < 1e-3);
        assert!((paper.center_x() - view.center().x).abs() < 1e-3);
        assert!((paper.center_y() - view.center().y).abs() < 1e-3);
        let screen = view.paper_screen_to_screen(Point::new(paper.x, paper.center_y()));
        assert!((screen.x - view.rect.center_x()).abs() < 1e-3);
        assert!((screen.y - view.rect.y).abs() < 1e-3);
    }

    #[test]
    fn shift_and_alt_drag_rect_match_illustrator() {
        let start = VisPoint::new(0.3, 0.3);
        let cur = VisPoint::new(0.5, 0.4);

        let sq = drag_rect(start, cur, true, false);
        assert!((sq.width() - 0.2).abs() < 1e-5);
        assert!((sq.height() - 0.2).abs() < 1e-5);

        let centered = drag_rect(start, cur, false, true);
        assert!((centered.center().x - 0.3).abs() < 1e-5);
        assert!((centered.center().y - 0.3).abs() < 1e-5);
        assert!((centered.width() - 0.4).abs() < 1e-5);
        assert!((centered.height() - 0.2).abs() < 1e-5);
    }

    #[test]
    fn constrain_angle_snaps_to_45_degrees() {
        let (dx, dy) = constrain_angle_45(10.0, 9.0);
        assert!((dx - dy).abs() < 1e-4);
        let (dx, dy) = constrain_angle_45(10.0, 1.0);
        assert!(dy.abs() < 1e-4 && dx > 9.9);
    }
}
