//! Merge a window's PDF tabs without changing their sessions or save points.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use crate::annotation::model::AnnotationId;
use crate::annotation::pdf_sync::{LoadedDocumentAnnotations, extract_and_strip_annotations};
use crate::annotation::rasterize::AnnotationExportSnapshot;
use crate::engine::{Engine, Job};
use crate::i18n::pick;

/// The editor takes ownership of the clean PDF and its editable layers.
/// Nothing is serialized to disk until the user chooses Save.
pub struct Merged {
    pub bytes: Vec<u8>,
    pub pages: u32,
    pub layers: LoadedDocumentAnnotations,
}

#[cfg(test)]
mod tests;

pub(crate) struct Input {
    pub path: PathBuf,
    /// Unvisited background tabs have a path but no PDFium session.
    pub live: Option<(Engine, u64, AnnotationExportSnapshot)>,
}

pub(super) fn snapshot(engine: &Engine, doc: u64) -> Result<Vec<u8>, String> {
    let (reply, receive) = mpsc::channel();
    engine.with_queue(move |queue| {
        if queue.doc == doc && !queue.close && !queue.shutdown && queue.open.is_none() {
            queue.jobs.push_back(Job::Snapshot { doc, reply });
        }
    });
    receive.recv().map_err(|_| {
        pick(
            "标签页已关闭或文档已更改。",
            "The tab closed or the document changed.",
        )
    })?
}

/// A single output attachment must index every Folio layer. Page import alone
/// would leave uneditable stamps and colliding IDs from different documents.
fn append_layers(
    output: &mut AnnotationExportSnapshot,
    source: AnnotationExportSnapshot,
    offset: u32,
    next_id: &mut u64,
) {
    if source.has_any_annotations() {
        // Visibility is document-wide. Never expose a previously hidden layer.
        output.visible &= source.visible;
        for (page, mut list) in source.pages {
            for annotation in &mut list {
                annotation.id = AnnotationId(*next_id);
                *next_id += 1;
            }
            output.pages.insert(page + offset, list);
        }
    }
}

pub(crate) fn combine(
    inputs: Vec<Input>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize),
) -> Result<Merged, String> {
    if inputs.len() < 2 {
        return Err(pick(
            "请选择至少两个 PDF 文档。",
            "Select at least two PDF documents.",
        )
        .into());
    }

    let check = || {
        if cancel.load(Ordering::Acquire) {
            Err(pick("已取消合并。", "Merge cancelled.").to_owned())
        } else {
            Ok(())
        }
    };
    let mut lock = super::exclusive();
    let pdfium = super::pdfium().as_ref().map_err(Clone::clone)?;
    let mut result = pdfium.create_new_pdf().map_err(|e| e.to_string())?;
    let mut layers = AnnotationExportSnapshot {
        visible: true,
        ..Default::default()
    };
    let mut next_id = 1;
    let mut total = 0u32;
    for (index, Input { path, live }) in inputs.into_iter().enumerate() {
        check()?;
        let context = |error: String| format!("{} — {error}", path.display());
        // Never wait for a worker while holding PDFium's global lock. Reacquire
        // it before *any* early return, including destruction of the output.
        let (source, annotations) = if let Some((engine, doc, annotations)) = live {
            drop(lock);
            let bytes = snapshot(&engine, doc);
            lock = super::exclusive();
            let source = pdfium
                .load_pdf_from_byte_vec(bytes.map_err(&context)?, None)
                .map_err(|e| context(super::describe_open_error(&e)))?;
            (source, annotations)
        } else {
            let mut source = pdfium
                .load_pdf_from_file(&path, None)
                .map_err(|e| context(super::describe_open_error(&e)))?;
            let loaded = extract_and_strip_annotations(&mut source);
            (
                source,
                AnnotationExportSnapshot {
                    visible: loaded.visible,
                    pages: loaded.pages,
                },
            )
        };
        let count = source.pages().len();
        if count <= 0 || total + count as u32 > u32::from(u16::MAX) {
            return Err(context(
                pick(
                    "无有效页面或页数过多。",
                    "Empty document or too many pages.",
                )
                .into(),
            ));
        }
        result
            .pages_mut()
            .append(&source)
            .map_err(|e| context(e.to_string()))?;
        append_layers(&mut layers, annotations, total, &mut next_id);
        total += count as u32;
        if result.pages().len() as u32 != total {
            return Err(context(
                pick("页面复制不完整。", "Some pages could not be copied.").into(),
            ));
        }
        progress(index + 1);
    }
    check()?;
    let bytes = result.save_to_bytes().map_err(|e| e.to_string())?;
    check()?;
    Ok(Merged {
        bytes,
        pages: total,
        layers: LoadedDocumentAnnotations {
            visible: layers.visible,
            pages: layers.pages,
        },
    })
}
