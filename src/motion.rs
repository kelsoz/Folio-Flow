//! Motion utilities for the native UI experiments.
use std::time::{Duration, Instant};

// Shared wheel tuning: a slower follow-through and a stronger, bounded edge impulse.
pub const SCROLL_OMEGA: f64 = 12.0;
pub const EDGE_GAIN: f64 = 24.0;
pub const EDGE_VELOCITY: f64 = 2800.0;
/// A pause in wheel input this long starts a new gesture, which may rebound again.
pub const EDGE_REARM: Duration = Duration::from_millis(250);
/// How close (px) the content must be to the edge before a wheel notch may rebound it.
pub const EDGE_ARRIVAL: f64 = 1.0;

/// Limits the mouse-wheel edge rebound to one per edge per continuous wheel gesture.
///
/// Without it every notch past the edge adds more outward velocity, even while the
/// content is already overshooting, so a spinning wheel stacks the kicks into a large
/// blank band that jitters back and forth before the spring can settle it.
#[derive(Debug, Clone, Copy, Default)]
pub struct WheelEdge {
    last_input: Option<Instant>,
    /// Sign of the edge (`-1.0` start, `1.0` end) already rebounded this gesture.
    spent: Option<f64>,
}

impl WheelEdge {
    /// Records one wheel notch on this axis and returns the axis velocity after it.
    ///
    /// `target` is the clamped scroll target, `requested` what the notch asked for and
    /// `position` where the content currently is.
    pub fn notch(
        &mut self,
        now: Instant,
        position: f64,
        target: f64,
        requested: f64,
        velocity: f64,
    ) -> f64 {
        let paused = self
            .last_input
            .is_none_or(|last| now.saturating_duration_since(last) >= EDGE_REARM);
        self.last_input = Some(now);
        let overflow = requested - target;
        if paused || overflow == 0.0 {
            self.spent = None;
        }
        // Content still travelling toward the edge glides in; it rebounds only once it
        // has arrived, and only once per edge per gesture.
        if overflow == 0.0
            || self.spent == Some(overflow.signum())
            || (position - target).abs() > EDGE_ARRIVAL
        {
            return velocity;
        }
        self.spent = Some(overflow.signum());
        (velocity + overflow * EDGE_GAIN).clamp(-EDGE_VELOCITY, EDGE_VELOCITY)
    }
}

// Apple NSScrollView / WebKit ScrollElasticityController-inspired trackpad physics:
// - Content scrolling is 1:1 immediate (no extra spring lag on top of OS precision deltas).
// - Direct overscroll uses the asymptotic rubber-band curve y = (d * x * c) / (d + x * c).
// - Release & momentum edge impact snap back crisply via a critically-damped spring (omega = 22).
pub const TRACKPAD_EDGE_OMEGA: f64 = 15.5;
pub const TRACKPAD_RUBBER_COEFF: f64 = 0.55;
pub const TRACKPAD_RUBBER_LIMIT: f64 = 80.0;
pub const TRACKPAD_LOCKED_DEADZONE: f64 = 28.0;
pub const TRACKPAD_LOCKED_RUBBER_COEFF: f64 = 0.35;
pub const TRACKPAD_LOCKED_RUBBER_LIMIT: f64 = 28.0;
pub const TRACKPAD_MOMENTUM_IMPACT_GAIN: f64 = 22.0;
pub const TRACKPAD_MOMENTUM_IMPACT_MAX: f64 = 650.0;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrackpadScrollPhase {
    #[default]
    Direct,
    Momentum,
}

/// Apple / WebKit asymptotic rubber-band curve: `y = (d * |x| * c) / (d + |x| * c)`.
pub fn rubber_band(raw: f64, coeff: f64, limit: f64) -> f64 {
    let abs = raw.abs();
    if abs <= 1e-6 {
        return 0.0;
    }
    raw.signum() * (limit * abs * coeff) / (limit + abs * coeff)
}

/// Per-axis elastic overscroll state for precision macOS trackpad gestures.
#[derive(Debug, Clone, Copy, Default)]
pub struct TrackpadElasticAxis {
    raw_stretch: f64,
    locked_accum: f64,
    momentum_bounced: bool,
}

impl TrackpadElasticAxis {
    pub fn reset(&mut self) {
        self.raw_stretch = 0.0;
        self.locked_accum = 0.0;
        self.momentum_bounced = false;
    }

    pub fn end_gesture(&mut self, is_momentum: bool) {
        self.raw_stretch = 0.0;
        self.locked_accum = 0.0;
        if is_momentum {
            self.momentum_bounced = false;
        }
    }

    /// Applies a direct finger-on-trackpad pixel delta (1:1 in content, asymptotic
    /// rubber-band past edges, direction-locked deadzone on non-scrollable axes).
    pub fn apply_direct(&mut self, position: &mut f64, delta: f64, max: f64) {
        self.momentum_bounced = false;
        let max = max.max(0.0);
        if max <= 0.5 {
            if self.raw_stretch != 0.0 {
                let next = self.raw_stretch + delta;
                if next * self.raw_stretch <= 0.0 {
                    self.raw_stretch = 0.0;
                    self.locked_accum = next;
                    *position = 0.0;
                } else {
                    self.raw_stretch = next;
                    *position = rubber_band(
                        self.raw_stretch,
                        TRACKPAD_LOCKED_RUBBER_COEFF,
                        TRACKPAD_LOCKED_RUBBER_LIMIT,
                    );
                }
            } else {
                self.locked_accum += delta;
                let excess = self.locked_accum.abs() - TRACKPAD_LOCKED_DEADZONE;
                if excess > 0.0 {
                    self.raw_stretch = self.locked_accum.signum() * excess;
                    *position = rubber_band(
                        self.raw_stretch,
                        TRACKPAD_LOCKED_RUBBER_COEFF,
                        TRACKPAD_LOCKED_RUBBER_LIMIT,
                    );
                } else {
                    *position = 0.0;
                }
            }
            return;
        }

        self.locked_accum = 0.0;
        if self.raw_stretch != 0.0 {
            let bound = if self.raw_stretch < 0.0 { 0.0 } else { max };
            let next = self.raw_stretch + delta;
            if next * self.raw_stretch <= 0.0 {
                self.raw_stretch = 0.0;
                *position = (bound + next).clamp(0.0, max);
            } else {
                self.raw_stretch = next;
                *position = bound
                    + rubber_band(
                        self.raw_stretch,
                        TRACKPAD_RUBBER_COEFF,
                        TRACKPAD_RUBBER_LIMIT,
                    );
            }
            return;
        }

        let requested = *position + delta;
        let clamped = requested.clamp(0.0, max);
        if requested == clamped {
            *position = clamped;
        } else {
            self.raw_stretch = requested - clamped;
            *position = clamped
                + rubber_band(
                    self.raw_stretch,
                    TRACKPAD_RUBBER_COEFF,
                    TRACKPAD_RUBBER_LIMIT,
                );
        }
    }

    /// Applies an OS inertial momentum pixel delta. Returns `Some(impact_velocity)`
    /// on the frame momentum hits a boundary so the caller can immediately trigger
    /// a crisp spring bounce and ignore the remaining OS momentum tail.
    pub fn apply_momentum(&mut self, position: &mut f64, delta: f64, max: f64) -> Option<f64> {
        let max = max.max(0.0);
        if max <= 0.5 || self.momentum_bounced {
            return None;
        }
        let requested = *position + delta;
        let clamped = requested.clamp(0.0, max);
        if requested == clamped {
            *position = clamped;
            None
        } else {
            *position = clamped;
            self.raw_stretch = 0.0;
            self.momentum_bounced = true;
            let impact = (delta * TRACKPAD_MOMENTUM_IMPACT_GAIN)
                .clamp(-TRACKPAD_MOMENTUM_IMPACT_MAX, TRACKPAD_MOMENTUM_IMPACT_MAX);
            (impact.abs() > 1.0).then_some(impact)
        }
    }
}

/// Shared UI motion duration tokens organized into 5 semantic rhythm tiers
/// (micro feedback, snappy dismissal/reorder, standard enter/morph, emphasized
/// mode/view switches, and dramatic spatial transitions).
pub mod duration {
    use std::time::Duration;

    // ── Base rhythm tiers ────────────────────────────────────────────────────
    /// Tier 1: Micro hover/press feedback.
    pub const MICRO: Duration = Duration::from_millis(120);
    /// Tier 2: Snappy collapses, dismissals, and local slot shifts.
    pub const SNAPPY: Duration = Duration::from_millis(160);
    /// Tier 3a: Crisp shape morphs and exits.
    pub const MORPH: Duration = Duration::from_millis(180);
    /// Tier 3b: Standard element expansion and dialog entry.
    pub const STANDARD: Duration = Duration::from_millis(200);
    /// Tier 4: Emphasized mode, view, and page-edit transitions.
    pub const EMPHASIZED: Duration = Duration::from_millis(240);
    /// Tier 5: Dramatic long-distance scroll and spatial transitions.
    pub const DRAMATIC: Duration = Duration::from_millis(420);

    // ── Scenario aliases ─────────────────────────────────────────────────────
    pub const TOOLBAR_HOVER: Duration = MICRO;

    pub const TAB_CLOSE: Duration = SNAPPY;
    pub const TAB_REORDER: Duration = SNAPPY;
    pub const DIALOG_CLOSE: Duration = SNAPPY;

    pub const TAB_DETACH: Duration = MORPH;
    #[allow(dead_code)]
    pub const PRESENTATION_EXIT: Duration = MORPH;

    pub const TAB_OPEN: Duration = STANDARD;
    pub const DIALOG_OPEN: Duration = STANDARD;

    pub const VIEW_SWITCH: Duration = EMPHASIZED;
    pub const EDIT_DELETE: Duration = EMPHASIZED;
    #[allow(dead_code)]
    pub const PRESENTATION_ENTER: Duration = EMPHASIZED;
    pub const PAGE_STEP: Duration = Duration::from_millis(280);

    pub const EDIT_ROTATE: Duration = Duration::from_millis(360);
    pub const PAGE_JUMP: Duration = DRAMATIC;
    pub const VIEW_TRANSITION: Duration = Duration::from_millis(460);
}

/// Shared spring physics presets (stiffness, damping, settle epsilon) so panel
/// and thumbnail-reorder spring feel can be tuned from a single place.
pub mod spring {
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Spec {
        pub stiffness: f32,
        pub damping: f32,
        pub epsilon: f32,
    }

    /// Default critically-damped UI spring (`stiffness = 300`, `damping = 28`).
    pub const DEFAULT: Spec = Spec {
        stiffness: 300.0,
        damping: 28.0,
        epsilon: 0.002,
    };

    /// Sidebars, find bar, and annotation toolbar reveal/dismissal springs.
    pub const PANEL: Spec = DEFAULT;
    /// Thumbnail/organizer 2D slide reorder springs.
    pub const SLIDE: Spec = DEFAULT;

    /// Crisp tactile button press-down spring (immediate resistance, zero mush).
    pub const TACTILE_PRESS: Spec = Spec {
        stiffness: 720.0,
        damping: 42.0,
        epsilon: 0.001,
    };

    /// Snappy Q-bounce button release spring (~4% overshoot then crisp settle).
    pub const TACTILE_RELEASE: Spec = Spec {
        stiffness: 480.0,
        damping: 22.0,
        epsilon: 0.001,
    };

    /// Fluid sliding pill indicator spring (subtle ~5% organic overshoot).
    pub const SLIDING_PILL: Spec = Spec {
        stiffness: 440.0,
        damping: 26.0,
        epsilon: 0.001,
    };

    /// Bouncy spring entrance for floating menus, popovers, annotation rail & toasts.
    pub const POPOVER: Spec = Spec {
        stiffness: 400.0,
        damping: 25.0,
        epsilon: 0.001,
    };
}

#[derive(Debug)]
pub struct WheelScroll {
    pub target: f64,
    velocity: f64,
    last: Instant,
    maximum: f64,
    trackpad: bool,
}

impl WheelScroll {
    pub fn new(position: f32) -> Self {
        Self {
            target: position as f64,
            velocity: 0.0,
            last: Instant::now(),
            maximum: f64::INFINITY,
            trackpad: false,
        }
    }
    pub fn target(&self) -> f32 {
        self.target as f32
    }

    pub fn scroll_to(&mut self, target: f32, maximum: f32) {
        self.maximum = maximum.max(0.0) as f64;
        self.target = (target as f64).clamp(0.0, self.maximum);
        self.trackpad = false;
    }

    pub fn push(&mut self, delta: f32, maximum: f32) {
        self.maximum = maximum.max(0.0) as f64;
        self.trackpad = false;
        let requested = self.target + delta as f64;
        self.target = requested.clamp(0.0, self.maximum);
        if requested != self.target {
            self.velocity = (self.velocity + (requested - self.target) * EDGE_GAIN)
                .clamp(-EDGE_VELOCITY, EDGE_VELOCITY);
        }
    }

    pub fn snap_back(target: f32, maximum: f32, velocity: f64) -> Self {
        Self {
            target: (target as f64).clamp(0.0, maximum.max(0.0) as f64),
            velocity,
            last: Instant::now(),
            maximum: maximum.max(0.0) as f64,
            trackpad: true,
        }
    }
    pub fn advance(&mut self, position: &mut f32, now: Instant) -> bool {
        let dt = now
            .saturating_duration_since(self.last)
            .as_secs_f64()
            .min(0.064);
        self.last = now;
        let current = *position as f64;
        let overshooting = current < 0.0 || current > self.maximum;
        let omega = if self.trackpad && overshooting {
            TRACKPAD_EDGE_OMEGA
        } else {
            SCROLL_OMEGA
        };
        let offset = current - self.target;
        let c = self.velocity + omega * offset;
        let decay = (-omega * dt).exp();
        let value = self.target + (offset + c * dt) * decay;
        self.velocity = (self.velocity - omega * c * dt) * decay;
        *position = value as f32;
        let epsilon = 0.03_f64.max(8.0 * f32::EPSILON as f64 * self.target.abs());
        if (value - self.target).abs() < epsilon && self.velocity.abs() < 0.5 {
            *position = self.target as f32;
            false
        } else {
            true
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub stiffness: f32,
    pub damping: f32,
    pub epsilon: f32,
}

impl Spring {
    pub const fn new(value: f32) -> Self {
        Self::with_spec(value, spring::DEFAULT)
    }

    pub const fn with_spec(value: f32, spec: spring::Spec) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            stiffness: spec.stiffness,
            damping: spec.damping,
            epsilon: spec.epsilon,
        }
    }

    pub fn retarget(&mut self, target: f32) {
        self.target = target;
    }

    pub fn set_spec(&mut self, spec: spring::Spec) {
        self.stiffness = spec.stiffness;
        self.damping = spec.damping;
        self.epsilon = spec.epsilon;
    }

    fn epsilon(&self) -> f32 {
        let scale = self.value.abs().max(self.target.abs()).max(1.0);
        self.epsilon.max(8.0 * f32::EPSILON * scale)
    }

    pub fn is_active(&self) -> bool {
        (self.value - self.target).abs() > self.epsilon()
    }

    pub fn advance(&mut self, dt: f32) -> bool {
        let dt = dt.clamp(0.0, 0.064);
        let steps = (dt / (1.0 / 240.0)).ceil() as usize;
        let step = dt / steps.max(1) as f32;

        for _ in 0..steps {
            let acceleration =
                self.stiffness * (self.target - self.value) - self.damping * self.velocity;
            self.velocity += acceleration * step;
            self.value += self.velocity * step;
        }

        if !self.is_active() {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Tween {
    pub value: f32,
    pub from: f32,
    pub to: f32,
    pub started: Instant,
    pub duration: Duration,
}

impl Tween {
    pub fn new(value: f32) -> Self {
        Self {
            value,
            from: value,
            to: value,
            started: Instant::now(),
            duration: Duration::ZERO,
        }
    }

    pub fn retarget(&mut self, to: f32, duration: Duration) {
        self.from = self.value;
        self.to = to;
        self.started = Instant::now();
        self.duration = duration;
        if duration.is_zero() {
            self.value = to;
        }
    }

    pub fn start(&mut self, to: f32, duration: Duration) {
        self.from = 0.0;
        self.value = 0.0;
        self.retarget(to, duration);
    }

    pub fn is_active(&self, _now: Instant) -> bool {
        // Keep the final frame subscribed until advance commits the target value.
        !self.duration.is_zero() && (self.value - self.to).abs() > f32::EPSILON
    }

    pub fn advance(&mut self, now: Instant) -> bool {
        if self.duration.is_zero() {
            self.value = self.to;
            return false;
        }

        let t = (now.duration_since(self.started).as_secs_f32() / self.duration.as_secs_f32())
            .clamp(0.0, 1.0);
        let eased = t * t * (3.0 - 2.0 * t);
        self.value = self.from + (self.to - self.from) * eased;

        if t >= 1.0 {
            self.value = self.to;
            false
        } else {
            true
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Slide {
    pub x: Spring,
    pub y: Spring,
}

impl Default for Slide {
    fn default() -> Self {
        Self {
            x: Spring::with_spec(0.0, spring::SLIDE),
            y: Spring::with_spec(0.0, spring::SLIDE),
        }
    }
}

impl Slide {
    pub fn shift(&mut self, dx: f32, dy: f32) {
        self.x.value += dx;
        self.y.value += dy;
    }

    pub fn offset(&self) -> (f32, f32) {
        (self.x.value, self.y.value)
    }

    pub fn advance(&mut self, dt: f32) -> bool {
        let x = self.x.advance(dt);
        let y = self.y.advance(dt);
        x || y
    }
}

#[derive(Debug)]
pub struct Motion {
    pub sidebar: Spring,
    pub find: Spring,
    pub annotation: Spring,
    pub annotation_popover: Spring,
    pub view: Tween,
    last: Option<Instant>,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            sidebar: Spring::with_spec(1.0, spring::PANEL),
            find: Spring::with_spec(0.0, spring::PANEL),
            annotation: Spring::with_spec(0.0, spring::PANEL),
            annotation_popover: Spring::with_spec(0.0, spring::PANEL),
            view: Tween::new(1.0),
            last: None,
        }
    }
}

impl Motion {
    pub fn set_sidebar(&mut self, open: bool) {
        self.sidebar.retarget(if open { 1.0 } else { 0.0 });
    }

    pub fn set_find(&mut self, open: bool) {
        self.find.retarget(if open { 1.0 } else { 0.0 });
    }

    pub fn set_annotation(&mut self, open: bool) {
        self.annotation.retarget(if open { 1.0 } else { 0.0 });
    }

    pub fn set_annotation_popover(&mut self, open: bool) {
        self.annotation_popover
            .retarget(if open { 1.0 } else { 0.0 });
    }

    pub fn switch_view(&mut self) {
        self.view.start(1.0, duration::VIEW_SWITCH);
    }

    pub fn advance(&mut self, now: Instant) -> bool {
        let dt = self
            .last
            .map_or(0.0, |last| now.duration_since(last).as_secs_f32());
        self.last = Some(now);

        let sidebar = self.sidebar.advance(dt);
        let find = self.find.advance(dt);
        let annotation = self.annotation.advance(dt);
        let annotation_popover = self.annotation_popover.advance(dt);
        let view = self.view.advance(now);
        sidebar || find || annotation || annotation_popover || view
    }

    pub fn is_active(&self, now: Instant) -> bool {
        self.sidebar.is_active()
            || self.find.is_active()
            || self.annotation.is_active()
            || self.annotation_popover.is_active()
            || self.view.is_active(now)
    }

    pub fn view_veil(&self) -> f32 {
        if self.view.duration.is_zero() {
            0.0
        } else {
            (1.0 - self.view.value).clamp(0.0, 1.0)
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Default)]
pub struct FrameBudget {
    pub samples: Vec<f32>,
}

#[allow(dead_code)]
impl FrameBudget {
    pub fn record(&mut self, dt: f32) {
        self.samples.push(dt);
    }

    pub fn percentiles(&self) -> Percentiles {
        if self.samples.is_empty() {
            return Percentiles::default();
        }

        let mut values = self.samples.clone();
        values.sort_by(f32::total_cmp);
        let percentile = |p: f32| {
            let index = ((values.len() - 1) as f32 * p).round() as usize;
            values[index]
        };

        Percentiles {
            count: values.len(),
            p50: percentile(0.50),
            p95: percentile(0.95),
            p99: percentile(0.99),
            max: percentile(1.0),
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Default)]
pub struct Percentiles {
    pub count: usize,
    pub p50: f32,
    pub p95: f32,
    pub p99: f32,
    pub max: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_has_visible_follow_through_and_bounded_edge_rebound() {
        let mut wheel = WheelScroll::new(0.0);
        wheel.push(120.0, 1000.0);
        let start = wheel.last;
        let mut position = 0.0;
        for i in 1..=10 {
            wheel.advance(&mut position, start + Duration::from_millis(i * 16));
        }
        assert!(position > 50.0 && position < 80.0, "{position}");
        wheel.push(-10000.0, 1000.0);
        assert_eq!(wheel.velocity, -EDGE_VELOCITY);
        let mut minimum = position;
        for i in 11..200 {
            wheel.advance(&mut position, start + Duration::from_millis(i * 16));
            minimum = minimum.min(position);
        }
        assert!(minimum < -35.0 && minimum > -100.0, "{minimum}");
        assert_eq!(position, 0.0);
    }

    #[test]
    fn spring_retarget_preserves_velocity() {
        let mut spring = Spring::new(0.0);
        spring.target = 1.0;
        assert!(spring.advance(1.0 / 60.0));
        let velocity = spring.velocity;
        spring.retarget(-1.0);
        assert_eq!(spring.velocity, velocity);
        assert_eq!(spring.target, -1.0);
    }

    #[test]
    fn spring_midflight_retarget_settles() {
        let mut spring = Spring::new(0.0);
        spring.target = 100.0;
        assert!(spring.advance(0.05));
        spring.retarget(-100.0);
        for _ in 0..600 {
            spring.advance(1.0 / 60.0);
        }
        assert!(!spring.is_active());
        assert_eq!(spring.value, -100.0);
        assert_eq!(spring.velocity, 0.0);
    }

    #[test]
    fn spring_settles_at_large_coordinates() {
        let mut spring = Spring::new(15_442.868);
        spring.target = 15_442.857;
        for _ in 0..120 {
            spring.advance(1.0 / 60.0);
        }
        assert!(!spring.is_active());
        assert_eq!(spring.value, spring.target);
        assert_eq!(spring.velocity, 0.0);
    }

    #[test]
    #[allow(clippy::excessive_precision)]
    fn spring_settles_when_f32_integration_stalls() {
        let mut spring = Spring::new(15_442.867_187_5);
        spring.target = 15_442.857_421_875;
        spring.velocity = -0.1;
        for _ in 0..120 {
            spring.advance(1.0 / 60.0);
        }
        assert!(!spring.is_active());
        assert_eq!(spring.value, spring.target);
        assert_eq!(spring.velocity, 0.0);
    }

    #[test]
    fn spring_settles_after_large_delta() {
        let mut spring = Spring::new(0.0);
        spring.target = 100.0;
        for _ in 0..600 {
            spring.advance(1.0 / 60.0);
        }
        assert!(!spring.is_active());
        assert_eq!(spring.value, 100.0);
        assert_eq!(spring.velocity, 0.0);
    }

    #[test]
    fn tween_reaches_target() {
        let mut tween = Tween::new(0.0);
        tween.retarget(1.0, Duration::from_millis(100));
        assert!(tween.advance(tween.started));
        assert!(!tween.advance(tween.started + Duration::from_millis(120)));
        assert_eq!(tween.value, 1.0);
    }

    #[test]
    fn zero_duration_tween_settles_immediately() {
        let mut tween = Tween::new(0.0);
        tween.retarget(1.0, Duration::ZERO);
        assert_eq!(tween.value, 1.0);
        assert!(!tween.is_active(tween.started));
    }

    #[test]
    fn tween_requests_its_final_frame_even_when_the_deadline_has_passed() {
        let mut tween = Tween::new(1.0);
        tween.retarget(0.0, Duration::from_millis(160));
        tween.advance(tween.started + Duration::from_millis(145));
        let late = tween.started + Duration::from_millis(250);
        assert!(tween.is_active(late));
        tween.advance(late);
        assert_eq!(tween.value, 0.0);
        assert!(!tween.is_active(late));
    }

    #[test]
    fn view_transition_starts_fully_veiled() {
        let mut motion = Motion::default();
        motion.switch_view();

        assert!(motion.is_active(motion.view.started));
        assert_eq!(motion.view_veil(), 1.0);
        motion.advance(motion.view.started + Duration::from_millis(120));
        assert!(motion.view_veil() > 0.4 && motion.view_veil() < 0.6);
        motion.advance(motion.view.started + Duration::from_millis(240));
        assert_eq!(motion.view_veil(), 0.0);
        assert!(!motion.is_active(motion.view.started + Duration::from_millis(240)));
    }

    #[test]
    fn shifted_slide_returns_to_its_origin() {
        let mut slide = Slide::default();
        slide.shift(40.0, -80.0);
        assert_eq!(slide.offset(), (40.0, -80.0));

        for _ in 0..240 {
            slide.advance(1.0 / 60.0);
        }

        assert_eq!(slide.offset(), (0.0, 0.0));
        assert!(!slide.advance(1.0 / 60.0));
    }

    #[test]
    fn frame_percentiles_are_ordered() {
        let mut budget = FrameBudget::default();
        for value in [10.0, 2.0, 1.0, 5.0] {
            budget.record(value);
        }
        let values = budget.percentiles();
        assert!(values.p50 <= values.p95 && values.p95 <= values.p99 && values.p99 <= values.max);
        assert_eq!(values.max, 10.0);
        assert_eq!(values.count, 4);
    }
}
