//! Coordinate space conversions and Illustrator-style drag geometry helpers.
//!
//! Annotations are stored in unrotated page-normalized coordinates (`0.0..=1.0`)
//! so they stay pinned across zoom, DPI, single/double-page layout switches, and
//! 90°/180°/270° page rotations. Visual-space calculations use aspect-corrected
//! coordinates (`0..aspect` x `0..1`) so Shift-constrained squares, circles, and
//! 45° lines are always visually exact on any page ratio.

use iced::{Point, Rectangle, Size};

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

/// Mapping between screen pixels, visual page space, and unrotated normalized page space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageTransform {
    /// Page rectangle in viewport-local logical pixels.
    pub rect: Rectangle,
    /// Clockwise quarter-turns applied to this page (`0..4`).
    pub rotation: u8,
}

impl PageTransform {
    pub fn new(rect: Rectangle, rotation: u8) -> Self {
        Self {
            rect,
            rotation: rotation % 4,
        }
    }

    /// Visual aspect ratio (`width / height`).
    pub fn aspect(self) -> f32 {
        if self.rect.height > 1e-4 {
            self.rect.width / self.rect.height
        } else {
            1.0
        }
    }

    /// Logical pixels per 1.0 unit of visual space (equals page height in logical px).
    pub fn px_per_unit(self) -> f32 {
        self.rect.height.max(1.0)
    }

    /// Converts a viewport-local logical pixel point to visual page space.
    pub fn screen_to_vis(self, screen: Point) -> VisPoint {
        let h = self.px_per_unit();
        VisPoint::new((screen.x - self.rect.x) / h, (screen.y - self.rect.y) / h)
    }

    /// Converts visual page space to viewport-local logical pixels.
    pub fn vis_to_screen(self, vis: VisPoint) -> Point {
        let h = self.px_per_unit();
        Point::new(self.rect.x + vis.x * h, self.rect.y + vis.y * h)
    }

    /// Converts a screen-space tolerance (in logical px) to visual-space units.
    pub fn px_to_vis(self, px: f32) -> f32 {
        px / self.px_per_unit()
    }

    /// Converts an unrotated normalized point to visual page space.
    pub fn norm_to_vis(self, norm: NormPoint) -> VisPoint {
        let (rx, ry) = rotate_norm(norm.x, norm.y, self.rotation);
        VisPoint::new(rx * self.aspect(), ry)
    }

    /// Converts visual page space back to unrotated normalized page space.
    pub fn vis_to_norm(self, vis: VisPoint) -> NormPoint {
        let aspect = self.aspect().max(1e-4);
        let (nx, ny) = unrotate_norm(vis.x / aspect, vis.y, self.rotation);
        NormPoint::new(nx, ny)
    }

    /// Converts unrotated normalized coordinates directly to viewport-local pixels.
    pub fn norm_to_screen(self, norm: NormPoint) -> Point {
        self.vis_to_screen(self.norm_to_vis(norm))
    }

    /// Converts a logical stroke width (defined at 100% zoom on a 792pt page) to
    /// screen pixels scaled proportionally with the rendered page size.
    pub fn stroke_px(self, logical_width: f32, page_points: Size) -> f32 {
        let base_height = page_points.height.max(1.0);
        let zoom_scale = self.rect.height / (base_height * (96.0 / 72.0));
        (logical_width * zoom_scale).max(0.75)
    }
}

/// Rotates normalized `(x, y)` clockwise by `turns * 90°`.
pub fn rotate_norm(x: f32, y: f32, turns: u8) -> (f32, f32) {
    match turns % 4 {
        0 => (x, y),
        1 => (1.0 - y, x),
        2 => (1.0 - x, 1.0 - y),
        _ => (y, 1.0 - x),
    }
}

/// Inverse of [`rotate_norm`].
pub fn unrotate_norm(x: f32, y: f32, turns: u8) -> (f32, f32) {
    rotate_norm(x, y, (4 - (turns % 4)) % 4)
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
            let tf = PageTransform::new(rect, turns);
            let vis = tf.norm_to_vis(norm);
            let back = tf.vis_to_norm(vis);
            assert!((back.x - norm.x).abs() < 1e-5, "turns={turns}");
            assert!((back.y - norm.y).abs() < 1e-5, "turns={turns}");
        }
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
