//! Tile/thumbnail/text caching, `wanted()` scheduling, selection, search, and links.

use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::Arc;

use iced::advanced::image;
use iced::{Point, Rectangle, Vector};

use crate::engine::text::{self, Rect};
use crate::engine::{
    Anchor, Bitmap, Granularity, Link, Match, PageSize, PageText, TILE, TileKey, Wanted,
    page_pixels,
};
use crate::ui::frosted::{self, BackdropPage};

use super::{
    Fit, MIN_ZOOM, PAGE_NIGHT_PAPER, POINT, PageSnapshot, REVEAL_EDGE, REVEAL_TOP, SCROLLBAR_INSET,
    SCROLLBAR_MIN, SCROLLBAR_WIDTH, Selection, THUMBNAIL_SPARE, TILE_SPARE, Tile, Viewer,
};

const PAGE_NIGHT_INK: u8 = 220;

/// Shift all channels together so light fills keep their tint on dark paper.
/// Fade the shift out for vivid colors, preserving strong document accents.
/// Adapted from rty813's Folio-Flow PR #65 (c3c6fa8).
fn apply_page_night_mode(bitmap: &mut Bitmap) {
    const PAPER: i32 = PAGE_NIGHT_PAPER as i32;
    const RANGE: i32 = PAGE_NIGHT_INK as i32 - PAPER;
    const TINT: i32 = 64;
    const VIVID: i32 = 192;
    for [r, g, b, _] in bitmap.rgba.as_chunks_mut::<4>().0 {
        if *r == *g && *g == *b {
            let gray = (PAPER + (255 - i32::from(*r)) * RANGE / 255) as u8;
            (*r, *g, *b) = (gray, gray, gray);
            continue;
        }

        let (red, green, blue) = (i32::from(*r), i32::from(*g), i32::from(*b));
        let chroma = red.max(green).max(blue) - red.min(green).min(blue);
        let luma = (54 * red + 183 * green + 19 * blue + 128) >> 8;
        let target = PAPER + (255 - luma) * RANGE / 255;
        let weight = (VIVID - chroma).clamp(0, VIVID - TINT);
        let shift = (target - luma) * weight / (VIVID - TINT);
        let adjust = |c: i32| (c + shift).clamp(0, 255) as u8;
        (*r, *g, *b) = (adjust(red), adjust(green), adjust(blue));
    }
}

/// Decoded page images held by one viewer. Compared across a session move.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResidentCache {
    pub tile_bytes: usize,
    pub received: u64,
    pub tiles: Vec<image::Id>,
    pub thumbnails: Vec<image::Id>,
    pub texts: usize,
}

impl Viewer {
    pub(super) fn tile_range(
        &self,
        page: u32,
        scale: f32,
        top: f64,
        bottom: f64,
    ) -> (Range<u16>, Range<u16>) {
        // Intersect the viewport with the page in the page's own pixels at
        // `scale`, which may differ from the current scale for stale tiles.
        let ratio = (scale / self.device_scale()) as f64;
        let device = self.scale_factor as f64;
        let (x, y, _, _) = self.device_rect(page);
        let (width, height) = page_pixels(self.size(page), scale);
        // Use the very same snapped pixel origin as the renderer. An
        // unsnapped Y could omit a visible edge tile at a fractional DPI.
        let page_y = y as f64;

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
    pub(super) fn presentation_scale(&self, page: u32) -> f32 {
        let zoom = self
            .fit_zoom(Fit::Page, page)
            .unwrap_or(self.zoom)
            .clamp(MIN_ZOOM, self.max_zoom());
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
        self.requested_scale = Some(scale.to_bits());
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
                    // Match fallback_scale's bounded work when a large drawing
                    // is shrunk abruptly. Such a stale scale is not paintable.
                    if cols.len().saturating_mul(rows.len())
                        > self.tiles.len().saturating_mul(2).max(256)
                    {
                        continue;
                    }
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
            if self.page_night_mode {
                self.original_thumbnails.resize(capacity);
            }
        }

        // Thumbnails stand in for pages whose tiles are still rendering.
        let landing = self.page_scroll.as_ref().map_or(0..0, |navigation| {
            let first = navigation.page / self.columns() * self.columns();
            first..(first + self.columns()).min(self.page_count())
        });
        for page in visible.chain(sidebar_thumbnails).chain(landing) {
            if self.page_night_mode {
                let _ = self.original_thumbnails.get(&page);
            }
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
            if self.page_night_mode {
                self.original_thumbnails.resize(capacity);
            }
        }

        for page in pages {
            if self.page_night_mode {
                let _ = self.original_thumbnails.get(page);
            }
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
    pub(super) fn tile_budget(&self) -> usize {
        self.needed
            + self.fallback_bytes
            + (self.needed / 2).clamp(*TILE_SPARE.start(), *TILE_SPARE.end())
    }

    /// CPU-side tiles and thumbnails currently held. Handle ids identify the
    /// decoded pixels, so a transfer that keeps them has not rendered again.
    #[cfg(test)]
    pub fn resident_cache(&self) -> ResidentCache {
        let mut tiles: Vec<_> = self
            .tiles
            .iter()
            .map(|(_, tile)| tile.handle.id())
            .collect();
        tiles.sort();
        let mut thumbnails: Vec<_> = self
            .thumbnails
            .iter()
            .map(|(_, handle)| handle.id())
            .collect();
        thumbnails.sort();
        ResidentCache {
            tile_bytes: self.tile_bytes,
            received: self.received,
            tiles,
            thumbnails,
            texts: self.texts.len(),
        }
    }

    pub fn acknowledge_tile(&mut self) {
        self.received += 1;
    }

    pub fn insert_tile(&mut self, key: TileKey, bitmap: Bitmap) {
        self.acknowledge_tile();
        // The worker may finish a superseded zoom batch after a new request.
        // Acknowledge every tile, but do not let unrelated scales displace
        // the tiles needed for the current crisp frame. Presentation mode
        // prefetches two slides at their own fit scales.
        if !self.presenting
            && self.requested_scale.is_some_and(|scale| scale != key.scale)
            && !self.stale_scales.contains(&key.scale)
        {
            return;
        }

        let mut bitmap = bitmap;
        if self.page_night_mode {
            apply_page_night_mode(&mut bitmap);
        }
        let bytes = bitmap.rgba.len();
        self.compaction.changed(bytes);
        let handle = image::Handle::from_rgba(bitmap.width, bitmap.height, bitmap.rgba);

        if let Some(previous) = self.tiles.put(key, Tile { handle, bytes }) {
            self.tile_bytes -= previous.bytes;
        }

        self.tile_bytes += bytes;
        self.trim_tiles();
    }

    pub(super) fn trim_tiles(&mut self) {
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

    pub fn insert_thumbnail(&mut self, page: u32, mut bitmap: Bitmap) {
        if self.page_night_mode {
            self.original_thumbnails.resize(self.thumbnails.cap());
            self.original_thumbnails.put(
                page,
                image::Handle::from_rgba(bitmap.width, bitmap.height, bitmap.rgba.clone()),
            );
            apply_page_night_mode(&mut bitmap);
        }
        self.compaction.changed(bitmap.rgba.len());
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

    #[cfg(any(windows, test))]
    pub fn original_thumbnail(&self, page: u32) -> Option<&image::Handle> {
        if self.page_night_mode {
            self.original_thumbnails.peek(&page)
        } else {
            self.thumbnail(page)
        }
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
    pub(super) fn locate(&self, point: Point) -> Option<Anchor> {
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

    pub(super) fn anchor_at(&self, page: u32, point: Point) -> Anchor {
        let rect = self.page_rect(page);
        let size = self.size(page);

        Anchor {
            page,
            x: (point.x - rect.x) / rect.width * size.width,
            y: (point.y - rect.y) / rect.height * size.height,
        }
    }

    #[cfg(test)]
    pub(super) fn locate_strict(&self, point: Point) -> Option<Anchor> {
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

    /// The markup comment under a viewport position, once the page's text has come.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn comment_at(&self, point: Point) -> Option<&text::Comment> {
        let anchor = self.locate(point)?;

        self.texts
            .peek(&anchor.page)?
            .comment_at(anchor.x, anchor.y)
    }

    /// Page and comment index under a viewport position, for hover redraws.
    pub fn comment_target(&self, point: Point) -> Option<(u32, u32)> {
        let anchor = self.locate(point)?;
        let text = self.texts.peek(&anchor.page)?;
        let index = text.comment_index_at(anchor.x, anchor.y)?;

        Some((anchor.page, index as u32))
    }

    /// Page-space point under a viewport position. The comment bubble is pinned here.
    pub fn page_anchor_at(&self, point: Point) -> Option<Point> {
        self.locate(point)
            .map(|anchor| Point::new(anchor.x, anchor.y))
    }

    /// Maps a point in page space back to viewport-local pixels.
    pub fn page_to_viewport(&self, page: u32, x: f32, y: f32) -> Point {
        let rect = self.page_rect(page);
        let size = self.size(page);
        Point::new(
            rect.x + x / size.width.max(0.01) * rect.width,
            rect.y + y / size.height.max(0.01) * rect.height,
        )
    }

    /// Comment text for a target previously returned by [`Self::comment_target`].
    pub fn comment_text(&self, page: u32, index: u32) -> Option<&str> {
        self.texts
            .peek(&page)?
            .comments
            .get(index as usize)
            .map(|comment| comment.text.as_ref())
    }

    /// Whether two targets are the same note. A highlight split into several
    /// quads is stored as several annotations that repeat the same text.
    pub fn same_comment(&self, a: (u32, u32), b: (u32, u32)) -> bool {
        a == b
            || self
                .comment_text(a.0, a.1)
                .zip(self.comment_text(b.0, b.1))
                .is_some_and(|(left, right)| a.0 == b.0 && left == right)
    }

    /// Whether `point` is still within `slack_px` of a comment, in viewport pixels.
    /// Crossing the hairline gaps inside a highlight should not dismiss its bubble.
    pub fn comment_near(&self, target: (u32, u32), point: Point, slack_px: f32) -> bool {
        let Some(anchor) = self.locate(point) else {
            return false;
        };
        if anchor.page != target.0 {
            return false;
        }
        let Some(comment) = self
            .texts
            .peek(&anchor.page)
            .and_then(|text| text.comments.get(target.1 as usize))
        else {
            return false;
        };
        let rect = self.page_rect(anchor.page);
        let size = self.size(anchor.page);
        let slack_x = slack_px / (rect.width / size.width).max(0.01);
        let slack_y = slack_px / (rect.height / size.height).max(0.01);
        let mark = comment.rect;
        anchor.x >= mark.x0 - slack_x
            && anchor.x <= mark.x1 + slack_x
            && anchor.y >= mark.y0 - slack_y
            && anchor.y <= mark.y1 + slack_y
    }

    pub fn press(&mut self, point: Point, granularity: Granularity, extend: bool) {
        self.stop_scroll();
        if let Some(page) = self.hit_page(point) {
            self.reading_page = Some(page);
        }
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

    pub(super) fn selection_rects(&self, page: u32) -> Vec<Rect> {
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
    pub(super) fn matches_on(&self, page: u32) -> (usize, &[Match]) {
        let start = self.matches.partition_point(|found| found.page < page);
        let end = self.matches.partition_point(|found| found.page <= page);

        (start, &self.matches[start..end])
    }

    pub(super) fn reveal_current(&mut self) {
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
    pub(super) fn reveal(&mut self, page: u32, rect: Rect) {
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
    pub(super) fn scrollbar(&self) -> Option<Rectangle> {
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

#[cfg(test)]
mod page_night_mode_tests {
    use super::*;

    #[test]
    fn page_night_mode_darkens_neutral_paper_and_brightens_neutral_ink() {
        let mut bitmap = Bitmap {
            width: 3,
            height: 1,
            rgba: vec![255, 255, 255, 255, 0, 0, 0, 255, 240, 30, 20, 255],
        };

        apply_page_night_mode(&mut bitmap);

        assert_eq!(
            &bitmap.rgba[..4],
            &[PAGE_NIGHT_PAPER, PAGE_NIGHT_PAPER, PAGE_NIGHT_PAPER, 255]
        );
        assert_eq!(
            &bitmap.rgba[4..8],
            &[PAGE_NIGHT_INK, PAGE_NIGHT_INK, PAGE_NIGHT_INK, 255]
        );
        assert_eq!(&bitmap.rgba[8..12], [240, 30, 20, 255]);
    }

    #[test]
    fn page_night_mode_keeps_tinted_headers_dark_and_text_edges_smooth() {
        for [r, g, b] in [
            [220u8, 230, 241],
            [226, 239, 218],
            [255, 242, 204],
            [242, 220, 219],
            [219, 229, 239],
        ] {
            // Simulate black glyphs at every coverage from solid ink to the bare fill.
            let mut bitmap = Bitmap {
                width: 256,
                height: 1,
                rgba: (0..=255u16)
                    .flat_map(|x| {
                        let mix = |c: u8| (u16::from(c) * x / 255) as u8;
                        [mix(r), mix(g), mix(b), 255]
                    })
                    .collect(),
            };
            apply_page_night_mode(&mut bitmap);
            let pixels = bitmap.rgba.as_chunks::<4>().0;
            assert_eq!(pixels[0], [220, 220, 220, 255]);
            assert!(pixels[255][..3].iter().all(|c| *c < 80));
            assert_ne!(pixels[255][0], pixels[255][2], "preserve the tint");
            for pair in pixels.windows(2) {
                assert!((0..3).all(|c| pair[0][c].abs_diff(pair[1][c]) <= 3));
            }
        }
    }

    #[test]
    fn switching_page_night_mode_invalidates_cached_page_images() {
        let mut viewer = Viewer::default();
        let bitmap = || Bitmap {
            width: 1,
            height: 1,
            rgba: vec![255, 255, 255, 255],
        };
        let key = TileKey {
            page: 0,
            scale: 1.0_f32.to_bits(),
            col: 0,
            row: 0,
        };
        viewer.insert_tile(key, bitmap());
        viewer.insert_thumbnail(0, bitmap());
        assert_eq!(viewer.resident_cache().tiles.len(), 1);
        assert!(viewer.thumbnail(0).is_some());
        assert_eq!(
            viewer.original_thumbnail(0).unwrap().id(),
            viewer.thumbnail(0).unwrap().id()
        );

        viewer.set_page_night_mode(true);

        assert!(viewer.page_night_mode());
        assert!(viewer.resident_cache().tiles.is_empty());
        assert!(viewer.thumbnail(0).is_none());

        viewer.insert_tile(key, bitmap());
        viewer.insert_thumbnail(0, bitmap());
        let Some(iced::advanced::image::Handle::Rgba { pixels, .. }) = viewer.thumbnail(0) else {
            panic!("thumbnail is RGBA");
        };
        assert_eq!(
            &pixels[0..4],
            &[PAGE_NIGHT_PAPER, PAGE_NIGHT_PAPER, PAGE_NIGHT_PAPER, 255]
        );
        let Some(iced::advanced::image::Handle::Rgba { pixels, .. }) = viewer.original_thumbnail(0)
        else {
            panic!("original print thumbnail is RGBA");
        };
        assert_eq!(&pixels[..4], &[255, 255, 255, 255]);
        let Some(tile) = viewer.tiles.peek(&key) else {
            panic!("tile was inserted");
        };
        let iced::advanced::image::Handle::Rgba { pixels, .. } = &tile.handle else {
            panic!("tile is RGBA");
        };
        assert_eq!(
            &pixels[0..4],
            &[PAGE_NIGHT_PAPER, PAGE_NIGHT_PAPER, PAGE_NIGHT_PAPER, 255]
        );
    }
}
