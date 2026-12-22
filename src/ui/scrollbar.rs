//! Shared liquid scrollbar thumb: the interaction geometry is independent of
//! the drawn silhouette, so neither animation nor its transparency can steal clicks.
use std::time::Instant;

use iced::widget::canvas::{Frame, Path};
use iced::{Color, Point, Rectangle, Size, border};

pub(crate) const HIT_WIDTH: f32 = 22.0;
const MAX_BULGE: f32 = 13.0;

pub(crate) fn gutter_left(size: Size) -> f32 {
    (size.width - HIT_WIDTH).max(0.0)
}

pub(crate) fn thumb_hit_rect(thumb: Rectangle, size: Size) -> Rectangle {
    let left = gutter_left(size);
    Rectangle {
        x: left,
        y: thumb.y,
        width: (size.width - left).max(0.0),
        height: thumb.height,
    }
}

#[derive(Debug, Default)]
pub(crate) struct LiquidThumb {
    amount: f32,
    from: f32,
    target: f32,
    center: f32,
    since: Option<Instant>,
}

impl LiquidThumb {
    pub(crate) fn update(
        &mut self,
        thumb: Option<Rectangle>,
        pointer: Option<Point>,
        dragging: bool,
        now: Instant,
    ) -> bool {
        let old = self.center;
        let Some(thumb) = thumb else {
            let changed = self.amount != 0.0 || self.target != 0.0;
            *self = Self::default();
            return changed;
        };
        let (target, center) = match pointer {
            Some(p) => (
                (thumb.x - p.x + 5.0).clamp(7.0, MAX_BULGE),
                ((p.y - thumb.y) / thumb.height).clamp(0.0, 1.0),
            ),
            None if dragging => (self.target.max(7.0), self.center),
            None => (0.0, self.center),
        };
        if pointer.is_some() {
            self.center = center;
        }
        self.set(target, now, motion_allowed()) || (self.amount > 0.0 && old != self.center)
    }

    fn set(&mut self, target: f32, now: Instant, animate: bool) -> bool {
        let before = self.amount;
        self.advance(now);
        if (self.target - target).abs() < 0.05 {
            return (before - self.amount).abs() > 0.001;
        }
        self.from = self.amount;
        self.target = target;
        if animate {
            self.since = Some(now);
            super::tactile::kick_frames();
        } else {
            self.amount = target;
            self.since = None;
        }
        true
    }

    pub(crate) fn advance(&mut self, now: Instant) -> bool {
        if let Some(start) = self.since {
            let duration = if self.target > self.from { 0.12 } else { 0.18 };
            let t = (now.saturating_duration_since(start).as_secs_f32() / duration).min(1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            self.amount = self.from + (self.target - self.from) * eased;
            if t >= 1.0 {
                self.amount = self.target;
                self.since = None;
            }
        }
        self.since.is_some()
    }

    pub(crate) fn is_animating(&self) -> bool {
        self.since.is_some()
    }

    pub(crate) fn has_bulge(&self, thumb: Rectangle) -> bool {
        let r = (thumb.width / 2.0).min(thumb.height / 2.0);
        self.amount > 0.02 && thumb.height > r * 2.0 + 2.0
    }

    pub(crate) fn paint(&self, frame: &mut Frame, thumb: Rectangle, color: Color) {
        let r = (thumb.width / 2.0).min(thumb.height / 2.0);
        if !self.has_bulge(thumb) {
            frame.fill(
                &Path::rounded_rectangle(thumb.position(), thumb.size(), border::radius(r)),
                color,
            );
            return;
        }
        let x = thumb.x;
        let y = thumb.y;
        let right = x + thumb.width;
        let bottom = y + thumb.height;
        let lo = y + r;
        let hi = bottom - r;
        let cy = bulge_center(thumb, self.center);
        let warp = |point: Point, tangent: Point| {
            let (shift, derivative) = bulge_shift(point.y, cy, self.amount);
            (
                Point::new(point.x - shift, point.y),
                Point::new(tangent.x - derivative * tangent.y, tangent.y),
            )
        };
        let top = warp(Point::new(x + r, y), Point::ORIGIN).0;
        let end = warp(Point::new(x + r, bottom), Point::ORIGIN).0;
        // The left shoulder AND the rounded caps use the same smooth displacement
        // field. The right edge remains fixed; the cap tips slide sideways with
        // horizontal tangents so a lobe can merge into either end like a droplet.
        let path = Path::new(|p| {
            p.move_to(top);
            p.bezier_curve_to(
                Point::new(top.x + (right - top.x) * 0.55, y),
                Point::new(right, lo - r * 0.55),
                Point::new(right, lo),
            );
            p.line_to(Point::new(right, hi));
            p.bezier_curve_to(
                Point::new(right, hi + r * 0.55),
                Point::new(end.x + (right - end.x) * 0.55, bottom),
                end,
            );

            // Cubic Hermite segments preserve the tangent of the warped capsule
            // at every join (including the corner/straight transitions).
            let mut append =
                |from: f32, to: f32, steps: usize, sample: &dyn Fn(f32) -> (Point, Point)| {
                    let dt = (to - from) / steps as f32;
                    if dt.abs() < 0.0001 {
                        return;
                    }
                    for index in 0..steps {
                        let a = from + dt * index as f32;
                        let b = if index + 1 == steps { to } else { a + dt };
                        let (start, d0) = sample(a);
                        let (end, d1) = sample(b);
                        let h = (b - a) / 3.0;
                        p.bezier_curve_to(
                            Point::new(start.x + d0.x * h, start.y + d0.y * h),
                            Point::new(end.x - d1.x * h, end.y - d1.y * h),
                            end,
                        );
                    }
                };
            let quarter = std::f32::consts::FRAC_PI_2;
            append(0.0, quarter, 4, &|theta| {
                let (sin, cos) = theta.sin_cos();
                warp(
                    Point::new(x + r - r * sin, hi + r * cos),
                    Point::new(-r * cos, -r * sin),
                )
            });
            // Subdivide only around the deformation. The long, unaffected rail
            // stays a single straight segment regardless of document length.
            let cuts = [
                hi,
                (cy + SHOULDER).clamp(lo, hi),
                cy.clamp(lo, hi),
                (cy - SHOULDER).clamp(lo, hi),
                lo,
            ];
            for (i, pair) in cuts.windows(2).enumerate() {
                append(
                    pair[0],
                    pair[1],
                    if i == 1 || i == 2 { 3 } else { 1 },
                    &|at| warp(Point::new(x, at), Point::new(0.0, 1.0)),
                );
            }
            append(quarter, 0.0, 4, &|theta| {
                let (sin, cos) = theta.sin_cos();
                warp(
                    Point::new(x + r - r * sin, lo - r * cos),
                    Point::new(-r * cos, r * sin),
                )
            });
            p.close();
        });
        frame.fill(&path, color);
    }
}

const SHOULDER: f32 = 15.0;

fn bulge_center(thumb: Rectangle, center: f32) -> f32 {
    let r = (thumb.width / 2.0).min(thumb.height / 2.0);
    let margin = (r + 3.0).min(thumb.height / 2.0);
    (thumb.y + thumb.height * center).clamp(thumb.y + margin, thumb.y + thumb.height - margin)
}

// Raised-cosine displacement and derivative: zero slope at the shoulder edges
// and the apex, so the entire left capsule contour remains tangent-continuous.
fn bulge_shift(y: f32, center: f32, amount: f32) -> (f32, f32) {
    let delta = (y - center) / SHOULDER;
    if delta.abs() >= 1.0 {
        return (0.0, 0.0);
    }
    let angle = delta * std::f32::consts::PI;
    (
        amount * (1.0 + angle.cos()) * 0.5,
        -amount * std::f32::consts::PI / (2.0 * SHOULDER) * angle.sin(),
    )
}

fn motion_allowed() -> bool {
    if cfg!(test) {
        return false;
    }
    static ALLOWED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ALLOWED.get_or_init(|| {
        if std::env::var_os("FOLIO_REDUCE_MOTION").is_some() {
            return false;
        }
        platform_motion_allowed()
    })
}

#[cfg(windows)]
fn platform_motion_allowed() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut enabled: i32 = 1;
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut i32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    result.is_err() || enabled != 0
}

#[cfg(target_os = "macos")]
fn platform_motion_allowed() -> bool {
    use objc2::{
        msg_send,
        runtime::{AnyClass, AnyObject, Bool},
    };
    let Some(cls) = AnyClass::get(c"NSWorkspace") else {
        return true;
    };
    unsafe {
        let ws: *mut AnyObject = msg_send![cls, sharedWorkspace];
        if ws.is_null() {
            return true;
        }
        let reduced: Bool = msg_send![ws, accessibilityDisplayShouldReduceMotion];
        !reduced.as_bool()
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_motion_allowed() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn liquid_thumb_hit_geometry_is_stable() {
        let size = Size::new(220.0, 400.0);
        let bar = Rectangle::new(Point::new(211.0, 20.0), Size::new(5.0, 36.0));
        let hit = thumb_hit_rect(bar, size);
        assert!(hit.contains(Point::new(200.0, 35.0)));
        assert!(!hit.contains(Point::new(197.0, 35.0)));
        assert!(!hit.contains(Point::new(211.0, 60.0)));
    }

    #[test]
    fn liquid_deformation_reaches_caps_with_smooth_tangents() {
        for height in [24.0, 36.0, 100.0] {
            let thumb = Rectangle::new(Point::new(190.0, 20.0), Size::new(8.0, height));
            let center_top = bulge_center(thumb, 0.0);
            let center_bottom = bulge_center(thumb, 1.0);
            let (top_shift, top_tangent) = bulge_shift(thumb.y, center_top, 13.0);
            let (bottom_shift, bottom_tangent) = bulge_shift(thumb.y + height, center_bottom, 13.0);
            assert!(
                top_shift > 0.0 && bottom_shift > 0.0,
                "caps must participate"
            );
            assert!((top_shift - bottom_shift).abs() < 0.001);
            assert!((top_tangent + bottom_tangent).abs() < 0.001);
            assert_eq!(bulge_shift(center_top, center_top, 13.0), (13.0, 0.0));
            assert_eq!(
                bulge_shift(center_top - SHOULDER, center_top, 13.0),
                (0.0, 0.0)
            );
            assert_eq!(
                bulge_shift(center_bottom + SHOULDER, center_bottom, 13.0),
                (0.0, 0.0)
            );
        }
        let long = Rectangle::new(Point::ORIGIN, Size::new(8.0, 100.0));
        assert_eq!(bulge_center(long, 0.5), 50.0);
        assert_eq!(bulge_shift(0.0, 50.0, 13.0), (0.0, 0.0));
        assert_eq!(bulge_shift(100.0, 50.0, 13.0), (0.0, 0.0));
    }

    #[test]
    fn liquid_thumb_eases_and_settles_without_overshoot() {
        let now = Instant::now();
        let mut motion = LiquidThumb::default();
        assert!(motion.set(13.0, now, true));
        assert!(motion.advance(now + Duration::from_millis(60)));
        assert!(motion.amount > 0.0 && motion.amount < 13.0);
        assert!(!motion.advance(now + Duration::from_millis(120)));
        assert_eq!(motion.amount, 13.0);
        motion.set(0.0, now + Duration::from_millis(120), true);
        assert!(motion.advance(now + Duration::from_millis(180)));
        assert!(!motion.advance(now + Duration::from_millis(300)));
        assert_eq!(motion.amount, 0.0);
        assert!(!motion.is_animating());
    }
}
