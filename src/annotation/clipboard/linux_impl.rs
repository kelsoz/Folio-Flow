use super::ClipboardContent;
use crate::annotation::image_store::encode_dynamic_image;
use image::{DynamicImage, RgbaImage};

pub(super) fn read() -> Option<ClipboardContent> {
    // arboard prefers Wayland data-control, with X11 support as well. Only
    // request image data here; clipboard paths and text are not interpreted.
    let mut clipboard = arboard::Clipboard::new().ok()?;
    from_rgba(clipboard.get_image().ok()?)
}

fn from_rgba(data: arboard::ImageData<'_>) -> Option<ClipboardContent> {
    let width = u32::try_from(data.width).ok()?;
    let height = u32::try_from(data.height).ok()?;
    let len = data.width.checked_mul(data.height)?.checked_mul(4)?;
    if width == 0 || height == 0 || data.bytes.len() != len {
        return None;
    }
    let rgba = RgbaImage::from_raw(width, height, data.bytes.into_owned())?;
    let (width, height, png) = encode_dynamic_image(DynamicImage::ImageRgba8(rgba)).ok()?;
    Some(ClipboardContent::Image { width, height, png })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_payload_keeps_dimensions_and_alpha() {
        let pixels = [255, 0, 0, 127, 0, 0, 255, 255];
        let Some(ClipboardContent::Image { width, height, png }) = from_rgba(arboard::ImageData {
            width: 2,
            height: 1,
            bytes: pixels.as_slice().into(),
        }) else {
            panic!("valid clipboard pixels did not produce an image");
        };
        assert_eq!((width, height), (2, 1));
        let decoded = image::load_from_memory(png.as_slice())
            .unwrap()
            .into_rgba8();
        assert_eq!(decoded.as_raw().as_slice(), &pixels);
    }

    #[test]
    fn malformed_pixel_buffer_does_not_create_an_annotation() {
        assert!(
            from_rgba(arboard::ImageData {
                width: 2,
                height: 2,
                bytes: (&[0; 4][..]).into(),
            })
            .is_none()
        );
    }

    #[test]
    fn oversized_image_uses_the_existing_storage_limit() {
        let Some(ClipboardContent::Image { width, height, .. }) = from_rgba(arboard::ImageData {
            width: 4096,
            height: 2,
            bytes: vec![0; 4096 * 2 * 4].into(),
        }) else {
            panic!("valid large clipboard pixels did not produce an image");
        };
        assert_eq!((width, height), (2048, 1));
    }
}
