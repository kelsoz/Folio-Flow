//! A separate printable report, in the selected source-page order.
use crate::annotation::model::Shape;
use crate::annotation::rasterize::AnnotationExportSnapshot;
use crate::i18n::Language;
use pdfium_render::prelude::*;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct Summary {
    pub pages: Vec<u32>,
    pub name: String,
    pub lang: Language,
}

impl Summary {
    fn collect(
        &self,
        bytes: Vec<u8>,
        annotations: &AnnotationExportSnapshot,
        cancel: &AtomicBool,
        mut progress: impl FnMut(u32),
    ) -> Result<String, String> {
        let mut guard = super::super::exclusive();
        let pdfium = super::super::pdfium().as_ref().map_err(Clone::clone)?;
        let doc = pdfium
            .load_pdf_from_byte_vec(bytes, None)
            .map_err(|e| e.to_string())?;
        let mut body = String::new();
        let mut count = 0;
        for (done, &index) in self.pages.iter().enumerate() {
            if cancel.load(Ordering::Acquire) {
                return Err(self.lang.pick("已取消。", "Cancelled.").to_string());
            }
            let mut page_notes = Vec::new();
            let page = doc.pages().get(index as i32).map_err(|e| e.to_string())?;
            for annotation in page.annotations().iter() {
                if annotation.is_hidden()
                    || !annotation.is_markup_annotation()
                    || matches!(
                        annotation.annotation_type(),
                        PdfPageAnnotationType::Popup | PdfPageAnnotationType::Link
                    )
                {
                    continue;
                }
                if let Some(content) = annotation.contents().filter(|s| !s.trim().is_empty()) {
                    let author = annotation
                        .creator()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "PDF".into());
                    page_notes.push((author, content));
                }
            }
            drop(page);
            if let Some(list) = annotations.page_visible(index) {
                for annotation in list {
                    let (kind, content) = match &annotation.shape {
                        Shape::Text { content, .. } => (self.lang.pick("文字", "Text"), content),
                        Shape::Bubble { content, .. } => {
                            (self.lang.pick("气泡", "Callout"), content)
                        }
                        _ => continue,
                    };
                    if !content.trim().is_empty() {
                        page_notes.push((kind.to_string(), content.clone()));
                    }
                }
            }
            if !page_notes.is_empty() {
                let page = index + 1;
                let header = match self.lang {
                    Language::Zh => format!("第 {page} 页"),
                    Language::En => format!("Page {page}"),
                };
                let _ = writeln!(body, "\n{header}");
                for (author, note) in page_notes {
                    count += 1;
                    let note = note.trim().replace("\r\n", "\n").replace('\r', "\n");
                    let _ = writeln!(body, "{count}.  {author}   —   {note}");
                }
            }
            drop(guard);
            progress(done as u32 + 1);
            guard = super::super::exclusive();
        }
        drop(doc);
        drop(guard);
        if count == 0 {
            return Err(self
                .lang
                .pick(
                    "所选页面没有可汇总的文字注释。",
                    "No text comments on the selected pages.",
                )
                .to_string());
        }
        let title = match self.lang {
            Language::Zh => format!("注释小结    ·    共 {count} 条"),
            Language::En => format!("Comment summary    ·    {count} comments"),
        };
        Ok(format!("{title}\n{}\n{body}", self.name))
    }

    pub(super) fn generate(
        &self,
        bytes: Vec<u8>,
        annotations: &AnnotationExportSnapshot,
        cancel: &AtomicBool,
        progress: impl FnMut(u32),
    ) -> Result<Vec<u8>, String> {
        let body = self.collect(bytes, annotations, cancel, progress)?;
        // Reuse the application's local Unicode-aware document renderer. The
        // intermediate package exists in memory only and escapes XML content.
        let mut report = rwml::Document::try_new().map_err(|e| e.to_string())?;
        report
            .insert_body_paragraph(0, &body)
            .map_err(|e| e.to_string())?;
        crate::engine::docx::pdf_bytes(&report.save().map_err(|e| e.to_string())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::geometry::NormPoint;
    use crate::annotation::model::{Annotation, AnnotationId, AnnotationStyle, TextKind};
    use crate::engine::tests::geometry_fixture_path;

    #[test]
    fn selected_notes_round_trip_as_a_printable_unicode_pdf_and_hidden_notes_are_excluded() {
        let bytes = std::fs::read(geometry_fixture_path()).unwrap();
        let summary = Summary {
            name: "设计方案.pdf".into(),
            pages: vec![1, 0],
            lang: Language::Zh,
        };
        let note = |text: &str| Annotation {
            id: AnnotationId(1),
            style: AnnotationStyle::default_text(),
            rotation: 0.0,
            shape: Shape::Text {
                anchor: NormPoint::new(0.1, 0.2),
                kind: TextKind::Point,
                content: text.into(),
            },
        };
        let mut annotations = AnnotationExportSnapshot {
            visible: true,
            pages: [
                (0, vec![note("Second & <review>")]),
                (1, vec![note("First 复核")]),
                (2, vec![note("Excluded")]),
            ]
            .into(),
        };
        let cancel = AtomicBool::new(false);
        let report = summary
            .generate(bytes.clone(), &annotations, &cancel, |_| {})
            .unwrap();
        if let Some(dir) = std::env::var_os("FOLIO_LAYOUT_TEST_OUTPUT") {
            std::fs::write(std::path::PathBuf::from(dir).join("summary.pdf"), &report).unwrap();
        }
        {
            let _guard = crate::engine::worker::exclusive();
            let pdf = crate::engine::shared_pdfium()
                .load_pdf_from_byte_vec(report, None)
                .unwrap();
            let page = pdf.pages().first().unwrap();
            let text = page.text().unwrap().all();
            assert!(
                text.contains("First") && text.contains("Second") && !text.contains("Excluded"),
                "{text}"
            );
            assert!(text.find("First") < text.find("Second"));
        }
        annotations.pages.insert(
            0,
            (1..=170)
                .map(|i| note(&format!("Review item {i:03} 复核")))
                .collect(),
        );
        let report = summary
            .generate(bytes.clone(), &annotations, &cancel, |_| {})
            .unwrap();
        if let Some(dir) = std::env::var_os("FOLIO_LAYOUT_TEST_OUTPUT") {
            std::fs::write(
                std::path::PathBuf::from(dir).join("summary-long.pdf"),
                &report,
            )
            .unwrap();
        }
        {
            let _guard = crate::engine::worker::exclusive();
            let pdf = crate::engine::shared_pdfium()
                .load_pdf_from_byte_vec(report, None)
                .unwrap();
            assert!(pdf.pages().len() > 1, "long summaries must paginate");
            let all = pdf
                .pages()
                .iter()
                .map(|page| page.text().unwrap().all())
                .collect::<String>();
            assert_eq!(all.matches("Review item").count(), 170);
            assert!(all.contains("Review item 170"));
        }
        annotations.visible = false;
        assert!(
            summary
                .generate(bytes, &annotations, &cancel, |_| {})
                .is_err()
        );
    }
}
