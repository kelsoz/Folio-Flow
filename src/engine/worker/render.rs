//! Whole-page rendering, in-memory tile slicing, and thumbnail downsampling.

use std::sync::atomic::Ordering;

use pdfium_render::prelude::*;

use crate::engine::{Bitmap, Event, Queue, THUMBNAIL_WIDTH, TILE, TileKey, page_pixels};
use crate::trace;

use super::Session;

impl<'p> Session<'_, 'p> {
    pub(super) fn tiles(&mut self, keys: Vec<TileKey>, also_thumbnail: bool, received: u64) {
        let Some(&first) = keys.first() else {
            return;
        };

        let lcd_text = self.shared.lcd_text.load(Ordering::Relaxed);
        if self.lcd_text != lcd_text {
            self.lcd_text = lcd_text;
            self.sent.clear();
        }

        // What the UI had by the time it asked is no longer on its way; if
        // it asks for any of that, it has let go of it since.
        while self
            .sent
            .front()
            .is_some_and(|(_, place)| *place <= received)
        {
            self.sent.pop_front();
        }

        let Some(size) = self.size(first.page) else {
            return;
        };
        let (width, height) = page_pixels(size, first.scale());

        let mut pending: Vec<TileKey> = Vec::with_capacity(keys.len());
        for key in keys {
            if self.sent.iter().any(|(sent, _)| *sent == key) || pending.contains(&key) {
                continue;
            }
            let x = key.col as u32 * TILE;
            let y = key.row as u32 * TILE;
            if x < width && y < height {
                pending.push(key);
            }
        }

        if pending.is_empty() {
            if also_thumbnail {
                self.thumbnail(first.page);
            }
            return;
        }

        let lcd_text = self.lcd_text;
        let doc_id = self.info.id;

        if pending.len() == 1 && !also_thumbnail {
            let key = pending[0];
            let x = key.col as u32 * TILE;
            let y = key.row as u32 * TILE;
            let region = Region {
                page_width: width,
                page_height: height,
                x,
                y,
                width: TILE.min(width - x),
                height: TILE.min(height - y),
            };
            let Some(page) = self.page(key.page) else {
                return;
            };
            if let Some(bitmap) = render(page, region, lcd_text) {
                trace::mark("engine: first tile rendered");
                self.tiles_sent += 1;
                self.sent.push_back((key, self.tiles_sent));

                (self.emit)(Event::Tile {
                    doc: doc_id,
                    key,
                    bitmap,
                    lcd_text,
                });
            }
            return;
        }

        // One PDFium call decodes shared images once. Keep full-page geometry
        // for text and vectors but allocate only the requested part, unless
        // the same pixels must also supply a whole-page thumbnail.
        let region = batch_region(width, height, &pending, also_thumbnail);
        let (origin_x, origin_y) = (region.x, region.y);
        let Some(page) = self.page(first.page) else {
            return;
        };
        let Some(batch_bitmap) = render(page, region, lcd_text) else {
            return;
        };

        // Let the reader paint the page while its thumbnail is downsampled.
        for key in pending {
            let x = key.col as u32 * TILE;
            let y = key.row as u32 * TILE;
            let tw = TILE.min(width - x);
            let th = TILE.min(height - y);
            let bitmap = slice_bitmap(&batch_bitmap, x - origin_x, y - origin_y, tw, th);
            trace::mark("engine: first tile rendered");
            self.tiles_sent += 1;
            self.sent.push_back((key, self.tiles_sent));
            (self.emit)(Event::Tile {
                doc: doc_id,
                key,
                bitmap,
                lcd_text,
            });
        }

        if !also_thumbnail {
            return;
        }

        // The scheduler took this thumbnail out of the queue with the tiles.
        // A newer view that has received tiles can request it again or drop it.
        let still_wanted = |queue: &Queue| {
            !queue.shutdown
                && !queue.close
                && queue.doc == doc_id
                && (queue.wanted.received == received
                    || queue.wanted.thumbnails.contains(&first.page))
        };
        {
            let Ok(mut queue) = self.shared.queue.lock() else {
                return;
            };
            if !still_wanted(&queue) {
                return;
            }
            if queue.open.is_some() {
                // Resume only if opening the replacement fails.
                if !queue.wanted.thumbnails.contains(&first.page) {
                    queue.wanted.thumbnails.push(first.page);
                }
                return;
            }
        }

        let scale = THUMBNAIL_WIDTH as f32 / size.width;
        let (thumb_w, thumb_h) = page_pixels(size, scale);
        let thumb_h = thumb_h.min(THUMBNAIL_WIDTH * 8);
        let bitmap = downsample_bitmap(&batch_bitmap, thumb_w, thumb_h);
        {
            let Ok(mut queue) = self.shared.queue.lock() else {
                return;
            };
            if !still_wanted(&queue) {
                return;
            }
            // Satisfy any repeated request with the same bitmap, avoiding
            // another PDFium pass after the tiles have been delivered.
            queue.wanted.thumbnails.retain(|&page| page != first.page);
        }
        (self.emit)(Event::Thumbnail {
            doc: doc_id,
            page: first.page,
            bitmap,
        });
    }

    pub(super) fn thumbnail(&mut self, index: u32) {
        let Some(size) = self.size(index) else {
            return;
        };

        let scale = THUMBNAIL_WIDTH as f32 / size.width;
        let (width, height) = page_pixels(size, scale);
        // Guard against absurdly tall pages.
        let height = height.min(THUMBNAIL_WIDTH * 8);

        let region = Region {
            page_width: width,
            page_height: height,
            x: 0,
            y: 0,
            width,
            height,
        };

        // A thumbnail is all that is wanted of most pages it is asked for,
        // so the page is not kept for more: see `PAGE_CACHE`.
        let bitmap = match self.pages.iter().find(|(page, _)| *page == index) {
            Some((_, page)) => render(page, region, false),
            None => {
                self.parsed += 1;
                self.document
                    .pages()
                    .get(index as PdfPageIndex)
                    .ok()
                    .and_then(|page| render(&page, region, false))
            }
        };

        if let Some(bitmap) = bitmap {
            (self.emit)(Event::Thumbnail {
                doc: self.info.id,
                page: index,
                bitmap,
            });
        }
    }
}

fn batch_region(width: u32, height: u32, keys: &[TileKey], thumbnail: bool) -> Region {
    let mut result = Region {
        page_width: width,
        page_height: height,
        x: 0,
        y: 0,
        width,
        height,
    };
    if !thumbnail && !keys.is_empty() {
        let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
        for key in keys {
            let x = u32::from(key.col) * TILE;
            let y = u32::from(key.row) * TILE;
            left = left.min(x);
            top = top.min(y);
            right = right.max((x + TILE).min(width));
            bottom = bottom.max((y + TILE).min(height));
        }
        result.x = left;
        result.y = top;
        result.width = right - left;
        result.height = bottom - top;
    }
    result
}

pub(super) struct Region {
    pub(super) page_width: u32,
    pub(super) page_height: u32,
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) width: u32,
    pub(super) height: u32,
}

/// Renders a region of a page straight into a buffer we own, so the pixels
/// travel to the GPU without an intermediate copy.
pub(super) fn render(page: &PdfPage, region: Region, lcd_text: bool) -> Option<Bitmap> {
    let mut rgba = vec![0xff_u8; region.width as usize * region.height as usize * 4];

    // PDFium deliberately suppresses LCD subpixel text on alpha-bearing
    // destination bitmaps. Chrome uses an opaque BGRx target on ordinary
    // pages; keep BGRA when transparency requires compositing.
    let lcd_bitmap = lcd_text && !page.has_transparency();
    let format = if lcd_bitmap {
        PdfBitmapFormat::BGRx
    } else {
        PdfBitmapFormat::BGRA
    };
    {
        let mut bitmap = PdfBitmap::from_bytes(
            region.width as Pixels,
            region.height as Pixels,
            format,
            &mut rgba,
        )
        .ok()?;

        let config = PdfRenderConfig::new()
            .set_fixed_size(region.page_width as Pixels, region.page_height as Pixels)
            .set_origin(-(region.x as Pixels), -(region.y as Pixels))
            // The buffer starts out opaque white already.
            .clear_before_rendering(false)
            .set_reverse_byte_order(true)
            .use_lcd_text_rendering(lcd_text)
            .render_annotations(true);

        page.render_into_bitmap_with_config(&mut bitmap, &config)
            .ok()?;
    }

    if lcd_bitmap {
        // BGRx's fourth byte is padding, not alpha. Always hand the GPU
        // opaque RGBA regardless of how PDFium populated that byte.
        for [_, _, _, alpha] in rgba.as_chunks_mut::<4>().0 {
            *alpha = 255;
        }
    }

    Some(Bitmap {
        width: region.width,
        height: region.height,
        rgba,
    })
}

/// Extracts a `[x..x+width, y..y+height]` sub-rectangle from a whole-page RGBA
/// bitmap via contiguous row copies.
fn slice_bitmap(src: &Bitmap, x: u32, y: u32, width: u32, height: u32) -> Bitmap {
    let src_stride = src.width as usize * 4;
    let dst_stride = width as usize * 4;
    let x_bytes = x as usize * 4;
    let mut rgba = Vec::with_capacity(dst_stride * height as usize);
    for row in 0..height as usize {
        let src_start = (y as usize + row) * src_stride + x_bytes;
        rgba.extend_from_slice(&src.rgba[src_start..src_start + dst_stride]);
    }
    Bitmap {
        width,
        height,
        rgba,
    }
}

/// Downsamples a whole-page RGBA bitmap to `(dst_w, dst_h)` using a fast
/// area-averaging box filter for crisp sidebar thumbnails without re-rendering
/// through PDFium.
fn downsample_bitmap(src: &Bitmap, dst_w: u32, dst_h: u32) -> Bitmap {
    let dst_w = dst_w.max(1);
    let dst_h = dst_h.max(1);
    let src_w = src.width.max(1) as usize;
    let src_h = src.height.max(1) as usize;
    let mut rgba = Vec::with_capacity(dst_w as usize * dst_h as usize * 4);

    // Every row samples the same horizontal spans. Compute them once per
    // thumbnail, and traverse contiguous pixels with a single bounds check.
    let spans: Vec<_> = (0..dst_w as usize)
        .map(|dx| {
            let left = dx * src_w / dst_w as usize;
            let right = ((dx + 1) * src_w / dst_w as usize).max(left + 1).min(src_w);
            (left * 4, right * 4, (right - left) as u32)
        })
        .collect();

    for dy in 0..dst_h as usize {
        let sy0 = dy * src_h / dst_h as usize;
        let sy1 = (((dy + 1) * src_h) / dst_h as usize)
            .max(sy0 + 1)
            .min(src_h);
        for &(start, end, columns) in &spans {
            let mut sum = [0u32; 4];
            for sy in sy0..sy1 {
                let row_off = sy * src_w * 4;
                for pixel in src.rgba[row_off + start..row_off + end].as_chunks::<4>().0 {
                    for channel in 0..4 {
                        sum[channel] += u32::from(pixel[channel]);
                    }
                }
            }
            let count = columns * (sy1 - sy0) as u32;
            rgba.extend_from_slice(&sum.map(|value| (value / count) as u8));
        }
    }

    Bitmap {
        width: dst_w,
        height: dst_h,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_keeps_edge_pixels_and_averages_alpha() {
        let src = Bitmap {
            width: 3,
            height: 2,
            rgba: (0..24).collect(),
        };
        assert_eq!(
            downsample_bitmap(&src, 2, 1).rgba,
            [6, 7, 8, 9, 12, 13, 14, 15]
        );
        assert_eq!(downsample_bitmap(&src, 3, 2).rgba, src.rgba);
        let large = downsample_bitmap(&src, 5, 3);
        assert_eq!(&large.rgba[56..], &[20, 21, 22, 23]);
    }

    #[test]
    fn grouped_zoom_tiles_keep_page_geometry_and_clip_at_both_edges() {
        let tile = |col, row| TileKey {
            page: 0,
            scale: 6.0f32.to_bits(),
            col,
            row,
        };
        let keys = [tile(7, 10), tile(6, 9), tile(6, 10)];
        let (w, h) = (7 * TILE + 30, 10 * TILE + 73);
        let region = batch_region(w, h, &keys, false);
        assert_eq!((region.page_width, region.page_height), (w, h));
        assert_eq!((region.x, region.y), (6 * TILE, 9 * TILE));
        assert_eq!((region.width, region.height), (TILE + 30, TILE + 73));
        let thumb = batch_region(w, h, &keys, true);
        assert_eq!((thumb.x, thumb.y, thumb.width, thumb.height), (0, 0, w, h));
    }

    #[test]
    fn slicing_a_nonzero_origin_copies_only_requested_columns() {
        let src = Bitmap {
            width: 4,
            height: 3,
            rgba: (0..48).collect(),
        };
        let tile = slice_bitmap(&src, 2, 1, 2, 2);
        let expected: Vec<u8> = (24..32).chain(40..48).collect();
        assert_eq!(tile.rgba, expected);
    }
}
