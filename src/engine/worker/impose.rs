//! Save one PDF page per printed side, with no dependency on a virtual printer.
//! Use form XObjects for ordinary pages so text and paths remain scalable.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use pdfium_render::prelude::*;

use crate::annotation::pdf_sync::apply_annotations_to_document;
use crate::annotation::rasterize::{AnnotationExportSnapshot, STAMP_DPI};
use crate::engine::print::layout::{Appearance, Plan, Rect, Side};
use crate::engine::print::preview::Request;
use crate::engine::{Engine, PageSize, raster};
use crate::i18n::pick;

use super::document::{publish_save, same_file, stage_save};

mod summary;
pub(crate) use summary::Summary;

#[cfg(test)]
mod tests;

pub(crate) struct Output {
    pub plan: Arc<Plan>,
    pub appearance: Appearance,
    pub annotations: Arc<AnnotationExportSnapshot>,
    pub engine: Engine,
    pub doc: u64,
    pub protected: Vec<PathBuf>,
}

/// Serialize the current document state without touching the session.
fn snapshot(engine: &Engine, doc: u64) -> Result<Vec<u8>, String> {
    let (reply, receive) = std::sync::mpsc::channel();
    engine.with_queue(move |queue| {
        if queue.doc == doc && !queue.close && !queue.shutdown && queue.open.is_none() {
            queue.jobs.push_back(crate::engine::Job::Snapshot { doc, reply });
        }
    });
    receive.recv().map_err(|_| {
        pick(
            "标签页已关闭或文档已更改。",
            "The tab closed or the document changed.",
        )
    })?
}

impl Output {
    pub fn write(
        &self,
        path: &Path,
        cancel: &AtomicBool,
        summary: Option<&Summary>,
        mut progress: impl FnMut(u32),
    ) -> Result<(), String> {
        if !crate::formats::is_pdf(path)
            || self.protected.iter().any(|source| {
                same_file(source, path)
                    || crate::instance::normalize_document_key(source)
                        == crate::instance::normalize_document_key(path)
            })
        {
            return Err(pick(
                "请选择新的 PDF 文件，不能覆盖打开的文档。",
                "Choose a new PDF path to preserve open documents.",
            )
            .to_owned());
        }
        let check = || {
            if cancel.load(Ordering::Acquire) {
                Err(pick("已取消。", "Cancelled.").to_owned())
            } else {
                Ok(())
            }
        };
        check()?;
        let bytes = snapshot(&self.engine, self.doc)?;
        if let Some(summary) = summary {
            let pdf = summary.generate(bytes, &self.annotations, cancel, progress)?;
            check()?;
            return super::document::atomic_write(path, &pdf).map_err(|err| err.to_string());
        }
        let mut guard = super::exclusive();
        let pdfium = super::pdfium().as_ref().map_err(Clone::clone)?;
        let mut source = pdfium
            .load_pdf_from_byte_vec(bytes, None)
            .map_err(|e| e.to_string())?;
        let mut output = raster::Output::new(pdfium, path, raster::Format::Pdf)?;
        let rasterize = self.appearance.grayscale
            || self.appearance.save_ink
            || self.appearance.image_dpi.is_some();
        if !rasterize && self.appearance.annotations && self.annotations.has_visible_annotations() {
            apply_annotations_to_document(&mut source, &self.annotations, STAMP_DPI)?;
        }
        for index in 0..self.plan.count {
            check()?;
            let side = self.plan.side(index).expect("valid plan side");
            if rasterize {
                let dpi = f32::from(self.appearance.image_dpi.unwrap_or(300));
                let bitmap = Request {
                    doc: self.doc,
                    side: side.clone(),
                    appearance: self.appearance,
                    annotations: self.annotations.clone(),
                }
                .render_at(&source, dpi / 72.0)?;
                let mut pixels = bitmap.rgba;
                for i in 0..(bitmap.width * bitmap.height) as usize {
                    pixels.copy_within(i * 4..i * 4 + 3, i * 3);
                }
                pixels.truncate((bitmap.width * bitmap.height * 3) as usize);
                let image = image::RgbImage::from_raw(bitmap.width, bitmap.height, pixels)
                    .expect("RGB buffer");
                output.add(
                    "",
                    index,
                    self.plan.count,
                    PageSize {
                        width: side.paper.width,
                        height: side.paper.height,
                    },
                    &image,
                    raster::Settings {
                        format: raster::Format::Pdf,
                        dpi,
                        quality: 95,
                    },
                )?;
                if let raster::Output::Pdf(document) = &mut output {
                    add_label(document, &side).map_err(|e| e.to_string())?;
                }
            } else if let raster::Output::Pdf(document) = &mut output {
                append_vector(&mut source, document, &side, self.appearance.annotations)
                    .map_err(|e| e.to_string())?;
            }
            // Keep the reader responsive between printed sides. Never return
            // or destroy either PDF document outside the process-wide lock.
            drop(guard);
            progress(index + 1);
            guard = super::exclusive();
        }
        check()?;
        let raster::Output::Pdf(document) = &output else {
            unreachable!()
        };
        let temp = stage_save(document, path)?;
        drop(output);
        drop(source);
        drop(guard);
        check()
            .and_then(|_| publish_save(&temp, path))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&temp);
            })?;
        Ok(())
    }
}

fn page_rect(rect: Rect, height: f32) -> PdfRect {
    PdfRect::new_from_values(
        height - rect.bottom(),
        rect.x,
        height - rect.y,
        rect.right(),
    )
}

fn add_label(document: &mut PdfDocument<'_>, side: &Side) -> Result<(), PdfiumError> {
    if let Some(label) = &side.label {
        let font = document.fonts_mut().helvetica();
        let area = side.paper.printable;
        let mut page = document.pages_mut().last()?;
        page.objects_mut().create_text_object(
            PdfPoints::new(area.x),
            PdfPoints::new(side.paper.height - area.y - 10.0),
            label,
            font,
            PdfPoints::new(9.0),
        )?;
        page.regenerate_content()?;
    }
    Ok(())
}

fn append_vector<'p>(
    source: &mut PdfDocument<'p>,
    output: &mut PdfDocument<'p>,
    side: &Side,
    annotations: bool,
) -> Result<(), PdfiumError> {
    let paper = side.paper;
    let mut objects = Vec::with_capacity(side.items.len());
    for item in &side.items {
        let mut original = source.pages_mut().get(item.page as i32)?;
        if annotations && !original.annotations().is_empty() {
            original.flatten()?;
            // PDFium reloads the page handle on flatten. Reopen by index so
            // the binding can locate the new handle when making a form.
            drop(original);
            original = source.pages_mut().get(item.page as i32)?;
        }
        let mut object = original
            .objects_mut()
            .copy_into_x_object_form_object(output)?;
        let bounds = item.bounds;
        let factor = if item.rotate {
            bounds.height
        } else {
            bounds.width
        } / original.width().value;
        if item.rotate {
            object.transform(0.0, -factor, factor, 0.0, bounds.x, paper.height - bounds.y)?;
        } else {
            object.transform(
                factor,
                0.0,
                0.0,
                factor,
                bounds.x,
                paper.height - bounds.bottom(),
            )?;
        }
        objects.push(object);
    }
    let mut page = output
        .pages_mut()
        .create_page_at_end(PdfPagePaperSize::Custom(
            PdfPoints::new(paper.width),
            PdfPoints::new(paper.height),
        ))?;
    page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
    for object in objects {
        page.objects_mut().add_object(object)?;
    }
    page.regenerate_content()?;
    // Only a one-up side can extend past its cell (poster or actual size).
    if let [item] = side.items.as_slice() {
        let b = item.bounds;
        let c = item.clip;
        if b.x < c.x || b.y < c.y || b.right() > c.right() || b.bottom() > c.bottom() {
            page.apply_matrix_with_clip(PdfMatrix::identity(), page_rect(c, paper.height))?;
            drop(page);
            page = output.pages_mut().last()?;
        }
    }
    for rect in side.decorations() {
        page.objects_mut().create_path_object_rect(
            page_rect(rect, paper.height),
            None,
            None,
            Some(PdfColor::BLACK),
        )?;
    }
    if !side.marks.is_empty() || side.items.iter().any(|item| item.border) {
        page.regenerate_content()?;
    }
    drop(page);
    add_label(output, side)?;
    Ok(())
}
