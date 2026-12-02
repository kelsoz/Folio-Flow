//! Whole-page rendering, in-memory tile slicing, and thumbnail downsampling.

use std::sync::atomic::Ordering;

use pdfium_render::prelude::*;

use crate::engine::{Bitmap, Event, THUMBNAIL_WIDTH, TILE, TileKey, page_pixels};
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
                });
            }
            return;
        }

        // Single-pass whole-page render + fast in-memory tile slicing: avoids
        // re-decoding huge embedded images (e.g. 50+ MP scanned JPEGs that
        // exceed PDFium's internal image cache) once per 510x510 tile.
        let full_region = Region {
            page_width: width,
            page_height: height,
            x: 0,
            y: 0,
            width,
            height,
        };
        let Some(page) = self.page(first.page) else {
            return;
        };
        let Some(full_bitmap) = render(page, full_region, lcd_text) else {
            return;
        };

        if also_thumbnail {
            let scale = THUMBNAIL_WIDTH as f32 / size.width;
            let (thumb_w, thumb_h) = page_pixels(size, scale);
            let thumb_h = thumb_h.min(THUMBNAIL_WIDTH * 8);
            let thumb = downsample_bitmap(&full_bitmap, thumb_w, thumb_h);
            (self.emit)(Event::Thumbnail {
                doc: doc_id,
                page: first.page,
                bitmap: thumb,
            });
        }

        for key in pending {
            let x = key.col as u32 * TILE;
            let y = key.row as u32 * TILE;
            let tw = TILE.min(width - x);
            let th = TILE.min(height - y);
            let bitmap = slice_bitmap(&full_bitmap, x, y, tw, th);
            trace::mark("engine: first tile rendered");
            self.tiles_sent += 1;
            self.sent.push_back((key, self.tiles_sent));
            (self.emit)(Event::Tile {
                doc: doc_id,
                key,
                bitmap,
            });
        }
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

    {
        let mut bitmap = PdfBitmap::from_bytes(
            region.width as Pixels,
            region.height as Pixels,
            PdfBitmapFormat::BGRA,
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
    let mut rgba = vec![0xff_u8; dst_stride * height as usize];
    for row in 0..height as usize {
        let src_start = (y as usize + row) * src_stride + x_bytes;
        let dst_start = row * dst_stride;
        rgba[dst_start..dst_start + dst_stride]
            .copy_from_slice(&src.rgba[src_start..src_start + dst_stride]);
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
    let mut rgba = vec![0xff_u8; dst_w as usize * dst_h as usize * 4];

    for dy in 0..dst_h as usize {
        let sy0 = dy * src_h / dst_h as usize;
        let sy1 = (((dy + 1) * src_h) / dst_h as usize)
            .max(sy0 + 1)
            .min(src_h);
        for dx in 0..dst_w as usize {
            let sx0 = dx * src_w / dst_w as usize;
            let sx1 = (((dx + 1) * src_w) / dst_w as usize)
                .max(sx0 + 1)
                .min(src_w);
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            let mut a = 0u32;
            let mut count = 0u32;
            for sy in sy0..sy1 {
                let row_off = sy * src_w * 4;
                for sx in sx0..sx1 {
                    let off = row_off + sx * 4;
                    r += src.rgba[off] as u32;
                    g += src.rgba[off + 1] as u32;
                    b += src.rgba[off + 2] as u32;
                    a += src.rgba[off + 3] as u32;
                    count += 1;
                }
            }
            let dst_off = (dy * dst_w as usize + dx) * 4;
            let denom = count.max(1);
            rgba[dst_off] = (r / denom) as u8;
            rgba[dst_off + 1] = (g / denom) as u8;
            rgba[dst_off + 2] = (b / denom) as u8;
            rgba[dst_off + 3] = (a / denom) as u8;
        }
    }

    Bitmap {
        width: dst_w,
        height: dst_h,
        rgba,
    }
}
