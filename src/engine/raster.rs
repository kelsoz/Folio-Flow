//! Page image export and image-only PDFs, on the existing PDFium worker.
mod large;

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use image::{ImageEncoder, RgbImage};
use pdfium_render::prelude::*;

use super::{PageSize, page_pixels};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Jpg,
    Png,
    Pdf,
}

impl Format {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Jpg => "jpg",
            Self::Png => "png",
            Self::Pdf => "pdf",
        }
    }

    pub const fn folder_suffix(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpg | Self::Pdf => "JPG",
        }
    }
}

/// Returns the folder name for image exports: `<stem>_JPG` or `<stem>_PNG`.
pub fn export_folder_name(stem: &str, format: Format) -> String {
    let suffix = format.folder_suffix();
    let stem = stem.trim();
    if stem.is_empty() {
        suffix.into()
    } else {
        format!("{stem}_{suffix}")
    }
}

/// Returns the zero-padding width for 1-based page numbers: at least 2 digits,
/// growing to 3 digits for 100–999 pages, 4 digits for 1000–9999 pages, etc.
pub fn page_number_width(total_pages: u32) -> usize {
    let digits = if total_pages == 0 {
        1
    } else {
        (total_pages.ilog10() + 1) as usize
    };
    digits.max(2)
}

/// Returns the exported image file name: `01_<stem>.jpg`, `001_<stem>.png`, etc.
pub fn page_filename(stem: &str, index: u32, total_pages: u32, format: Format) -> String {
    let width = page_number_width(total_pages);
    let page = index + 1;
    let extension = format.extension();
    let stem = stem.trim();
    if stem.is_empty() {
        format!("{page:0width$}.{extension}")
    } else {
        format!("{page:0width$}_{stem}.{extension}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub format: Format,
    pub dpi: f32,
    pub quality: u8,
}

impl Settings {
    pub fn dimensions(self, size: PageSize) -> Result<(u32, u32), String> {
        if !self.dpi.is_finite()
            || !(36.0..=600.0).contains(&self.dpi)
            || !(1..=100).contains(&self.quality)
            || !size.width.is_finite()
            || !size.height.is_finite()
            || size.width <= 0.0
            || size.height <= 0.0
        {
            return Err(crate::i18n::pick(
                "图片尺寸或质量无效",
                "Invalid image dimensions or quality",
            )
            .into());
        }
        let dimensions = page_pixels(size, self.dpi / 72.0);
        if dimensions.0 > 16384
            || dimensions.1 > 16384
            || u64::from(dimensions.0) * u64::from(dimensions.1) > 48_000_000
        {
            return Err(crate::i18n::pick(
                "单页图片超过 4800 万像素或 16384 像素边长，请降低倍率",
                "Page image exceeds 48 MP or 16,384 px side limit; please lower the scale",
            )
            .into());
        }
        Ok(dimensions)
    }
}

fn image_dpi(
    path: &Path,
    format: image::ImageFormat,
    decoder: &mut dyn image::ImageDecoder,
) -> Option<(f32, f32)> {
    use image::ImageFormat;
    use std::io::{BufReader, Read};
    let file = || fs::File::open(path).ok().map(BufReader::new);
    if format == ImageFormat::Tiff {
        use tiff::{
            decoder::{Decoder, ifd::Value},
            tags::Tag,
        };
        let mut tiff = Decoder::new(file()?).ok()?;
        let unit = match tiff
            .get_tag_unsigned::<u16>(Tag::ResolutionUnit)
            .unwrap_or(2)
        {
            2 => 1.0,
            3 => 2.54,
            _ => return None,
        };
        let mut resolution = |tag| match tiff.get_tag(tag).ok()? {
            Value::Rational(n, d) if d > 0 => Some(n as f32 / d as f32 * unit),
            _ => None,
        };
        return Some((resolution(Tag::XResolution)?, resolution(Tag::YResolution)?));
    }
    if let Some(raw) = decoder.exif_metadata().ok().flatten()
        && let Ok(exif) = exif::Reader::new().read_raw(raw)
    {
        let field = |tag| exif.get_field(tag, exif::In::PRIMARY).map(|f| &f.value);
        let unit = field(exif::Tag::ResolutionUnit)
            .and_then(|v| v.get_uint(0))
            .unwrap_or(2);
        if let (Some(exif::Value::Rational(x)), Some(exif::Value::Rational(y))) =
            (field(exif::Tag::XResolution), field(exif::Tag::YResolution))
            && matches!(unit, 2 | 3)
            && !x.is_empty()
            && !y.is_empty()
        {
            let factor = if unit == 3 { 2.54 } else { 1.0 };
            return Some((x[0].to_f32() * factor, y[0].to_f32() * factor));
        }
    }
    match format {
        ImageFormat::Png => {
            let reader = png::Decoder::new(file()?).read_info().ok()?;
            let d = reader.info().pixel_dims?;
            (d.unit == png::Unit::Meter).then_some((d.xppu as f32 * 0.0254, d.yppu as f32 * 0.0254))
        }
        ImageFormat::Jpeg => {
            let mut header = [0; 18];
            file()?.read_exact(&mut header).ok()?;
            if header[..4] != [255, 216, 255, 224] || &header[6..11] != b"JFIF\0" {
                return None;
            }
            let factor = match header[13] {
                1 => 1.0,
                2 => 2.54,
                _ => return None,
            };
            Some((
                u16::from_be_bytes([header[14], header[15]]) as f32 * factor,
                u16::from_be_bytes([header[16], header[17]]) as f32 * factor,
            ))
        }
        ImageFormat::Bmp => {
            let mut h = [0; 46];
            file()?.read_exact(&mut h).ok()?;
            if u32::from_le_bytes(h[14..18].try_into().ok()?) < 40 {
                return None;
            }
            Some((
                i32::from_le_bytes(h[38..42].try_into().ok()?) as f32 * 0.0254,
                i32::from_le_bytes(h[42..46].try_into().ok()?) as f32 * 0.0254,
            ))
        }
        _ => None,
    }
}

// The image crate reports CMYK as RGB after conversion. Inspect the encoded
// components before handing the original stream to PDFium instead.
fn compatible_jpeg(bytes: &[u8], dimensions: (u32, u32)) -> bool {
    use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace};
    let options = zune_jpeg::zune_core::options::DecoderOptions::default()
        .set_max_width(65_500)
        .set_max_height(65_500);
    let mut header = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    header.decode_headers().is_ok()
        && header.dimensions() == Some((dimensions.0 as usize, dimensions.1 as usize))
        && matches!(
            header.input_colorspace(),
            Some(ColorSpace::YCbCr | ColorSpace::Luma)
        )
        && header.icc_profile().is_none()
        && bytes.ends_with(&[0xff, 0xd9])
}

// PDFium requires four-byte row alignment. Reuse the decoder's allocation
// whenever possible and flatten transparency over the same white paper as export.
fn opaque_bitmap(image: image::DynamicImage) -> (PdfBitmapFormat, Vec<u8>) {
    match image {
        image::DynamicImage::ImageRgb8(rgb) if rgb.width().is_multiple_of(4) => {
            let mut bytes = rgb.into_raw();
            for pixel in bytes.as_chunks_mut::<3>().0 {
                pixel.swap(0, 2);
            }
            (PdfBitmapFormat::BGR, bytes)
        }
        image => {
            let mut bytes = image.into_rgba8().into_raw();
            for pixel in bytes.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
                let alpha = u32::from(pixel[3]);
                if alpha < 255 {
                    for channel in &mut pixel[..3] {
                        *channel =
                            ((u32::from(*channel) * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
                    }
                    pixel[3] = 255;
                }
            }
            (PdfBitmapFormat::BGRx, bytes)
        }
    }
}

pub fn append_image_file(document: &mut PdfDocument, path: &Path) -> Result<(), String> {
    use image::ImageDecoder;
    let mut reader = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let format = reader.format();
    let jpeg = format == Some(image::ImageFormat::Jpeg);
    // The JPEG decoder reads the compressed stream before reporting dimensions.
    let jpeg_len = if jpeg {
        let len = fs::metadata(path).map_err(|e| e.to_string())?.len();
        large::check_jpeg(0, 0, len)?;
        len
    } else {
        0
    };
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(large::BUDGET / 2);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| match crate::i18n::current() {
            crate::i18n::Language::Zh => format!("无法读取图片：{e}"),
            crate::i18n::Language::En => format!("Could not read image: {e}"),
        })?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let (width, height) = decoder.dimensions();
    let tiled = large::tiled(width, height);
    let inline = jpeg && (tiled || orientation == image::metadata::Orientation::NoTransforms);
    if inline {
        large::check_jpeg(width, height, jpeg_len)?;
    }
    let (x_dpi, y_dpi) = format
        .and_then(|fmt| image_dpi(path, fmt, &mut decoder))
        .filter(|(x, y)| (10.0..=9600.0).contains(x) && (10.0..=9600.0).contains(y))
        .unwrap_or((72.0, 72.0));
    let mut points = (width as f32 * 72.0 / x_dpi, height as f32 * 72.0 / y_dpi);
    if orientation.to_exif() >= 5 {
        std::mem::swap(&mut points.0, &mut points.1);
    }
    let compressed = if inline {
        let bytes = fs::read(path).map_err(|e| e.to_string())?;
        if compatible_jpeg(&bytes, (width, height)) {
            PdfPageImageObject::new_from_jpeg_reader(document, Cursor::new(bytes)).ok()
        } else {
            None
        }
    } else {
        None
    };
    if compressed.is_none() && tiled {
        return large::append(
            document,
            path,
            decoder,
            orientation,
            points,
            format == Some(image::ImageFormat::Png),
        );
    }
    let transform = if compressed.is_some() {
        orientation
    } else {
        image::metadata::Orientation::NoTransforms
    };
    let mut bitmap_bytes;
    let mut object = if let Some(object) = compressed {
        drop(decoder);
        object
    } else {
        let mut image = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
        image.apply_orientation(orientation);
        let (width, height) = (image.width(), image.height());
        let format;
        (format, bitmap_bytes) = opaque_bitmap(image);
        let bitmap =
            PdfBitmap::from_bytes(width as Pixels, height as Pixels, format, &mut bitmap_bytes)
                .map_err(|e| e.to_string())?;
        let mut object = PdfPageImageObject::new(document).map_err(|e| e.to_string())?;
        object.set_bitmap(&bitmap).map_err(|e| e.to_string())?;
        object
    };
    // PDF coordinates start at the bottom left. Apply EXIF to the unit
    // square without rotating a full-size JPEG in memory.
    use image::metadata::Orientation::*;
    let (w, h) = points;
    match transform {
        NoTransforms => object.scale(w, h),
        FlipHorizontal => object.transform(-w, 0., 0., h, w, 0.),
        Rotate180 => object.transform(-w, 0., 0., -h, w, h),
        FlipVertical => object.transform(w, 0., 0., -h, 0., h),
        Rotate90FlipH => object.transform(0., -h, -w, 0., w, h),
        Rotate90 => object.transform(0., -h, w, 0., 0., h),
        Rotate270FlipH => object.transform(0., h, w, 0., 0., 0.),
        Rotate270 => object.transform(0., h, -w, 0., w, 0.),
    }
    .map_err(|e| e.to_string())?;
    let mut page = document
        .pages_mut()
        .create_page_at_end(PdfPagePaperSize::Custom(
            PdfPoints::new(points.0),
            PdfPoints::new(points.1),
        ))
        .map_err(|e| e.to_string())?;
    page.objects_mut()
        .add_image_object(object)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn render(
    document: &PdfDocument,
    page: u32,
    size: PageSize,
    settings: Settings,
) -> Result<RgbImage, String> {
    let (width, height) = settings.dimensions(size)?;
    let page = document
        .pages()
        .get(page as PdfPageIndex)
        .map_err(|e| e.to_string())?;
    let bitmap = page
        .render_with_config(
            &PdfRenderConfig::new()
                .set_fixed_size(width as Pixels, height as Pixels)
                .set_clear_color(PdfColor::WHITE)
                .render_annotations(true),
        )
        .map_err(|e| e.to_string())?;
    // Render over white before converting to RGB; transparent pages stay white.
    let rgba = bitmap.as_rgba_bytes();
    let rgb = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    RgbImage::from_raw(width, height, rgb)
        .ok_or_else(|| crate::i18n::pick("无法读取页面图像", "Could not read page image").into())
}

pub fn jpeg(image: &RgbImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
        .encode(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

pub enum Output<'p> {
    Images(Images),
    Pdf(PdfDocument<'p>),
}

pub struct Images {
    stage: PathBuf,
    files: Vec<PathBuf>,
}

impl Drop for Images {
    fn drop(&mut self) {
        for file in &self.files {
            let _ = fs::remove_file(file);
        }
        let _ = fs::remove_dir(&self.stage);
    }
}

impl<'p> Output<'p> {
    pub fn new(pdfium: &'p Pdfium, dest: &Path, format: Format) -> Result<Self, String> {
        if format == Format::Pdf {
            return pdfium
                .create_new_pdf()
                .map(Self::Pdf)
                .map_err(|e| e.to_string());
        }
        if dest.exists() && !dest.is_dir() {
            return Err(crate::i18n::pick(
                "目标位置存在同名文件，无法创建导出文件夹",
                "A file already exists at the export folder path",
            )
            .into());
        }
        static SEQUENCE: AtomicU64 = AtomicU64::new(1);
        let parent = dest
            .parent()
            .ok_or_else(|| crate::i18n::pick("无效的导出目录", "Invalid export directory"))?;
        for _ in 0..32 {
            let stage = parent.join(format!(
                ".folio-flow-images-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&stage) {
                Ok(()) => {
                    return Ok(Self::Images(Images {
                        stage,
                        files: Vec::new(),
                    }));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        Err(crate::i18n::pick(
            "无法创建导出临时目录",
            "Could not create temporary export folder",
        )
        .into())
    }

    pub fn add(
        &mut self,
        stem: &str,
        index: u32,
        total_pages: u32,
        size: PageSize,
        image: &RgbImage,
        settings: Settings,
    ) -> Result<(), String> {
        match self {
            Self::Images(output) => {
                let path =
                    output
                        .stage
                        .join(page_filename(stem, index, total_pages, settings.format));
                output.files.push(path.clone());
                let mut file = fs::File::create(&path).map_err(|e| e.to_string())?;
                if settings.format == Format::Png {
                    image::codecs::png::PngEncoder::new(&mut file)
                        .write_image(
                            image.as_raw(),
                            image.width(),
                            image.height(),
                            image::ExtendedColorType::Rgb8,
                        )
                        .map_err(|e| e.to_string())?;
                } else {
                    use std::io::Write;
                    file.write_all(&jpeg(image, settings.quality)?)
                        .map_err(|e| e.to_string())?;
                }
            }
            Self::Pdf(document) => {
                let mut object = PdfPageImageObject::new_from_jpeg_reader(
                    document,
                    Cursor::new(jpeg(image, settings.quality)?),
                )
                .map_err(|e| e.to_string())?;
                object
                    .scale(size.width, size.height)
                    .map_err(|e| e.to_string())?;
                let mut page = document
                    .pages_mut()
                    .create_page_at_end(PdfPagePaperSize::Custom(
                        PdfPoints::new(size.width),
                        PdfPoints::new(size.height),
                    ))
                    .map_err(|e| e.to_string())?;
                page.objects_mut()
                    .add_image_object(object)
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    pub fn publish_images(&mut self, dest: &Path) -> Result<(), String> {
        let Self::Images(output) = self else {
            return Err(crate::i18n::pick("导出类型无效", "Invalid export type").into());
        };
        if !dest.exists() {
            fs::rename(&output.stage, dest).map_err(|e| e.to_string())?;
            output.files.clear();
            return Ok(());
        }
        if !dest.is_dir() {
            return Err(crate::i18n::pick(
                "目标位置存在同名文件，未覆盖已有文件",
                "A file already exists at the export folder path; existing files were not overwritten",
            )
            .into());
        }
        for src in std::mem::take(&mut output.files) {
            let Some(name) = src.file_name() else {
                continue;
            };
            let target = dest.join(name);
            fs::rename(&src, &target).map_err(|e| e.to_string())?;
        }
        let _ = fs::remove_dir(&output.stage);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bitmap_channels_and_alpha_match_white_paper_compositing() {
        for width in [3, 4] {
            let image = RgbImage::from_pixel(width, 2, image::Rgb([8, 17, 240]));
            let (format, bytes) = opaque_bitmap(image.into());
            let pixel: &[u8] = match format {
                PdfBitmapFormat::BGR => &[240, 17, 8],
                PdfBitmapFormat::BGRx => &[240, 17, 8, 255],
                _ => panic!("expected opaque bitmap"),
            };
            assert_eq!(bytes, pixel.repeat(width as usize * 2));
        }
        let image = image::RgbaImage::from_fn(256, 1, |x, _| image::Rgba([7, 125, 247, x as u8]));
        let (_, bytes) = opaque_bitmap(image.into());
        for (a, pixel) in bytes.as_chunks::<4>().0.iter().enumerate() {
            let blend = |c: usize| (255 - ((255 - c) * a + 127) / 255) as u8;
            assert_eq!(*pixel, [blend(247), blend(125), blend(7), 255]);
        }
    }

    #[test]
    fn jpeg_fast_path_skips_profiles_and_incomplete_streams() {
        let mut bytes = jpeg(&RgbImage::new(32, 16), 85).unwrap();
        assert!(compatible_jpeg(&bytes, (32, 16)));
        assert!(!compatible_jpeg(&bytes[..bytes.len() - 2], (32, 16)));
        let profile = b"\xff\xe2\x00\x14ICC_PROFILE\0\x01\x01test";
        bytes.splice(2..2, profile.iter().copied());
        assert!(!compatible_jpeg(&bytes, (32, 16)));
    }

    #[test]
    fn dimensions_use_72_dpi_and_reject_oversized_pages() {
        let size = PageSize {
            width: 600.0,
            height: 800.0,
        };
        for factor in [1.0, 1.5, 2.0, 3.0] {
            let settings = Settings {
                format: Format::Png,
                dpi: 72.0 * factor,
                quality: 85,
            };
            assert_eq!(
                settings.dimensions(size).unwrap(),
                ((600.0 * factor) as u32, (800.0 * factor) as u32)
            );
        }
        let settings = Settings {
            format: Format::Pdf,
            dpi: 216.0,
            quality: 75,
        };
        assert!(
            settings
                .dimensions(PageSize {
                    width: 10000.0,
                    height: 10000.0
                })
                .is_err()
        );
        assert!(
            Settings {
                dpi: f32::NAN,
                ..settings
            }
            .dimensions(size)
            .is_err()
        );
    }

    #[test]
    fn export_folder_and_page_filenames_follow_dynamic_digit_width() {
        assert_eq!(export_folder_name("报告", Format::Jpg), "报告_JPG");
        assert_eq!(export_folder_name("report", Format::Png), "report_PNG");

        assert_eq!(page_number_width(1), 2);
        assert_eq!(page_number_width(9), 2);
        assert_eq!(page_number_width(99), 2);
        assert_eq!(page_number_width(100), 3);
        assert_eq!(page_number_width(999), 3);
        assert_eq!(page_number_width(1000), 4);
        assert_eq!(page_number_width(9999), 4);
        assert_eq!(page_number_width(10000), 5);

        assert_eq!(page_filename("年报", 0, 12, Format::Jpg), "01_年报.jpg");
        assert_eq!(page_filename("年报", 98, 99, Format::Png), "99_年报.png");
        assert_eq!(page_filename("book", 0, 100, Format::Png), "001_book.png");
        assert_eq!(
            page_filename("manual", 999, 1000, Format::Jpg),
            "1000_manual.jpg"
        );
    }
}
