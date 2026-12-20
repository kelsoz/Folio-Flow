//! Render only the requested paper side on the document's PDFium worker.
//! The destination stays bounded even for very high tile or custom scales.
use std::sync::Arc;

use pdfium_render::prelude::*;
use resvg::tiny_skia::{FilterQuality, PixmapMut, PixmapPaint, Transform};

use super::layout::{Appearance, Placement, Side};
use crate::annotation::rasterize::{AnnotationExportSnapshot, render_annotations_tight_pixmap};
use crate::engine::Bitmap;

pub struct Request {
    pub doc: u64,
    pub side: Side,
    pub appearance: Appearance,
    pub annotations: Arc<AnnotationExportSnapshot>,
}

impl Request {
    pub(crate) fn render(&self, document: &PdfDocument<'_>) -> Result<Bitmap, String> {
        let paper = self.side.paper;
        let scale = 1152.0 / paper.width.max(paper.height);
        let mut bitmap = self.render_at(document, scale)?;
        if let Some(label) = self.side.label.as_deref() {
            // The PDF and GDI outputs use live text for this mark. Rasterize
            // it only for the on-screen proof, once, at the preview scale.
            use iced::advanced::graphics::text::cosmic_text::SwashCache;
            use resvg::tiny_skia::{IntSize, Pixmap};
            let size = IntSize::from_wh(bitmap.width, bitmap.height).expect("nonempty bitmap");
            let mut pixmap = Pixmap::from_vec(bitmap.rgba, size).expect("RGBA bitmap");
            let area = paper.printable;
            crate::annotation::rasterize::draw_text_to_pixmap(
                &mut pixmap,
                &mut SwashCache::new(),
                label,
                iced::Point::new(area.x * scale, area.y * scale),
                None,
                None,
                9.0 * scale,
                1.12,
                iced::Font::DEFAULT,
                iced::Color::BLACK,
            );
            bitmap.rgba = pixmap.take();
        }
        Ok(bitmap)
    }

    pub(crate) fn render_at(
        &self,
        document: &PdfDocument<'_>,
        scale: f32,
    ) -> Result<Bitmap, String> {
        let paper = self.side.paper;
        let width = (paper.width * scale).round().max(1.0) as u32;
        let height = (paper.height * scale).round().max(1.0) as u32;
        if u64::from(width) * u64::from(height) > 48_000_000 {
            return Err(crate::i18n::pick(
                "图像过大，请降低分辨率。",
                "Image too large. Reduce resolution.",
            )
            .into());
        }
        let mut output = Bitmap {
            width,
            height,
            rgba: vec![255; (width * height * 4) as usize],
        };
        for item in &self.side.items {
            let page = document
                .pages()
                .get(item.page as i32)
                .map_err(|e| e.to_string())?;
            self.place(&mut output, &page, item, scale)?;
        }
        for mark in self.side.decorations() {
            let left = (mark.x * scale).round() as u32;
            let top = (mark.y * scale).round() as u32;
            let right = ((mark.right() * scale).round() as u32)
                .max(left + 1)
                .min(width);
            let bottom = ((mark.bottom() * scale).round() as u32)
                .max(top + 1)
                .min(height);
            for row in top..bottom {
                for col in left..right {
                    let pos = ((row * width + col) * 4) as usize;
                    output.rgba[pos..pos + 3].fill(0);
                }
            }
        }
        Ok(output)
    }

    fn place(
        &self,
        dst: &mut Bitmap,
        page: &PdfPage<'_>,
        item: &Placement,
        scale: f32,
    ) -> Result<(), String> {
        let bounds = item.bounds;
        let clip = item.clip;
        let px = |n: f32| (n * scale).round() as i32;
        let x = px(clip.x).clamp(0, dst.width as i32);
        let y = px(clip.y).clamp(0, dst.height as i32);
        let w = px(clip.right()).min(dst.width as i32) - x;
        let h = px(clip.bottom()).min(dst.height as i32) - y;
        if w <= 0 || h <= 0 {
            return Ok(());
        }
        let mut rgba = vec![255; (w * h * 4) as usize];
        let (left, top) = (px(bounds.x) - x, px(bounds.y) - y);
        // Round both edges in paper coordinates, just as the GDI output does.
        let width = (px(bounds.right()) - px(bounds.x)).max(1);
        let height = (px(bounds.bottom()) - px(bounds.y)).max(1);
        {
            let mut bitmap = PdfBitmap::from_bytes(w, h, PdfBitmapFormat::BGRA, &mut rgba)
                .map_err(|e| e.to_string())?;
            let rotation = if item.rotate {
                PdfPageRenderRotation::Degrees90
            } else {
                PdfPageRenderRotation::None
            };
            let config = PdfRenderConfig::new()
                .set_fixed_size(width, height)
                .set_origin(left, top)
                .rotate(rotation, false)
                .clear_before_rendering(false)
                .set_reverse_byte_order(true)
                .use_print_quality(true)
                .render_annotations(self.appearance.annotations);
            page.render_into_bitmap_with_config(&mut bitmap, &config)
                .map_err(|e| e.to_string())?;
        }
        if self.appearance.annotations
            && let Some(annotations) = self.annotations.page_visible(item.page)
        {
            let points = iced::Size::new(page.width().value, page.height().value);
            let (w_px, h_px) = if item.rotate {
                (height, width)
            } else {
                (width, height)
            };
            let fx = w_px as f32 / points.width;
            let fy = h_px as f32 / points.height;
            if let Some((region, ink)) =
                render_annotations_tight_pixmap(annotations, points, 72.0 * fx.max(fy))
            {
                let sx = region.width * fx / ink.width() as f32;
                let sy = region.height * fy / ink.height() as f32;
                let (ox, oy) = (region.x * fx, region.y * fy);
                let transform = if item.rotate {
                    Transform::from_row(
                        0.0,
                        sx,
                        -sy,
                        0.0,
                        (left + width) as f32 - oy,
                        top as f32 + ox,
                    )
                } else {
                    Transform::from_row(sx, 0.0, 0.0, sy, left as f32 + ox, top as f32 + oy)
                };
                if let Some(mut layer) = PixmapMut::from_bytes(&mut rgba, w as u32, h as u32) {
                    let paint = PixmapPaint {
                        quality: FilterQuality::Bilinear,
                        ..Default::default()
                    };
                    layer.draw_pixmap(0, 0, ink.as_ref(), &paint, transform, None);
                }
            }
        }
        if self.appearance.grayscale || self.appearance.save_ink {
            for pixel in rgba.as_chunks_mut::<4>().0 {
                self.appearance.adjust_rgb(&mut pixel[..3]);
            }
        }
        for (i, row) in rgba.chunks_exact(w as usize * 4).enumerate() {
            let pos = ((y as usize + i) * dst.width as usize + x as usize) * 4;
            dst.rgba[pos..pos + row.len()].copy_from_slice(row);
        }
        Ok(())
    }
}
