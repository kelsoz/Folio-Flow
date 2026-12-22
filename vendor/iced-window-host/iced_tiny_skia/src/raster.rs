use crate::core::image as raster;
use crate::core::{Rectangle, Size};
use crate::graphics;

use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::hash_map;

#[derive(Debug)]
pub struct Pipeline {
    cache: RefCell<Cache>,
}

impl Pipeline {
    pub fn new() -> Self {
        Self {
            cache: RefCell::new(Cache::default()),
        }
    }

    pub fn load(&self, handle: &raster::Handle) -> Result<raster::Allocation, raster::Error> {
        let mut cache = self.cache.borrow_mut();
        let (image, _) = cache.allocate(handle)?;

        #[allow(unsafe_code)]
        Ok(unsafe { raster::allocate(handle, Size::new(image.width(), image.height())) })
    }

    pub fn dimensions(&self, handle: &raster::Handle) -> Option<Size<u32>> {
        let mut cache = self.cache.borrow_mut();
        let (image, _) = cache.allocate(handle).ok()?;

        Some(Size::new(image.width(), image.height()))
    }

    pub fn draw(
        &mut self,
        item: &crate::core::Image,
        bounds: Rectangle,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        transform: tiny_skia::Transform,
        clip_mask: Option<&tiny_skia::Mask>,
        clip: Rectangle,
    ) {
        // Reader tiles arrive at native resolution. Write opaque RGBA
        // pixels straight into the window's BGRA rows instead of allocating
        // a second, converted copy for the short-lived software renderer.
        if item.snap
            && item.opacity == 1.0
            && let raster::Handle::Rgba { width, height, pixels: rgba, .. } = &item.handle
            && rgba.len() >= 16 * 1024
        {
            let place = transform
                .pre_translate(bounds.x, bounds.y)
                .pre_scale(bounds.width / *width as f32, bounds.height / *height as f32);
            if let Some((x, y)) = native_origin(place, *width, *height)
                && blit_rgba(rgba, (*width, *height), (x, y), pixels, clip_mask)
            {
                return;
            }
        }
        let mut cache = self.cache.borrow_mut();

        let Ok((image, opaque)) = cache.allocate(&item.handle) else {
            return;
        };

        let width_scale = bounds.width / image.width() as f32;
        let height_scale = bounds.height / image.height() as f32;

        // Keep the destination origin in logical coordinates. Truncating
        // it to a source pixel shifts an enlarged preview by several screen
        // pixels and can leave a white strip along the clipped edge.
        let transform = transform
            .pre_translate(bounds.x, bounds.y)
            .pre_scale(width_scale, height_scale);

        // PDFium renders our opaque tiles at their final device resolution.
        // A plain row copy avoids filtering and blending a whole page again.
        if opaque
            && item.opacity == 1.0
            && item.snap
            && let Some((dx, dy)) = native_origin(transform, image.width(), image.height())
        {
            blit_tile(image, dx, dy, pixels, clip_mask);
            return;
        }

        let quality = match item.filter_method {
            raster::FilterMethod::Linear => tiny_skia::FilterQuality::Bilinear,
            raster::FilterMethod::Nearest => tiny_skia::FilterQuality::Nearest,
        };

        // A scaled page can have several disjoint preview strips. A mask
        // alone still samples the entire page once for every strip. Bound
        // rasterization to the gap while keeping page-relative texture UVs.
        if clip_mask.is_some()
            && transform.kx == 0.0
            && transform.ky == 0.0
            && transform.sx > 1.0
            && transform.sy > 1.0
        {
            let page = Rectangle {
                x: transform.tx,
                y: transform.ty,
                width: image.width() as f32 * transform.sx,
                height: image.height() as f32 * transform.sy,
            };
            if let Some(area) = page.intersection(&clip)
                && let Some(rect) = tiny_skia::Rect::from_xywh(
                    area.x, area.y, area.width, area.height,
                )
            {
                let paint = tiny_skia::Paint {
                    shader: tiny_skia::Pattern::new(
                        image,
                        tiny_skia::SpreadMode::Pad,
                        quality,
                        item.opacity,
                        transform,
                    ),
                    anti_alias: false,
                    ..Default::default()
                };
                pixels.fill_rect(
                    rect,
                    &paint,
                    tiny_skia::Transform::identity(),
                    clip_mask,
                );
            }
            return;
        }

        pixels.draw_pixmap(
            0,
            0,
            image,
            &tiny_skia::PixmapPaint {
                quality,
                opacity: item.opacity,
                ..Default::default()
            },
            transform,
            clip_mask,
        );
    }

    pub fn trim_cache(&mut self) {
        self.cache.borrow_mut().trim();
    }
}

fn native_origin(
    transform: tiny_skia::Transform,
    width: u32,
    height: u32,
) -> Option<(i32, i32)> {
    (transform.kx == 0.0
        && transform.ky == 0.0
        && ((transform.sx - 1.0) * width as f32).abs() < 0.001
        && ((transform.sy - 1.0) * height as f32).abs() < 0.001)
        .then(|| (transform.tx.round() as i32, transform.ty.round() as i32))
}

fn blit_rgba(
    rgba: &[u8],
    size: (u32, u32),
    origin: (i32, i32),
    target: &mut tiny_skia::PixmapMut<'_>,
    clip: Option<&tiny_skia::Mask>,
) -> bool {
    let (src, tail) = rgba.as_chunks::<4>();
    if !tail.is_empty()
        || u64::from(size.0) * u64::from(size.1) != src.len() as u64
        || src.iter().fold(255u8, |alpha, p| alpha & p[3]) != 255
    {
        // No writes until we know the whole image is opaque.
        return false;
    }
    blit_rows(size, origin, target, clip, |start, span| {
        let end = start + span.len();
        let dst: &mut [[u8; 4]] = bytemuck::cast_slice_mut(span);
        for (out, &[r, g, b, a]) in dst.iter_mut().zip(&src[start..end]) {
            *out = [b, g, r, a];
        }
    });
    true
}

fn blit_tile(
    image: tiny_skia::PixmapRef<'_>,
    x: i32,
    y: i32,
    target: &mut tiny_skia::PixmapMut<'_>,
    clip: Option<&tiny_skia::Mask>,
) {
    blit_rows((image.width(), image.height()), (x, y), target, clip, |start, span| {
        span.copy_from_slice(&image.pixels()[start..start + span.len()]);
    });
}

fn blit_rows(
    (w, h): (u32, u32),
    (x, y): (i32, i32),
    target: &mut tiny_skia::PixmapMut<'_>,
    clip: Option<&tiny_skia::Mask>,
    mut copy: impl FnMut(usize, &mut [tiny_skia::PremultipliedColorU8]),
) {
    let sx = x.saturating_neg().max(0) as u32;
    let sy = y.saturating_neg().max(0) as u32;
    let dx = x.max(0) as u32;
    let dy = y.max(0) as u32;
    let width = w
        .saturating_sub(sx)
        .min(target.width().saturating_sub(dx)) as usize;
    let height = h
        .saturating_sub(sy)
        .min(target.height().saturating_sub(dy));
    if width == 0 || height == 0 {
        return;
    }
    for row in 0..height {
        let from = (sy + row) as usize * w as usize + sx as usize;
        let to = (dy + row) as usize * target.width() as usize + dx as usize;
        let mut left = 0;
        let mut right = width;
        // ClipMask uses a single non-antialiased rectangle, so each row
        // contains at most one contiguous run of covered pixels.
        if let Some(clip) = clip {
            let span = &clip.data()[to..to + width];
            let Some(first) = span.iter().position(|&v| v != 0) else {
                continue;
            };
            left = first;
            right = span.iter().rposition(|&v| v != 0).unwrap() + 1;
        }
        copy(from + left, &mut target.pixels_mut()[to + left..to + right]);
    }
}

#[derive(Debug, Default)]
struct Cache {
    entries: FxHashMap<raster::Id, Option<Entry>>,
    hits: FxHashSet<raster::Id>,
}

impl Cache {
    pub fn allocate(
        &mut self,
        handle: &raster::Handle,
    ) -> Result<(tiny_skia::PixmapRef<'_>, bool), raster::Error> {
        let id = handle.id();

        if let hash_map::Entry::Vacant(entry) = self.entries.entry(id) {
            let image = match graphics::image::load(handle) {
                Ok(image) => image,
                Err(error) => {
                    let _ = entry.insert(None);

                    return Err(error);
                }
            };

            if image.width() == 0 || image.height() == 0 {
                return Err(raster::Error::Empty);
            }

            let count = image.width() as usize * image.height() as usize;
            let (buffer, opaque) = convert_rgba(&image.as_raw()[..count * 4]);

            let _ = entry.insert(Some(Entry {
                width: image.width(),
                height: image.height(),
                opaque,
                pixels: buffer,
            }));
        }

        let _ = self.hits.insert(id);

        Ok(self
            .entries
            .get(&id)
            .unwrap()
            .as_ref()
            .map(|entry| {
                let image = tiny_skia::PixmapRef::from_bytes(
                    bytemuck::cast_slice(&entry.pixels),
                    entry.width,
                    entry.height,
                )
                .expect("Build pixmap from image bytes");
                (image, entry.opaque)
            })
            .expect("Image should be allocated"))
    }

    fn trim(&mut self) {
        self.entries.retain(|key, _| self.hits.contains(key));
        self.hits.clear();
    }
}

/// Make opaque PDF tiles a branch-free byte shuffle and alpha reduction.
/// Only images containing transparency need the premultiplication pass.
fn convert_rgba(bytes: &[u8]) -> (Vec<u32>, bool) {
    let mut all = u32::MAX;
    let mut buffer: Vec<u32> = bytes
        .chunks_exact(4)
        .map(|p| {
            let bgra = u32::from_ne_bytes([p[2], p[1], p[0], p[3]]);
            all &= bgra;
            bgra
        })
        .collect();
    let opaque = all.to_ne_bytes()[3] == 255;
    if !opaque {
        for pixel in &mut buffer {
            let [b, g, r, a] = pixel.to_ne_bytes();
            *pixel = bytemuck::cast(tiny_skia::ColorU8::from_rgba(b, g, r, a).premultiply());
        }
    }
    (buffer, opaque)
}

#[derive(Debug)]
struct Entry {
    width: u32,
    height: u32,
    opaque: bool,
    pixels: Vec<u32>,
}

#[cfg(test)]
mod tests {
    use super::{blit_rgba, blit_tile, convert_rgba, native_origin};
    use tiny_skia::{ColorU8, Mask, Pixmap};

    #[test]
    fn direct_copy_matches_the_cached_bgra_path_including_clipped_edges() {
        let bytes: Vec<_> = (0u32..93 * 77)
            .flat_map(|i| [i as u8, (i / 31) as u8, (i * 17) as u8, 255])
            .collect();
        let (cached, opaque) = convert_rgba(&bytes);
        assert!(opaque);
        let pixmap = tiny_skia::PixmapRef::from_bytes(bytemuck::cast_slice(&cached), 93, 77).unwrap();
        let mut mask = Mask::new(130, 101).unwrap();
        for row in mask.data_mut().chunks_exact_mut(130).skip(12).take(63) {
            row[23..113].fill(255);
        }
        for clip in [None, Some(&mask)] {
            for (x, y) in [(0, 0), (19, 11), (-9, 30), (60, -11), (129, 100), (-100, 0)] {
                let mut direct = Pixmap::new(130, 101).unwrap();
                let mut reference = direct.clone();
                blit_tile(pixmap, x, y, &mut reference.as_mut(), clip);
                assert!(blit_rgba(&bytes, (93, 77), (x, y), &mut direct.as_mut(), clip));
                assert_eq!(direct.data(), reference.data());
            }
        }
    }

    #[test]
    fn direct_copy_rejects_non_native_and_translucent_images_before_writing() {
        let id = tiny_skia::Transform::identity();
        assert_eq!(native_origin(id.pre_translate(3.1, 0.9), 510, 510), Some((3, 1)));
        assert_eq!(native_origin(id.pre_scale(1.001, 1.0), 510, 510), None);
        assert_eq!(native_origin(id.pre_rotate(30.0), 510, 510), None);
        let mut target = Pixmap::new(33, 50).unwrap();
        let mut rgba = vec![255; 33 * 50 * 4];
        *rgba.last_mut().unwrap() = 254;
        for bytes in [&rgba[..], &rgba[..rgba.len()-1], &rgba[..rgba.len()-4]] {
            assert!(!blit_rgba(bytes, (33, 50), (0, 0), &mut target.as_mut(), None));
            assert!(target.data().iter().all(|&x| x == 0));
        }
    }

    #[test]
    fn converted_tiles_match_skia_for_opaque_and_mixed_alpha() {
        let mut bytes = [17, 33, 61, 255].repeat(65);
        for alpha in [255, 127, 1, 0, 254] {
            bytes[255] = alpha;
            let (converted, opaque) = convert_rgba(&bytes);
            assert_eq!(opaque, alpha == 255);
            for (&pixel, p) in converted.iter().zip(bytes.chunks_exact(4)) {
                let expected = ColorU8::from_rgba(p[2], p[1], p[0], p[3]).premultiply();
                assert_eq!(pixel, bytemuck::cast::<_, u32>(expected));
            }
        }
    }

    #[test]
    fn opaque_tile_copy_respects_source_and_destination_edges() {
        let mut tile = Pixmap::new(4, 3).unwrap();
        for (i, pixel) in tile.pixels_mut().iter_mut().enumerate() {
            *pixel = ColorU8::from_rgba(10 * i as u8, 57, 31, 255).premultiply();
        }
        let mut clip = Mask::new(5, 4).unwrap();
        clip.data_mut()[6..9].fill(255);
        clip.data_mut()[11..14].fill(255);
        for mask in [None, Some(&clip)] {
            for (x, y) in [(-1, 0), (1, -1), (-4, -4), (0, 0), (3, 2), (5, 4)] {
                let mut actual = Pixmap::new(5, 4).unwrap();
                let mut expected = actual.clone();
                blit_tile(tile.as_ref(), x, y, &mut actual.as_mut(), mask);
                // Check each source pixel individually. A filtered shader
                // can repeat the edge pixel one column beyond the tile.
                for sy in 0..3 {
                    for sx in 0..4 {
                        let (dx, dy) = (x + sx, y + sy);
                        if (0..5).contains(&dx) && (0..4).contains(&dy) {
                            let index = (dy * 5 + dx) as usize;
                            if mask.is_none_or(|m| m.data()[index] != 0) {
                                expected.pixels_mut()[index] =
                                    tile.pixel(sx as u32, sy as u32).unwrap();
                            }
                        }
                    }
                }
                assert_eq!(actual.data(), expected.data(), "at {x}, {y}");
            }
        }
    }
}
