//! Illustrator-exact 8-handle bounding-box geometry, ported from
//! VectorCraft (`crates/tools/src/bbox.rs`).

use iced::mouse;

use super::geometry::{VisPoint, VisRect, constrain_angle_45};

/// The 8 handles, clockwise from top-left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

impl Handle {
    pub const ALL: [Handle; 8] = [
        Handle::TopLeft,
        Handle::Top,
        Handle::TopRight,
        Handle::Right,
        Handle::BottomRight,
        Handle::Bottom,
        Handle::BottomLeft,
        Handle::Left,
    ];

    pub fn pos(self, r: VisRect) -> VisPoint {
        let c = r.center();
        match self {
            Handle::TopLeft => VisPoint::new(r.x0, r.y0),
            Handle::Top => VisPoint::new(c.x, r.y0),
            Handle::TopRight => VisPoint::new(r.x1, r.y0),
            Handle::Right => VisPoint::new(r.x1, c.y),
            Handle::BottomRight => VisPoint::new(r.x1, r.y1),
            Handle::Bottom => VisPoint::new(c.x, r.y1),
            Handle::BottomLeft => VisPoint::new(r.x0, r.y1),
            Handle::Left => VisPoint::new(r.x0, c.y),
        }
    }

    pub fn opposite(self) -> Handle {
        Handle::ALL[(self as usize + 4) % 8]
    }

    pub fn is_corner(self) -> bool {
        (self as usize).is_multiple_of(2)
    }

    /// Which axes this handle scales `(x, y)`.
    pub fn axes(self) -> (bool, bool) {
        match self {
            Handle::Top | Handle::Bottom => (false, true),
            Handle::Left | Handle::Right => (true, false),
            _ => (true, true),
        }
    }

    /// Platform cursor shape for hovering or dragging this handle.
    pub fn cursor(self) -> mouse::Interaction {
        match self {
            Handle::TopLeft | Handle::BottomRight => mouse::Interaction::ResizingDiagonallyDown,
            Handle::TopRight | Handle::BottomLeft => mouse::Interaction::ResizingDiagonallyUp,
            Handle::Top | Handle::Bottom => mouse::Interaction::ResizingVertically,
            Handle::Left | Handle::Right => mouse::Interaction::ResizingHorizontally,
        }
    }

    /// Platform resize cursor adjusted for an annotation's clockwise `rotation` (radians).
    pub fn cursor_rotated(self, rotation: f32) -> mouse::Interaction {
        let step = (rotation / std::f32::consts::FRAC_PI_4).round() as i32;
        let idx = (self as i32 + step).rem_euclid(8) as usize;
        Handle::ALL[idx].cursor()
    }
}

/// Handle under `p` within `tol` visual-space units.
pub fn hit_handle(r: VisRect, p: VisPoint, tol: f32) -> Option<Handle> {
    Handle::ALL.into_iter().find(|h| {
        let q = h.pos(r);
        (q.x - p.x).abs() <= tol && (q.y - p.y).abs() <= tol
    })
}

/// Non-uniform scale transform about `origin`: `p' = origin + (p - origin) * (sx, sy)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScaleTransform {
    pub origin: VisPoint,
    pub sx: f32,
    pub sy: f32,
}

impl ScaleTransform {
    pub fn apply(self, p: VisPoint) -> VisPoint {
        VisPoint::new(
            self.origin.x + (p.x - self.origin.x) * self.sx,
            self.origin.y + (p.y - self.origin.y) * self.sy,
        )
    }

    #[cfg(test)]
    pub fn apply_rect(self, r: VisRect) -> VisRect {
        VisRect::from_points(
            self.apply(VisPoint::new(r.x0, r.y0)),
            self.apply(VisPoint::new(r.x1, r.y1)),
        )
    }
}

/// Scale transform for dragging `handle` of `r` to `p` (ported verbatim from
/// VectorCraft `bbox::scale_for_drag`).
///
/// - `proportional` (`Shift`): preserves aspect ratio, following the dominant
///   axis and mirroring cleanly when crossing the origin.
/// - `from_center` (`Alt`): scales symmetrically about `r.center()`.
pub fn scale_for_drag(
    r: VisRect,
    handle: Handle,
    p: VisPoint,
    proportional: bool,
    from_center: bool,
) -> ScaleTransform {
    let origin = if from_center {
        r.center()
    } else {
        handle.opposite().pos(r)
    };
    let start = handle.pos(r);
    let (ax, ay) = handle.axes();
    let d0x = start.x - origin.x;
    let d0y = start.y - origin.y;
    let d1x = p.x - origin.x;
    let d1y = p.y - origin.y;

    let mut sx = if ax && d0x.abs() > 1e-6 {
        d1x / d0x
    } else {
        1.0
    };
    let mut sy = if ay && d0y.abs() > 1e-6 {
        d1y / d0y
    } else {
        1.0
    };

    if proportional {
        if handle.is_corner() {
            let s = if (sx - 1.0).abs() >= (sy - 1.0).abs() {
                sx
            } else {
                sy
            };
            sx = s;
            sy = s;
        } else if ax {
            sy = sx.abs();
        } else {
            sx = sy.abs();
        }
    }

    // Avoid degenerate zero scales (Illustrator never collapses an object completely).
    let clamp = |s: f32| {
        if s.abs() < 1e-3 {
            1e-3 * if s < 0.0 { -1.0 } else { 1.0 }
        } else {
            s
        }
    };

    ScaleTransform {
        origin,
        sx: clamp(sx),
        sy: clamp(sy),
    }
}

/// Move offset constrained to 45° multiples when `shift` is held (VectorCraft `bbox::move_delta`).
pub fn move_delta(from: VisPoint, to: VisPoint, shift: bool) -> (f32, f32) {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    if shift {
        constrain_angle_45(dx, dy)
    } else {
        (dx, dy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: VisRect = VisRect {
        x0: 0.0,
        y0: 0.0,
        x1: 1.0,
        y1: 0.5,
    };

    #[test]
    fn handle_positions_and_hit_test() {
        assert_eq!(Handle::Right.pos(R), VisPoint::new(1.0, 0.25));
        assert_eq!(Handle::TopLeft.opposite(), Handle::BottomRight);
        assert_eq!(
            hit_handle(R, VisPoint::new(0.99, 0.24), 0.03),
            Some(Handle::Right)
        );
        assert_eq!(hit_handle(R, VisPoint::new(0.5, 0.25), 0.03), None);
    }

    #[test]
    fn scale_corner_free_proportional_and_center() {
        let free = scale_for_drag(
            R,
            Handle::BottomRight,
            VisPoint::new(2.0, 0.5),
            false,
            false,
        );
        assert_eq!(free.apply_rect(R), VisRect::new(0.0, 0.0, 2.0, 0.5));

        let prop = scale_for_drag(R, Handle::BottomRight, VisPoint::new(2.0, 0.5), true, false);
        assert_eq!(prop.apply_rect(R), VisRect::new(0.0, 0.0, 2.0, 1.0));

        let centered = scale_for_drag(R, Handle::Right, VisPoint::new(1.5, 0.25), false, true);
        let out = centered.apply_rect(R);
        assert!((out.x0 - (-0.5)).abs() < 1e-5);
        assert!((out.x1 - 1.5).abs() < 1e-5);
    }
}
