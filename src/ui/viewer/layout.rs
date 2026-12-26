//! Page layout geometry, viewport fit, smooth scrolling, navigation, and zoom.

use std::ops::Range;
use std::sync::Arc;

use iced::{Point, Rectangle, Size};

use crate::engine::{DocInfo, PageSize, TileKey, page_pixels};

use super::{
    Fit, GAP, MARGIN, MAX_STALE_SCALES, MIN_ZOOM, POINT, PageScroll, SCROLLBAR_WIDTH, Viewer,
    WheelMotion, ZOOM_STEPS,
};

enum FittedVertical {
    /// The requested anchor, or the top of the page.
    Target,
    /// The top of the document.
    Start,
    /// The bottom of the document.
    End,
}

fn zoom_moves(from: f32, to: f32) -> bool {
    (from - to).abs() >= 0.0008
}

struct ZoomFlight {
    zoom_to: f32,
    anchor_top: f64,
    screen_from: (f64, f64),
    screen_to: (f64, f64),
}

impl Viewer {
    pub(super) fn columns(&self) -> u32 {
        if self.double_page { 2 } else { 1 }
    }

    pub(super) fn rebuild_layout(&mut self) {
        self.offsets.clear();
        self.widest = 1.0;
        let mut total = 0.0;
        if let Some(doc) = &self.doc {
            for row in doc.pages.chunks(self.columns() as usize) {
                self.offsets.extend(std::iter::repeat_n(total, row.len()));
                total += row
                    .iter()
                    .map(|page| page.height as f64)
                    .fold(0.0, f64::max);
                self.widest = self.widest.max(row.iter().map(|page| page.width).sum());
            }
        }
        self.offsets.push(total);
    }

    pub(super) fn row_height(&self, page: u32) -> f64 {
        let first = page / self.columns() * self.columns();
        (first..(first + self.columns()).min(self.page_count()))
            .map(|page| self.size(page).height as f64)
            .fold(0.0, f64::max)
    }

    /// Returns `(spread_width_pt, has_gap)` for the row containing `page`.
    /// In double-page mode, a lone odd last page reserves a full two-page
    /// spread width (`2 * page.width + GAP`) so it stays at the same scale
    /// as normal spreads instead of jumping to 2× width.
    pub(super) fn row_width(&self, page: u32) -> (f32, bool) {
        if !self.double_page || self.page_count() <= 1 {
            return (self.size(page).width.max(1.0), false);
        }
        let first = page / 2 * 2;
        if first + 1 < self.page_count() {
            let sum = (self.size(first).width + self.size(first + 1).width).max(1.0);
            (sum, true)
        } else {
            ((self.size(first).width * 2.0).max(1.0), true)
        }
    }

    pub(super) fn page_left(&self, page: u32) -> f64 {
        if !self.double_page {
            return (self.content_width() - self.size(page).width as f64 * self.ppp()) / 2.0;
        }
        let first = page / 2 * 2;
        let has_right = first + 1 < self.page_count();
        let left_width = self.size(first).width as f64 * self.ppp();
        let width = left_width
            + if has_right {
                GAP as f64 + self.size(first + 1).width as f64 * self.ppp()
            } else {
                0.0
            };
        (self.content_width() - width) / 2.0
            + if page == first {
                0.0
            } else {
                left_width + GAP as f64
            }
    }

    pub fn update_document_info(&mut self, doc: Arc<DocInfo>) {
        if self
            .doc
            .as_ref()
            .is_some_and(|current| current.id == doc.id)
        {
            self.doc = Some(doc);
        }
    }

    /// Whether the size of the view is known yet.
    pub fn has_viewport(&self) -> bool {
        self.viewport.height > 0.0
    }

    pub fn viewport(&self) -> Size {
        self.viewport
    }

    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Whether every tile in view had been rendered when [`wanted`] was last
    /// called.
    ///
    /// [`wanted`]: Self::wanted
    pub fn is_complete(&self) -> bool {
        self.missing == 0
    }

    pub fn page_count(&self) -> u32 {
        self.doc.as_ref().map_or(0, |doc| doc.pages.len() as u32)
    }

    pub(crate) fn size(&self, page: u32) -> PageSize {
        self.doc
            .as_ref()
            .and_then(|doc| doc.pages.get(page as usize).copied())
            .unwrap_or(PageSize {
                width: 1.0,
                height: 1.0,
            })
    }

    pub fn reading_position(&self) -> crate::reading::Position {
        let probe = if self.presenting {
            self.scroll_y
        } else {
            self.scroll_y + GAP.min(MARGIN) as f64
        };
        let page = self.page_at(probe);
        // Both pages of a spread share its vertical anchor. Preserve the
        // explicitly focused partner when it belongs to that same spread.
        let page = self
            .reading_page
            .filter(|&focused| self.double_page && focused / 2 == page / 2)
            .unwrap_or(page);
        self.reading_position_at(page, self.scroll_y)
    }

    /// Logical reading position: when a smooth jump is in flight, returns its
    /// destination rather than an arbitrary mid-animation frame.
    pub fn navigation_position(&self) -> crate::reading::Position {
        if let Some(navigation) = &self.page_scroll {
            if (navigation.zoom_to - self.zoom).abs() < 0.0008 {
                self.reading_position_at(navigation.page, navigation.to.1)
            } else {
                let ppp = f64::from(navigation.zoom_to * POINT);
                let page_top = self.page_top_for_zoom(navigation.page, navigation.zoom_to);
                crate::reading::Position {
                    page: navigation.page,
                    top: ((navigation.to.1 - page_top + GAP.min(MARGIN) as f64) / ppp) as f32,
                    zoom: navigation.zoom_to,
                    fit: match self.fit {
                        Fit::Width => 0,
                        Fit::Page => 1,
                        Fit::Manual => 2,
                    },
                    double: self.double_page,
                }
            }
        } else {
            self.reading_position()
        }
    }

    pub(super) fn reading_position_at(&self, page: u32, scroll_y: f64) -> crate::reading::Position {
        crate::reading::Position {
            page,
            top: ((scroll_y - self.page_top(page) + GAP.min(MARGIN) as f64) / self.ppp()) as f32,
            zoom: self.zoom,
            fit: match self.fit {
                Fit::Width => 0,
                Fit::Page => 1,
                Fit::Manual => 2,
            },
            double: self.double_page,
        }
    }

    pub fn restore_reading_position(&mut self, position: &crate::reading::Position) {
        self.set_double_page(position.double);
        self.go_to_page(position.page);
        match position.fit {
            0 => self.set_fit(Fit::Width),
            1 => self.set_fit(Fit::Page),
            _ => self.zoom_to(position.zoom, None),
        }
        if !(self.single_page_canvas() && self.fit == Fit::Page) {
            self.go_to(position.page, Some(position.top));
        }
    }

    /// Reopen a document at its last read page using the current global
    /// opening layout and zoom, never the previous document's view settings.
    pub fn restore_reading_progress(&mut self, progress: &crate::reading::Progress) {
        if self.fit == Fit::Page {
            self.go_to_page(progress.page);
            if self.single_page_canvas() {
                self.set_fit(Fit::Page);
            }
        } else {
            self.go_to(progress.page, Some(progress.top));
        }
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    #[cfg(test)]
    pub fn fit(&self) -> Fit {
        self.fit
    }

    /// Logical pixels per point.
    pub(super) fn ppp(&self) -> f64 {
        (self.zoom * POINT) as f64
    }

    /// Device pixels per point: the scale tiles are rendered at.
    pub(super) fn device_scale(&self) -> f32 {
        self.zoom * POINT * self.scale_factor
    }

    pub(crate) fn single_page_canvas(&self) -> bool {
        !self.presenting && self.page_count() == 1
    }

    pub(super) fn page_top(&self, page: u32) -> f64 {
        if self.single_page_canvas() {
            return f64::from(self.viewport.height) / 2.0;
        }
        if self.presenting {
            let height = self.row_height(page) * self.ppp();
            let slot = self.viewport.height as f64 + GAP as f64;
            return (page / self.columns()) as f64 * slot
                + (self.viewport.height as f64 - height).max(0.0) / 2.0;
        }

        MARGIN as f64
            + self.offsets[page as usize] * self.ppp()
            + (page / self.columns()) as f64 * GAP as f64
    }

    fn page_top_for_zoom(&self, page: u32, zoom: f32) -> f64 {
        if self.single_page_canvas() {
            return f64::from(self.viewport.height) / 2.0;
        }
        let ppp = f64::from(zoom * POINT);
        if self.presenting {
            let height = self.row_height(page) * ppp;
            let slot = self.viewport.height as f64 + GAP as f64;
            return (page / self.columns()) as f64 * slot
                + (self.viewport.height as f64 - height).max(0.0) / 2.0;
        }
        MARGIN as f64
            + self.offsets[page as usize] * ppp
            + (page / self.columns()) as f64 * GAP as f64
    }

    /// Horizontal centre of the row, and a point `top_pt` down `page`, in content space.
    fn row_anchor(&self, page: u32, top_pt: f64) -> (f64, f64) {
        let page = page.min(self.page_count().saturating_sub(1));
        let y = self.page_top(page) + top_pt * self.ppp();
        if !self.double_page {
            let centre = self.page_left(page) + self.size(page).width as f64 * self.ppp() / 2.0;
            return (centre, y);
        }
        let first = page / self.columns() * self.columns();
        let mut width = self.size(first).width as f64 * self.ppp();
        if first + 1 < self.page_count() {
            width += GAP as f64 + self.size(first + 1).width as f64 * self.ppp();
        }
        (self.page_left(first) + width / 2.0, y)
    }

    pub(super) fn content_height(&self) -> f64 {
        let pages = self.page_count();

        if pages == 0 {
            return 0.0;
        }
        if self.presenting {
            let rows = pages.div_ceil(self.columns());
            return rows as f64 * self.viewport.height as f64
                + rows.saturating_sub(1) as f64 * GAP as f64;
        }

        if self.single_page_canvas() {
            return self.viewport.height as f64 + self.size(0).height as f64 * self.ppp();
        }
        self.page_top(pages - 1) + self.row_height(pages - 1) * self.ppp() + MARGIN as f64
    }

    pub(super) fn content_width(&self) -> f64 {
        if self.single_page_canvas() {
            return self.viewport.width as f64 + self.size(0).width as f64 * self.ppp();
        }
        if self.presenting {
            return self.viewport.width as f64;
        }

        (self.widest as f64 * self.ppp()
            + if self.double_page && self.page_count() > 1 {
                GAP as f64
            } else {
                0.0
            }
            + 2.0 * MARGIN as f64)
            .max(self.viewport.width as f64)
    }

    pub(super) fn max_scroll(&self) -> (f64, f64) {
        (
            (self.content_width() - self.viewport.width as f64).max(0.0),
            (self.content_height() - self.viewport.height as f64).max(0.0),
        )
    }

    pub(super) fn clamp(&mut self) {
        self.page_scroll = None;
        self.wheel = None;
        self.trackpad_x.reset();
        self.trackpad_y.reset();
        let (max_x, max_y) = self.max_scroll();

        self.scroll_x = self.scroll_x.clamp(0.0, max_x);
        self.scroll_y = self.scroll_y.clamp(0.0, max_y);
        if let Some(page) = self.reading_page
            && !self.is_page_in_viewport(page)
        {
            self.reading_page = None;
        }
    }

    /// The first page whose bottom edge is below `y` (content space).
    pub(super) fn page_at(&self, y: f64) -> u32 {
        let pages = self.page_count();

        if pages == 0 {
            return 0;
        }
        if self.presenting {
            let slot = (self.viewport.height + GAP).max(1.0) as f64;
            return ((y / slot).floor() as u32).min(pages - 1);
        }

        let columns = self.columns();
        let (mut low, mut high) = (0u32, pages.div_ceil(columns) - 1);

        while low < high {
            let middle = (low + high) / 2;
            let page = middle * columns;
            let bottom = self.page_top(page) + self.row_height(page) * self.ppp();

            if bottom < y {
                low = middle + 1;
            } else {
                high = middle;
            }
        }

        low * columns
    }

    pub(super) fn pages_between(&self, top: f64, bottom: f64) -> Range<u32> {
        let pages = self.page_count();

        if pages == 0 {
            return 0..0;
        }
        if self.presenting {
            let page = self.page_at(top);
            return page..page + 1;
        }

        let first = self.page_at(top);
        let mut last = self.page_at(bottom);

        if self.page_top(last) <= bottom {
            last += self.columns();
        }

        first..last.clamp(first, pages)
    }

    pub fn visible_pages(&self) -> Range<u32> {
        self.pages_between(self.scroll_y, self.scroll_y + self.viewport.height as f64)
    }

    pub(super) fn is_page_in_viewport(&self, page: u32) -> bool {
        if page >= self.page_count() || self.viewport.height <= 0.0 {
            return false;
        }
        let top = self.page_top(page);
        let bottom = top + self.size(page).height as f64 * self.ppp();
        bottom > self.scroll_y && top < self.scroll_y + self.viewport.height as f64
    }

    pub fn hit_page(&self, point: Point) -> Option<u32> {
        self.visible_pages()
            .find(|&page| self.page_rect(page).contains(point))
    }

    pub fn focus_page(&mut self, page: u32) {
        if page < self.page_count() {
            self.reading_page = Some(page);
        }
    }

    /// The page the reader is on: honors an explicitly focused/clicked page as
    /// long as it remains visible in the viewport, otherwise falls back to the
    /// page under a line a third of the way down the viewport.
    pub fn current_page(&self) -> u32 {
        let first = self.page_at(self.scroll_y + self.viewport.height as f64 * 0.35);
        self.reading_page
            .filter(|&page| self.is_page_in_viewport(page))
            .unwrap_or(first)
    }

    /// Geometry of a page in device pixels relative to the viewport origin.
    /// Snapping here is what keeps tiles on the pixel grid.
    pub(super) fn device_rect(&self, page: u32) -> (i64, i64, u32, u32) {
        let size = self.size(page);
        let scale = self.scale_factor as f64;
        let (width, height) = page_pixels(size, self.device_scale());
        let x = self.page_left(page) - self.scroll_x;
        let y = self.page_top(page) - self.scroll_y;

        (
            (x * scale).round() as i64,
            (y * scale).round() as i64,
            width,
            height,
        )
    }

    /// Geometry of a page in logical pixels relative to the viewport origin.
    pub(crate) fn page_rect(&self, page: u32) -> Rectangle {
        let (x, y, width, height) = self.device_rect(page);
        let scale = self.scale_factor;

        Rectangle {
            x: x as f32 / scale,
            y: y as f32 / scale,
            width: width as f32 / scale,
            height: height as f32 / scale,
        }
    }

    /// Returns the visible page slot containing viewport-local `point`, together
    /// with its rendered rectangle and logical page dimensions in points.
    pub(crate) fn page_at_screen(&self, point: Point) -> Option<(u32, Rectangle, PageSize)> {
        for page in self.visible_pages() {
            let rect = self.page_rect(page);
            if rect.contains(point) {
                return Some((page, rect, self.size(page)));
            }
        }
        None
    }

    /// Returns the rendered rectangle and point dimensions of a specific page slot.
    pub(crate) fn page_geometry(&self, page: u32) -> Option<(Rectangle, PageSize)> {
        if page >= self.page_count() {
            return None;
        }
        Some((self.page_rect(page), self.size(page)))
    }

    // --- Navigation -------------------------------------------------------

    pub fn scroll_by(&mut self, dx: f32, dy: f32) {
        self.compaction.postpone();
        if dy != 0.0 {
            self.heading = dy.signum() as f64;
        }

        self.scroll_x += dx as f64;
        self.scroll_y += dy as f64;
        self.clamp();
    }

    pub fn wheel_by(&mut self, dx: f32, dy: f32) {
        self.page_scroll = None;
        if self.doc.is_none() {
            return;
        }
        if !self.scroll_inertia {
            self.scroll_by(dx, dy);
            return;
        }
        let maximum = self.max_scroll();
        let motion = self.wheel.get_or_insert(WheelMotion {
            target: (self.scroll_x, self.scroll_y),
            velocity: (0.0, 0.0),
            last: std::time::Instant::now(),
            trackpad: false,
        });
        motion.trackpad = false;
        for (target, velocity, delta, max) in [
            (
                &mut motion.target.0,
                &mut motion.velocity.0,
                dx as f64,
                maximum.0,
            ),
            (
                &mut motion.target.1,
                &mut motion.velocity.1,
                dy as f64,
                maximum.1,
            ),
        ] {
            let requested = *target + delta;
            *target = requested.clamp(0.0, max);
            // Resist repeated boundary input instead of accumulating unlimited travel.
            if requested != *target {
                *velocity = (*velocity + (requested - *target) * crate::motion::EDGE_GAIN)
                    .clamp(-crate::motion::EDGE_VELOCITY, crate::motion::EDGE_VELOCITY);
            }
        }
        if dy != 0.0 {
            self.heading = dy.signum() as f64;
        }
    }

    /// Applies precision trackpad pixel deltas using Apple NSScrollView / WebKit
    /// rubber-band physics: 1:1 immediate scrolling in content, asymptotic rubber-band
    /// resistance past bounds, direction-locked deadzone on non-scrollable axes, and
    /// crisp spring bounce on release or momentum edge impact.
    pub fn wheel_by_trackpad(
        &mut self,
        dx: f32,
        dy: f32,
        phase: crate::motion::TrackpadScrollPhase,
    ) {
        self.page_scroll = None;
        if self.doc.is_none() {
            return;
        }
        if !self.scroll_inertia {
            if phase == crate::motion::TrackpadScrollPhase::Direct {
                self.scroll_by(dx, dy);
            }
            return;
        }
        let maximum = self.max_scroll();
        let dx = if maximum.0 <= 0.5 && dy.abs() > 0.0 && dx.abs() <= dy.abs() * 1.5 {
            0.0
        } else {
            dx
        };

        match phase {
            crate::motion::TrackpadScrollPhase::Direct => {
                self.wheel = None;
                self.trackpad_x
                    .apply_direct(&mut self.scroll_x, dx as f64, maximum.0);
                self.trackpad_y
                    .apply_direct(&mut self.scroll_y, dy as f64, maximum.1);
            }
            crate::motion::TrackpadScrollPhase::Momentum => {
                let impact_x =
                    self.trackpad_x
                        .apply_momentum(&mut self.scroll_x, dx as f64, maximum.0);
                let impact_y =
                    self.trackpad_y
                        .apply_momentum(&mut self.scroll_y, dy as f64, maximum.1);
                if impact_x.is_some() || impact_y.is_some() {
                    let motion = self.wheel.get_or_insert(WheelMotion {
                        target: (
                            self.scroll_x.clamp(0.0, maximum.0),
                            self.scroll_y.clamp(0.0, maximum.1),
                        ),
                        velocity: (0.0, 0.0),
                        last: std::time::Instant::now(),
                        trackpad: true,
                    });
                    motion.trackpad = true;
                    if let Some(vx) = impact_x {
                        motion.target.0 = self.scroll_x.clamp(0.0, maximum.0);
                        motion.velocity.0 = vx;
                    }
                    if let Some(vy) = impact_y {
                        motion.target.1 = self.scroll_y.clamp(0.0, maximum.1);
                        motion.velocity.1 = vy;
                    }
                }
            }
        }
        if dy != 0.0 {
            self.heading = dy.signum() as f64;
        }
        if let Some(page) = self.reading_page
            && !self.is_page_in_viewport(page)
        {
            self.reading_page = None;
        }
    }

    /// Ends a trackpad scroll or momentum gesture and immediately snaps back
    /// any elastic overscroll via a crisp critically-damped spring.
    pub fn end_trackpad_scroll(&mut self, momentum: bool) {
        if !self.scroll_inertia {
            return;
        }
        self.trackpad_x.end_gesture(momentum);
        self.trackpad_y.end_gesture(momentum);
        if self.doc.is_none() {
            return;
        }
        let maximum = self.max_scroll();
        let clamped_x = self.scroll_x.clamp(0.0, maximum.0);
        let clamped_y = self.scroll_y.clamp(0.0, maximum.1);
        if (self.scroll_x - clamped_x).abs() > 0.02 || (self.scroll_y - clamped_y).abs() > 0.02 {
            let motion = self.wheel.get_or_insert(WheelMotion {
                target: (clamped_x, clamped_y),
                velocity: (0.0, 0.0),
                last: std::time::Instant::now(),
                trackpad: true,
            });
            motion.target = (clamped_x, clamped_y);
            motion.trackpad = true;
        }
    }

    pub fn stop_scroll(&mut self) {
        self.clamp();
    }

    pub fn scrolling(&self) -> bool {
        self.wheel.is_some() || self.page_scroll.is_some()
    }

    /// Page a running jump is heading for. `None` once the jump has settled.
    pub(crate) fn navigation_page(&self) -> Option<u32> {
        self.page_scroll.as_ref().map(|navigation| navigation.page)
    }

    pub fn advance_scroll(&mut self, now: std::time::Instant) {
        if self.scrolling() {
            self.compaction.postpone();
        }
        if self.page_scroll.is_some() {
            self.advance_page_scroll(now);
            return;
        }
        let maximum = self.max_scroll();
        let Some(motion) = &mut self.wheel else {
            return;
        };
        let elapsed = now.saturating_duration_since(motion.last).as_secs_f64();
        if elapsed == 0.0 {
            return;
        }
        // Resume with one frame of motion after a stall instead of catching up
        // in one visible jump. Keep normal frame timing and trackpad elasticity.
        let dt = elapsed.min(if motion.trackpad { 0.064 } else { 1.0 / 30.0 });
        motion.last = now;
        let trackpad = motion.trackpad;
        let mut active = false;
        for (position, target, velocity, max) in [
            (
                &mut self.scroll_x,
                motion.target.0,
                &mut motion.velocity.0,
                maximum.0,
            ),
            (
                &mut self.scroll_y,
                motion.target.1,
                &mut motion.velocity.1,
                maximum.1,
            ),
        ] {
            // Exact critical spring solution, shared tuning with the sidebar.
            let overshooting = *position < 0.0 || *position > max;
            let omega = if trackpad && overshooting {
                crate::motion::TRACKPAD_EDGE_OMEGA
            } else {
                crate::motion::SCROLL_OMEGA
            };
            let offset = *position - target;
            let c = *velocity + omega * offset;
            let decay = (-omega * dt).exp();
            *position = target + (offset + c * dt) * decay;
            *velocity = (*velocity - omega * c * dt) * decay;
            if (*position - target).abs() < 0.02 && velocity.abs() < 0.5 {
                *position = target;
                *velocity = 0.0;
            } else {
                active = true;
            }
        }
        if !active {
            self.wheel = None;
        }
        if let Some(page) = self.reading_page
            && !self.is_page_in_viewport(page)
        {
            self.reading_page = None;
        }
    }

    /// Scrolls by a fraction of the viewport height.
    pub fn scroll_by_viewport(&mut self, fraction: f32) {
        self.scroll_by(0.0, (self.viewport.height - 40.0).max(40.0) * fraction);
    }

    pub fn scroll_to_fraction(&mut self, fraction: f32) {
        self.compaction.postpone();
        self.scroll_y = self.max_scroll().1 * fraction.clamp(0.0, 1.0) as f64;
        self.clamp();
    }

    pub fn go_to_page(&mut self, page: u32) {
        self.go_to(page, None);
    }

    /// Moves forward or backward by one page (or one spread in double-page mode).
    /// Animates smoothly in Reader single-page and double-page layouts.
    pub fn step_page(&mut self, direction: i32) {
        let count = self.page_count();
        if count == 0 || direction == 0 {
            return;
        }
        let stride = self.columns();
        let base_page = self
            .page_scroll
            .as_ref()
            .map_or_else(|| self.current_page(), |navigation| navigation.page);
        let current_row = base_page / stride;
        let max_row = (count - 1) / stride;
        let next_row =
            (current_row as i64 + direction.signum() as i64).clamp(0, max_row as i64) as u32;
        if next_row == current_row && direction > 0 {
            return;
        }
        let target = (next_row * stride).min(count - 1);
        self.heading = direction.signum() as f64;
        if self.presenting {
            self.go_to_page(target);
        } else {
            self.begin_fitted_scroll(
                target,
                None,
                FittedVertical::Target,
                crate::motion::duration::PAGE_STEP,
            );
        }
    }

    pub fn present_page(&mut self, page: u32) {
        if self.page_count() == 0 {
            return;
        }
        let previous = self.current_page();
        let page = page.min(self.page_count() - 1);
        if page != previous {
            self.heading = if page > previous { 1.0 } else { -1.0 };
        }
        self.page_scroll = None;
        self.wheel = None;
        self.fit = Fit::Page;
        if let Some(zoom) = self.fit_zoom(Fit::Page, page) {
            self.apply_zoom(zoom, Some(Point::ORIGIN));
        }
        self.go_to_page(page);
    }

    /// Resolves a PDF internal link's vertical anchor into an effective top
    /// offset. When aligning to the top of the page already shows the entire
    /// page or places the anchor in the upper portion of the viewport, returns
    /// `None` so the top of the page is not clipped off.
    pub fn resolve_link_top(&self, page: u32, top: Option<f32>) -> Option<f32> {
        let top = top?;
        if self.page_count() == 0 || self.presenting {
            return None;
        }
        let page = page.min(self.page_count() - 1);
        let size = self.size(page);
        let ppp = self.ppp();
        let top_gap = GAP.min(MARGIN) as f64;
        let viewport_height = self.viewport.height as f64;
        if viewport_height > 0.0 {
            let page_height = size.height as f64 * ppp;
            if page_height + top_gap <= viewport_height {
                return None;
            }
            let anchor_y = top.clamp(0.0, size.height) as f64 * ppp;
            if top_gap + anchor_y <= viewport_height * 0.35 {
                return None;
            }
        }
        Some(top)
    }

    #[cfg(test)]
    pub fn animate_to_page(&mut self, page: u32) {
        self.animate_to(page, None);
    }

    pub fn animate_to(&mut self, page: u32, top: Option<f32>) -> bool {
        if self.page_count() == 0 {
            return false;
        }
        let page = page.min(self.page_count() - 1);
        self.begin_fitted_scroll(
            page,
            top,
            FittedVertical::Target,
            crate::motion::duration::PAGE_JUMP,
        )
    }

    pub fn animate_to_start(&mut self) -> bool {
        if self.page_count() == 0 {
            return false;
        }
        self.begin_fitted_scroll(
            0,
            None,
            FittedVertical::Start,
            crate::motion::duration::PAGE_JUMP,
        )
    }

    pub fn animate_to_end(&mut self) -> bool {
        let Some(last) = self.page_count().checked_sub(1) else {
            return false;
        };
        self.begin_fitted_scroll(
            last,
            None,
            FittedVertical::End,
            crate::motion::duration::PAGE_JUMP,
        )
    }

    pub(super) fn scroll_target(&self, page: u32, top: Option<f32>) -> (f64, f64) {
        let page = page.min(self.page_count().saturating_sub(1));
        let mut x = self.scroll_x;
        if self.double_page || self.fit != Fit::Manual {
            // Fit modes always land centered on a page or spread. Do not
            // carry a horizontal pan from a differently sized previous page.
            // Manual single-page jumps preserve the user's chosen pan.
            let centre = self.row_anchor(page, 0.0).0;
            x = centre - self.viewport.width as f64 / 2.0;
        }
        let down = top.map_or(0.0, |top| top.clamp(0.0, self.size(page).height) as f64);
        let y = if self.presenting {
            (page / self.columns()) as f64 * (self.viewport.height as f64 + GAP as f64)
                + down * self.ppp()
        } else {
            // Leave the gap above the page in view, so it reads as a page top.
            self.page_top(page) + down * self.ppp() - GAP.min(MARGIN) as f64
        };
        let (max_x, max_y) = self.max_scroll();
        (x.clamp(0.0, max_x), y.clamp(0.0, max_y))
    }

    fn fitted_zoom(&self, page: u32) -> f32 {
        if self.presenting || self.fit == Fit::Manual {
            return self.zoom;
        }
        self.fit_zoom(self.fit, page)
            .map(|zoom| zoom.clamp(MIN_ZOOM, self.max_zoom()))
            .unwrap_or(self.zoom)
    }

    /// Scroll and, when the destination spread needs a different fit, zoom there together.
    fn begin_fitted_scroll(
        &mut self,
        page: u32,
        top: Option<f32>,
        vertical: FittedVertical,
        duration: std::time::Duration,
    ) -> bool {
        if self.page_count() == 0 {
            return false;
        }
        let page = page.min(self.page_count() - 1);
        let zoom_from = self.zoom;
        let zoom_to = self.fitted_zoom(page);
        let top_pt = top.map_or(0.0, |top| top.clamp(0.0, self.size(page).height) as f64);
        if !zoom_moves(zoom_from, zoom_to) {
            let mut to = self.scroll_target(page, top);
            match vertical {
                FittedVertical::Target => {}
                FittedVertical::Start => to.1 = 0.0,
                FittedVertical::End => to.1 = self.max_scroll().1,
            }
            return self.start_page_scroll(page, to, duration, None);
        }

        let anchor_top = match vertical {
            FittedVertical::Target => top_pt,
            FittedVertical::Start | FittedVertical::End => 0.0,
        };
        let content_from = self.row_anchor(page, anchor_top);
        let screen_from = (
            content_from.0 - self.scroll_x,
            content_from.1 - self.scroll_y,
        );

        // Same final place as zooming around the viewport centre, then jumping.
        // Measured here so the animation can start from the current zoom.
        let anchor = Point::new(self.viewport.width / 2.0, self.viewport.height / 2.0);
        let content_y = self.scroll_y + f64::from(anchor.y);
        let held = self
            .locate(anchor)
            .map_or_else(|| self.page_at(content_y), |hit| hit.page);
        let into_page = (content_y - self.page_top(held)) / self.ppp();
        let from_left = (self.scroll_x + f64::from(anchor.x) - self.page_left(held)) / self.ppp();
        let saved_scroll = (self.scroll_x, self.scroll_y);
        self.zoom = zoom_to;
        let (max_x, max_y) = self.max_scroll();
        self.scroll_x =
            (self.page_left(held) + from_left * self.ppp() - f64::from(anchor.x)).clamp(0.0, max_x);
        self.scroll_y =
            (self.page_top(held) + into_page * self.ppp() - f64::from(anchor.y)).clamp(0.0, max_y);
        let mut to = self.scroll_target(page, top);
        match vertical {
            FittedVertical::Target => {}
            FittedVertical::Start => to.1 = 0.0,
            FittedVertical::End => to.1 = self.max_scroll().1,
        }
        let (max_x, max_y) = self.max_scroll();
        to = (to.0.clamp(0.0, max_x), to.1.clamp(0.0, max_y));
        let content_to = self.row_anchor(page, anchor_top);
        let screen_to = (content_to.0 - to.0, content_to.1 - to.1);
        self.zoom = zoom_from;
        self.scroll_x = saved_scroll.0;
        self.scroll_y = saved_scroll.1;

        self.start_page_scroll(
            page,
            to,
            duration,
            Some(ZoomFlight {
                zoom_to,
                anchor_top,
                screen_from,
                screen_to,
            }),
        )
    }

    fn start_page_scroll(
        &mut self,
        page: u32,
        target: (f64, f64),
        duration: std::time::Duration,
        flight: Option<ZoomFlight>,
    ) -> bool {
        if self.page_count() == 0 {
            return false;
        }
        let page = page.min(self.page_count() - 1);
        let zoom_from = self.zoom;
        let zoom_to = flight.as_ref().map_or(zoom_from, |flight| flight.zoom_to);
        let to = if flight.is_some() {
            target
        } else {
            let (max_x, max_y) = self.max_scroll();
            (target.0.clamp(0.0, max_x), target.1.clamp(0.0, max_y))
        };
        let from = (self.scroll_x, self.scroll_y);
        if self.page_scroll.as_ref().is_some_and(|navigation| {
            navigation.page == page
                && !zoom_moves(navigation.zoom_to, zoom_to)
                && (navigation.to.0 - to.0).abs() < 0.5
                && (navigation.to.1 - to.1).abs() < 0.5
        }) {
            return false;
        }
        self.wheel = None;
        if flight.is_none() && (from.0 - to.0).abs() < 0.5 && (from.1 - to.1).abs() < 0.5 {
            self.page_scroll = None;
            self.reading_page = Some(page);
            self.scroll_x = to.0;
            self.scroll_y = to.1;
            return false;
        }
        if zoom_moves(zoom_from, zoom_to) {
            self.remember_stale_scale();
            let current = self.current_page();
            if page != current {
                self.heading = if page > current { 1.0 } else { -1.0 };
            }
        } else if from.1 != to.1 {
            self.heading = (to.1 - from.1).signum();
        }
        let mut progress = crate::motion::Tween::new(0.0);
        progress.start(1.0, duration);
        let (anchor_from, anchor_to, anchor_top) = flight
            .map_or(((0.0, 0.0), (0.0, 0.0), 0.0), |flight| {
                (flight.screen_from, flight.screen_to, flight.anchor_top)
            });
        self.page_scroll = Some(PageScroll {
            from,
            to,
            page,
            progress,
            zoom_from,
            zoom_to,
            anchor_from,
            anchor_to,
            anchor_top,
        });
        true
    }

    fn advance_page_scroll(&mut self, now: std::time::Instant) {
        let Some(mut navigation) = self.page_scroll.take() else {
            return;
        };
        let active = navigation.progress.advance(now);
        let t = f64::from(navigation.progress.value);
        if !zoom_moves(navigation.zoom_from, navigation.zoom_to) {
            self.scroll_x = navigation.from.0 + (navigation.to.0 - navigation.from.0) * t;
            self.scroll_y = navigation.from.1 + (navigation.to.1 - navigation.from.1) * t;
        } else {
            self.zoom =
                navigation.zoom_from + (navigation.zoom_to - navigation.zoom_from) * t as f32;
            let screen = (
                navigation.anchor_from.0 + (navigation.anchor_to.0 - navigation.anchor_from.0) * t,
                navigation.anchor_from.1 + (navigation.anchor_to.1 - navigation.anchor_from.1) * t,
            );
            let content = self.row_anchor(navigation.page, navigation.anchor_top);
            self.scroll_x = content.0 - screen.0;
            self.scroll_y = content.1 - screen.1;
        }
        if !active {
            self.zoom = navigation.zoom_to;
            self.scroll_x = navigation.to.0;
            self.scroll_y = navigation.to.1;
            self.reading_page = Some(navigation.page);
            return;
        }
        self.page_scroll = Some(navigation);
    }

    /// Brings a place on a page, `top` points down it, to the top of the
    /// view; the top of the page itself, without one.
    pub fn go_to(&mut self, page: u32, top: Option<f32>) {
        self.compaction.postpone();
        if self.page_count() == 0 {
            return;
        }

        let page = page.min(self.page_count() - 1);
        self.apply_fit_zoom(page);
        let (x, y) = self.scroll_target(page, top);
        self.reading_page = Some(page);
        self.scroll_x = x;
        self.scroll_y = y;
        self.clamp();
    }

    #[cfg(test)]
    pub fn go_to_start(&mut self) {
        self.page_scroll = None;
        self.reading_page = None;
        self.wheel = None;
        self.scroll_y = 0.0;
    }

    #[cfg(test)]
    pub fn go_to_end(&mut self) {
        self.page_scroll = None;
        self.reading_page = self.page_count().checked_sub(1);
        self.wheel = None;
        self.scroll_y = self.max_scroll().1;
    }

    pub fn set_viewport(&mut self, size: Size) {
        if size == self.viewport {
            return;
        }

        let first = !self.has_viewport();
        let page = self.current_page();

        let centered = self.single_page_canvas() && self.fit == Fit::Page && {
            let (x, y) = self.max_scroll();
            first
                || ((self.scroll_x - x / 2.0).abs() < 1.0 && (self.scroll_y - y / 2.0).abs() < 1.0)
        };
        self.viewport = size;

        if centered {
            self.set_fit(Fit::Page);
        } else if self.presenting {
            if self.fit != Fit::Manual
                && let Some(zoom) = self.fit_zoom(self.fit, page)
            {
                self.apply_zoom(zoom, Some(Point::ORIGIN));
            }
            self.go_to_page(page);
        } else {
            if self.fit != Fit::Manual {
                self.refit_for(page);
            }
            self.clamp();
        }

        // A match found before the view had a size could not be shown.
        if first {
            self.reveal_current();
        }
    }

    pub fn set_scale_factor(&mut self, scale_factor: f32) {
        if scale_factor > 0.0 && scale_factor != self.scale_factor {
            self.remember_stale_scale();
            self.scale_factor = scale_factor;
        }
    }

    pub(super) fn remember_stale_scale(&mut self) {
        let scale = self.device_scale().to_bits();
        let top = self.scroll_y;
        let bottom = top + self.viewport.height as f64;
        let useful = self.pages_between(top, bottom).any(|page| {
            let (cols, rows) = self.tile_range(page, f32::from_bits(scale), top, bottom);
            rows.into_iter().any(|row| {
                cols.clone().any(|col| {
                    self.tiles.contains(&TileKey {
                        page,
                        scale,
                        col,
                        row,
                    })
                })
            })
        });

        if useful {
            self.stale_scales.retain(|saved| *saved != scale);
            if self.stale_scales.len() == MAX_STALE_SCALES {
                self.stale_scales.remove(0);
            }
            self.stale_scales.push(scale);
        }
    }

    pub(super) fn fallback_scale(&self, page: u32) -> Option<f32> {
        let top = self.scroll_y;
        let bottom = top + self.viewport.height as f64;
        let has_thumbnail = self.thumbnails.peek(&page).is_some();
        let mut best = None;
        let mut covered = 0;

        for saved in self.stale_scales.iter().rev() {
            let scale = f32::from_bits(*saved);
            let (cols, rows) = self.tile_range(page, scale, top, bottom);
            let total = cols.len().saturating_mul(rows.len());
            // Zooming out from 12800% can expose an enormous old-scale grid.
            // It cannot be a complete fallback if more tiles are needed than
            // we actually hold. Never walk the entire high-resolution page.
            if total > self.tiles.len() && has_thumbnail
                || total > self.tiles.len().saturating_mul(2).max(256)
            {
                continue;
            }
            let mut count = 0;

            for row in rows {
                for col in cols.clone() {
                    if self.tiles.contains(&TileKey {
                        page,
                        scale: *saved,
                        col,
                        row,
                    }) {
                        count += 1;
                    }
                }
            }

            if total > 0 && count == total {
                return Some(scale);
            }
            // Avoid overlaying partial stale tiles onto a lower-resolution
            // thumbnail, which creates a sharp/blurry split across a tile seam.
            // Keep partial fallback only when no thumbnail is available yet.
            if !has_thumbnail && count > covered {
                covered = count;
                best = Some(scale);
            }
        }

        best
    }

    // --- Zoom -------------------------------------------------------------

    pub(super) fn fit_zoom(&self, fit: Fit, page: u32) -> Option<f32> {
        if self.viewport.width <= 0.0 || self.doc.is_none() {
            return None;
        }

        let (row_w, has_gap) = self.row_width(page);
        let gap = if has_gap { GAP } else { 0.0 };
        let scrollbar = if self.presenting {
            0.0
        } else {
            SCROLLBAR_WIDTH
        };
        let width = if self.presenting && fit == Fit::Page {
            self.viewport.width / (self.size(page).width * POINT)
        } else {
            (self.viewport.width - 2.0 * MARGIN - scrollbar - gap) / (row_w * POINT)
        };

        match fit {
            Fit::Width => Some(width),
            Fit::Page => {
                let height = if self.presenting {
                    self.viewport.height / (self.row_height(page) as f32 * POINT)
                } else {
                    (self.viewport.height - 2.0 * MARGIN) / (self.row_height(page) as f32 * POINT)
                };

                Some(width.min(height))
            }
            Fit::Manual => None,
        }
    }

    pub fn is_fitted_to_current(&self, fit: Fit) -> bool {
        self.fit == fit
            && self
                .fit_zoom(fit, self.current_page())
                .is_some_and(|target| {
                    (target.clamp(MIN_ZOOM, self.max_zoom()) - self.zoom).abs() < 0.005
                })
    }

    /// Keeps Fit Width or Fit Page on a page jump. Wheel scrolling does not
    /// call this, so mixed page sizes stay at the zoom already on screen.
    fn apply_fit_zoom(&mut self, page: u32) {
        if self.presenting || self.fit == Fit::Manual {
            return;
        }
        let Some(zoom) = self.fit_zoom(self.fit, page) else {
            return;
        };
        self.apply_zoom(zoom, None);
    }

    pub(super) fn refit(&mut self) {
        let page = self.current_page();
        self.refit_for(page);
    }

    pub(super) fn refit_for(&mut self, page: u32) {
        let Some(zoom) = self.fit_zoom(self.fit, page) else {
            return;
        };
        let clamped = zoom.clamp(MIN_ZOOM, self.max_zoom());
        let pinned = self.reading_page == Some(page);

        if clamped != self.zoom && self.doc.is_some() {
            let old_screen_y = self.page_top(page) - self.scroll_y;
            let into_page = if old_screen_y < 0.0 {
                (-old_screen_y) / self.ppp()
            } else {
                0.0
            };
            self.remember_stale_scale();
            self.zoom = clamped;
            if old_screen_y < 0.0 {
                self.scroll_y = self.page_top(page) + into_page * self.ppp();
            } else if self.fit == Fit::Width && !self.single_page_canvas() {
                self.scroll_y = self.page_top(page) - GAP.min(MARGIN) as f64;
            } else {
                self.scroll_y = self.page_top(page) - old_screen_y;
            }
            if matches!(self.fit, Fit::Width | Fit::Page) {
                self.scroll_x = self.max_scroll().0 / 2.0;
            }
            self.clamp();
        } else {
            self.zoom = clamped;
            if matches!(self.fit, Fit::Width | Fit::Page) {
                self.scroll_x = self.max_scroll().0 / 2.0;
            }
        }
        if pinned && page < self.page_count() && self.is_page_in_viewport(page) {
            self.reading_page = Some(page);
        }
    }

    pub fn set_fit(&mut self, fit: Fit) {
        self.page_scroll = None;
        self.wheel = None;
        self.fit = fit;

        let page = self.current_page();
        self.refit_for(page);

        if matches!(fit, Fit::Page | Fit::Width) && self.single_page_canvas() {
            let (width, height) = self.max_scroll();
            self.scroll_x = width / 2.0;
            // Tall width-fitted pages start at the top; shorter ones stay centered.
            self.scroll_y = if fit == Fit::Width {
                (height / 2.0).min((self.page_top(page) - f64::from(MARGIN)).max(0.0))
            } else {
                height / 2.0
            };
            self.wheel = None;
        } else if fit == Fit::Page {
            self.go_to_page(page);
            self.scroll_x = self.max_scroll().0 / 2.0;
        }
    }

    /// Zooms keeping the document point under `anchor` (viewport space)
    /// where it is; the viewport centre when `None`.
    pub fn zoom_to(&mut self, zoom: f32, anchor: Option<Point>) {
        self.compaction.postpone();
        self.page_scroll = None;
        self.fit = Fit::Manual;
        self.apply_zoom(zoom, anchor);
    }

    pub fn zoom_by(&mut self, factor: f32, anchor: Option<Point>) {
        self.zoom_to(self.zoom * factor, anchor);
    }

    /// Toggles between fit modes or zooms around `anchor` in response to a
    /// macOS two-finger double-tap smart-zoom gesture.
    pub fn smart_zoom(&mut self, anchor: Point) {
        if self.doc.is_none() || self.presenting {
            return;
        }
        let page = self
            .locate(anchor)
            .map_or_else(|| self.current_page(), |hit| hit.page);
        let fit_width = self
            .fit_zoom(Fit::Width, page)
            .map(|z| z.clamp(MIN_ZOOM, self.max_zoom()));
        let fit_page = self
            .fit_zoom(Fit::Page, page)
            .map(|z| z.clamp(MIN_ZOOM, self.max_zoom()));

        match self.fit {
            Fit::Manual => {
                let restore = if self.single_page_canvas() {
                    Fit::Page
                } else {
                    Fit::Width
                };
                self.set_fit(restore);
            }
            Fit::Page => {
                if let Some(target) = fit_width
                    && target > self.zoom * 1.05
                {
                    self.set_fit(Fit::Width);
                } else {
                    self.zoom_by(1.6, Some(anchor));
                }
            }
            Fit::Width => {
                if let Some(target) = fit_page
                    && target < self.zoom * 0.95
                {
                    self.set_fit(Fit::Page);
                } else {
                    self.zoom_by(1.6, Some(anchor));
                }
            }
        }
    }

    /// Steps to the next preset level in the given direction.
    pub fn zoom_step(&mut self, direction: i8) {
        let current = self.zoom;
        let next = if direction > 0 {
            ZOOM_STEPS
                .iter()
                .copied()
                .find(|step| *step <= self.max_zoom() && *step > current * 1.01)
        } else {
            ZOOM_STEPS
                .iter()
                .rev()
                .copied()
                .find(|step| *step <= self.max_zoom() && *step < current * 0.99)
        };

        if let Some(zoom) = next {
            self.zoom_to(zoom, None);
        }
    }

    pub(super) fn apply_zoom(&mut self, zoom: f32, anchor: Option<Point>) {
        let zoom = zoom.clamp(MIN_ZOOM, self.max_zoom());

        if zoom == self.zoom || self.doc.is_none() {
            self.zoom = zoom;
            return;
        }

        let anchor = anchor.unwrap_or(Point::new(
            self.viewport.width / 2.0,
            self.viewport.height / 2.0,
        ));

        // Express the anchored point independently of zoom: a page, an
        // offset into it in points, and a horizontal offset from the centre.
        let content_y = self.scroll_y + anchor.y as f64;
        let page = self
            .locate(anchor)
            .map_or_else(|| self.page_at(content_y), |anchor| anchor.page);
        let into_page = (content_y - self.page_top(page)) / self.ppp();
        let from_left = (self.scroll_x + anchor.x as f64 - self.page_left(page)) / self.ppp();

        self.remember_stale_scale();
        self.zoom = zoom;

        self.scroll_y = self.page_top(page) + into_page * self.ppp() - anchor.y as f64;
        self.scroll_x = self.page_left(page) + from_left * self.ppp() - anchor.x as f64;
        self.clamp();
    }

    // --- Content ----------------------------------------------------------
}
