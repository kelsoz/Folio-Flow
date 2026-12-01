use std::path::Path;

pub const IMAGES: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff"];

pub fn is_image(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| IMAGES.iter().any(|v| ext.eq_ignore_ascii_case(v)))
}
pub fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}
pub fn supported(path: &Path) -> bool {
    is_pdf(path) || is_image(path)
}
