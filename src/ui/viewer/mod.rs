//! The page view: continuous scrolling over a virtualised stack of pages.
//!
//! [`Viewer`] holds the state — layout, scroll position, zoom, the tile cache
//! and the selection — and [`view`] returns a widget that paints it and
//! reports raw [`Interaction`]s. Only pages intersecting the viewport are
//! ever laid out, painted or rendered, so cost is independent of document
//! length.

mod cache;
mod compact;
pub use compact::PackedImages;
mod layout;
#[cfg(test)]
pub(crate) mod tests;
mod widget;

#[cfg(test)]
pub use cache::ResidentCache;
#[cfg(test)]
pub use widget::view;
pub use widget::{AnnotationOverlay, HandInput, Interaction, view_with_annotations};

use std::num::NonZeroUsize;
use std::sync::Arc;

use iced::advanced::image;
use iced::{Rectangle, Size};
use lru::LruCache;

use crate::engine::{Anchor, DocInfo, Granularity, Match, PageSize, PageText, TileKey};
use crate::ui::frosted::BlurredThumbnail;
use crate::ui::order::PageOrder;

/// Space around the page stack, in logical pixels.
const MARGIN: f32 = 20.0;
/// Space between pages.
const GAP: f32 = 14.0;
/// Logical pixels per point at 100 %.
const POINT: f32 = 96.0 / 72.0;

pub const MIN_ZOOM: f32 = 0.1;
pub const MAX_ZOOM: f32 = 8.0;
pub const EXTENDED_MAX_ZOOM: f32 = 128.0;

pub const ZOOM_STEPS: [f32; 29] = [
    0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 3.0, 4.0, 6.0, 8.0,
    10.0, 12.0, 16.0, 20.0, 24.0, 32.0, 40.0, 48.0, 64.0, 80.0, 96.0, 128.0,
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
const PAGE_NIGHT_PAPER: u8 = 34;

const SCROLLBAR_WIDTH: f32 = 8.0;
const SCROLLBAR_INSET: f32 = 3.0;
const SCROLLBAR_MIN: f32 = 36.0;
/// Distance from the viewer viewport's right edge to the right edge of a
/// `Fit::Width` page (`MARGIN + SCROLLBAR_WIDTH / 2.0`), clearing the scrollbar.
pub const FIT_WIDTH_RIGHT_INSET: f32 = MARGIN + SCROLLBAR_WIDTH * 0.5;
/// Distance a mouse wheel notch scrolls, and the zoom applied for one notch.
const WHEEL_LINE: f32 = 56.0;
const WHEEL_ZOOM_PER_LINE: f32 = 0.12;

/// Multiplicative zoom for one wheel event, shared by the page and the toolbar
/// zoom control so a notch feels the same in both places.
pub(crate) fn wheel_zoom_factor(delta: iced::mouse::ScrollDelta) -> f32 {
    let lines = match delta {
        iced::mouse::ScrollDelta::Lines { y, .. } => y,
        iced::mouse::ScrollDelta::Pixels { y, .. } => y / WHEEL_LINE,
    };
    (lines * WHEEL_ZOOM_PER_LINE).exp()
}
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
    trackpad: bool,
}

/// Page navigation has a fixed wall-clock duration, independent of document distance.
struct PageScroll {
    from: (f64, f64),
    to: (f64, f64),
    page: u32,
    progress: crate::motion::Tween,
    /// Zoom at the start and end. Equal values keep a pure scroll animation.
    zoom_from: f32,
    zoom_to: f32,
    /// Screen position of the destination row's anchor while zoom and scroll move together.
    anchor_from: (f64, f64),
    anchor_to: (f64, f64),
    /// Points down the destination page to the anchor.
    anchor_top: f64,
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
    high_zoom: bool,
    scroll_inertia: bool,
    fit: Fit,
    /// Content position at the viewport's top-left, in logical pixels.
    scroll_x: f64,
    scroll_y: f64,
    wheel: Option<WheelMotion>,
    trackpad_x: crate::motion::TrackpadElasticAxis,
    trackpad_y: crate::motion::TrackpadElasticAxis,
    page_scroll: Option<PageScroll>,
    viewport: Size,
    scale_factor: f32,
    tiles: LruCache<TileKey, Tile>,
    tile_bytes: usize,
    compaction: compact::Compaction,
    /// Rendered scales kept stretched until tiles at the current scale arrive.
    stale_scales: Vec<u32>,
    /// Visible tiles at those scales that the cache budget must retain.
    fallback_bytes: usize,
    thumbnails: LruCache<u32, image::Handle>,
    blurred_thumbnails: LruCache<u32, BlurredThumbnail>,
    frosted_backdrop: bool,
    page_night_mode: bool,
    // Print source thumbnails retain original colors, only allocated in dark page mode.
    original_thumbnails: LruCache<u32, image::Handle>,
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
    /// Device scale of the latest reader request. Late tiles at unrelated
    /// scales may be acknowledged without filling the active tile cache.
    requested_scale: Option<u32>,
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
            high_zoom: false,
            scroll_inertia: true,
            fit: Fit::Width,
            scroll_x: 0.0,
            scroll_y: 0.0,
            wheel: None,
            trackpad_x: crate::motion::TrackpadElasticAxis::default(),
            trackpad_y: crate::motion::TrackpadElasticAxis::default(),
            page_scroll: None,
            viewport: Size::ZERO,
            scale_factor: 1.0,
            tiles: LruCache::unbounded(),
            tile_bytes: 0,
            compaction: compact::Compaction::default(),
            stale_scales: Vec::new(),
            fallback_bytes: 0,
            thumbnails: LruCache::new(NonZeroUsize::new(THUMBNAIL_SPARE).unwrap()),
            blurred_thumbnails: LruCache::new(NonZeroUsize::new(THUMBNAIL_SPARE * 2).unwrap()),
            frosted_backdrop: false,
            page_night_mode: false,
            original_thumbnails: LruCache::new(NonZeroUsize::new(THUMBNAIL_SPARE).unwrap()),
            texts: LruCache::new(NonZeroUsize::new(TEXT_CACHE).unwrap()),
            selection: None,
            matches: Vec::new(),
            current: None,
            origin: Anchor::start_of(0),
            heading: 1.0,
            missing: 0,
            needed: 0,
            received: 0,
            requested_scale: None,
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

    pub fn max_zoom(&self) -> f32 {
        if self.high_zoom {
            EXTENDED_MAX_ZOOM
        } else {
            MAX_ZOOM
        }
    }

    pub fn set_high_zoom(&mut self, enabled: bool) {
        if self.high_zoom == enabled {
            return;
        }
        self.high_zoom = enabled;
        let max = self.max_zoom();
        if self.zoom > max
            || self
                .page_scroll
                .as_ref()
                .is_some_and(|scroll| scroll.zoom_to > max)
        {
            self.page_scroll = None;
            if self.fit == Fit::Manual {
                self.zoom_to(self.zoom.min(max), None);
            } else {
                self.refit();
            }
        }
    }

    pub fn set_scroll_inertia(&mut self, enabled: bool) {
        if self.scroll_inertia != enabled {
            self.scroll_inertia = enabled;
            if !enabled {
                // Stop wheel/trackpad motion immediately. Deliberate page jumps
                // still animate; this setting is confined to scrolling input.
                self.wheel = None;
                self.trackpad_x.reset();
                self.trackpad_y.reset();
                let (x, y) = self.max_scroll();
                self.scroll_x = self.scroll_x.clamp(0.0, x);
                self.scroll_y = self.scroll_y.clamp(0.0, y);
            }
        }
    }

    pub fn page_night_mode(&self) -> bool {
        self.page_night_mode
    }

    pub fn paper_color(&self) -> iced::Color {
        if self.page_night_mode {
            iced::Color::from_rgb8(PAGE_NIGHT_PAPER, PAGE_NIGHT_PAPER, PAGE_NIGHT_PAPER)
        } else {
            crate::ui::theme::PAPER
        }
    }

    pub fn set_page_night_mode(&mut self, enabled: bool) {
        if self.page_night_mode == enabled {
            return;
        }
        self.page_night_mode = enabled;
        self.invalidate_tiles();
        self.thumbnails.clear();
        self.original_thumbnails.clear();
        self.blurred_thumbnails.clear();
    }

    /// Drops rendered page tiles so the next sync re-renders them (e.g. after
    /// switching LCD subpixel font rendering preference).
    pub fn invalidate_tiles(&mut self) {
        self.requested_scale = None;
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
        self.compaction = compact::Compaction::default();
        self.page_scroll = None;
        self.wheel = None;
        self.doc = None;
        self.presenting = false;
        self.rebuild_layout();
        self.reading_page = None;
        self.tiles.clear();
        self.tile_bytes = 0;
        self.received = 0;
        self.requested_scale = None;
        self.missing = 0;
        self.needed = 0;
        self.stale_scales.clear();
        self.fallback_bytes = 0;
        self.thumbnails.clear();
        self.original_thumbnails.clear();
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
        self.compaction = compact::Compaction::default();
        self.page_scroll = None;
        self.wheel = None;
        self.doc = Some(doc);
        self.rebuild_layout();
        self.reading_page = None;
        self.tiles.clear();
        self.tile_bytes = 0;
        self.received = 0;
        self.requested_scale = None;
        self.missing = 0;
        self.needed = 0;
        self.stale_scales.clear();
        self.fallback_bytes = 0;
        self.thumbnails.clear();
        self.original_thumbnails.clear();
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
            self.scroll_x = self.max_scroll().0 / 2.0;
            self.clamp();
        }
    }

    pub fn set_document_after_edit(
        &mut self,
        doc: Arc<DocInfo>,
        previous: &PageOrder,
        next: &PageOrder,
        invalidated: &[u32],
    ) {
        let mut slot_map = std::collections::HashMap::new();
        for (slot, source) in previous.as_sources().iter().copied().enumerate() {
            if invalidated.contains(&source) {
                continue;
            }
            let Some(target) = next.slot_of(source) else {
                continue;
            };
            let old_size = self
                .doc
                .as_ref()
                .and_then(|old| old.pages.get(slot).copied());
            let new_size = doc.pages.get(target as usize).copied();
            if let (Some(old), Some(new)) = (old_size, new_size)
                && (old.width - new.width).abs() < 0.5
                && (old.height - new.height).abs() < 0.5
            {
                slot_map.insert(slot as u32, target);
            }
        }

        let thumbnails = slot_map
            .iter()
            .filter_map(|(&old_slot, &target)| Some((target, self.thumbnail(old_slot)?.clone())))
            .collect::<Vec<_>>();

        let original = slot_map
            .iter()
            .filter_map(|(&old_slot, &target)| {
                Some((target, self.original_thumbnails.peek(&old_slot)?.clone()))
            })
            .collect::<Vec<_>>();
        let blurred = slot_map
            .iter()
            .filter_map(|(&old_slot, &target)| {
                Some((target, self.blurred_thumbnails.peek(&old_slot)?.clone()))
            })
            .collect::<Vec<_>>();

        let mut kept_tiles = Vec::new();
        let mut old_tiles = std::mem::replace(&mut self.tiles, LruCache::unbounded());
        while let Some((mut key, tile)) = old_tiles.pop_lru() {
            if let Some(&target) = slot_map.get(&key.page) {
                key.page = target;
                kept_tiles.push((key, tile));
            }
        }

        let mut kept_texts = Vec::new();
        let mut old_texts = std::mem::replace(
            &mut self.texts,
            LruCache::new(NonZeroUsize::new(TEXT_CACHE).unwrap()),
        );
        while let Some((old_slot, text)) = old_texts.pop_lru() {
            if let Some(&target) = slot_map.get(&old_slot) {
                kept_texts.push((target, text));
            }
        }

        let prev_single = self.single_page_canvas();
        let prev_fit = self.fit;
        let prev_zoom = self.zoom;
        let prev_scroll = (self.scroll_x, self.scroll_y);
        let prev_stale_scales = self.stale_scales.clone();

        let retained = if prev_single && doc.pages.len() > 1 {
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
        let preserve_scroll = previous.as_sources().len() == next.as_sources().len();
        self.set_document(doc);
        // Restore preserved caches BEFORE `refit()` so that if `refit()` changes zoom
        // (e.g. rotating the currently focused page under Fit Width), `remember_stale_scale()`
        // sees the preserved tiles and keeps them as seamless fallback instead of flashing white.
        for (key, tile) in kept_tiles {
            self.tile_bytes += tile.bytes;
            self.tiles.put(key, tile);
        }
        for (slot, text) in kept_texts {
            self.texts.put(slot, text);
        }
        for (slot, thumbnail) in thumbnails {
            self.thumbnails.put(slot, thumbnail);
        }
        for (slot, thumbnail) in original {
            self.original_thumbnails.put(slot, thumbnail);
        }
        self.retry_compaction();
        for (slot, blurred_thumbnail) in blurred {
            self.blurred_thumbnails.put(slot, blurred_thumbnail);
        }
        if let Some((slot, zoom, x, y)) = retained {
            self.zoom = zoom;
            self.fit = Fit::Manual;
            self.scroll_x = self.page_left(slot) - x;
            self.scroll_y = self.page_top(slot) - y;
            self.clamp();
        } else if !prev_single && !self.single_page_canvas() {
            self.fit = prev_fit;
            self.zoom = prev_zoom;
            if preserve_scroll {
                self.scroll_x = prev_scroll.0;
                self.scroll_y = prev_scroll.1;
            }
            self.stale_scales = prev_stale_scales;
            if self.fit != Fit::Manual {
                self.refit();
            }
            self.clamp();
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
        self.refit_for(page);
        self.go_to_page(page);
    }
}
