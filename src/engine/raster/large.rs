//! Large imports stay on a single PDF page. Only the temporary pixel buffers
//! are bounded by the band size: both PDF documents still retain image data.
use super::*;
use image::{DynamicImage, ImageDecoder};
use std::io::BufReader;

pub(super) const BUDGET: u64 = 1536 * 1024 * 1024;
const BAND: usize = 32 * 1024 * 1024;
const EDGE: u32 = 4096;
const RESERVE: u64 = 128 * 1024 * 1024;

pub(super) fn tiled(width: u32, height: u32) -> bool {
    width.max(height) > 8192 || u64::from(width) * u64::from(height) > 16_777_216
}

fn over_budget() -> String {
    crate::i18n::pick(
        "图片转换预计超过内存预算，请缩小图片或分段打开",
        "Image conversion exceeds the memory budget. Resize or split the image.",
    )
    .into()
}

pub(super) fn check_jpeg(width: u32, height: u32, compressed: u64) -> Result<(), String> {
    // PDFium/libjpeg's dimension ceiling is independent of the memory budget.
    if width.max(height) > 65_500 {
        return Err(crate::i18n::pick(
            "JPEG 边长超过解码器的 65500 像素上限",
            "JPEG exceeds the decoder limit of 65,500 pixels per side",
        )
        .into());
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels
        .saturating_mul(6)
        .saturating_add(compressed.saturating_mul(3))
        .saturating_add(RESERVE)
        > BUDGET
    {
        return Err(over_budget());
    }
    Ok(())
}

fn check_budget(width: u32, height: u32, decoded: u64) -> Result<(), String> {
    // Allow four bytes per pixel for each of the source and working PDFs.
    // For non-streaming codecs reserve another decode buffer for scratch/rotation.
    let bytes = (u64::from(width) * u64::from(height))
        .saturating_mul(8)
        .saturating_add(decoded.saturating_mul(2))
        .saturating_add(RESERVE);
    if width == 0 || height == 0 || bytes > BUDGET {
        return Err(over_budget());
    }
    Ok(())
}

type Rows = png::Reader<BufReader<fs::File>>;

fn png_rows(path: &Path, size: (u32, u32)) -> Result<Option<Rows>, String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut png = png::Decoder::new(BufReader::new(file));
    png.set_transformations(png::Transformations::EXPAND);
    let rows = png.read_info().map_err(|e| e.to_string())?;
    let info = rows.info();
    if (info.width, info.height) != size
        || info.interlaced
        || info.is_animated()
        || rows.output_color_type().1 != png::BitDepth::Eight
    {
        return Ok(None);
    }
    Ok(Some(rows))
}

fn read_band(rows: &mut Rows, width: u32, height: u32) -> Result<DynamicImage, String> {
    let channels = rows.output_color_type().0.samples();
    let stride = width as usize * channels;
    let mut data = Vec::with_capacity(stride * height as usize);
    for _ in 0..height {
        let row = rows
            .next_row()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Incomplete PNG".to_string())?;
        if row.data().len() != stride {
            return Err("Invalid PNG row length".into());
        }
        data.extend_from_slice(row.data());
    }
    match channels {
        1 => image::GrayImage::from_raw(width, height, data).map(DynamicImage::ImageLuma8),
        2 => image::GrayAlphaImage::from_raw(width, height, data).map(DynamicImage::ImageLumaA8),
        3 => image::RgbImage::from_raw(width, height, data).map(DynamicImage::ImageRgb8),
        4 => image::RgbaImage::from_raw(width, height, data).map(DynamicImage::ImageRgba8),
        _ => None,
    }
    .ok_or_else(|| "Invalid PNG band".into())
}

pub(super) fn append(
    document: &mut PdfDocument,
    path: &Path,
    decoder: impl ImageDecoder,
    orientation: image::metadata::Orientation,
    points: (f32, f32),
    png: bool,
) -> Result<(), String> {
    let (mut width, mut height) = decoder.dimensions();
    check_budget(width, height, 0)?;
    let mut rows = if png && orientation == image::metadata::Orientation::NoTransforms {
        png_rows(path, (width, height))?
    } else {
        None
    };
    let full = if rows.is_none() {
        check_budget(width, height, decoder.total_bytes())?;
        let mut image = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
        image.apply_orientation(orientation);
        (width, height) = (image.width(), image.height());
        Some(image)
    } else {
        drop(decoder);
        None
    };
    let band_height = if rows.is_some() {
        EDGE.min((BAND / 4 / width as usize) as u32)
    } else {
        EDGE
    };
    // Bound PDF object count for pathological single-row/column inputs.
    if band_height == 0
        || u64::from(width.div_ceil(EDGE)) * u64::from(height.div_ceil(band_height)) > 4096
    {
        return Err(over_budget());
    }
    let mut page = document
        .pages_mut()
        .create_page_at_end(PdfPagePaperSize::Custom(
            PdfPoints::new(points.0),
            PdfPoints::new(points.1),
        ))
        .map_err(|e| e.to_string())?;
    page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
    for y in (0..height).step_by(band_height as usize) {
        let h = band_height.min(height - y);
        let band = rows.as_mut().map(|r| read_band(r, width, h)).transpose()?;
        for x in (0..width).step_by(EDGE as usize) {
            let w = EDGE.min(width - x);
            let tile = match &band {
                Some(image) => image.crop_imm(x, 0, w, h),
                None => full.as_ref().expect("decoded image").crop_imm(x, y, w, h),
            };
            let (format, mut bytes) = opaque_bitmap(tile);
            let bitmap = PdfBitmap::from_bytes(w as Pixels, h as Pixels, format, &mut bytes)
                .map_err(|e| e.to_string())?;
            let mut object = PdfPageImageObject::new(document).map_err(|e| e.to_string())?;
            object.set_bitmap(&bitmap).map_err(|e| e.to_string())?;
            // Use shared boundaries and convert top-down rows to PDF coordinates.
            let px = |v: u32| points.0 * (v as f32 / width as f32);
            let py = |v: u32| points.1 * (v as f32 / height as f32);
            let left = px(x);
            let bottom = py(height - y - h);
            object
                .transform(
                    px(x + w) - left,
                    0.,
                    0.,
                    py(height - y) - bottom,
                    left,
                    bottom,
                )
                .map_err(|e| e.to_string())?;
            page.objects_mut()
                .add_image_object(object)
                .map_err(|e| e.to_string())?;
        }
    }
    if let Some(mut rows) = rows {
        rows.finish().map_err(|e| e.to_string())?;
    }
    page.regenerate_content().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_budget_accounts_for_decode_strategy_and_overflow() {
        assert!(check_budget(44_531, 3177, 0).is_ok());
        assert!(check_budget(44_531, 3177, 44_531 * 3177 * 4).is_err());
        assert!(check_budget(1, 100_000, 400_000).is_ok());
        assert!(check_budget(u32::MAX, u32::MAX, u64::MAX).is_err());
        assert!(check_jpeg(44_531, 3177, 16_000_000).is_ok());
        assert!(check_jpeg(65_500, 65_500, 1).is_err());
        assert!(check_jpeg(100, 100, u64::MAX).is_err());
    }
}
