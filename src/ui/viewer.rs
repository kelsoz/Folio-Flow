//! The page view: continuous scrolling over a virtualised stack of pages.
//!
//! [`Viewer`] holds the state — layout, scroll position, zoom, the tile cache
//! and the selection — and [`view`] returns a widget that paints it and
//! reports raw [`Interaction`]s. Only pages intersecting the viewport are
//! ever laid out, painted or rendered, so cost is independent of document
//! length.

use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::Arc;

use iced::advanced::graphics::geometry::Renderer as _;
use iced::advanced::image::{self, Renderer as _};
use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse::click;
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::keyboard;
use iced::mouse;
use iced::widget::canvas;
use iced::window;
use iced::{Border, Color, Element, Event, Length, Point, Rectangle, Shadow, Size, Vector, border};
use lru::LruCache;

use crate::annotation::AnnotationState;
use crate::app::{EditAnimation, EditKind};
use crate::engine::text::{self, Rect};
use crate::engine::{
    Anchor, Bitmap, DocInfo, Granularity, Link, Match, PageSize, PageText, TILE, TileKey, Wanted,
    page_pixels,
};
use crate::trace;
use crate::ui::frosted::{self, BackdropPage, BlurredThumbnail};
use crate::ui::order::{EditState, PageOrder};
use crate::ui::theme::Palette;

/// Space around the page stack, in logical pixels.
const MARGIN: f32 = 20.0;
/// Space between pages.
const GAP: f32 = 14.0;
/// Logical pixels per point at 100 %.
const POINT: f32 = 96.0 / 72.0;

pub const MIN_ZOOM: f32 = 0.1;
pub const MAX_ZOOM: f32 = 8.0;

pub const ZOOM_STEPS: [f32; 17] = [
    0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 3.0, 4.0, 6.0, 8.0,
];

/// Rendered tiles are kept beyond the ones the view and its prefetch need,
/// for scrolling back to without rendering them again: half as much again,
/// within these bounds.
const TILE_SPARE: std::ops::RangeInclusive<usize> = 8 * 1024 * 1024..=64 * 1024 * 1024;
const TEXT_CACHE: usize = 48;
/// Thumbnails kept beyond those the sidebar is showing: the ones standing in
/// for pages in view, and a few the sidebar has just scrolled past.
const THUMBNAIL_SPARE: usize = 12;
const MAX_STALE_SCALES: usize = 4;

const SCROLLBAR_WIDTH: f32 = 8.0;
const SCROLLBAR_INSET: f32 = 3.0;
const SCROLLBAR_MIN: f32 = 36.0;
/// Distance from the viewer viewport's right edge to the right edge of a
/// `Fit::Width` page (`MARGIN + SCROLLBAR_WIDTH / 2.0`), clearing the scrollbar.
pub const FIT_WIDTH_RIGHT_INSET: f32 = MARGIN + SCROLLBAR_WIDTH * 0.5;
/// Distance a mouse wheel notch scrolls.
const WHEEL_LINE: f32 = 56.0;
/// How far the cursor may stray between press and release for the two to
/// count as a click.
const CLICK_SLACK: f32 = 4.0;

/// How close to the viewport's edges a search match may sit before the view
/// moves to show it. The top allows for the find bar floating there.
const REVEAL_TOP: f64 = 72.0;
const REVEAL_EDGE: f64 = 32.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fit {
    /// Zoom follows the window so the widest page fills it.
    #[default]
    Width,
    /// Zoom follows the window so a whole page is visible.
    Page,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Selection {
    anchor: Anchor,
    focus: Anchor,
    granularity: Granularity,
}

struct Tile {
    handle: image::Handle,
    bytes: usize,
}

#[derive(Clone)]
pub(crate) struct PageSnapshot {
    pub rect: Rectangle,
    pub size: PageSize,
    pub thumbnail: Option<image::Handle>,
    pub tiles: Vec<(Rectangle, image::Handle)>,
}

// Critically damped response (Apple WWDC18 session 803); values tuned for wheel input.
struct WheelMotion {
    target: (f64, f64),
    velocity: (f64, f64),
    last: std::time::Instant,
}

/// Page navigation has a fixed wall-clock duration, independent of document distance.
struct PageScroll {
    from: (f64, f64),
    to: (f64, f64),
    page: u32,
    progress: crate::motion::Tween,
}

pub struct Viewer {
    doc: Option<Arc<DocInfo>>,
    /// `offsets[i]` is the summed height in points of the pages before `i`.
    offsets: Vec<f64>,
    widest: f32,
    double_page: bool,
    presenting: bool,
    cursor_hidden: bool,
    reading_page: Option<u32>,
    zoom: f32,
    fit: Fit,
    /// Content position at the viewport's top-left, in logical pixels.
    scroll_x: f64,
    scroll_y: f64,
    wheel: Option<WheelMotion>,
    page_scroll: Option<PageScroll>,
    viewport: Size,
    scale_factor: f32,
    tiles: LruCache<TileKey, Tile>,
    tile_bytes: usize,
    /// Rendered scales kept stretched until tiles at the current scale arrive.
    stale_scales: Vec<u32>,
    /// Visible tiles at those scales that the cache budget must retain.
    fallback_bytes: usize,
    thumbnails: LruCache<u32, image::Handle>,
    blurred_thumbnails: LruCache<u32, BlurredThumbnail>,
    frosted_backdrop: bool,
    texts: LruCache<u32, Arc<PageText>>,
    selection: Option<Selection>,
    /// Search matches, in document order.
    matches: Vec<Match>,
    /// The match the reader is on.
    current: Option<usize>,
    /// Where the search counts from: the first match at or after it becomes
    /// the current one.
    origin: Anchor,
    /// Sign of the last vertical scroll, to prefetch in that direction.
    heading: f64,
    /// Tiles in view that had not been rendered when last asked.
    missing: usize,
    /// Bytes of the tiles the view and its prefetch called for when last
    /// asked, rendered or not.
    needed: usize,
    /// Tiles of this document taken in so far: see [`Wanted::received`].
    received: u64,
    /// When `true`, plain wheel zooms at cursor and `Ctrl/Cmd + wheel` scrolls.
    wheel_zoom_default: bool,
}

impl Default for Viewer {
    fn default() -> Self {
        Self {
            doc: None,
            offsets: vec![0.0],
            widest: 1.0,
            double_page: false,
            presenting: false,
            cursor_hidden: false,
            reading_page: None,
            zoom: 1.0,
            fit: Fit::Width,
            scroll_x: 0.0,
            scroll_y: 0.0,
            wheel: None,
            page_scroll: None,
            viewport: Size::ZERO,
            scale_factor: 1.0,
            tiles: LruCache::unbounded(),
            tile_bytes: 0,
            stale_scales: Vec::new(),
            fallback_bytes: 0,
            thumbnails: LruCache::new(NonZeroUsize::new(THUMBNAIL_SPARE).unwrap()),
            blurred_thumbnails: LruCache::new(NonZeroUsize::new(THUMBNAIL_SPARE * 2).unwrap()),
            frosted_backdrop: false,
            texts: LruCache::new(NonZeroUsize::new(TEXT_CACHE).unwrap()),
            selection: None,
            matches: Vec::new(),
            current: None,
            origin: Anchor::start_of(0),
            heading: 1.0,
            missing: 0,
            needed: 0,
            received: 0,
            wheel_zoom_default: false,
        }
    }
}

impl Viewer {
    pub fn document(&self) -> Option<&Arc<DocInfo>> {
        self.doc.as_ref()
    }

    #[cfg(test)]
    pub fn wheel_zoom_default(&self) -> bool {
        self.wheel_zoom_default
    }

    pub fn set_wheel_zoom_default(&mut self, zoom_default: bool) {
        self.wheel_zoom_default = zoom_default;
    }

    /// Drops rendered page tiles so the next sync re-renders them (e.g. after
    /// switching LCD subpixel font rendering preference).
    pub fn invalidate_tiles(&mut self) {
        self.tiles.clear();
        self.tile_bytes = 0;
        self.stale_scales.clear();
        self.fallback_bytes = 0;
        self.missing = 0;
        self.needed = 0;
    }

    /// Clears the active document and its caches while preserving window-level
    /// viewer preferences (viewport, scale factor, and double-page mode).
    pub fn clear_document(&mut self) {
        self.page_scroll = None;
        self.wheel = None;
        self.doc = None;
        self.presenting = false;
        self.rebuild_layout();
        self.reading_page = None;
        self.tiles.clear();
        self.tile_bytes = 0;
        self.received = 0;
        self.missing = 0;
        self.needed = 0;
        self.stale_scales.clear();
        self.fallback_bytes = 0;
        self.thumbnails.clear();
        self.blurred_thumbnails.clear();
        self.texts.clear();
        self.selection = None;
        self.clear_matches();
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        self.fit = Fit::Width;
        self.zoom = 1.0;
    }

    pub fn set_document(&mut self, doc: Arc<DocInfo>) {
        self.page_scroll = None;
        self.wheel = None;
        self.doc = Some(doc);
        self.rebuild_layout();
        self.reading_page = None;
        self.tiles.clear();
        self.tile_bytes = 0;
        self.received = 0;
        self.missing = 0;
        self.needed = 0;
        self.stale_scales.clear();
        self.fallback_bytes = 0;
        self.thumbnails.clear();
        self.blurred_thumbnails.clear();
        self.texts.clear();
        self.selection = None;
        self.clear_matches();
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        if self.single_page_canvas() {
            self.set_fit(Fit::Page);
            return;
        }
        self.fit = Fit::Width;
        self.refit();

        // Fitting the width of a small page to a large window would open the
        // document absurdly magnified.
        if self.zoom > 1.5 {
            self.fit = Fit::Manual;
            self.zoom = 1.25;
        }
    }

    pub fn set_document_after_edit(
        &mut self,
        doc: Arc<DocInfo>,
        previous: &PageOrder,
        next: &PageOrder,
        invalidated: &[u32],
    ) {
        let thumbnails = previous
            .as_sources()
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, source)| !invalidated.contains(source))
            .filter_map(|(slot, source)| {
                let target = next.slot_of(source)?;
                Some((target, self.thumbnail(slot as u32)?.clone()))
            })
            .collect::<Vec<_>>();

        let blurred = previous
            .as_sources()
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, source)| !invalidated.contains(source))
            .filter_map(|(slot, source)| {
                let target = next.slot_of(source)?;
                Some((
                    target,
                    self.blurred_thumbnails.peek(&(slot as u32))?.clone(),
                ))
            })
            .collect::<Vec<_>>();

        let retained = if self.single_page_canvas() && doc.pages.len() > 1 {
            next.slot_of(previous.as_sources()[0]).map(|slot| {
                (
                    slot,
                    self.zoom,
                    self.page_left(0) - self.scroll_x,
                    self.page_top(0) - self.scroll_y,
                )
            })
        } else {
            None
        };
        self.set_document(doc);
        if let Some((slot, zoom, x, y)) = retained {
            self.zoom = zoom;
            self.fit = Fit::Manual;
            self.scroll_x = self.page_left(slot) - x;
            self.scroll_y = self.page_top(slot) - y;
            self.clamp();
        }
        for (slot, thumbnail) in thumbnails {
            self.thumbnails.put(slot, thumbnail);
        }
        for (slot, blurred_thumbnail) in blurred {
            self.blurred_thumbnails.put(slot, blurred_thumbnail);
        }
    }

    pub fn is_double_page(&self) -> bool {
        self.double_page
    }

    pub fn set_presenting(&mut self, presenting: bool) {
        self.presenting = presenting;
    }

    pub fn set_cursor_hidden(&mut self, hidden: bool) {
        self.cursor_hidden = hidden;
    }

    #[cfg(test)]
    pub fn is_presenting(&self) -> bool {
        self.presenting
    }

    pub fn set_double_page(&mut self, double_page: bool) {
        if self.double_page == double_page {
            return;
        }
        let page = self.current_page();
        self.remember_stale_scale();
        self.double_page = double_page;
        if self.fit == Fit::Manual {
            self.fit = Fit::Width;
        }
        self.rebuild_layout();
        self.refit();
        self.go_to_page(page);
    }

    fn columns(&self) -> u32 {
        if self.double_page { 2 } else { 1 }
    }

    fn rebuild_layout(&mut self) {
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

    fn row_height(&self, page: u32) -> f64 {
        let first = page / self.columns() * self.columns();
        (first..(first + self.columns()).min(self.page_count()))
            .map(|page| self.size(page).height as f64)
            .fold(0.0, f64::max)
    }

    fn page_left(&self, page: u32) -> f64 {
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

    fn size(&self, page: u32) -> PageSize {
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
        self.reading_position_at(page, self.scroll_y)
    }

    /// Logical reading position: when a smooth jump is in flight, returns its
    /// destination rather than an arbitrary mid-animation frame.
    pub fn navigation_position(&self) -> crate::reading::Position {
        if let Some(navigation) = &self.page_scroll {
            self.reading_position_at(navigation.page, navigation.to.1)
        } else {
            self.reading_position()
        }
    }

    fn reading_position_at(&self, page: u32, scroll_y: f64) -> crate::reading::Position {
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

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn fit(&self) -> Fit {
        self.fit
    }

    /// Logical pixels per point.
    fn ppp(&self) -> f64 {
        (self.zoom * POINT) as f64
    }

    /// Device pixels per point: the scale tiles are rendered at.
    fn device_scale(&self) -> f32 {
        self.zoom * POINT * self.scale_factor
    }

    pub(crate) fn single_page_canvas(&self) -> bool {
        !self.presenting && self.page_count() == 1
    }

    fn page_top(&self, page: u32) -> f64 {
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

    fn content_height(&self) -> f64 {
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

    fn content_width(&self) -> f64 {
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

    fn max_scroll(&self) -> (f64, f64) {
        (
            (self.content_width() - self.viewport.width as f64).max(0.0),
            (self.content_height() - self.viewport.height as f64).max(0.0),
        )
    }

    fn clamp(&mut self) {
        self.page_scroll = None;
        self.wheel = None;
        let (max_x, max_y) = self.max_scroll();

        self.scroll_x = self.scroll_x.clamp(0.0, max_x);
        self.scroll_y = self.scroll_y.clamp(0.0, max_y);
    }

    /// The first page whose bottom edge is below `y` (content space).
    fn page_at(&self, y: f64) -> u32 {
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

    fn pages_between(&self, top: f64, bottom: f64) -> Range<u32> {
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

    /// The page the reader is on: the one under a line a third of the way
    /// down the viewport.
    pub fn current_page(&self) -> u32 {
        let first = self.page_at(self.scroll_y + self.viewport.height as f64 * 0.35);
        self.reading_page
            .filter(|page| self.double_page && *page / 2 == first / 2)
            .unwrap_or(first)
    }

    /// Geometry of a page in device pixels relative to the viewport origin.
    /// Snapping here is what keeps tiles on the pixel grid.
    fn device_rect(&self, page: u32) -> (i64, i64, u32, u32) {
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
        let maximum = self.max_scroll();
        let motion = self.wheel.get_or_insert(WheelMotion {
            target: (self.scroll_x, self.scroll_y),
            velocity: (0.0, 0.0),
            last: std::time::Instant::now(),
        });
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

    pub fn stop_scroll(&mut self) {
        self.clamp();
    }

    pub fn scrolling(&self) -> bool {
        self.wheel.is_some() || self.page_scroll.is_some()
    }

    pub fn advance_scroll(&mut self, now: std::time::Instant) {
        if let Some(navigation) = &mut self.page_scroll {
            let active = navigation.progress.advance(now);
            let t = navigation.progress.value as f64;
            self.scroll_x = navigation.from.0 + (navigation.to.0 - navigation.from.0) * t;
            self.scroll_y = navigation.from.1 + (navigation.to.1 - navigation.from.1) * t;
            if !active {
                self.scroll_x = navigation.to.0;
                self.scroll_y = navigation.to.1;
                self.reading_page = Some(navigation.page);
                self.page_scroll = None;
            }
            return;
        }
        let Some(motion) = &mut self.wheel else {
            return;
        };
        let dt = now
            .saturating_duration_since(motion.last)
            .as_secs_f64()
            .min(0.064);
        motion.last = now;
        let mut active = false;
        for (position, target, velocity) in [
            (&mut self.scroll_x, motion.target.0, &mut motion.velocity.0),
            (&mut self.scroll_y, motion.target.1, &mut motion.velocity.1),
        ] {
            // Exact critical spring solution, shared tuning with the sidebar.
            let omega = crate::motion::SCROLL_OMEGA;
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
    }

    /// Scrolls by a fraction of the viewport height.
    pub fn scroll_by_viewport(&mut self, fraction: f32) {
        self.scroll_by(0.0, (self.viewport.height - 40.0).max(40.0) * fraction);
    }

    pub fn scroll_to_fraction(&mut self, fraction: f32) {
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
            let to = self.scroll_target(target, None);
            self.start_page_scroll(target, to, crate::motion::duration::PAGE_STEP);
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
        let to = self.scroll_target(page, top);
        self.start_page_scroll(page, to, crate::motion::duration::PAGE_JUMP)
    }

    pub fn animate_to_start(&mut self) -> bool {
        if self.page_count() == 0 {
            return false;
        }
        self.start_page_scroll(0, (self.scroll_x, 0.0), crate::motion::duration::PAGE_JUMP)
    }

    pub fn animate_to_end(&mut self) -> bool {
        let Some(last) = self.page_count().checked_sub(1) else {
            return false;
        };
        let to = (self.scroll_x, self.max_scroll().1);
        self.start_page_scroll(last, to, crate::motion::duration::PAGE_JUMP)
    }

    fn scroll_target(&self, page: u32, top: Option<f32>) -> (f64, f64) {
        let page = page.min(self.page_count().saturating_sub(1));
        let mut x = self.scroll_x;
        if self.double_page {
            let centre = self.page_left(page) + self.size(page).width as f64 * self.ppp() / 2.0;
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

    fn start_page_scroll(
        &mut self,
        page: u32,
        target: (f64, f64),
        duration: std::time::Duration,
    ) -> bool {
        if self.page_count() == 0 {
            return false;
        }
        let page = page.min(self.page_count() - 1);
        let (max_x, max_y) = self.max_scroll();
        let to = (target.0.clamp(0.0, max_x), target.1.clamp(0.0, max_y));
        let from = (self.scroll_x, self.scroll_y);
        if self.page_scroll.as_ref().is_some_and(|navigation| {
            navigation.page == page
                && (navigation.to.0 - to.0).abs() < 0.5
                && (navigation.to.1 - to.1).abs() < 0.5
        }) {
            return false;
        }
        self.wheel = None;
        if (from.0 - to.0).abs() < 0.5 && (from.1 - to.1).abs() < 0.5 {
            self.page_scroll = None;
            self.reading_page = Some(page);
            self.scroll_x = to.0;
            self.scroll_y = to.1;
            return false;
        }
        if from.1 != to.1 {
            self.heading = (to.1 - from.1).signum();
        }
        let mut progress = crate::motion::Tween::new(0.0);
        progress.start(1.0, duration);
        self.page_scroll = Some(PageScroll {
            from,
            to,
            page,
            progress,
        });
        true
    }

    /// Brings a place on a page, `top` points down it, to the top of the
    /// view; the top of the page itself, without one.
    pub fn go_to(&mut self, page: u32, top: Option<f32>) {
        if self.page_count() == 0 {
            return;
        }

        let page = page.min(self.page_count() - 1);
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
                self.refit();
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

    fn remember_stale_scale(&mut self) {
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

    fn fallback_scale(&self, page: u32) -> Option<f32> {
        let top = self.scroll_y;
        let bottom = top + self.viewport.height as f64;
        let has_thumbnail = self.thumbnails.peek(&page).is_some();
        let mut best = None;
        let mut covered = 0;

        for saved in self.stale_scales.iter().rev() {
            let scale = f32::from_bits(*saved);
            let (cols, rows) = self.tile_range(page, scale, top, bottom);
            let total = cols.len() * rows.len();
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

    fn fit_zoom(&self, fit: Fit, page: u32) -> Option<f32> {
        if self.viewport.width <= 0.0 || self.doc.is_none() {
            return None;
        }

        let gap = if self.double_page && self.page_count() > 1 {
            GAP
        } else {
            0.0
        };
        let scrollbar = if self.presenting {
            0.0
        } else {
            SCROLLBAR_WIDTH
        };
        let width = if self.presenting && fit == Fit::Page {
            self.viewport.width / (self.size(page).width * POINT)
        } else {
            (self.viewport.width - 2.0 * MARGIN - scrollbar - gap) / (self.widest * POINT)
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

    fn refit(&mut self) {
        // Anchor at the top edge so the reader's place is kept.
        if let Some(zoom) = self.fit_zoom(self.fit, self.current_page()) {
            self.apply_zoom(zoom, Some(Point::ORIGIN));
        }
    }

    pub fn set_fit(&mut self, fit: Fit) {
        self.page_scroll = None;
        self.fit = fit;

        let page = self.current_page();
        self.refit();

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
        }
    }

    /// Zooms keeping the document point under `anchor` (viewport space)
    /// where it is; the viewport centre when `None`.
    pub fn zoom_to(&mut self, zoom: f32, anchor: Option<Point>) {
        self.page_scroll = None;
        self.fit = Fit::Manual;
        self.apply_zoom(zoom, anchor);
    }

    pub fn zoom_by(&mut self, factor: f32, anchor: Option<Point>) {
        self.zoom_to(self.zoom * factor, anchor);
    }

    /// Steps to the next preset level in the given direction.
    pub fn zoom_step(&mut self, direction: i8) {
        let current = self.zoom;
        let next = if direction > 0 {
            ZOOM_STEPS
                .iter()
                .copied()
                .find(|step| *step > current * 1.01)
        } else {
            ZOOM_STEPS
                .iter()
                .rev()
                .copied()
                .find(|step| *step < current * 0.99)
        };

        if let Some(zoom) = next {
            self.zoom_to(zoom, None);
        }
    }

    fn apply_zoom(&mut self, zoom: f32, anchor: Option<Point>) {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);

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

    fn tile_range(&self, page: u32, scale: f32, top: f64, bottom: f64) -> (Range<u16>, Range<u16>) {
        // Intersect the viewport with the page in the page's own pixels at
        // `scale`, which may differ from the current scale for stale tiles.
        let ratio = (scale / self.device_scale()) as f64;
        let device = self.scale_factor as f64;
        let (x, _, _, _) = self.device_rect(page);
        let (width, height) = page_pixels(self.size(page), scale);
        let page_y = (self.page_top(page) - self.scroll_y) * device;

        let left = ((-(x as f64)) * ratio).max(0.0);
        let right = ((self.viewport.width as f64 * device - x as f64) * ratio).min(width as f64);
        let top = ((top - self.scroll_y) * device - page_y) * ratio;
        let bottom = ((bottom - self.scroll_y) * device - page_y) * ratio;
        let top = top.max(0.0);
        let bottom = bottom.min(height as f64);

        if right <= left || bottom <= top {
            return (0..0, 0..0);
        }

        let tile = TILE as f64;

        (
            (left / tile) as u16..((right / tile).ceil() as u16),
            (top / tile) as u16..((bottom / tile).ceil() as u16),
        )
    }

    /// Exact device scale that [`Self::present_page`] will render `page` at.
    fn presentation_scale(&self, page: u32) -> f32 {
        let zoom = self
            .fit_zoom(Fit::Page, page)
            .unwrap_or(self.zoom)
            .clamp(MIN_ZOOM, MAX_ZOOM);
        zoom * POINT * self.scale_factor
    }

    /// Everything missing for the current view, most urgent first: visible
    /// tiles nearest the centre, then text, then a screenful of prefetch in
    /// the direction of travel.
    pub fn wanted(&mut self, sidebar_thumbnails: Range<u32>) -> Wanted {
        let mut wanted = Wanted {
            received: self.received,
            ..Wanted::default()
        };

        self.missing = 0;
        self.needed = 0;

        if self.doc.is_none() || self.viewport.height <= 0.0 {
            return wanted;
        }

        let scale = self.device_scale();
        let top = self.scroll_y;
        let bottom = top + self.viewport.height as f64;
        let centre = (top + bottom) / 2.0;
        let mut complete = true;

        let mut tiles: Vec<(f64, u8, u32, f64, TileKey)> = Vec::new();
        let sort_tiles = |tiles: &mut Vec<(f64, u8, u32, f64, TileKey)>| {
            // Finish one page at a time (closest row to viewport centre first,
            // preferring the jumped-to reading page within a double-page spread)
            // so a page reaches `complete` without waiting on its neighbour.
            tiles.sort_by(|a, b| {
                a.0.total_cmp(&b.0)
                    .then_with(|| a.1.cmp(&b.1))
                    .then_with(|| a.2.cmp(&b.2))
                    .then_with(|| a.3.total_cmp(&b.3))
                    .then_with(|| a.4.row.cmp(&b.4.row))
                    .then_with(|| a.4.col.cmp(&b.4.col))
            });
        };

        let collect = |viewer: &mut Self,
                       top: f64,
                       bottom: f64,
                       tiles: &mut Vec<(f64, u8, u32, f64, TileKey)>| {
            let mut missing = false;

            for page in viewer.pages_between(top, bottom) {
                let (cols, rows) = viewer.tile_range(page, scale, top, bottom);
                let page_top = viewer.page_top(page);
                let row_centre = page_top + viewer.row_height(page) * viewer.ppp() / 2.0;
                let row_dist = (row_centre - centre).abs();
                let focus_rank = u8::from(viewer.reading_page != Some(page));

                for row in rows {
                    for col in cols.clone() {
                        let key = TileKey {
                            page,
                            scale: scale.to_bits(),
                            col,
                            row,
                        };

                        // `get` also marks the tile as recently used.
                        if let Some(tile) = viewer.tiles.get(&key) {
                            viewer.needed += tile.bytes;
                        } else {
                            let y = page_top
                                + (row as f64 + 0.5) * TILE as f64 / viewer.scale_factor as f64;

                            tiles.push((row_dist, focus_rank, page, (y - centre).abs(), key));
                            missing = true;
                            // As large as a tile gets.
                            viewer.needed += (TILE * TILE * 4) as usize;
                        }
                    }
                }
            }

            missing
        };

        if collect(self, top, bottom, &mut tiles) {
            complete = false;
        }

        sort_tiles(&mut tiles);
        wanted
            .tiles
            .extend(tiles.drain(..).map(|(_, _, _, _, key)| key));
        self.missing = wanted.tiles.len();

        let visible = self.visible_pages();

        for page in visible.clone() {
            if self.texts.get(&page).is_none() {
                wanted.texts.push(page);
            }
        }

        if self.presenting {
            // Prefetch the full previous and next slides at their exact
            // Fit::Page scales so flipping slides never flashes blurry tiles.
            let current = self.current_page();
            let count = self.page_count();
            let next = (current + 1 < count).then_some(current + 1);
            let prev = current.checked_sub(1);
            let neighbors = if self.heading >= 0.0 {
                [next, prev]
            } else {
                [prev, next]
            };

            for neighbor in neighbors.into_iter().flatten() {
                let neighbor_scale = self.presentation_scale(neighbor);
                let (width, height) = page_pixels(self.size(neighbor), neighbor_scale);
                let cols = (width as f64 / TILE as f64).ceil() as u16;
                let rows = (height as f64 / TILE as f64).ceil() as u16;

                for row in 0..rows {
                    for col in 0..cols {
                        let key = TileKey {
                            page: neighbor,
                            scale: neighbor_scale.to_bits(),
                            col,
                            row,
                        };
                        if let Some(tile) = self.tiles.get(&key) {
                            self.needed += tile.bytes;
                        } else {
                            wanted.tiles.push(key);
                            self.needed += (TILE * TILE * 4) as usize;
                        }
                    }
                }
            }
        } else {
            // Prefetch ahead, then a little behind.
            let span = self.viewport.height as f64;
            let (ahead, behind) = if self.heading >= 0.0 {
                ((bottom, bottom + span), (top - span * 0.5, top))
            } else {
                ((top - span, top), (bottom, bottom + span * 0.5))
            };

            for (from, to) in [ahead, behind] {
                collect(
                    self,
                    from.max(0.0),
                    to.min(self.content_height()),
                    &mut tiles,
                );
                sort_tiles(&mut tiles);
                wanted
                    .tiles
                    .extend(tiles.drain(..).map(|(_, _, _, _, key)| key));
            }
        }

        if complete {
            self.stale_scales.clear();
            self.fallback_bytes = 0;
            self.trim_tiles();
        } else {
            self.fallback_bytes = 0;
            for scale in self.stale_scales.clone() {
                let scale = f32::from_bits(scale);
                for page in visible.clone() {
                    let (cols, rows) = self.tile_range(page, scale, top, bottom);
                    for row in rows {
                        for col in cols.clone() {
                            if let Some(tile) = self.tiles.get(&TileKey {
                                page,
                                scale: scale.to_bits(),
                                col,
                                row,
                            }) {
                                self.fallback_bytes += tile.bytes;
                            }
                        }
                    }
                }
            }
        }

        // Reader and sidebar thumbnails are requested separately; shrinking
        // here would evict images the next request in the same frame needs.
        if let Some(capacity) = NonZeroUsize::new(sidebar_thumbnails.len() + THUMBNAIL_SPARE)
            && capacity > self.thumbnails.cap()
        {
            self.thumbnails.resize(capacity);
        }

        // Thumbnails stand in for pages whose tiles are still rendering.
        let landing = self.page_scroll.as_ref().map_or(0..0, |navigation| {
            let first = navigation.page / self.columns() * self.columns();
            first..(first + self.columns()).min(self.page_count())
        });
        for page in visible.chain(sidebar_thumbnails).chain(landing) {
            if self.thumbnails.get(&page).is_none() && !wanted.thumbnails.contains(&page) {
                wanted.thumbnails.push(page);
            }
        }

        wanted
    }

    /// Thumbnails missing for a view that does not lay out Reader pages.
    pub fn wanted_thumbnails(&mut self, pages: &[u32]) -> Wanted {
        let mut wanted = Wanted {
            received: self.received,
            ..Wanted::default()
        };

        if self.doc.is_none() {
            return wanted;
        }

        if let Some(capacity) = NonZeroUsize::new(pages.len() + THUMBNAIL_SPARE)
            && capacity > self.thumbnails.cap()
        {
            self.thumbnails.resize(capacity);
        }

        for page in pages {
            if self.thumbnails.get(page).is_none() && !wanted.thumbnails.contains(page) {
                wanted.thumbnails.push(*page);
            }
        }

        wanted
    }

    /// Bytes of rendered tiles to keep: those the view and its prefetch
    /// need, however many that is, and a share of that again to spare. The
    /// budget must never be less than what is needed: a tile dropped while
    /// it was still wanted would be rendered again, only to push out
    /// another.
    fn tile_budget(&self) -> usize {
        self.needed
            + self.fallback_bytes
            + (self.needed / 2).clamp(*TILE_SPARE.start(), *TILE_SPARE.end())
    }

    pub fn insert_tile(&mut self, key: TileKey, bitmap: Bitmap) {
        self.received += 1;

        let bytes = bitmap.rgba.len();
        let handle = image::Handle::from_rgba(bitmap.width, bitmap.height, bitmap.rgba);

        if let Some(previous) = self.tiles.put(key, Tile { handle, bytes }) {
            self.tile_bytes -= previous.bytes;
        }

        self.tile_bytes += bytes;
        self.trim_tiles();
    }

    fn trim_tiles(&mut self) {
        let budget = self.tile_budget();

        while self.tile_bytes > budget {
            match self.tiles.pop_lru() {
                Some((_, tile)) => self.tile_bytes -= tile.bytes,
                None => break,
            }
        }
    }

    /// Development aid: what the caches hold, for the trace.
    pub fn cache_report(&self) -> String {
        format!(
            "{} tiles in {:.1} MiB (budget {:.1} MiB), {} thumbnails, {} text layers of {} glyphs",
            self.tiles.len(),
            self.tile_bytes as f64 / (1024.0 * 1024.0),
            self.tile_budget() as f64 / (1024.0 * 1024.0),
            self.thumbnails.len(),
            self.texts.len(),
            self.texts
                .iter()
                .map(|(_, text)| text.glyphs.len())
                .sum::<usize>(),
        )
    }

    pub fn set_frosted_backdrop(&mut self, enabled: bool) {
        self.frosted_backdrop = enabled;
        if !enabled {
            self.blurred_thumbnails.clear();
        }
    }

    pub fn insert_thumbnail(&mut self, page: u32, bitmap: Bitmap) {
        if self.frosted_backdrop
            && let Some(blurred) = frosted::blur_thumbnail(&bitmap)
        {
            self.blurred_thumbnails.put(page, blurred);
        }
        self.thumbnails.put(
            page,
            image::Handle::from_rgba(bitmap.width, bitmap.height, bitmap.rgba),
        );
    }

    /// Pages intersecting the top frosted-glass toolbar strip, expressed in
    /// window coordinates so the blurred backdrop tracks scrolling 1:1.
    #[allow(dead_code)]
    pub(crate) fn backdrop_pages(
        &self,
        reader_origin: Vector,
        bar_height: f32,
    ) -> Vec<BackdropPage> {
        if self.doc.is_none() || self.viewport.height <= 0.0 || bar_height <= 0.0 {
            return Vec::new();
        }
        let visible = self.visible_pages();
        let lookback = 2 * self.columns();
        let start = visible.start.saturating_sub(lookback);
        let end = visible.end.min(self.page_count());
        let mut pages = Vec::new();

        for page in start..end {
            let rect = self.page_rect(page) + reader_origin;
            if rect.y < bar_height && rect.y + rect.height > -24.0 {
                pages.push(BackdropPage {
                    rect,
                    blurred: self.blurred_thumbnails.peek(&page).cloned(),
                });
            }
        }
        pages
    }

    pub fn thumbnail(&self, page: u32) -> Option<&image::Handle> {
        self.thumbnails.peek(&page)
    }

    pub(crate) fn page_rects(&self) -> Vec<Rectangle> {
        (0..self.page_count())
            .map(|page| self.page_rect(page))
            .collect()
    }

    pub(crate) fn snapshot(&self, page: u32) -> Option<PageSnapshot> {
        let doc = self.doc.as_ref()?;
        if page as usize >= doc.pages.len() {
            return None;
        }

        let rect = self.page_rect(page);
        let size = self.size(page);
        let scale = self.device_scale();
        let device = self.scale_factor;
        let top = self.scroll_y;
        let bottom = top + self.viewport.height as f64;
        let (cols, rows) = self.tile_range(page, scale, top, bottom);
        let (page_width, page_height) = page_pixels(size, scale);
        let mut tiles = Vec::new();

        for row in rows {
            for col in cols.clone() {
                let Some(tile) = self.tiles.peek(&TileKey {
                    page,
                    scale: scale.to_bits(),
                    col,
                    row,
                }) else {
                    continue;
                };
                let x = col as u32 * TILE;
                let y = row as u32 * TILE;
                tiles.push((
                    Rectangle {
                        x: rect.x + x as f32 / device,
                        y: rect.y + y as f32 / device,
                        width: (page_width - x).min(TILE) as f32 / device,
                        height: (page_height - y).min(TILE) as f32 / device,
                    },
                    tile.handle.clone(),
                ));
            }
        }

        Some(PageSnapshot {
            rect,
            size,
            thumbnail: self.thumbnail(page).cloned(),
            tiles,
        })
    }

    pub fn insert_text(&mut self, page: u32, text: Arc<PageText>) {
        self.texts.put(page, text);
    }

    // --- Selection --------------------------------------------------------

    /// Converts a viewport position to the nearest position on a page.
    fn locate(&self, point: Point) -> Option<Anchor> {
        if self.page_count() == 0 {
            return None;
        }

        let first = self.page_at(self.scroll_y + point.y as f64);
        let page = (first..(first + self.columns()).min(self.page_count()))
            .min_by(|left, right| {
                let distance = |page| {
                    let rect = self.page_rect(page);
                    (rect.x - point.x).max(0.0) + (point.x - rect.x - rect.width).max(0.0)
                };
                distance(*left).total_cmp(&distance(*right))
            })
            .unwrap_or(first);

        Some(self.anchor_at(page, point))
    }

    fn anchor_at(&self, page: u32, point: Point) -> Anchor {
        let rect = self.page_rect(page);
        let size = self.size(page);

        Anchor {
            page,
            x: (point.x - rect.x) / rect.width * size.width,
            y: (point.y - rect.y) / rect.height * size.height,
        }
    }

    #[cfg(test)]
    fn locate_strict(&self, point: Point) -> Option<Anchor> {
        let page = self
            .visible_pages()
            .find(|page| self.page_rect(*page).contains(point))?;

        Some(self.anchor_at(page, point))
    }

    pub fn is_over_text(&self, point: Point) -> bool {
        self.locate(point).is_some_and(|anchor| {
            self.texts
                .peek(&anchor.page)
                .is_some_and(|text| text.hit(anchor.x, anchor.y))
        })
    }

    /// The link under a viewport position, once the page's text has come.
    pub fn link_at(&self, point: Point) -> Option<&Link> {
        let anchor = self.locate(point)?;

        self.texts.peek(&anchor.page)?.link_at(anchor.x, anchor.y)
    }

    pub fn press(&mut self, point: Point, granularity: Granularity, extend: bool) {
        self.stop_scroll();
        let Some(anchor) = self.locate(point) else {
            return;
        };

        self.reading_page = Some(anchor.page);
        self.selection = match self.selection {
            Some(selection) if extend => Some(Selection {
                focus: anchor,
                ..selection
            }),
            _ => Some(Selection {
                anchor,
                focus: anchor,
                granularity,
            }),
        };
    }

    pub fn drag(&mut self, point: Point) {
        // Dragging past the edge scrolls the view along.
        if point.y < 0.0 {
            self.scroll_by(0.0, point.y.max(-60.0));
        } else if point.y > self.viewport.height {
            self.scroll_by(0.0, (point.y - self.viewport.height).min(60.0));
        }

        let clamped = Point::new(point.x, point.y.clamp(0.0, self.viewport.height));

        if let (Some(focus), Some(selection)) = (self.locate(clamped), self.selection.as_mut()) {
            selection.focus = focus;
        }
    }

    pub fn select_all(&mut self) {
        if self.page_count() > 0 {
            self.selection = Some(Selection {
                anchor: Anchor::start_of(0),
                focus: Anchor::end_of(self.page_count() - 1),
                granularity: Granularity::Char,
            });
        }
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// The selection in document order, if it covers anything.
    pub fn selection(&self) -> Option<(Anchor, Anchor, Granularity)> {
        let selection = self.selection?;

        if selection.anchor == selection.focus && selection.granularity == Granularity::Char {
            return None;
        }

        let text = self.texts.peek(&selection.anchor.page).map(Arc::as_ref);

        Some(if selection.anchor.precedes(&selection.focus, text) {
            (selection.anchor, selection.focus, selection.granularity)
        } else {
            (selection.focus, selection.anchor, selection.granularity)
        })
    }

    fn selection_rects(&self, page: u32) -> Vec<Rect> {
        let Some((from, to, granularity)) = self.selection() else {
            return Vec::new();
        };

        if page < from.page || page > to.page {
            return Vec::new();
        }

        self.texts.peek(&page).map_or_else(Vec::new, |text| {
            text.rects(text::selected_range(text, page, &from, &to, granularity))
        })
    }

    /// Computes line-aligned PDF text highlight rectangles between two viewport
    /// points, returning `(page_slot, page_size, rects)` for every touched page.
    pub(crate) fn text_highlight_quads(
        &self,
        start: Point,
        end: Point,
        granularity: Granularity,
    ) -> Vec<(u32, PageSize, Vec<Rect>)> {
        let (Some(anchor), Some(focus)) = (self.locate(start), self.locate(end)) else {
            return Vec::new();
        };
        if anchor == focus && granularity == Granularity::Char {
            return Vec::new();
        }
        let anchor_text = self.texts.peek(&anchor.page).map(Arc::as_ref);
        let (from, to) = if anchor.precedes(&focus, anchor_text) {
            (anchor, focus)
        } else {
            (focus, anchor)
        };

        let mut out = Vec::new();
        for page in from.page..=to.page {
            if let Some(text) = self.texts.peek(&page) {
                let rects = text.rects(text::selected_range(text, page, &from, &to, granularity));
                if !rects.is_empty() {
                    out.push((page, self.size(page), rects));
                }
            }
        }
        out
    }

    // --- Search -----------------------------------------------------------

    /// Forgets the matches of the last search and returns the page the next
    /// one should start from. The reader's place is kept: a query being
    /// refined stays on the match it is on while that is in view, and
    /// otherwise matches count from the top of the view.
    pub fn begin_search(&mut self) -> u32 {
        let visible = self.visible_pages();

        self.origin = match self
            .current
            .and_then(|current| self.matches.get(current))
            .filter(|found| visible.contains(&found.page))
        {
            Some(found) => Anchor {
                page: found.page,
                x: found.rects[0].x0,
                y: found.rects[0].y0,
            },
            None => {
                let page = self.page_at(self.scroll_y);

                Anchor {
                    page,
                    x: f32::NEG_INFINITY,
                    y: ((self.scroll_y - self.page_top(page)) / self.ppp()) as f32,
                }
            }
        };

        self.clear_matches();
        self.origin.page
    }

    pub fn clear_matches(&mut self) {
        self.matches.clear();
        self.current = None;
    }

    /// Takes in the matches of one page, which arrive in the order pages are
    /// searched: from the origin's page to the end, then from the start.
    pub fn add_matches(&mut self, matches: Vec<Match>) {
        let Some(page) = matches.first().map(|found| found.page) else {
            return;
        };

        let at = self.matches.partition_point(|found| found.page < page);
        let count = matches.len();

        // The first match to turn up at or after the origin is the nearest
        // one ahead of the reader.
        let nearest = if self.current.is_some() {
            None
        } else if page == self.origin.page {
            let (x, y) = (self.origin.x, self.origin.y);

            matches.iter().position(|found| {
                let rect = found.rects[0];

                rect.y0 > y + 1.0 || (rect.y0 >= y - 1.0 && rect.x0 >= x - 1.0)
            })
        } else {
            Some(0)
        };

        self.matches.splice(at..at, matches);

        if let Some(current) = self.current.as_mut() {
            if *current >= at {
                *current += count;
            }
        } else if let Some(nearest) = nearest {
            self.current = Some(at + nearest);
            self.reveal_current();
        }
    }

    /// Called once every page has been searched.
    pub fn finish_search(&mut self) {
        // Every match lies before the origin: wrap round to the first.
        if self.current.is_none() && !self.matches.is_empty() {
            self.current = Some(0);
            self.reveal_current();
        }
    }

    /// Moves to the next match (or the previous, for a negative
    /// `direction`), wrapping round at either end.
    pub fn step_match(&mut self, direction: i8) {
        let count = self.matches.len();

        if count == 0 {
            return;
        }

        self.current = Some(match self.current {
            Some(current) if direction < 0 => (current + count - 1) % count,
            Some(current) => (current + 1) % count,
            None => 0,
        });
        self.reveal_current();
    }

    pub fn match_count(&self) -> usize {
        self.matches.len()
    }

    /// Position of the current match among all of them, counting from one.
    pub fn current_match(&self) -> Option<usize> {
        self.current.map(|current| current + 1)
    }

    /// The matches on `page`, and the index of the first among all matches.
    fn matches_on(&self, page: u32) -> (usize, &[Match]) {
        let start = self.matches.partition_point(|found| found.page < page);
        let end = self.matches.partition_point(|found| found.page <= page);

        (start, &self.matches[start..end])
    }

    fn reveal_current(&mut self) {
        if let Some(found) = self.current.and_then(|current| self.matches.get(current)) {
            let rect = found
                .rects
                .iter()
                .skip(1)
                .fold(found.rects[0], |all, rect| all.union(rect));

            self.reveal(found.page, rect);
        }
    }

    /// Scrolls just enough to bring a rectangle of a page (in points) into
    /// comfortable view; not at all if it already is.
    fn reveal(&mut self, page: u32, rect: Rect) {
        if page >= self.page_count() || self.viewport.height <= 0.0 {
            return;
        }

        let ppp = self.ppp();
        let (width, height) = (self.viewport.width as f64, self.viewport.height as f64);

        let top = self.page_top(page) + rect.y0 as f64 * ppp;
        let bottom = self.page_top(page) + rect.y1 as f64 * ppp;

        if top < self.scroll_y + REVEAL_TOP || bottom > self.scroll_y + height - REVEAL_EDGE {
            // A third of the way down, where the eye rests.
            let target = top - height / 3.0;

            self.heading = if target < self.scroll_y { -1.0 } else { 1.0 };
            self.scroll_y = target;
        }

        self.reading_page = Some(page);
        let page_left = self.page_left(page);
        let left = page_left + rect.x0 as f64 * ppp;
        let right = page_left + rect.x1 as f64 * ppp;

        if left < self.scroll_x + REVEAL_EDGE || right > self.scroll_x + width - REVEAL_EDGE {
            self.scroll_x = left - width / 3.0;
        }

        self.clamp();
    }

    // --- Scrollbar --------------------------------------------------------

    /// The scrollbar thumb in viewport space, when the content overflows.
    fn scrollbar(&self) -> Option<Rectangle> {
        if self.presenting {
            return None;
        }
        let content = self.content_height();
        let view = self.viewport.height as f64;

        if content <= view + 1.0 || view <= 0.0 {
            return None;
        }

        let track = self.viewport.height - 2.0 * SCROLLBAR_INSET;
        let length = ((view / content) as f32 * track)
            .max(SCROLLBAR_MIN)
            .min(track);
        let progress = (self.scroll_y / (content - view)).clamp(0.0, 1.0) as f32;

        Some(Rectangle {
            x: self.viewport.width - SCROLLBAR_WIDTH - SCROLLBAR_INSET,
            y: SCROLLBAR_INSET + (track - length) * progress,
            width: SCROLLBAR_WIDTH,
            height: length,
        })
    }
}

/// Raw input from the page view, in viewport coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Interaction {
    Resized(Size),
    PresentationStep(i32),
    Scrolled {
        dx: f32,
        dy: f32,
    },
    Panned {
        dx: f32,
        dy: f32,
    },
    Zoomed {
        factor: f32,
        at: Point,
    },
    Pressed {
        at: Point,
        granularity: Granularity,
        extend: bool,
    },
    Dragged {
        at: Point,
    },
    Released,
    /// Pressed and released in one place, once: after the [`Released`] of
    /// the same press.
    ///
    /// [`Released`]: Self::Released
    Clicked {
        at: Point,
    },
    ScrolledTo {
        fraction: f32,
    },
}

/// Read-only view of annotation state passed into the virtualized page widget.
#[derive(Clone, Copy)]
pub struct AnnotationOverlay<'a> {
    pub state: &'a AnnotationState,
    pub order: &'a PageOrder,
    pub edits: &'a EditState,
}

#[cfg(test)]
pub fn view<'a, Message: 'a>(
    viewer: &'a Viewer,
    palette: Palette,
    animation: Option<&'a EditAnimation>,
    on_interaction: impl Fn(Interaction) -> Message + 'a,
) -> Element<'a, Message> {
    view_with_annotations(viewer, palette, animation, None, on_interaction)
}

pub fn view_with_annotations<'a, Message: 'a>(
    viewer: &'a Viewer,
    palette: Palette,
    animation: Option<&'a EditAnimation>,
    annotations: Option<AnnotationOverlay<'a>>,
    on_interaction: impl Fn(Interaction) -> Message + 'a,
) -> Element<'a, Message> {
    Element::new(View {
        viewer,
        palette,
        animation,
        annotations,
        on_interaction: Box::new(on_interaction),
    })
}

struct View<'a, Message> {
    viewer: &'a Viewer,
    palette: Palette,
    animation: Option<&'a EditAnimation>,
    annotations: Option<AnnotationOverlay<'a>>,
    on_interaction: Box<dyn Fn(Interaction) -> Message + 'a>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Drag {
    #[default]
    None,
    Select {
        /// Where the press fell, while a release would still make a click
        /// of it.
        click: Option<Point>,
    },
    /// Dragging the scrollbar thumb, grabbed this far below its top.
    Scrollbar {
        grab: f32,
    },
    Pan {
        last: Point,
    },
}

#[derive(Default)]
struct State {
    size: Size,
    modifiers: keyboard::Modifiers,
    drag: Drag,
    last_click: Option<click::Click>,
}

impl<Message> View<'_, Message> {
    fn scroll_fraction(&self, thumb: Rectangle, y: f32, grab: f32) -> f32 {
        let track = self.viewer.viewport.height - 2.0 * SCROLLBAR_INSET - thumb.height;

        if track <= 0.0 {
            0.0
        } else {
            (y - grab - SCROLLBAR_INSET) / track
        }
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for View<'_, Message> {
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        let local = |point: Point| Point::new(point.x - bounds.x, point.y - bounds.y);
        let mut publish = |interaction| shell.publish((self.on_interaction)(interaction));

        match event {
            Event::Window(window::Event::RedrawRequested(_)) => {
                trace::mark("first redraw of the page view");

                if state.size != bounds.size() {
                    state.size = bounds.size();
                    publish(Interaction::Resized(bounds.size()));
                }
            }
            Event::Window(window::Event::Unfocused) => {
                if matches!(state.drag, Drag::Pan { .. }) {
                    crate::app::native_window::set_grabbing_cursor(false);
                }
                if state.drag != Drag::None {
                    shell.request_redraw();
                }
                state.drag = Drag::None;
                state.last_click = None;
                state.modifiers = keyboard::Modifiers::default();
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                if state.modifiers != *modifiers {
                    state.modifiers = *modifiers;
                    if self.annotations.is_some_and(|o| o.state.mode_open) {
                        shell.request_redraw();
                    }
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if self.viewer.presenting => {
                state.drag = Drag::None;
                let dy = match *delta {
                    mouse::ScrollDelta::Lines { y, .. } => y * WHEEL_LINE,
                    mouse::ScrollDelta::Pixels { y, .. } => y,
                };
                if dy != 0.0 {
                    publish(Interaction::PresentationStep(if dy < 0.0 { 1 } else { -1 }));
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if matches!(state.drag, Drag::Pan { .. }) {
                    shell.capture_event();
                    return;
                }
                let Some(position) = cursor.position_in(bounds) else {
                    return;
                };

                let single_page_wheel = self.viewer.page_count() == 1
                    && state.modifiers.is_empty()
                    && matches!(delta, mouse::ScrollDelta::Lines { y, .. } if *y != 0.0);
                let should_zoom = if self.viewer.wheel_zoom_default {
                    !state.modifiers.command()
                } else {
                    state.modifiers.command() || single_page_wheel
                };
                if should_zoom {
                    let dy = match *delta {
                        mouse::ScrollDelta::Lines { y, .. } => y * WHEEL_LINE,
                        mouse::ScrollDelta::Pixels { y, .. } => y,
                    };
                    publish(Interaction::Zoomed {
                        factor: (dy / WHEEL_LINE * 0.12).exp(),
                        at: position,
                    });
                } else {
                    let (dx, dy) = match *delta {
                        mouse::ScrollDelta::Lines { x, y } => (
                            x * crate::ui::content_wheel_step(bounds.width),
                            y * crate::ui::content_wheel_step(bounds.height),
                        ),
                        mouse::ScrollDelta::Pixels { x, y } => (x, y),
                    };
                    if state.modifiers.shift() {
                        publish(Interaction::Scrolled { dx: -dy, dy: 0.0 });
                    } else {
                        publish(Interaction::Scrolled { dx: -dx, dy: -dy });
                    }
                }

                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Middle))
                if self.viewer.presenting =>
            {
                state.drag = Drag::None;
                state.last_click = None;
                if self.viewer.page_count() > 0 {
                    publish(Interaction::PresentationStep(1));
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Middle)) => {
                if state.drag != Drag::None || self.viewer.page_count() == 0 {
                    return;
                }
                let Some(position) = cursor.position_over(bounds) else {
                    return;
                };
                state.drag = Drag::Pan { last: position };
                state.last_click = None;
                crate::app::native_window::set_grabbing_cursor(true);
                publish(Interaction::Panned { dx: 0.0, dy: 0.0 });
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Middle))
                if self.viewer.presenting =>
            {
                state.drag = Drag::None;
                crate::app::native_window::set_grabbing_cursor(false);
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Middle))
                if matches!(state.drag, Drag::Pan { .. }) =>
            {
                state.drag = Drag::None;
                crate::app::native_window::set_grabbing_cursor(false);
                shell.request_redraw();
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if matches!(state.drag, Drag::Pan { .. }) {
                    shell.capture_event();
                    return;
                }
                let Some(position) = cursor.position_in(bounds) else {
                    return;
                };

                let thumb = self.viewer.scrollbar();
                let in_gutter =
                    position.x >= bounds.width - SCROLLBAR_WIDTH - 2.0 * SCROLLBAR_INSET;

                match thumb {
                    Some(thumb) if in_gutter => {
                        let grab = if position.y >= thumb.y && position.y <= thumb.y + thumb.height
                        {
                            position.y - thumb.y
                        } else {
                            // Clicking the track jumps the thumb under the cursor.
                            let grab = thumb.height / 2.0;
                            publish(Interaction::ScrolledTo {
                                fraction: self.scroll_fraction(thumb, position.y, grab),
                            });
                            grab
                        };

                        state.drag = Drag::Scrollbar { grab };
                    }
                    _ => {
                        let click =
                            click::Click::new(position, mouse::Button::Left, state.last_click);

                        state.last_click = Some(click);
                        state.drag = Drag::Select {
                            click: (click.kind() == click::Kind::Single
                                && !state.modifiers.shift())
                            .then_some(position),
                        };

                        publish(Interaction::Pressed {
                            at: position,
                            granularity: match click.kind() {
                                click::Kind::Single => Granularity::Char,
                                click::Kind::Double => Granularity::Word,
                                click::Kind::Triple => Granularity::Line,
                            },
                            extend: state.modifiers.shift(),
                        });
                    }
                }

                shell.capture_event();
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => match &mut state.drag {
                Drag::Pan { last } => {
                    publish(Interaction::Panned {
                        dx: last.x - position.x,
                        dy: last.y - position.y,
                    });
                    *last = *position;
                    shell.capture_event();
                }
                Drag::Select { click } => {
                    let at = local(*position);

                    if click.is_some_and(|from| from.distance(at) > CLICK_SLACK) {
                        *click = None;
                    }

                    publish(Interaction::Dragged { at });
                }
                Drag::Scrollbar { grab } => {
                    if let Some(thumb) = self.viewer.scrollbar() {
                        publish(Interaction::ScrolledTo {
                            fraction: self.scroll_fraction(thumb, local(*position).y, *grab),
                        });
                    }
                }
                Drag::None => {}
            },
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if matches!(state.drag, Drag::Select { .. } | Drag::Scrollbar { .. }) =>
            {
                let drag = std::mem::take(&mut state.drag);

                publish(Interaction::Released);

                if let Drag::Select { click: Some(at) } = drag {
                    publish(Interaction::Clicked { at });
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if self.viewer.cursor_hidden {
            return mouse::Interaction::Hidden;
        }
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();

        match state.drag {
            Drag::Pan { .. } => return mouse::Interaction::Grabbing,
            Drag::Select { click: None } => {
                if let Some(overlay) = self.annotations
                    && !self.viewer.presenting
                    && overlay.state.is_dragging()
                    && let Some(resolved) =
                        overlay.state.hover_cursor_with_mods(None, state.modifiers)
                {
                    crate::app::native_window::request_tool_cursor(resolved.custom);
                    return resolved.interaction;
                }
                return mouse::Interaction::Text;
            }
            Drag::Scrollbar { .. } => return mouse::Interaction::Idle,
            // A press that may yet be a click shows what is under it.
            Drag::Select { click: Some(_) } | Drag::None => {}
        }

        let Some(position) = cursor.position_in(bounds) else {
            return mouse::Interaction::None;
        };

        let in_gutter = self.viewer.scrollbar().is_some()
            && position.x >= bounds.width - SCROLLBAR_WIDTH - 2.0 * SCROLLBAR_INSET;

        if in_gutter {
            return mouse::Interaction::Idle;
        }

        if let Some(overlay) = self.annotations
            && !self.viewer.presenting
            && overlay.state.mode_open
        {
            let hit = self
                .viewer
                .page_at_screen(position)
                .map(|(page, rect, page_size)| {
                    let source = overlay.order.source_at(page);
                    let rotation = overlay.edits.rotation_of(source);
                    crate::annotation::state::make_page_hit(
                        source,
                        rect,
                        rotation,
                        Size::new(page_size.width, page_size.height),
                        position,
                    )
                });
            if let Some(resolved) = overlay.state.hover_cursor_with_mods(hit, state.modifiers) {
                crate::app::native_window::request_tool_cursor(resolved.custom);
                return resolved.interaction;
            }
        }

        if self.viewer.link_at(position).is_some() {
            mouse::Interaction::Pointer
        } else if self.viewer.is_over_text(position) {
            mouse::Interaction::Text
        } else {
            // In annotation mode, empty canvas/paper uses our dedicated VectorCraft
            // `SelectionArrow` so it matches `SelectionMove`/`SelectionCopy` size
            // identically and gives a clear visual cue that annotation mode is active.
            if let Some(overlay) = self.annotations
                && !self.viewer.presenting
                && overlay.state.mode_open
            {
                crate::app::native_window::request_tool_cursor(
                    crate::app::native_window::CustomCursor::SelectionArrow,
                );
            }
            mouse::Interaction::Idle
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let viewer = self.viewer;
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();

        if viewer.doc.is_none() || viewer.viewport.height <= 0.0 {
            return;
        }

        let origin = Vector::new(bounds.x, bounds.y);
        let scale = viewer.device_scale();
        let device = viewer.scale_factor;
        let top = viewer.scroll_y;
        let bottom = top + viewer.viewport.height as f64;
        let pages = viewer.visible_pages();

        let snapped_bounds = {
            let left = (bounds.x * device).ceil();
            let top = (bounds.y * device).ceil();
            let right = ((bounds.x + bounds.width) * device).floor().max(left);
            let bottom = ((bounds.y + bounds.height) * device).floor().max(top);
            Rectangle {
                x: left / device,
                y: top / device,
                width: (right - left) / device,
                height: (bottom - top) / device,
            }
        };

        renderer.with_layer(bounds, |renderer| {
            for page in pages.clone() {
                let rotating = self
                    .animation
                    .and_then(|animation| animation.rotation(page))
                    .filter(|page| page.has_image());
                if rotating.is_some() {
                    continue;
                }
                let target = viewer.page_rect(page);
                let raw_rect = self
                    .animation
                    .map_or(target, |animation| animation.reader_rect(page, target))
                    + origin;
                let rect_x_px = (raw_rect.x * device).round();
                let rect_y_px = (raw_rect.y * device).round();
                let rect = Rectangle {
                    x: rect_x_px / device,
                    y: rect_y_px / device,
                    width: raw_rect.width,
                    height: raw_rect.height,
                };
                let (cols, rows) = viewer.tile_range(page, scale, top, bottom);
                let tile_at = |col, row, scale: f32| {
                    viewer.tiles.peek(&TileKey {
                        page,
                        scale: scale.to_bits(),
                        col,
                        row,
                    })
                };

                let complete = rows
                    .clone()
                    .all(|row| cols.clone().all(|col| tile_at(col, row, scale).is_some()));

                renderer.fill_quad(
                    Quad {
                        bounds: rect,
                        border: Border::default(),
                        shadow: Shadow {
                            color: self.palette.shadow,
                            offset: Vector::new(0.0, 1.0),
                            blur_radius: 10.0,
                        },
                        snap: true,
                    },
                    Color::WHITE,
                );

                let fallback = if complete {
                    None
                } else {
                    viewer.fallback_scale(page)
                };

                if complete {
                    let (page_width, page_height) = page_pixels(viewer.size(page), scale);
                    let exact_pixel_fit = (rect.width * device - page_width as f32).abs() < 0.5
                        && (rect.height * device - page_height as f32).abs() < 0.5;
                    let filter = if exact_pixel_fit {
                        image::FilterMethod::Nearest
                    } else {
                        image::FilterMethod::Linear
                    };
                    let clip = if exact_pixel_fit {
                        snapped_bounds
                    } else {
                        bounds
                    };

                    for row in rows {
                        for col in cols.clone() {
                            if let Some(tile) = tile_at(col, row, scale) {
                                let x = col as u32 * TILE;
                                let y = row as u32 * TILE;

                                renderer.draw_image(
                                    image::Image::new(tile.handle.clone())
                                        .filter_method(filter)
                                        .snap(true),
                                    Rectangle {
                                        x: (rect_x_px + x as f32) / device,
                                        y: (rect_y_px + y as f32) / device,
                                        width: (page_width - x).min(TILE) as f32 / device,
                                        height: (page_height - y).min(TILE) as f32 / device,
                                    },
                                    clip,
                                );
                            }
                        }
                    }
                } else {
                    // Until every visible tile arrives, paint one old page
                    // rather than interleaving old and new tile resolutions.
                    if let Some(thumbnail) = viewer.thumbnails.peek(&page) {
                        renderer.draw_image(image::Image::new(thumbnail.clone()), rect, bounds);
                    }

                    if let Some(stale) = fallback {
                        let (stale_cols, stale_rows) = viewer.tile_range(page, stale, top, bottom);
                        let (stale_width, stale_height) = page_pixels(viewer.size(page), stale);
                        let step_x = rect.width / stale_width as f32;
                        let step_y = rect.height / stale_height as f32;

                        for row in stale_rows {
                            for col in stale_cols.clone() {
                                if let Some(tile) = tile_at(col, row, stale) {
                                    let x = (col as u32 * TILE) as f32;
                                    let y = (row as u32 * TILE) as f32;
                                    let width = (stale_width as f32 - x).min(TILE as f32);
                                    let height = (stale_height as f32 - y).min(TILE as f32);

                                    renderer.draw_image(
                                        image::Image::new(tile.handle.clone()),
                                        Rectangle {
                                            x: rect.x + x * step_x,
                                            y: rect.y + y * step_y,
                                            width: width * step_x,
                                            height: height * step_y,
                                        },
                                        bounds,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        });

        if let Some(animation) = self.animation {
            renderer.with_translation(origin, |renderer| {
                let mut frame = canvas::Frame::new(renderer, bounds.size());
                for page in &animation.pages {
                    if !page.has_image() {
                        continue;
                    }
                    let target = match animation.kind {
                        EditKind::Rotate => {
                            let Some(slot) = page.to_slot.filter(|slot| pages.contains(slot))
                            else {
                                continue;
                            };
                            viewer.page_rect(slot)
                        }
                        EditKind::Delete => page.snapshot.rect,
                    };
                    let transform = animation.transform(page, target);
                    let old = page.snapshot.rect;

                    frame.with_save(|frame| {
                        frame.translate(Vector::new(transform.center.x, transform.center.y));
                        frame.rotate(iced::Radians(transform.angle));
                        frame.scale(transform.scale);
                        frame.translate(Vector::new(-old.center_x(), -old.center_y()));

                        if let Some(thumbnail) = &page.snapshot.thumbnail {
                            frame.draw_image(
                                old,
                                image::Image::new(thumbnail.clone()).opacity(transform.opacity),
                            );
                        }
                        for (bounds, handle) in &page.snapshot.tiles {
                            frame.draw_image(
                                *bounds,
                                image::Image::new(handle.clone())
                                    .opacity(transform.opacity)
                                    .snap(true),
                            );
                        }
                    });
                }
                renderer.draw_geometry(frame.into_geometry());
            });
        }

        // A second layer, so these paint above the page images.
        renderer.with_layer(bounds, |renderer| {
            for page in pages.clone() {
                let target = viewer.page_rect(page);
                let rect = self
                    .animation
                    .map_or(target, |animation| animation.reader_rect(page, target))
                    + origin;
                let size = viewer.size(page);
                let (sx, sy) = (rect.width / size.width, rect.height / size.height);

                let (first, matches) = viewer.matches_on(page);

                for (index, found) in matches.iter().enumerate() {
                    let current = viewer.current == Some(first + index);

                    for highlight in &found.rects {
                        renderer.fill_quad(
                            Quad {
                                bounds: Rectangle {
                                    x: rect.x + highlight.x0 * sx,
                                    y: rect.y + highlight.y0 * sy,
                                    width: highlight.width() * sx,
                                    height: highlight.height() * sy,
                                },
                                border: border::rounded(2.0),
                                ..Quad::default()
                            },
                            if current {
                                self.palette.found_current
                            } else {
                                self.palette.found
                            },
                        );
                    }
                }

                for highlight in viewer.selection_rects(page) {
                    renderer.fill_quad(
                        Quad {
                            bounds: Rectangle {
                                x: rect.x + highlight.x0 * sx,
                                y: rect.y + highlight.y0 * sy,
                                width: highlight.width() * sx,
                                height: highlight.height() * sy,
                            },
                            ..Quad::default()
                        },
                        self.palette.selection,
                    );
                }
            }

            if let Some(overlay) = self.annotations
                && overlay.state.visible
            {
                let mut selected_to_draw = None;
                let show_selection = overlay.state.mode_open && !viewer.presenting;
                let viewport_local = Rectangle::with_size(bounds.size());

                renderer.with_translation(origin, |renderer| {
                    for page in pages.clone() {
                        let target = viewer.page_rect(page);
                        let rect = self
                            .animation
                            .map_or(target, |animation| animation.reader_rect(page, target));
                        // Skip pages outside the viewport (e.g. the previous page sitting
                        // flush at `y + height == 0` after `go_to_page`, or an off-screen
                        // column when zoomed horizontally). Submitting each visible page
                        // and the selection overlay in its own `canvas::Frame` also isolates
                        // their `triangle::Item::Group`s so a sub-pixel clipped mesh can
                        // never hit `iced_wgpu 0.14.0`'s `index_offset` desync bug.
                        if rect.intersection(&viewport_local).is_none() {
                            continue;
                        }
                        let source = overlay.order.source_at(page);
                        if !crate::annotation::render::page_has_content(overlay.state, source) {
                            continue;
                        }
                        let rotation = overlay.edits.rotation_of(source);
                        let size = viewer.size(page);
                        let page_points = Size::new(size.width, size.height);
                        let tf = crate::annotation::geometry::PageTransform::new(rect, rotation);
                        let mut page_frame = canvas::Frame::new(renderer, bounds.size());
                        if let Some(selected) = crate::annotation::render::draw_page_annotations(
                            &mut page_frame,
                            overlay.state,
                            source,
                            tf,
                            page_points,
                            show_selection,
                        ) {
                            selected_to_draw = Some((selected, tf, page_points));
                        }
                        renderer.draw_geometry(page_frame.into_geometry());
                    }

                    if let Some((selected, tf, page_points)) = selected_to_draw {
                        let mut selection_frame = canvas::Frame::new(renderer, bounds.size());
                        crate::annotation::render::draw_selection_overlay(
                            &mut selection_frame,
                            selected,
                            tf,
                            page_points,
                        );
                        renderer.draw_geometry(selection_frame.into_geometry());
                    }
                });
            }

            if let Some(thumb) = viewer.scrollbar() {
                let engaged = matches!(state.drag, Drag::Scrollbar { .. })
                    || cursor.position_in(bounds).is_some_and(|position| {
                        position.x >= bounds.width - SCROLLBAR_WIDTH - 2.0 * SCROLLBAR_INSET
                    });

                renderer.fill_quad(
                    Quad {
                        bounds: thumb + origin,
                        border: border::rounded(SCROLLBAR_WIDTH / 2.0),
                        ..Quad::default()
                    },
                    Color {
                        a: self.palette.scrollbar.a * if engaged { 1.7 } else { 1.0 },
                        ..self.palette.scrollbar
                    },
                );
            }
        });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use iced::mouse::{Button, ScrollDelta};

    use super::*;
    use crate::engine::Target;
    use crate::engine::text::Glyph;

    const LETTER: PageSize = PageSize {
        width: 612.0,
        height: 792.0,
    };
    const GEOMETRY_PAGES: [PageSize; 5] = [
        PageSize {
            width: 512.0,
            height: 672.0,
        },
        PageSize {
            width: 672.0,
            height: 512.0,
        },
        PageSize {
            width: 512.0,
            height: 672.0,
        },
        PageSize {
            width: 672.0,
            height: 512.0,
        },
        PageSize {
            width: 732.0,
            height: 532.0,
        },
    ];
    const GEOMETRY_RECTS: [Rect; 5] = [
        Rect {
            x0: 50.0,
            y0: 522.0,
            x1: 130.0,
            y1: 582.0,
        },
        Rect {
            x0: 90.0,
            y0: 50.0,
            x1: 150.0,
            y1: 130.0,
        },
        Rect {
            x0: 382.0,
            y0: 90.0,
            x1: 462.0,
            y1: 150.0,
        },
        Rect {
            x0: 522.0,
            y0: 382.0,
            x1: 582.0,
            y1: 462.0,
        },
        Rect {
            x0: 70.0,
            y0: 362.0,
            x1: 150.0,
            y1: 422.0,
        },
    ];

    fn viewer(pages: usize) -> Viewer {
        viewer_of(LETTER, pages)
    }

    fn viewer_of(page: PageSize, pages: usize) -> Viewer {
        let mut viewer = Viewer::default();

        viewer.set_viewport(Size::new(800.0, 600.0));
        viewer.set_document(Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![page; pages],
            outline: Vec::new(),
        }));
        viewer
    }

    fn viewer_in_order(order: &PageOrder) -> Viewer {
        let mut viewer = Viewer::default();
        viewer.set_viewport(Size::new(900.0, 700.0));
        viewer.set_document(Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: order
                .as_sources()
                .iter()
                .map(|source| GEOMETRY_PAGES[*source as usize])
                .collect(),
            outline: Vec::new(),
        }));
        viewer
    }

    #[test]
    fn reading_position_restores_page_offset_zoom_and_layout() {
        for double in [false, true] {
            for fit in [Fit::Width, Fit::Page, Fit::Manual] {
                let mut original = viewer(30);
                original.set_double_page(double);
                original.go_to_page(10);
                if fit == Fit::Manual {
                    original.zoom_to(2.3, None);
                } else {
                    original.set_fit(fit);
                }
                original.go_to(10, Some(237.5));
                let position = original.reading_position();
                let mut reopened = viewer(30);
                reopened.restore_reading_position(&position);
                assert_eq!(reopened.is_double_page(), double);
                assert_eq!(reopened.fit(), fit);
                assert!((reopened.scroll_y - original.scroll_y).abs() < 0.01);
                assert!((reopened.zoom - original.zoom).abs() < 0.001);
            }
        }
    }

    #[test]
    fn presentation_wheel_and_middle_click_step_without_scrolling() {
        let mut viewer = viewer(5);
        viewer.set_presenting(true);
        viewer.present_page(2);
        let mut simulator = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(800.0, 600.0),
            view(&viewer, Palette::DARK, None, |interaction| interaction),
        );
        simulator.point_at(Point::new(300.0, 200.0));
        simulator.simulate([
            Event::Keyboard(keyboard::Event::ModifiersChanged(
                keyboard::Modifiers::COMMAND,
            )),
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: ScrollDelta::Lines { x: 0.0, y: -1.0 },
            }),
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: ScrollDelta::Pixels { x: 0.0, y: 56.0 },
            }),
            Event::Mouse(mouse::Event::ButtonPressed(Button::Middle)),
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(500.0, 400.0),
            }),
            Event::Mouse(mouse::Event::ButtonReleased(Button::Middle)),
        ]);

        let messages: Vec<Interaction> = simulator.into_messages().collect();
        assert_eq!(
            messages,
            [
                Interaction::PresentationStep(1),
                Interaction::PresentationStep(-1),
                Interaction::PresentationStep(1),
            ]
        );
    }

    #[test]
    fn middle_drag_pans_without_selecting_or_clicking_in_both_layouts() {
        for double in [false, true] {
            let mut v = viewer(30);
            v.set_double_page(double);
            v.zoom_to(3.0, None);
            let mut simulator = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(800.0, 600.0),
                view(&v, Palette::DARK, None, |interaction| interaction),
            );
            simulator.point_at(Point::new(300.0, 200.0));
            simulator.simulate([
                Event::Mouse(mouse::Event::ButtonPressed(Button::Middle)),
                Event::Mouse(mouse::Event::CursorMoved {
                    position: Point::new(260.0, 150.0),
                }),
                Event::Mouse(mouse::Event::ButtonReleased(Button::Left)),
                Event::Mouse(mouse::Event::CursorMoved {
                    position: Point::new(-20.0, -10.0),
                }),
                Event::Mouse(mouse::Event::ButtonReleased(Button::Middle)),
                Event::Mouse(mouse::Event::CursorMoved {
                    position: Point::new(100.0, 100.0),
                }),
            ]);
            let messages: Vec<_> = simulator.into_messages().collect();
            assert!(
                matches!(
                    messages.as_slice(),
                    [
                        Interaction::Panned { dx: 0.0, dy: 0.0 },
                        Interaction::Panned { dx: 40.0, dy: 50.0 },
                        Interaction::Panned {
                            dx: 280.0,
                            dy: 160.0
                        },
                    ]
                ),
                "{messages:?}"
            );
        }
    }

    #[test]
    fn focus_loss_stops_middle_drag_and_empty_view_does_not_pan() {
        for pages in [0, 30] {
            let v = viewer(pages);
            let mut simulator = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(800.0, 600.0),
                view(&v, Palette::DARK, None, |interaction| interaction),
            );
            simulator.point_at(Point::new(300.0, 200.0));
            simulator.simulate([
                Event::Mouse(mouse::Event::ButtonPressed(Button::Middle)),
                Event::Window(window::Event::Unfocused),
                Event::Mouse(mouse::Event::CursorMoved {
                    position: Point::new(500.0, 400.0),
                }),
                Event::Mouse(mouse::Event::ButtonReleased(Button::Middle)),
            ]);
            let messages: Vec<_> = simulator.into_messages().collect();
            if pages == 0 {
                assert!(messages.is_empty(), "{messages:?}");
            } else {
                assert!(
                    matches!(
                        messages.as_slice(),
                        [Interaction::Panned { dx: 0.0, dy: 0.0 }]
                    ),
                    "{messages:?}"
                );
            }
        }
    }

    #[test]
    fn thumbnail_navigation_has_the_same_deadline_for_near_and_far_pages() {
        for double in [false, true] {
            for page in [3, 9999] {
                let mut v = viewer(10000);
                v.set_double_page(double);
                v.go_to_start();
                let from = (v.scroll_x, v.scroll_y);
                v.animate_to_page(page);
                assert_eq!((v.scroll_x, v.scroll_y), from);
                let navigation = v.page_scroll.as_ref().unwrap();
                let start = navigation.progress.started;
                let to = navigation.to;
                assert_eq!(
                    navigation.progress.duration,
                    std::time::Duration::from_millis(420)
                );
                let wanted = v.wanted(0..0);
                assert!(wanted.thumbnails.contains(&page));
                assert!(
                    wanted.tiles.len() < 100,
                    "only viewport tiles are requested"
                );
                v.advance_scroll(start + std::time::Duration::from_millis(210));
                assert!((v.scroll_y - (from.1 + to.1) / 2.0).abs() < 0.001);
                assert!(v.scrolling());
                v.advance_scroll(start + std::time::Duration::from_millis(420));
                assert_eq!((v.scroll_x, v.scroll_y), to);
                assert_eq!(v.current_page(), page);
                assert!(!v.scrolling());
            }
        }
    }

    #[test]
    fn navigation_retargets_from_current_position_and_repeated_click_keeps_its_deadline() {
        let mut v = viewer(10000);
        v.animate_to_page(8000);
        let start = v.page_scroll.as_ref().unwrap().progress.started;
        v.advance_scroll(start + std::time::Duration::from_millis(160));
        let current = (v.scroll_x, v.scroll_y);
        v.animate_to_page(3);
        let navigation = v.page_scroll.as_ref().unwrap();
        let start = navigation.progress.started;
        let to = navigation.to;
        assert_eq!(navigation.from, current);
        assert_eq!((v.scroll_x, v.scroll_y), current);
        v.animate_to_page(3);
        assert_eq!(v.page_scroll.as_ref().unwrap().progress.started, start);
        v.advance_scroll(start + std::time::Duration::from_millis(210));
        assert!(v.scroll_y < current.1 && v.scroll_y > to.1);
        v.advance_scroll(start + std::time::Duration::from_millis(900));
        assert_eq!((v.scroll_x, v.scroll_y), to);
        assert!(!v.scrolling());
    }

    #[test]
    fn user_controls_cancel_navigation_and_same_place_needs_no_frames() {
        let mut v = viewer(40);
        v.go_to_page(0);
        v.animate_to_page(0);
        assert!(!v.scrolling());
        v.animate_to_page(30);
        v.wheel_by(0.0, 56.0);
        assert!(v.page_scroll.is_none());
        assert!(v.wheel.is_some());
        v.animate_to_page(30);
        v.scroll_to_fraction(0.5);
        assert!(!v.scrolling());
        v.animate_to_page(30);
        v.set_viewport(Size::new(1000.0, 700.0));
        assert!(!v.scrolling());
        v.animate_to_page(30);
        v.zoom_to(v.zoom, None);
        assert!(!v.scrolling());
        v.animate_to_page(30);
        v.press(Point::new(100.0, 100.0), Granularity::Char, false);
        assert!(!v.scrolling());
        v.animate_to_page(30);
        v.go_to_page(1);
        assert!(!v.scrolling());
        v.animate_to_page(30);
        v.set_document(Arc::new(DocInfo {
            id: 2,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![LETTER],
            outline: Vec::new(),
        }));
        assert!(!v.scrolling());
    }

    #[test]
    fn double_page_pairs_fit_and_right_page_selection_survives_zoom() {
        let mut v = viewer(5);
        v.zoom_to(1.25, None);
        v.set_double_page(true);
        assert_eq!(v.fit, Fit::Width);
        let left = v.page_rect(0);
        let right = v.page_rect(1);
        assert_eq!(left.y, right.y);
        assert!(left.x + left.width < right.x);
        assert!(right.x + right.width <= v.viewport.width);
        assert!(v.visible_pages().contains(&0) && v.visible_pages().contains(&1));
        v.insert_text(1, hello());
        let at = on_screen(&v, 1, 105.0, 105.0);
        assert_eq!(v.locate(at).unwrap().page, 1);
        assert!(v.is_over_text(at));
        v.press(at, Granularity::Word, false);
        assert_eq!(v.selection().unwrap().0.page, 1);
        v.insert_text(1, linked());
        assert!(v.link_at(on_screen(&v, 1, 120.0, 106.0)).is_some());
        v.zoom_by(1.5, Some(at));
        let after = v.locate(at).unwrap();
        assert_eq!(after.page, 1);
        assert!((after.x - 105.0).abs() < 2.0);
        assert!((after.y - 105.0).abs() < 2.0);
        v.set_fit(Fit::Width);
        v.go_to_page(3);
        assert_eq!(v.current_page(), 3);
        v.set_double_page(false);
        assert_eq!(v.current_page(), 3);
        assert!(v.page_top(3) > v.page_top(2));
    }

    #[test]
    fn double_page_search_reveals_a_match_on_the_right_at_high_zoom() {
        let mut v = viewer(8);
        v.set_double_page(true);
        v.zoom_to(3.0, None);
        let rect = Rect {
            x0: 500.0,
            y0: 30.0,
            x1: 540.0,
            y1: 42.0,
        };
        v.reveal(5, rect);
        let left = on_screen(&v, 5, 500.0, 30.0);
        let right = on_screen(&v, 5, 540.0, 42.0);
        assert!(left.x >= 0.0 && right.x <= v.viewport.width);
        assert!(left.y >= 0.0 && right.y <= v.viewport.height);
        assert_eq!(v.current_page(), 5);
    }

    #[test]
    fn double_page_uses_tallest_row_and_centres_an_odd_last_page() {
        let mut v = viewer(3);
        v.set_document(Arc::new(DocInfo {
            id: 2,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 1200.0,
                },
                PageSize {
                    width: 612.0,
                    height: 300.0,
                },
                LETTER,
            ],
            outline: Vec::new(),
        }));
        v.set_double_page(true);
        assert!((v.page_top(2) - v.page_top(0) - 1200.0 * v.ppp() - GAP as f64).abs() < 0.01);
        assert_eq!(v.page_at(v.page_top(0) + 900.0 * v.ppp()), 0);
        v.go_to_end();
        assert_eq!(v.current_page(), 2);
        let last = v.page_rect(2);
        assert!((last.x + last.width / 2.0 - v.viewport.width / 2.0).abs() < 1.0);
        let bottom = v.page_top(2) + v.size(2).height as f64 * v.ppp();
        assert!(bottom <= v.scroll_y + v.viewport.height as f64);
    }

    #[test]
    fn wheel_is_smooth_bounces_and_navigation_cancels_it() {
        let mut v = viewer(3);
        v.go_to_start();
        v.wheel_by(0.0, 120.0);
        assert_eq!(v.scroll_y, 0.0);
        let start = v.wheel.as_ref().unwrap().last;
        v.advance_scroll(start + std::time::Duration::from_millis(16));
        assert!(v.scroll_y > 0.0 && v.scroll_y < 120.0);
        v.go_to_start();
        assert!(!v.scrolling());
        v.wheel_by(0.0, -120.0);
        let start = v.wheel.as_ref().unwrap().last;
        v.advance_scroll(start + std::time::Duration::from_millis(16));
        assert!(v.scroll_y < 0.0);
        for i in 2..180 {
            v.advance_scroll(start + std::time::Duration::from_millis(i * 16));
        }
        assert_eq!(v.scroll_y, 0.0);
        assert!(!v.scrolling());
        v.go_to_end();
        let end = v.scroll_y;
        v.wheel_by(0.0, 120.0);
        let start = v.wheel.as_ref().unwrap().last;
        v.advance_scroll(start + std::time::Duration::from_millis(16));
        assert!(v.scroll_y > end);
        v.scroll_to_fraction(0.5);
        assert!(!v.scrolling());
    }

    #[test]
    fn thumbnails_stay_rectangular() {
        let mut viewer = viewer(1);
        viewer.insert_thumbnail(
            0,
            Bitmap {
                width: 64,
                height: 64,
                rgba: vec![255; 64 * 64 * 4],
            },
        );

        let image::Handle::Rgba { pixels, .. } = viewer.thumbnail(0).unwrap() else {
            panic!("expected rgba pixels");
        };
        let alpha = |x: usize, y: usize| pixels[(y * 64 + x) * 4 + 3];

        assert_eq!(alpha(0, 0), 255);
        assert_eq!(alpha(32, 0), 255);
        assert_eq!(alpha(32, 32), 255);
    }

    #[test]
    fn snapshot_keeps_visible_tiles_and_thumbnail() {
        let mut viewer = viewer(1);
        viewer.insert_thumbnail(
            0,
            Bitmap {
                width: 64,
                height: 64,
                rgba: vec![255; 64 * 64 * 4],
            },
        );
        render_until_complete(&mut viewer);

        let snapshot = viewer.snapshot(0).unwrap();
        assert_eq!(snapshot.rect, viewer.page_rect(0));
        assert!(snapshot.thumbnail.is_some());
        assert!(!snapshot.tiles.is_empty());
    }

    #[test]
    fn edited_document_rekeys_thumbnails_and_invalidates_only_changed_pages() {
        let mut viewer = viewer(3);
        for page in 0..3 {
            viewer.insert_thumbnail(
                page,
                Bitmap {
                    width: 1,
                    height: 1,
                    rgba: vec![page as u8 * 40, 99, 77, 255],
                },
            );
        }
        let current = viewer.document().unwrap();
        let doc = DocInfo {
            id: 2,
            path: current.path.clone(),
            title: current.title.clone(),
            pages: current.pages.clone(),
            outline: current.outline.clone(),
        };
        let mut previous = PageOrder::default();
        previous.reset(3);
        let mut next = PageOrder::default();
        next.reset(3);
        next.move_slot(1, 0);

        viewer.set_document_after_edit(Arc::new(doc), &previous, &next, &[1]);

        assert!(viewer.thumbnail(0).is_none());
        for (slot, source) in [(1, 0), (2, 2)] {
            let image::Handle::Rgba { pixels, .. } = viewer.thumbnail(slot).unwrap() else {
                panic!("expected rgba pixels");
            };
            assert_eq!(pixels[0], source as u8 * 40);
        }
        assert_eq!(viewer.wanted_thumbnails(&[0, 1, 2]).thumbnails, [0]);
    }

    #[test]
    fn thumbnail_cache_does_not_evict_when_requests_shrink() {
        let mut viewer = viewer(20);
        let pages: Vec<u32> = (0..20).collect();
        viewer.wanted_thumbnails(&pages);

        for page in &pages {
            viewer.insert_thumbnail(
                *page,
                Bitmap {
                    width: 1,
                    height: 1,
                    rgba: vec![255; 4],
                },
            );
        }

        viewer.wanted(0..0);
        let wanted = viewer.wanted_thumbnails(&[0]);

        assert!(wanted.thumbnails.is_empty());
        assert!(pages.iter().all(|page| viewer.thumbnail(*page).is_some()));
    }

    /// A page with the word "hello" at (100, 100), in 10pt-wide glyphs.
    fn hello() -> Arc<PageText> {
        Arc::new(PageText::new(
            "hello"
                .chars()
                .enumerate()
                .map(|(index, ch)| Glyph {
                    ch,
                    rect: Rect {
                        x0: 100.0 + index as f32 * 10.0,
                        y0: 100.0,
                        x1: 110.0 + index as f32 * 10.0,
                        y1: 112.0,
                    },
                    size: 12.0,
                    style: 0,
                })
                .collect(),
        ))
    }

    /// The page of [`hello`], with the word a link to a place on page 3.
    fn linked() -> Arc<PageText> {
        let mut text = Arc::into_inner(hello()).unwrap();

        text.links.push(Link {
            rect: Rect {
                x0: 100.0,
                y0: 100.0,
                x1: 150.0,
                y1: 112.0,
            },
            target: Target::Page {
                page: 2,
                top: Some(300.0),
            },
        });

        Arc::new(text)
    }

    /// Where a page-space point currently sits in the viewport.
    pub(crate) fn on_screen(viewer: &Viewer, page: u32, x: f32, y: f32) -> Point {
        let rect = viewer.page_rect(page);
        let size = viewer.size(page);

        Point::new(
            rect.x + x / size.width * rect.width,
            rect.y + y / size.height * rect.height,
        )
    }

    fn overlay_rect(viewer: &Viewer, page: u32, rect: Rect) -> Option<Rectangle> {
        let page_rect = viewer.page_rect(page);
        let size = viewer.size(page);
        let (sx, sy) = (page_rect.width / size.width, page_rect.height / size.height);
        let mapped = Rectangle {
            x: page_rect.x + rect.x0 * sx,
            y: page_rect.y + rect.y0 * sy,
            width: rect.width() * sx,
            height: rect.height() * sy,
        };
        let x = mapped.x.max(page_rect.x).max(0.0);
        let y = mapped.y.max(page_rect.y).max(0.0);
        let right = (mapped.x + mapped.width)
            .min(page_rect.x + page_rect.width)
            .min(viewer.viewport.width);
        let bottom = (mapped.y + mapped.height)
            .min(page_rect.y + page_rect.height)
            .min(viewer.viewport.height);
        let clipped = Rectangle {
            x,
            y,
            width: right - x,
            height: bottom - y,
        };

        (clipped.width > 0.0 && clipped.height > 0.0).then_some(clipped)
    }

    fn rect_center(rect: Rectangle) -> Point {
        Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    }

    fn assert_point_close(actual: Point, expected: Point, tolerance: f32) {
        assert!(
            (actual.x - expected.x).abs() <= tolerance
                && (actual.y - expected.y).abs() <= tolerance,
            "{actual:?} != {expected:?} within {tolerance}"
        );
    }

    fn assert_anchor_close(actual: Anchor, page: u32, x: f32, y: f32, tolerance: f32) {
        assert_eq!(actual.page, page);
        assert_point_close(Point::new(actual.x, actual.y), Point::new(x, y), tolerance);
    }

    #[test]
    fn fits_the_page_width_to_the_viewport() {
        let mut viewer = viewer(3);
        let page = viewer.page_rect(0);

        assert_eq!(viewer.fit(), Fit::Width);
        assert!(page.x >= MARGIN - 1.0);
        assert!(page.x + page.width <= 800.0 - MARGIN + 1.0);

        viewer.set_viewport(Size::new(1000.0, 600.0));

        assert!(
            viewer.page_rect(0).width > page.width,
            "zoom follows the window"
        );
    }

    #[test]
    fn only_pages_in_view_are_visible() {
        let mut viewer = viewer(500);

        assert_eq!(viewer.visible_pages(), 0..1);
        assert_eq!(viewer.current_page(), 0);

        viewer.go_to_page(321);

        assert_eq!(viewer.current_page(), 321);
        assert!(viewer.visible_pages().len() <= 2);
        assert!(viewer.visible_pages().contains(&321));

        viewer.go_to_end();

        assert_eq!(viewer.current_page(), 499);
    }

    #[test]
    fn asks_for_visible_tiles_before_prefetch() {
        let mut viewer = viewer(10);
        let wanted = viewer.wanted(0..0);
        let scale = viewer.device_scale().to_bits();

        assert!(wanted.tiles.iter().all(|tile| tile.scale == scale));
        assert_eq!(wanted.texts, [0]);

        // The viewport shows the top of page 0; what is beyond it comes last.
        let visible: Vec<TileKey> = wanted
            .tiles
            .iter()
            .copied()
            .take_while(|tile| tile.page == 0 && tile.row <= 1)
            .collect();

        assert!(!visible.is_empty());
        assert!(wanted.tiles.len() > visible.len(), "prefetch follows");

        for key in &visible {
            viewer.insert_tile(
                *key,
                Bitmap {
                    width: 1,
                    height: 1,
                    rgba: vec![255; 4],
                },
            );
        }

        let remaining = viewer.wanted(0..0);

        assert!(visible.iter().all(|key| !remaining.tiles.contains(key)));
    }

    /// Plays the engine: renders whatever is wanted, until nothing is.
    fn render_until_complete(viewer: &mut Viewer) -> usize {
        for round in 0..8 {
            let wanted = viewer.wanted(0..0);

            if wanted.tiles.is_empty() {
                return round;
            }

            for key in wanted.tiles {
                let (width, height) = page_pixels(viewer.size(key.page), key.scale());
                let width = TILE.min(width - key.col as u32 * TILE);
                let height = TILE.min(height - key.row as u32 * TILE);

                viewer.insert_tile(
                    key,
                    Bitmap {
                        width,
                        height,
                        rgba: vec![255; (width * height * 4) as usize],
                    },
                );
            }
        }

        panic!("the view never had all its tiles");
    }

    #[test]
    fn strict_page_hits_preserve_nearest_selection_and_reject_gutters() {
        let empty = viewer(0);
        assert!(empty.locate_strict(Point::ORIGIN).is_none());
        let mut viewer = viewer(2);
        viewer.set_double_page(true);
        let left = viewer.page_rect(0);
        let right = viewer.page_rect(1);
        let y = left.y + left.height / 2.0;

        for (page, rect) in [(0, left), (1, right)] {
            let point = Point::new(rect.x + rect.width / 2.0, y);
            let strict = viewer.locate_strict(point).unwrap();
            assert_eq!(strict, viewer.locate(point).unwrap());
            assert_eq!(strict.page, page);
        }

        let gutter = Point::new((left.x + left.width + right.x) / 2.0, y);
        assert!(viewer.locate(gutter).is_some());
        assert!(viewer.locate_strict(gutter).is_none());

        let outside = Point::new(left.x - 1.0, y);
        assert!(viewer.locate(outside).is_some());
        assert!(viewer.locate_strict(outside).is_none());
    }

    #[test]
    fn page_geometry_round_trips_across_layout_zoom_dpi_and_scroll() {
        for double in [false, true] {
            for scale_factor in [1.0, 1.25, 1.75] {
                for zoom in [0.75, 1.0, 1.65] {
                    let mut order = PageOrder::default();
                    order.reset(GEOMETRY_PAGES.len() as u32);
                    let mut viewer = viewer_in_order(&order);
                    viewer.set_double_page(double);
                    viewer.set_scale_factor(scale_factor);
                    viewer.zoom_to(zoom, None);
                    viewer.go_to_page(2);
                    viewer.scroll_by(41.25, 27.5);

                    let point = on_screen(&viewer, 2, 123.25, 234.75);
                    let anchor = viewer.locate_strict(point).unwrap_or_else(|| {
                        panic!("missed {point:?} at {double}/{scale_factor}/{zoom}")
                    });
                    assert_anchor_close(anchor, 2, 123.25, 234.75, 1.0 / scale_factor + 0.001);
                }
            }
        }
    }

    #[test]
    fn page_geometry_round_trips_after_presentation_resize() {
        let mut order = PageOrder::default();
        order.reset(GEOMETRY_PAGES.len() as u32);
        let mut viewer = viewer_in_order(&order);
        viewer.set_scale_factor(1.25);
        viewer.set_presenting(true);
        viewer.present_page(3);

        for size in [
            Size::new(800.0, 600.0),
            Size::new(1360.0, 870.0),
            Size::new(900.0, 500.0),
        ] {
            viewer.set_viewport(size);
            let point = on_screen(&viewer, 3, 123.25, 234.75);
            let anchor = viewer
                .locate_strict(point)
                .unwrap_or_else(|| panic!("missed {point:?} at {size:?}"));
            assert_anchor_close(anchor, 3, 123.25, 234.75, 1.0 / 1.25 + 0.001);
        }
    }

    #[test]
    fn fixed_overlay_is_clipped_and_uses_the_current_page_rectangle() {
        let mut order = PageOrder::default();
        order.reset(GEOMETRY_PAGES.len() as u32);
        let mut viewer = viewer_in_order(&order);
        viewer.zoom_to(2.0, None);
        viewer.go_to(0, Some(480.0));
        viewer.scroll_by(-viewer.scroll_x as f32, 0.0);
        let marker = overlay_rect(&viewer, 0, GEOMETRY_RECTS[0]).unwrap_or_else(|| {
            panic!(
                "marker outside {:?}; scroll {:?}; size {:?}",
                viewer.page_rect(0),
                (viewer.scroll_x, viewer.scroll_y),
                viewer.size(0)
            )
        });
        assert_point_close(
            rect_center(marker),
            on_screen(&viewer, 0, 90.0, 552.0),
            0.01,
        );
        let anchor = viewer.locate_strict(rect_center(marker)).unwrap();
        assert_anchor_close(anchor, 0, 90.0, 552.0, 0.01);

        let page = viewer.page_rect(0);
        let clipped = overlay_rect(
            &viewer,
            0,
            Rect {
                x0: -20.0,
                y0: 500.0,
                x1: 30.0,
                y1: 540.0,
            },
        )
        .unwrap();
        let size = viewer.size(0);
        assert_point_close(
            Point::new(clipped.x, clipped.y),
            Point::new(page.x, page.y + 500.0 / size.height * page.height),
            0.01,
        );
        assert!((clipped.width - 30.0 / size.width * page.width).abs() < 0.01);
        assert!((clipped.height - 40.0 / size.height * page.height).abs() < 0.01);
        assert!(
            overlay_rect(
                &viewer,
                0,
                Rect {
                    x0: size.width + 10.0,
                    y0: 10.0,
                    x1: size.width + 30.0,
                    y1: 30.0,
                },
            )
            .is_none()
        );
    }

    #[test]
    fn source_anchored_overlay_follows_reorder_instead_of_slot_identity() {
        let mut order = PageOrder::default();
        order.reset(GEOMETRY_PAGES.len() as u32);
        assert!(order.move_source(4, 0));
        assert!(order.move_source(3, 1));
        assert_eq!(order.as_sources(), [4, 3, 0, 1, 2]);
        let mut viewer = viewer_in_order(&order);

        for source in 0..GEOMETRY_PAGES.len() as u32 {
            let slot = order.slot_of(source).unwrap();
            let rect = GEOMETRY_RECTS[source as usize];
            let x = (rect.x0 + rect.x1) / 2.0;
            let y = (rect.y0 + rect.y1) / 2.0;
            viewer.go_to(slot, Some((y - 60.0).max(0.0)));
            let overlay = overlay_rect(&viewer, slot, rect).unwrap();
            assert_point_close(rect_center(overlay), on_screen(&viewer, slot, x, y), 0.01);
            let anchor = viewer.locate_strict(rect_center(overlay)).unwrap();
            assert_anchor_close(anchor, slot, x, y, 0.01);
        }
    }

    #[test]
    fn overlay_alignment_ignores_tile_resolution_and_moving_it_requests_no_tiles() {
        let mut order = PageOrder::default();
        order.reset(GEOMETRY_PAGES.len() as u32);
        let mut viewer = viewer_in_order(&order);
        viewer.set_scale_factor(1.25);
        viewer.zoom_to(1.25, None);
        render_until_complete(&mut viewer);
        viewer.go_to(0, Some(480.0));
        let anchor = on_screen(&viewer, 0, 90.0, 552.0);
        viewer.zoom_to(2.0, Some(anchor));

        let mut marker = GEOMETRY_RECTS[0];
        let before = overlay_rect(&viewer, 0, marker).unwrap();
        let wanted = viewer.wanted(0..0);
        assert!(!wanted.tiles.is_empty());
        assert!(viewer.fallback_scale(0).is_some());
        assert!(viewer.fallback_bytes > 0);
        assert_eq!(overlay_rect(&viewer, 0, marker), Some(before));

        render_until_complete(&mut viewer);
        assert!(viewer.fallback_scale(0).is_none());
        assert_eq!(overlay_rect(&viewer, 0, marker), Some(before));

        let stable = viewer.wanted(0..0);
        let tiles = viewer.tiles.len();
        let received = viewer.received;
        marker.x0 += 10.0;
        marker.x1 += 10.0;
        assert_ne!(overlay_rect(&viewer, 0, marker), Some(before));
        let moved = viewer.wanted(0..0);
        assert_eq!(moved, stable);
        assert_eq!(viewer.tiles.len(), tiles);
        assert_eq!(viewer.received, received);
        assert_eq!(
            moved.tiles.len(),
            0,
            "moving only the overlay rendered new tiles"
        );
    }

    #[test]
    fn resize_and_zoom_keep_the_last_rendered_scale() {
        let mut viewer = viewer(3);
        render_until_complete(&mut viewer);

        let rendered = viewer.device_scale().to_bits();
        let top = viewer.scroll_y;
        let bottom = top + viewer.viewport.height as f64;
        let (cols, rows) = viewer.tile_range(0, f32::from_bits(rendered), top, bottom);
        let retained = TileKey {
            page: 0,
            scale: rendered,
            col: cols.clone().next().unwrap(),
            row: rows.clone().next().unwrap(),
        };
        assert!(viewer.tiles.contains(&retained));

        for width in [820.0, 840.0, 860.0, 880.0] {
            viewer.set_viewport(Size::new(width, 600.0));
        }
        viewer.zoom_by(1.1, None);
        viewer.zoom_by(1.1, None);

        assert_eq!(viewer.stale_scales, [rendered]);
        assert_eq!(viewer.fallback_scale(0), Some(f32::from_bits(rendered)));

        let wanted = viewer.wanted(0..0);
        assert!(!wanted.tiles.is_empty());
        assert!(viewer.fallback_bytes > 0);

        viewer.insert_tile(
            wanted.tiles[0],
            Bitmap {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
            },
        );
        assert!(viewer.tiles.contains(&retained));

        render_until_complete(&mut viewer);
        assert!(viewer.stale_scales.is_empty());
        assert_eq!(viewer.fallback_bytes, 0);
        assert!(viewer.tile_bytes <= viewer.tile_budget());
    }

    #[test]
    fn a_partial_new_scale_does_not_hide_a_complete_fallback() {
        let mut viewer = viewer(3);
        render_until_complete(&mut viewer);
        let rendered = viewer.device_scale().to_bits();

        viewer.zoom_by(1.1, None);
        let wanted = viewer.wanted(0..0);
        viewer.insert_tile(
            wanted.tiles[0],
            Bitmap {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
            },
        );
        viewer.zoom_by(1.1, None);

        assert_eq!(viewer.stale_scales.len(), 2);
        assert_eq!(viewer.fallback_scale(0), Some(f32::from_bits(rendered)));
    }

    #[test]
    fn partial_stale_tiles_yield_to_thumbnail_instead_of_splitting_page() {
        let mut viewer = viewer(3);
        viewer.set_viewport(Size::new(1200.0, 900.0));
        viewer.zoom_to(1.5, None);
        let first_wanted = viewer.wanted(0..0);
        assert!(
            first_wanted.tiles.len() > 1,
            "need multiple visible tiles to test partial coverage"
        );
        // Insert only the first tile at the initial scale, leaving other rows missing.
        let stale_scale = viewer.device_scale().to_bits();
        viewer.insert_tile(
            first_wanted.tiles[0],
            Bitmap {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
            },
        );

        viewer.zoom_by(1.2, None);
        // Without a thumbnail, partial stale tiles still stand in to avoid blank white.
        assert_eq!(viewer.fallback_scale(0), Some(f32::from_bits(stale_scale)));

        // Once a thumbnail exists, partial stale coverage yields to it so the
        // page never paints a sharp/blurry split along a tile seam.
        viewer.insert_thumbnail(
            0,
            Bitmap {
                width: 64,
                height: 64,
                rgba: vec![255; 64 * 64 * 4],
            },
        );
        assert_eq!(viewer.fallback_scale(0), None);

        // Complete stale coverage still beats the thumbnail.
        for key in first_wanted.tiles.into_iter().skip(1) {
            if key.page == 0 {
                viewer.insert_tile(
                    key,
                    Bitmap {
                        width: 1,
                        height: 1,
                        rgba: vec![255; 4],
                    },
                );
            }
        }
        assert_eq!(viewer.fallback_scale(0), Some(f32::from_bits(stale_scale)));
    }

    #[test]
    fn double_page_wanted_finishes_target_page_before_sibling() {
        let mut viewer = viewer(6);
        viewer.set_viewport(Size::new(1400.0, 900.0));
        viewer.set_double_page(true);
        viewer.zoom_to(1.5, None);

        // Jumping to the right-hand page of a spread prioritizes all of its
        // visible tiles consecutively before starting its left-hand sibling.
        viewer.go_to_page(3);
        let wanted = viewer.wanted(0..0);
        let visible_pages: Vec<u32> = wanted
            .tiles
            .iter()
            .take(viewer.missing)
            .map(|key| key.page)
            .collect();
        let mut runs = Vec::new();
        for page in visible_pages {
            if runs.last() != Some(&page) {
                runs.push(page);
            }
        }
        assert_eq!(runs[0], 3);
        assert!(runs.contains(&2));
        assert_eq!(
            runs.iter().filter(|&&page| page == 3).count(),
            1,
            "target page tiles should not be interleaved with sibling tiles: {runs:?}"
        );
        assert_eq!(
            runs.iter().filter(|&&page| page == 2).count(),
            1,
            "sibling page tiles should stay grouped too: {runs:?}"
        );
    }

    #[test]
    fn keeps_every_tile_the_view_needs_however_far_in() {
        const A4: PageSize = PageSize {
            width: 595.0,
            height: 842.0,
        };

        // Zoomed in, a view takes many more tiles than it has pixels for:
        // each is whole, however little of it shows. An A4 page at 300 % in
        // a window of the default size once needed more than was kept.
        for (page, size) in [(LETTER, (800.0, 600.0)), (A4, (915.0, 795.0))] {
            for zoom in [0.1, 1.0, 3.0, MAX_ZOOM] {
                let mut viewer = viewer_of(page, 40);

                viewer.set_viewport(Size::new(size.0, size.1));
                viewer.zoom_to(zoom, None);
                viewer.go_to_page(20);

                assert_eq!(render_until_complete(&mut viewer), 1, "{size:?} at {zoom}");
                assert!(viewer.is_complete());

                // Wherever the view comes to rest against the grid of
                // tiles, what it needs stays once rendered.
                for _ in 0..28 {
                    viewer.scroll_by(0.0, 170.0);

                    assert!(
                        render_until_complete(&mut viewer) <= 1,
                        "{size:?} at {zoom}"
                    );
                }
            }
        }
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor() {
        let mut viewer = viewer(10);

        viewer.go_to_page(4);

        let cursor = Point::new(300.0, 250.0);
        let before = viewer.locate(cursor).unwrap();

        viewer.zoom_by(2.5, Some(cursor));

        let after = viewer.locate(cursor).unwrap();

        assert_eq!(viewer.fit(), Fit::Manual);
        assert_eq!(after.page, before.page);
        assert!((after.x - before.x).abs() < 1.0, "{before:?} -> {after:?}");
        assert!((after.y - before.y).abs() < 1.0, "{before:?} -> {after:?}");
    }

    #[test]
    fn single_page_corners_reach_center_and_stay_at_the_zoom_anchor() {
        let mut viewer = viewer(1);
        let center = Point::new(400.0, 300.0);
        for (right, bottom) in [(false, false), (false, true), (true, false), (true, true)] {
            viewer.set_fit(Fit::Page);
            let rect = viewer.page_rect(0);
            assert!(rect.center().distance(center) < 2.0);
            let corner = |r: Rectangle| {
                Point::new(
                    r.x + if right { r.width } else { 0.0 },
                    r.y + if bottom { r.height } else { 0.0 },
                )
            };
            viewer.scroll_by(
                if right { 100000.0 } else { -100000.0 },
                if bottom { 100000.0 } else { -100000.0 },
            );
            for _ in 0..3 {
                assert!(corner(viewer.page_rect(0)).distance(center) < 2.0);
                viewer.zoom_by(1.25, Some(center));
            }
            assert!(corner(viewer.page_rect(0)).distance(center) < 2.0);
            assert!(!viewer.wanted(0..0).tiles.is_empty());
        }
    }

    #[test]
    fn zoom_is_clamped() {
        let mut viewer = viewer(1);

        viewer.zoom_to(100.0, None);
        assert_eq!(viewer.zoom(), MAX_ZOOM);

        viewer.zoom_to(0.0, None);
        assert_eq!(viewer.zoom(), MIN_ZOOM);

        viewer.zoom_step(1);
        assert_eq!(viewer.zoom(), 0.25);
    }

    #[test]
    fn dragging_selects_text() {
        let mut viewer = viewer(2);

        viewer.insert_text(0, hello());

        // From the middle of "e" leftwards to before "h": dragging backwards.
        viewer.press(
            on_screen(&viewer, 0, 119.0, 106.0),
            Granularity::Char,
            false,
        );
        assert_eq!(viewer.selection(), None, "a click alone selects nothing");

        viewer.drag(on_screen(&viewer, 0, 95.0, 106.0));

        let (from, to, _) = viewer.selection().unwrap();
        let text = hello();
        let range = text::selected_range(&text, 0, &from, &to, Granularity::Char);

        assert_eq!(text.text(range), "he");
        assert_eq!(viewer.selection_rects(0).len(), 1);
        assert!(viewer.selection_rects(1).is_empty());

        viewer.clear_selection();
        assert_eq!(viewer.selection(), None);
    }

    #[test]
    fn double_click_selects_a_word() {
        let mut viewer = viewer(1);

        viewer.insert_text(0, hello());
        viewer.press(
            on_screen(&viewer, 0, 125.0, 106.0),
            Granularity::Word,
            false,
        );

        let rects = viewer.selection_rects(0);

        assert_eq!(rects.len(), 1);
        assert_eq!((rects[0].x0, rects[0].x1), (100.0, 150.0));
    }

    #[test]
    fn select_all_spans_the_document() {
        let mut viewer = viewer(7);

        viewer.select_all();

        let (from, to, _) = viewer.selection().unwrap();

        assert_eq!((from.page, to.page), (0, 6));
    }

    #[test]
    fn text_shows_the_text_cursor() {
        let mut viewer = viewer(1);

        viewer.insert_text(0, hello());

        assert!(viewer.is_over_text(on_screen(&viewer, 0, 120.0, 106.0)));
        assert!(!viewer.is_over_text(on_screen(&viewer, 0, 400.0, 400.0)));
    }

    #[test]
    fn finds_the_link_under_the_cursor() {
        let mut viewer = viewer(5);
        let over = on_screen(&viewer, 0, 120.0, 106.0);

        // Not before the page's text has come, and its links with it.
        assert_eq!(viewer.link_at(over), None);

        viewer.insert_text(0, linked());

        assert_eq!(
            viewer.link_at(over).map(|link| &link.target),
            Some(&Target::Page {
                page: 2,
                top: Some(300.0)
            })
        );
        assert_eq!(viewer.link_at(on_screen(&viewer, 0, 120.0, 130.0)), None);
    }

    #[test]
    fn goes_to_a_place_on_a_page() {
        let mut viewer = viewer(5);

        viewer.go_to(2, Some(300.0));

        // The place is at the top of the view, under the usual gap.
        let place = on_screen(&viewer, 2, 0.0, 300.0);

        assert!((place.y - GAP).abs() < 1.0, "{place:?}");
        assert_eq!(viewer.current_page(), 2);

        // A place off the foot of the page is its foot, and no further.
        viewer.go_to(2, Some(5000.0));

        let foot = on_screen(&viewer, 2, 0.0, LETTER.height);

        assert!((foot.y - GAP).abs() < 1.0, "{foot:?}");
    }

    #[test]
    fn resolve_link_top_avoids_clipping_page_top_while_revealing_deep_anchors() {
        // Landscape slide/manual page that fits completely in the viewport.
        let mut landscape = Viewer::default();
        landscape.set_viewport(Size::new(1000.0, 760.0));
        landscape.set_document(Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 1133.86,
                    height: 637.79,
                };
                5
            ],
            outline: Vec::new(),
        }));
        landscape.set_fit(Fit::Width);
        assert_eq!(landscape.resolve_link_top(2, Some(117.28)), None);
        assert_eq!(landscape.resolve_link_top(2, Some(400.0)), None);

        // Tall portrait page: near-top heading keeps page top intact, deep anchor scrolls.
        let mut portrait = viewer(5);
        portrait.set_viewport(Size::new(1000.0, 760.0));
        portrait.set_fit(Fit::Width);
        assert_eq!(portrait.resolve_link_top(2, Some(52.0)), None);
        assert_eq!(portrait.resolve_link_top(2, Some(420.0)), Some(420.0));
    }

    #[test]
    fn widget_tells_a_click_from_a_drag() {
        let viewer = viewer(10);
        let interactions = |events: &[Event]| -> Vec<Interaction> {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(800.0, 600.0),
                view(&viewer, Palette::DARK, None, |interaction| interaction),
            );

            ui.point_at(Point::new(300.0, 200.0));
            ui.simulate(events.iter().cloned());
            ui.into_messages().collect()
        };
        let clicks = |events: &[Event]| -> Vec<Point> {
            interactions(events)
                .into_iter()
                .filter_map(|interaction| match interaction {
                    Interaction::Clicked { at } => Some(at),
                    _ => None,
                })
                .collect()
        };

        let press = Event::Mouse(mouse::Event::ButtonPressed(Button::Left));
        let release = Event::Mouse(mouse::Event::ButtonReleased(Button::Left));
        let move_to = |x, y| {
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(x, y),
            })
        };

        // A hand is not perfectly still: the click is where it pressed.
        assert_eq!(
            interactions(&[press.clone(), move_to(302.0, 201.0), release.clone()])[2..],
            [
                Interaction::Released,
                Interaction::Clicked {
                    at: Point::new(300.0, 200.0)
                }
            ]
        );

        // A drag is not a click, wherever it ends.
        assert_eq!(
            clicks(&[
                press.clone(),
                move_to(340.0, 260.0),
                move_to(300.0, 200.0),
                release.clone()
            ]),
            []
        );

        // Nor is the second press of a double click, which selects a word.
        assert_eq!(
            clicks(&[
                press.clone(),
                release.clone(),
                press.clone(),
                release.clone()
            ])
            .len(),
            1
        );

        // Nor a press with Shift, which extends the selection.
        assert_eq!(
            clicks(&[
                Event::Keyboard(keyboard::Event::ModifiersChanged(
                    keyboard::Modifiers::SHIFT
                )),
                press,
                release
            ]),
            []
        );
    }

    #[test]
    fn single_page_wheel_zooms_at_cursor_but_pixel_scrolling_still_pans() {
        let viewer = viewer(1);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(800.0, 600.0),
            view(&viewer, Palette::DARK, None, |interaction| interaction),
        );
        let point = Point::new(420.0, 250.0);
        ui.point_at(point);
        for delta in [
            ScrollDelta::Lines { x: 0.0, y: 1.0 },
            ScrollDelta::Lines { x: 0.0, y: -1.0 },
            ScrollDelta::Pixels { x: 3.0, y: 12.0 },
        ] {
            ui.simulate([Event::Mouse(mouse::Event::WheelScrolled { delta })]);
        }
        let events: Vec<_> = ui.into_messages().collect();
        assert!(matches!(events[..], [
            Interaction::Zoomed { factor: up, at: a },
            Interaction::Zoomed { factor: down, at: b },
            Interaction::Scrolled { dx: -3.0, dy: -12.0 }
        ] if up > 1.0 && down < 1.0 && a == point && b == point));
    }

    #[test]
    fn widget_translates_input() {
        let viewer = viewer(10);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(800.0, 600.0),
            view(&viewer, Palette::DARK, None, |interaction| interaction),
        );

        ui.point_at(Point::new(300.0, 200.0));
        ui.simulate([
            Event::Mouse(mouse::Event::ButtonPressed(Button::Left)),
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(340.0, 260.0),
            }),
            Event::Mouse(mouse::Event::ButtonReleased(Button::Left)),
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: ScrollDelta::Lines { x: 0.0, y: -1.0 },
            }),
            Event::Keyboard(keyboard::Event::ModifiersChanged(
                keyboard::Modifiers::COMMAND,
            )),
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: ScrollDelta::Lines { x: 0.0, y: 1.0 },
            }),
        ]);

        let messages: Vec<Interaction> = ui.into_messages().collect();

        assert_eq!(
            messages[..4],
            [
                Interaction::Pressed {
                    at: Point::new(300.0, 200.0),
                    granularity: Granularity::Char,
                    extend: false,
                },
                Interaction::Dragged {
                    at: Point::new(340.0, 260.0),
                },
                Interaction::Released,
                Interaction::Scrolled {
                    dx: 0.0,
                    dy: crate::ui::content_wheel_step(600.0),
                },
            ]
        );

        match messages[4] {
            Interaction::Zoomed { factor, at } => {
                assert!(factor > 1.0);
                assert_eq!(at, Point::new(300.0, 200.0));
            }
            other => panic!("expected a zoom, got {other:?}"),
        }
    }

    #[test]
    fn wheel_zoom_default_inverts_plain_and_command_wheel() {
        let mut viewer = viewer(10);
        viewer.set_wheel_zoom_default(true);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(800.0, 600.0),
            view(&viewer, Palette::DARK, None, |interaction| interaction),
        );

        ui.point_at(Point::new(300.0, 200.0));
        ui.simulate([
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: ScrollDelta::Lines { x: 0.0, y: 1.0 },
            }),
            Event::Keyboard(keyboard::Event::ModifiersChanged(
                keyboard::Modifiers::COMMAND,
            )),
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: ScrollDelta::Lines { x: 0.0, y: -1.0 },
            }),
        ]);

        let messages: Vec<Interaction> = ui.into_messages().collect();
        assert_eq!(messages.len(), 2);
        match messages[0] {
            Interaction::Zoomed { factor, at } => {
                assert!(factor > 1.0);
                assert_eq!(at, Point::new(300.0, 200.0));
            }
            other => panic!("expected plain wheel zoom, got {other:?}"),
        }
        assert_eq!(
            messages[1],
            Interaction::Scrolled {
                dx: 0.0,
                dy: crate::ui::content_wheel_step(600.0),
            }
        );
    }

    /// A search match 50pt wide at (100, `y`) on `page`.
    fn found(page: u32, start: u32, y: f32) -> Match {
        Match {
            page,
            start,
            rects: vec![Rect {
                x0: 100.0,
                y0: y,
                x1: 150.0,
                y1: y + 12.0,
            }],
        }
    }

    /// Whether a match made by [`found`] is in comfortable view.
    fn in_view(viewer: &Viewer, page: u32, y: f32) -> bool {
        let top = on_screen(viewer, page, 100.0, y).y as f64;
        let bottom = on_screen(viewer, page, 100.0, y + 12.0).y as f64;

        top >= REVEAL_TOP - 0.5 && bottom <= 600.0 - REVEAL_EDGE + 0.5
    }

    #[test]
    fn search_goes_to_the_nearest_match_ahead() {
        let mut viewer = viewer(5);

        // A little way into the third page.
        viewer.go_to_page(2);
        viewer.scroll_by(0.0, 300.0);

        assert_eq!(viewer.begin_search(), 2);

        // Matches arrive from the reader's page on, then wrap round. The
        // first on this page has already scrolled past.
        viewer.add_matches(vec![found(2, 0, 100.0), found(2, 9, 500.0)]);
        viewer.add_matches(vec![found(4, 0, 50.0)]);
        viewer.add_matches(vec![found(0, 0, 50.0)]);
        viewer.finish_search();

        assert_eq!(viewer.match_count(), 4);
        assert_eq!(viewer.current_match(), Some(3));
        assert!(in_view(&viewer, 2, 500.0));

        viewer.step_match(1);
        assert_eq!(viewer.current_match(), Some(4));
        assert!(in_view(&viewer, 4, 50.0));

        viewer.step_match(1);
        assert_eq!(viewer.current_match(), Some(1), "wraps to the start");
        assert!(in_view(&viewer, 0, 50.0));

        viewer.step_match(-1);
        assert_eq!(viewer.current_match(), Some(4), "and back to the end");
        assert!(in_view(&viewer, 4, 50.0));
    }

    #[test]
    fn search_wraps_when_no_match_lies_ahead() {
        let mut viewer = viewer(3);

        viewer.go_to_page(1);
        viewer.scroll_by(0.0, 300.0);
        viewer.begin_search();
        viewer.add_matches(vec![found(1, 0, 100.0)]);

        assert_eq!(viewer.current_match(), None, "it may yet turn up ahead");

        viewer.finish_search();

        assert_eq!(viewer.current_match(), Some(1));
        assert!(in_view(&viewer, 1, 100.0));
    }

    #[test]
    fn refining_a_query_stays_on_its_match() {
        let mut viewer = viewer(3);

        viewer.begin_search();
        viewer.add_matches(vec![found(0, 0, 100.0), found(0, 5, 300.0)]);
        viewer.step_match(1);

        assert_eq!(viewer.current_match(), Some(2));

        let scroll = viewer.scroll_y;

        // The longer query still matches at both places.
        assert_eq!(viewer.begin_search(), 0);
        assert_eq!(viewer.match_count(), 0);

        viewer.add_matches(vec![found(0, 0, 100.0), found(0, 7, 300.0)]);

        assert_eq!(viewer.current_match(), Some(2));
        assert_eq!(viewer.scroll_y, scroll, "a match in view does not move");
    }

    #[test]
    fn a_match_off_to_the_side_is_scrolled_to() {
        let mut viewer = viewer(1);

        viewer.zoom_to(4.0, None);
        viewer.scroll_by(-10_000.0, 0.0);
        viewer.begin_search();
        viewer.add_matches(vec![Match {
            page: 0,
            start: 0,
            rects: vec![Rect {
                x0: 500.0,
                y0: 30.0,
                x1: 540.0,
                y1: 42.0,
            }],
        }]);
        viewer.finish_search();

        let left = on_screen(&viewer, 0, 500.0, 30.0).x;
        let right = on_screen(&viewer, 0, 540.0, 30.0).x;

        assert!(left >= 0.0 && right <= 800.0, "{left}..{right}");
    }

    #[test]
    fn presentation_fits_each_page_and_hides_the_scrollbar() {
        let mut viewer = Viewer::default();
        viewer.set_document(Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                LETTER,
                PageSize {
                    width: 792.0,
                    height: 612.0,
                },
                PageSize {
                    width: 400.0,
                    height: 1000.0,
                },
                PageSize {
                    width: 400.0,
                    height: 500.0,
                },
                PageSize {
                    width: 1600.0,
                    height: 900.0,
                },
            ],
            outline: Vec::new(),
        }));
        viewer.set_scale_factor(1.75);
        viewer.set_viewport(Size::new(1600.0, 900.0));
        viewer.set_presenting(true);

        for page in 0..5 {
            viewer.present_page(page);
            assert_eq!(viewer.current_page(), page);
            assert_eq!(viewer.fit(), Fit::Page);
            assert!(viewer.scrollbar().is_none());
            let rect = viewer.page_rect(page);
            assert!(rect.x >= 0.0 && rect.y >= 0.0, "{rect:?}");
            assert!(
                rect.x + rect.width <= viewer.viewport.width
                    && rect.y + rect.height <= viewer.viewport.height,
                "{rect:?} does not fit {:?}",
                viewer.viewport
            );
            assert!(
                (rect.width - 1600.0).abs() < 1.0 || (rect.height - 900.0).abs() < 1.0,
                "{rect:?} does not fill the available page area"
            );
            assert!(
                ((viewer.viewport.width - rect.width) / 2.0 - rect.x).abs() < 1.0
                    && ((viewer.viewport.height - rect.height) / 2.0 - rect.y).abs() < 1.0,
                "{rect:?} is not centered in {:?}",
                viewer.viewport
            );
            if page == 4 {
                assert!(rect.x.abs() < 1.0 && rect.y.abs() < 1.0, "{rect:?}");
                assert!(
                    (rect.width - viewer.viewport.width).abs() < 1.0
                        && (rect.height - viewer.viewport.height).abs() < 1.0,
                    "{rect:?} does not fill the viewport"
                );
            }
        }

        viewer.set_viewport(Size::new(1920.0, 1080.0));
        let rect = viewer.page_rect(4);
        assert_eq!(viewer.current_page(), 4);
        assert!(rect.x.abs() < 1.0 && rect.y.abs() < 1.0, "{rect:?}");
        assert!(
            (rect.width - 1920.0).abs() < 1.0 && (rect.height - 1080.0).abs() < 1.0,
            "{rect:?} does not fill the resized viewport"
        );
    }

    #[test]
    fn widget_drags_the_scrollbar() {
        let viewer = viewer(100);
        let thumb = viewer.scrollbar().expect("content overflows");
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(800.0, 600.0),
            view(&viewer, Palette::DARK, None, |interaction| interaction),
        );

        ui.point_at(Point::new(thumb.x + 2.0, thumb.y + 2.0));
        ui.simulate([
            Event::Mouse(mouse::Event::ButtonPressed(Button::Left)),
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(thumb.x + 2.0, 600.0),
            }),
        ]);

        let messages: Vec<Interaction> = ui.into_messages().collect();

        // Dragging to the bottom edge runs past the end of the track; the
        // viewer clamps it.
        match messages[..] {
            [Interaction::ScrolledTo { fraction }] => assert!(fraction >= 1.0, "{fraction}"),
            _ => panic!("expected one scroll, got {messages:?}"),
        }
    }

    #[test]
    fn presentation_prefetches_previous_and_next_slides_at_exact_fit_scales() {
        let mut viewer = Viewer::default();
        viewer.set_scale_factor(1.5);
        viewer.set_viewport(Size::new(1920.0, 1080.0));
        viewer.set_document(Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0,
                },
                PageSize {
                    width: 960.0,
                    height: 540.0,
                },
                PageSize {
                    width: 612.0,
                    height: 792.0,
                },
                PageSize {
                    width: 960.0,
                    height: 540.0,
                },
            ],
            outline: Vec::new(),
        }));

        viewer.set_presenting(true);
        viewer.present_page(1);
        let wanted = viewer.wanted(0..0);

        // Current slide (1) comes first, then next slide (2), then previous slide (0).
        let mut seen_pages = Vec::new();
        for key in &wanted.tiles {
            if seen_pages.last() != Some(&key.page) {
                seen_pages.push(key.page);
            }
        }
        assert_eq!(seen_pages, [1, 2, 0]);

        // Deliver every requested tile (current + both adjacent slides).
        for key in wanted.tiles {
            viewer.insert_tile(
                key,
                Bitmap {
                    width: TILE,
                    height: TILE,
                    rgba: vec![255; (TILE * TILE * 4) as usize],
                },
            );
        }

        // Stepping forward to slide 2 (different aspect ratio!) is immediately sharp with 0 missing tiles.
        viewer.present_page(2);
        let after_forward = viewer.wanted(0..0);
        assert!(viewer.is_complete(), "next slide should already be sharp");
        assert!(
            !after_forward.tiles.iter().any(|k| k.page == 2),
            "no visible tiles of slide 2 should need re-rendering"
        );
        assert!(
            after_forward.tiles.iter().any(|k| k.page == 3),
            "new next slide (3) should now be queued for prefetch"
        );

        // Stepping back to slide 1 (and back to slide 0) is also immediately sharp.
        viewer.present_page(1);
        let _ = viewer.wanted(0..0);
        assert!(viewer.is_complete());

        viewer.present_page(0);
        let after_back = viewer.wanted(0..0);
        assert!(viewer.is_complete(), "previous slide should still be sharp");
        assert!(!after_back.tiles.iter().any(|k| k.page == 0));
    }

    #[test]
    fn offscreen_previous_page_annotations_do_not_corrupt_next_page_freehand_or_handles() {
        use crate::annotation::geometry::{NormPoint, PageTransform, VisPoint};
        use crate::annotation::model::{Annotation, AnnotationId, AnnotationStyle, Shape};
        use crate::annotation::pdf_sync::LoadedDocumentAnnotations;
        use crate::annotation::state::make_page_hit;
        use crate::annotation::tool::ToolId;
        use std::collections::HashMap;

        // 3-page widescreen deck matching `demo.pdf` (960x540 pt) so page 2 is not clamped by max_scroll.
        let mut viewer = Viewer::default();
        viewer.set_viewport(Size::new(900.0, 600.0));
        viewer.set_document(Arc::new(DocInfo {
            id: 1,
            path: PathBuf::from("deck.pdf"),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 960.0,
                    height: 540.0,
                },
                PageSize {
                    width: 960.0,
                    height: 540.0,
                },
                PageSize {
                    width: 960.0,
                    height: 540.0,
                },
            ],
            outline: Vec::new(),
        }));
        viewer.set_fit(Fit::Width);
        // Clicking page 2 in the sidebar lands at `scroll_y == page_bottom(0)`,
        // where `visible_pages()` still includes page 0 flush at `y + height == 0`.
        viewer.go_to_page(1);
        assert!(viewer.visible_pages().contains(&0));
        assert!(viewer.visible_pages().contains(&1));

        // Page 0 has a small freehand stroke; page 1 has a selected freehand wave.
        let p0_pts = (0..4)
            .map(|i| {
                let t = i as f32 / 3.0;
                (
                    NormPoint::new(0.15 + 0.3 * t, 0.5 + 0.03 * (t * 6.0).sin()),
                    0.5,
                )
            })
            .collect();
        let p1_pts = (0..120)
            .map(|i| {
                let t = i as f32 / 119.0;
                (
                    NormPoint::new(0.12 + 0.45 * t, 0.65 + 0.04 * (t * 9.0).sin()),
                    0.5,
                )
            })
            .collect();

        let mut pages = HashMap::new();
        pages.insert(
            0,
            vec![Annotation {
                id: AnnotationId(1),
                shape: Shape::Freehand { points: p0_pts },
                style: AnnotationStyle::default_freehand(),
            }],
        );
        pages.insert(
            1,
            vec![Annotation {
                id: AnnotationId(2),
                shape: Shape::Freehand { points: p1_pts },
                style: AnnotationStyle::default_freehand(),
            }],
        );

        let mut ann = AnnotationState::default();
        ann.load_document_annotations(LoadedDocumentAnnotations {
            pages,
            visible: true,
        });
        ann.mode_open = true;
        ann.active_tool = ToolId::Select;

        // Verify both exact flush (`scroll_y == page_bottom(0)`) and sub-pixel sliver
        // (`scroll_y` shifted up by 0.2 logical px so `rect.intersection` is `Some`
        // while `Rectangle::snap()` may still drop the sliver mesh in `iced_wgpu`).
        for (case_idx, nudge_y) in [0.0_f32, -0.2_f32].into_iter().enumerate() {
            viewer.go_to_page(1);
            if nudge_y != 0.0 {
                viewer.scroll_by(0.0, nudge_y);
            }
            let p1_rect = viewer.page_rect(1);
            let p1_size = Size::new(960.0, 540.0);
            let tf1 = PageTransform::new(p1_rect, 0);
            let click_at = tf1.norm_to_screen(NormPoint::new(0.12, 0.65));
            let hit = make_page_hit(1, p1_rect, 0, p1_size, click_at);
            let _ = ann.pointer_down(hit, false);
            let _ = ann.pointer_up();
            assert_eq!(ann.selected(), Some((1, AnnotationId(2))));

            let mut order = PageOrder::default();
            order.reset(3);
            let edits = EditState::identity(3);
            let overlay = AnnotationOverlay {
                state: &ann,
                order: &order,
                edits: &edits,
            };

            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(900.0, 600.0),
                view_with_annotations(&viewer, Palette::DARK, None, Some(overlay), |i| i),
            );
            let snap = ui.snapshot(&iced::Theme::Dark).expect("viewer snapshot");

            let stem = std::env::temp_dir().join(format!(
                "folio_offscreen_spike_regression_{}_{}",
                std::process::id(),
                case_idx
            ));
            let wgpu_png = stem.with_file_name(format!(
                "{}-wgpu.png",
                stem.file_name().unwrap().to_string_lossy()
            ));
            let skia_png = stem.with_file_name(format!(
                "{}-tiny-skia.png",
                stem.file_name().unwrap().to_string_lossy()
            ));
            let _ = std::fs::remove_file(&wgpu_png);
            let _ = std::fs::remove_file(&skia_png);
            let _ = snap.matches_image(&stem);

            let actual_path = if wgpu_png.exists() {
                &wgpu_png
            } else {
                &skia_png
            };
            let img = ::image::open(actual_path)
                .expect("decode rendered viewer PNG")
                .to_rgba8();
            let _ = std::fs::remove_file(&wgpu_png);
            let _ = std::fs::remove_file(&skia_png);

            // Simulator renders at scale_factor = 2.0.
            let scale = 2.0_f32;
            let sel_bounds = ann
                .selected_annotation()
                .unwrap()
                .visual_bounds(tf1, p1_size);
            let sel_tl = tf1.vis_to_screen(VisPoint::new(sel_bounds.x0, sel_bounds.y0));
            let sel_br = tf1.vis_to_screen(VisPoint::new(sel_bounds.x1, sel_bounds.y1));

            // 1. The white page area strictly above the selection box must have ZERO
            //    blue spike pixels shooting toward `(0, 0)`.
            let scan_x0 = ((p1_rect.x + 12.0) * scale) as u32;
            let scan_x1 = ((p1_rect.x + p1_rect.width - 12.0) * scale) as u32;
            let scan_y0 = ((p1_rect.y + 12.0) * scale) as u32;
            let scan_y1 = ((sel_tl.y - 16.0) * scale) as u32;
            let mut stray_blue = 0usize;
            for y in scan_y0..scan_y1 {
                for x in scan_x0..scan_x1 {
                    let px = img.get_pixel(x, y).0;
                    if px[2] as i32 - px[0] as i32 > 18 {
                        stray_blue += 1;
                    }
                }
            }
            assert_eq!(
                stray_blue, 0,
                "case {case_idx}: found {stray_blue} stray blue spike pixels above selection box"
            );

            // 2. The bottom-right handle (Handle #4) must be rendered completely.
            let hx = (sel_br.x * scale) as u32;
            let hy = (sel_br.y * scale) as u32;
            let mut br_handle_blue = 0usize;
            for y in hy.saturating_sub(10)..=(hy + 10).min(img.height() - 1) {
                for x in hx.saturating_sub(10)..=(hx + 10).min(img.width() - 1) {
                    let px = img.get_pixel(x, y).0;
                    if px[2] as i32 - px[0] as i32 > 40 {
                        br_handle_blue += 1;
                    }
                }
            }
            let cx = img.get_pixel(hx, hy).0;
            let br_handle_white_center = cx[0] > 240 && cx[1] > 240 && cx[2] > 240;
            assert!(
                br_handle_white_center && br_handle_blue >= 60,
                "case {case_idx}: bottom-right selection handle missing (white_center={br_handle_white_center}, blue_px={br_handle_blue})"
            );

            // 3. The rightmost tail of the freehand stroke must reach the right edge
            //    of its bounding box rather than terminating prematurely.
            let tail_pt = tf1.norm_to_screen(NormPoint::new(0.57, 0.65 + 0.04 * 9.0_f32.sin()));
            let tx = ((tail_pt.x - 6.0) * scale) as u32;
            let ty = (tail_pt.y * scale) as u32;
            let mut tail_ink = 0usize;
            for y in ty.saturating_sub(12)..=(ty + 12).min(img.height() - 1) {
                for x in tx.saturating_sub(6)..=(tx + 6).min(img.width() - 1) {
                    let px = img.get_pixel(x, y).0;
                    // Default freehand stroke is vivid blue/red/dark ink (far from white).
                    if px[0] < 220 || px[1] < 220 || px[2] < 220 {
                        tail_ink += 1;
                    }
                }
            }
            assert!(
                tail_ink >= 10,
                "case {case_idx}: right tail of freehand stroke was truncated (tail_ink={tail_ink})"
            );
        }
    }
}
