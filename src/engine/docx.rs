//! Word (.docx) to PDF. The result is an in-memory PDF, same as an opened image:
//! closing an unedited document drops it, and edits must be saved as a new PDF.

use std::path::Path;

pub fn pdf_bytes(docx: &[u8]) -> Result<Vec<u8>, String> {
    dxpdf::convert(docx).map_err(|error| {
        format!(
            "{}{error}",
            crate::i18n::pick(
                "无法转换 Word 文档：",
                "Could not convert the Word document: "
            )
        )
    })
}

pub fn read_pdf_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(path).map_err(|error| {
        format!(
            "{}{error}",
            crate::i18n::pick("无法读取 Word 文档：", "Could not read the Word document: ")
        )
    })?;
    pdf_bytes(&bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn converts_a_minimal_docx_into_a_pdf() {
        let pdf =
            super::pdf_bytes(include_bytes!("../../fixtures/hello.docx")).expect("docx converts");
        assert!(pdf.starts_with(b"%PDF"), "output is not a PDF");
    }
}
