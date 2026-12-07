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
pub fn is_docx(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("docx"))
}
/// Word 97–2003 binary (`.doc`). The extension check is exact, so `.docx` does not match.
pub fn is_doc(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("doc"))
}
/// Either Word package: OOXML `.docx` or legacy `.doc`.
pub fn is_word(path: &Path) -> bool {
    is_docx(path) || is_doc(path)
}
/// A source that is shown as a generated PDF and must be saved as a new PDF.
pub fn is_derived(path: &Path) -> bool {
    is_image(path) || is_word(path)
}
pub fn supported(path: &Path) -> bool {
    is_pdf(path) || is_derived(path)
}
