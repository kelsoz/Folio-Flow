//! Document editing, page rebuilding, importing, and atomic PDF persistence.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use pdfium_render::prelude::*;

use crate::engine::text::PageText;
use crate::engine::{
    DocInfo, EditRequest, Event, ImportRequest, ImportSource, NormalizedCrop, OutlineItem, Wanted,
    raster,
};

use super::extract::{ViewMap, comments, extract, links};
use super::{Session, TEMP_SEQUENCE, describe, describe_open_error, next_document_id};

type BookmarkOutput = (Vec<u8>, Vec<OutlineItem>);

impl<'p> Session<'_, 'p> {
    pub(super) fn text(&mut self, index: u32) {
        let info = self.info.clone();
        // The links come with the text of a page on show, and with no other:
        // nothing that reads the whole document has a use for them.
        let text = self.page(index).and_then(|page| {
            let mut text = extract(page)?;

            let width = info
                .pages
                .get(index as usize)
                .map_or(0.0, |size| size.width);

            text.set_links(links(page, &info.pages), width);
            text.set_comments(comments(page));
            Some(text)
        });

        // A page that could not be read is not remembered as blank: that
        // would rule it out of every search to come.
        if let Some(text) = &text {
            self.remember(index, text);
        }

        let text = text.unwrap_or_default();

        (self.emit)(Event::Text {
            doc: self.info.id,
            page: index,
            text: Arc::new(text),
        });
    }

    /// Keeps what a search needs of a page's text, for the searches to come.
    pub(super) fn remember(&mut self, index: u32, text: &PageText) {
        if let Some(haystack @ None) = self.haystacks.get_mut(index as usize) {
            *haystack = Some(text.haystack());
        }
    }

    pub(super) fn saved_info(&self, path: &Path) -> DocInfo {
        let mut info = describe(&self.document, self.info.id, path);
        info.title = self.info.title.clone();
        // Read the actual persisted tree so raw preorder IDs are rebased after
        // page deletions and optional sorting fallback.
        info
    }

    fn reset_document_state(&mut self, page_count: usize) {
        self.pages.clear();
        self.scratch = None;
        self.parsed = 0;
        self.sent.clear();
        self.haystacks = (0..page_count).map(|_| None).collect();
    }

    /// Canonical commit & cache-invalidation pipeline for any structurally rebuilt
    /// document (rotate, reorder, delete, or page import).
    fn commit_rebuilt_document(&mut self, document: PdfDocument<'p>, sources: &[u32]) {
        let mut info = describe(&document, next_document_id(), &self.info.path);
        info.title = self.source_title.clone();
        info.outline = remap_outline(&self.source_outline, sources);
        if sources.windows(2).any(|p| p[0] > p[1]) {
            crate::engine::sort_outline_by_page(&mut info.outline);
        }
        self.bookmark_sources = sources.to_vec();

        self.reset_document_state(info.pages.len());
        self.document = document;
        self.modified = true;
        self.tiles_sent = 0;
        self.copy = None;
        self.search = None;
        self.info = Arc::new(info);

        if let Ok(mut queue) = self.shared.queue.lock() {
            queue.doc = self.info.id;
            queue.wanted = Wanted::default();
        }
    }

    pub(super) fn replace_document(&mut self, temp: &Path, dest: &Path) -> Result<(), String> {
        let recovery = self.document.save_to_bytes().map_err(|e| e.to_string())?;
        self.pages.clear();
        self.scratch = None;

        let placeholder = match self.pdfium.create_new_pdf() {
            Ok(document) => document,
            Err(error) => {
                let _ = fs::remove_file(temp);
                return Err(match crate::i18n::current() {
                    crate::i18n::Language::Zh => format!("无法关闭先前的 PDF：{error}"),
                    crate::i18n::Language::En => format!("Could not close previous PDF: {error}"),
                });
            }
        };
        let previous = std::mem::replace(&mut self.document, placeholder);
        drop(previous);

        if let Err(error) = publish_save(temp, dest) {
            self.document = self
                .pdfium
                .load_pdf_from_byte_vec(recovery, None)
                .map_err(|e| match crate::i18n::current() {
                    crate::i18n::Language::Zh => format!(
                        "保存失败，无法恢复编辑内容：{e}；临时副本位于 {}",
                        temp.display()
                    ),
                    crate::i18n::Language::En => format!(
                        "Save failed and edits could not be restored: {e}; temporary copy at {}",
                        temp.display()
                    ),
                })?;
            self.reset_document_state(self.info.pages.len());
            let _ = fs::remove_file(temp);
            return Err(error);
        }

        let mut reopened = self
            .pdfium
            .load_pdf_from_file(dest, None)
            .or_else(|_| self.pdfium.load_pdf_from_byte_vec(recovery, None))
            .map_err(|error| match crate::i18n::current() {
                crate::i18n::Language::Zh => format!("无法重新打开保存后的 PDF：{error}"),
                crate::i18n::Language::En => format!("Could not reopen saved PDF: {error}"),
            })?;
        let _ = crate::annotation::pdf_sync::extract_and_strip_annotations(&mut reopened);
        self.document = reopened;
        self.reset_document_state(self.info.pages.len());
        Ok(())
    }

    pub(super) fn document_with_annotations(
        &self,
        annotations: Option<&crate::annotation::rasterize::AnnotationExportSnapshot>,
    ) -> Result<Option<PdfDocument<'p>>, String> {
        let Some(snapshot) = annotations.filter(|s| s.has_any_annotations()) else {
            return Ok(None);
        };
        let bytes = self.document.save_to_bytes().map_err(|e| e.to_string())?;
        let mut copy = self
            .pdfium
            .load_pdf_from_byte_vec(bytes, None)
            .map_err(|e| e.to_string())?;
        crate::annotation::pdf_sync::apply_annotations_to_document(
            &mut copy,
            snapshot,
            crate::annotation::rasterize::STAMP_DPI,
        )?;
        Ok(Some(copy))
    }

    /// The smart compressor only edits image objects in the original file or an
    /// explicit snapshot of current changes. Never replace a document in place.
    pub(super) fn smart_compress_input(
        &self,
        dest: Option<&Path>,
        use_source: bool,
        annotations: Option<&crate::annotation::rasterize::AnnotationExportSnapshot>,
    ) -> Result<(crate::engine::smart_compression::Input, u64), String> {
        use crate::engine::smart_compression::Input;
        if dest.is_some_and(|dest| same_file(dest, &self.info.path)) {
            return Err(crate::i18n::pick(
                "请选择其他路径，智能压缩只保存副本。",
                "Choose a different path; smart compression saves a copy.",
            )
            .into());
        }
        if let Some(error) = dest.and_then(|dest| refuse_derived_overwrite(&self.info.path, dest)) {
            return Err(error);
        }
        if !self.document.signatures().is_empty() {
            return Err(crate::i18n::pick(
                "智能压缩不处理带签名的 PDF。",
                "Smart compression does not process signed PDFs.",
            )
            .into());
        }
        let before = fs::metadata(&self.info.path).map(|m| m.len()).unwrap_or(0);
        let source = (crate::formats::is_pdf(&self.info.path)
            && !self.info.path.as_os_str().is_empty())
        .then(|| self.info.path.clone());
        if use_source
            && !self.modified
            && let Some(path) = source.as_ref()
        {
            return Ok((Input::Original(path.clone()), before));
        }
        let stamped = self.document_with_annotations(annotations)?;
        let doc = stamped.as_ref().unwrap_or(&self.document);
        let bytes = doc.save_to_bytes().map_err(|e| e.to_string())?;
        Ok((Input::Snapshot { source, bytes }, before))
    }

    pub(super) fn finish_smart_compress(
        &self,
        request: u64,
        dest: Option<PathBuf>,
        before: u64,
        stamp: crate::engine::smart_compression::SourceStamp,
        output: Vec<u8>,
        expected_outline: Option<Vec<OutlineItem>>,
    ) -> Result<(), String> {
        use crate::engine::smart_compression::{Prepared, source_stamp};
        if stamp != source_stamp(&self.info.path) {
            return Err(crate::i18n::pick(
                "原文件已经变化，请重新预导出。",
                "The source changed; prepare the PDF again.",
            )
            .into());
        }
        // An independently opened result must still match the active document.
        // In particular PDFium snapshots of a structural edit may omit an
        // outline; refuse to silently export such a result.
        let reopened = self
            .pdfium
            .load_pdf_from_byte_slice(&output, None)
            .map_err(|e| e.to_string())?;
        let info = describe(&reopened, self.info.id, &self.info.path);
        let expected = expected_outline.as_deref().unwrap_or(&self.info.outline);
        if info.pages != self.info.pages
            || info.outline.len() != expected.len()
            || info
                .outline
                .iter()
                .zip(expected)
                .any(|(a, b)| a.title != b.title || a.depth != b.depth || a.page != b.page)
        {
            return Err(crate::i18n::pick(
                "压缩结果的页码或书签与当前文档不一致，未保存；请先保存编辑并重新打开再试。",
                "The compressed copy's pages or bookmarks differ from the active document; nothing was saved. Save and reopen before retrying.",
            ).into());
        }
        drop(reopened);
        let prepared = Prepared {
            doc: self.info.id,
            before,
            stamp,
            bytes: output,
        };
        if let Some(dest) = dest {
            self.publish_smart_compress(request, dest, &prepared)
        } else {
            (self.emit)(Event::SmartPrepared {
                doc: self.info.id,
                request,
                prepared: Arc::new(prepared),
            });
            Ok(())
        }
    }

    pub(super) fn publish_smart_compress(
        &self,
        request: u64,
        dest: PathBuf,
        prepared: &crate::engine::smart_compression::Prepared,
    ) -> Result<(), String> {
        if prepared.doc != self.info.id
            || prepared.stamp != crate::engine::smart_compression::source_stamp(&self.info.path)
        {
            return Err(crate::i18n::pick(
                "文档已经变化，请重新预导出。",
                "The document changed; prepare the PDF again.",
            )
            .into());
        }
        if same_file(&dest, &self.info.path) {
            return Err(crate::i18n::pick(
                "请选择其他路径，智能压缩只保存副本。",
                "Choose a different path; smart compression saves a copy.",
            )
            .into());
        }
        if let Some(error) = refuse_derived_overwrite(&self.info.path, &dest) {
            return Err(error);
        }
        atomic_write(&dest, &prepared.bytes).map_err(|e| e.to_string())?;
        let before = prepared.before;
        let after = prepared.bytes.len() as u64;
        (self.emit)(Event::Compacted {
            request,
            path: dest,
            before,
            after,
            replaced: true,
        });
        Ok(())
    }

    pub(super) fn needs_bookmark_write(&self, edits: &[crate::engine::BookmarkEdit]) -> bool {
        !edits.is_empty()
            || (!self.source_outline.is_empty()
                && self.bookmark_sources.windows(2).any(|p| p[0] > p[1]))
    }

    pub(super) fn bookmark_output(
        &self,
        annotations: Option<&crate::annotation::rasterize::AnnotationExportSnapshot>,
        edits: &[crate::engine::BookmarkEdit],
        use_source: bool,
    ) -> Result<BookmarkOutput, String> {
        use crate::engine::{BookmarkEdit, bookmark_edit};
        if !self.document.signatures().is_empty() {
            return Err(crate::i18n::pick(
                "无法编辑已签名 PDF 的书签。",
                "Cannot edit bookmarks in a signed PDF.",
            )
            .into());
        }
        let source =
            crate::formats::is_pdf(&self.info.path) && !self.info.path.as_os_str().is_empty();
        let stamp = crate::engine::smart_compression::source_stamp(&self.info.path);
        if stamp.is_some_and(|(n, _)| n > 512 * 1024 * 1024) {
            return Err(bookmark_edit::error());
        }
        let mut original_outline = None;
        let bytes = if source && use_source && !self.modified {
            fs::read(&self.info.path).map_err(|e| e.to_string())?
        } else {
            if source {
                let original = fs::read(&self.info.path).map_err(|e| e.to_string())?;
                original_outline = Some(bookmark_edit::fingerprint(&original)?);
            }
            let stamped = self.document_with_annotations(annotations)?;
            stamped
                .as_ref()
                .unwrap_or(&self.document)
                .save_to_bytes()
                .map_err(|e| e.to_string())?
        };
        if stamp != crate::engine::smart_compression::source_stamp(&self.info.path) {
            return Err(bookmark_edit::error());
        }
        if bytes.len() > 512 * 1024 * 1024 {
            return Err(bookmark_edit::error());
        }
        if let Some(original_outline) = original_outline
            && bookmark_edit::fingerprint(&bytes)? != original_outline
        {
            return Err(bookmark_edit::error());
        }
        let mut expected = self.info.outline.clone();
        for edit in edits {
            match edit {
                BookmarkEdit::Rename { id, title } => {
                    let n = expected
                        .iter_mut()
                        .find(|n| n.id == *id)
                        .ok_or_else(bookmark_edit::error)?;
                    n.title = title.split_whitespace().collect::<Vec<_>>().join(" ");
                }
                BookmarkEdit::Delete { id } => {
                    let i = expected
                        .iter()
                        .position(|n| n.id == *id)
                        .ok_or_else(bookmark_edit::error)?;
                    let depth = expected.remove(i).depth;
                    for n in expected[i..].iter_mut().take_while(|n| n.depth > depth) {
                        n.depth -= 1
                    }
                }
                BookmarkEdit::Add {
                    id,
                    title,
                    source_page,
                } => {
                    let page = self
                        .bookmark_sources
                        .iter()
                        .position(|p| p == source_page)
                        .ok_or_else(bookmark_edit::error)? as u32;
                    expected.push(OutlineItem {
                        id: *id,
                        title: title.split_whitespace().collect::<Vec<_>>().join(" "),
                        depth: 0,
                        page: Some(page),
                    });
                }
            }
        }
        if self.bookmark_sources.windows(2).any(|p| p[0] > p[1]) {
            crate::engine::sort_outline_by_page(&mut expected);
        }
        // A formerly non-navigable parent can become a hidden leaf.
        let keep: Vec<_> = expected
            .iter()
            .enumerate()
            .map(|(i, n)| {
                n.page.is_some() || expected.get(i + 1).is_some_and(|c| c.depth > n.depth)
            })
            .collect();
        let mut index = 0;
        expected.retain(|_| {
            let keep = keep[index];
            index += 1;
            keep
        });
        let output = bookmark_edit::apply(
            &bytes,
            &self.source_outline,
            &self.info.outline,
            &self.bookmark_sources,
            edits,
        )?;
        let checked = self
            .pdfium
            .load_pdf_from_byte_slice(&output, None)
            .map_err(|e| e.to_string())?;
        let info = describe(&checked, self.info.id, &self.info.path);
        if info.pages != self.info.pages
            || info.outline.len() != expected.len()
            || info
                .outline
                .iter()
                .zip(&expected)
                .any(|(a, b)| a.title != b.title || a.depth != b.depth || a.page != b.page)
        {
            return Err(bookmark_edit::error());
        }
        drop(checked);
        Ok((output, info.outline))
    }

    /// Reordering the outline is optional for ordinary page edits. A PDFium
    /// readable but structurally unusual/malformed PDF must still retain its
    /// existing save behavior. Explicit bookmark edits, by contrast, must not
    /// be silently dropped if their identity cannot be verified.
    pub(super) fn optional_bookmark_output(
        &self,
        annotations: Option<&crate::annotation::rasterize::AnnotationExportSnapshot>,
        edits: &[crate::engine::BookmarkEdit],
        use_source: bool,
    ) -> Result<Option<BookmarkOutput>, String> {
        if !self.needs_bookmark_write(edits) {
            return Ok(None);
        }
        match self.bookmark_output(annotations, edits, use_source) {
            Ok(output) => Ok(Some(output)),
            Err(_) if edits.is_empty() => {
                crate::trace::mark("optional bookmark sort skipped; preserving PDFium save");
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn save_current(
        &mut self,
        dest: PathBuf,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
        bookmarks: Vec<crate::engine::BookmarkEdit>,
        bookmark_use_source: bool,
    ) -> Result<Arc<DocInfo>, String> {
        if let Some(error) = refuse_derived_overwrite(&self.info.path, &dest) {
            return Err(error);
        }
        if let Some((bytes, outline)) =
            self.optional_bookmark_output(annotations.as_ref(), &bookmarks, bookmark_use_source)?
        {
            let (mut file, temp) =
                create_temporary(&dest, &TEMP_SEQUENCE).map_err(|e| e.to_string())?;
            let result = (|| -> std::io::Result<()> {
                file.write_all(&bytes)?;
                file.flush()?;
                file.sync_all()
            })();
            drop(file);
            if let Err(e) = result {
                let _ = fs::remove_file(&temp);
                return Err(e.to_string());
            }
            self.replace_document(&temp, &dest)?;
            let mut info = self.saved_info(&dest);
            info.outline = outline;
            let info = Arc::new(info);
            self.source_outline = info.outline.clone();
            self.source_title = info.title.clone();
            self.bookmark_sources = (0..info.pages.len() as u32).collect();
            self.info = info.clone();
            self.source_baseline = None;
            self.modified = false;
            return Ok(info);
        }
        let stamped = self.document_with_annotations(annotations.as_ref())?;
        let doc_to_save = stamped.as_ref().unwrap_or(&self.document);
        if let Some(error) =
            refuse_mismatched_document(doc_to_save.pages().len() as usize, self.info.pages.len())
        {
            return Err(error);
        }
        if same_file(&dest, &self.info.path) {
            let temp = stage_save(doc_to_save, &dest)?;
            drop(stamped);
            self.replace_document(&temp, &dest)?;
        } else {
            atomic_save(doc_to_save, &dest)?;
        }

        let info = Arc::new(self.saved_info(&dest));
        self.source_outline = info.outline.clone();
        self.bookmark_sources = (0..info.pages.len() as u32).collect();
        self.source_title = info.title.clone();
        self.info = info.clone();
        self.source_baseline = None;
        self.modified = false;
        Ok(info)
    }

    pub(super) fn apply_edit(&mut self, (request, edit): (u64, EditRequest)) {
        if edit.doc != self.info.id {
            return;
        }

        match self.rebuild(&edit.sources, &edit.rotations, &edit.crops) {
            Ok(document) => {
                self.commit_rebuilt_document(document, &edit.sources);
                (self.emit)(Event::Edited {
                    request,
                    info: self.info.clone(),
                });
            }
            Err(error) => (self.emit)(Event::EditFailed {
                request,
                doc: edit.doc,
                error,
            }),
        }
    }

    pub(super) fn rebuild(
        &self,
        sources: &[u32],
        rotations: &[(u32, u8)],
        crops: &[(u32, NormalizedCrop)],
    ) -> Result<PdfDocument<'p>, String> {
        let baseline = if let Some(source) = &self.source_baseline {
            self.pdfium
                .load_pdf_from_byte_vec(source.save_to_bytes().map_err(|e| e.to_string())?, None)
        } else {
            self.pdfium.load_pdf_from_file(&self.info.path, None)
        }
        .map_err(|error| match crate::i18n::current() {
            crate::i18n::Language::Zh => format!("无法重新加载源 PDF：{error}"),
            crate::i18n::Language::En => format!("Could not reload source PDF: {error}"),
        })?;
        self.rebuild_from(baseline, sources, rotations, crops)
    }

    fn rebuild_from(
        &self,
        baseline: PdfDocument<'p>,
        sources: &[u32],
        rotations: &[(u32, u8)],
        crops: &[(u32, NormalizedCrop)],
    ) -> Result<PdfDocument<'p>, String> {
        let page_count = baseline.pages().len() as u32;

        if sources.is_empty() || sources.len() > page_count as usize {
            return Err(crate::i18n::pick(
                "PDF 必须至少保留一页。",
                "A PDF must keep at least one page.",
            )
            .into());
        }

        let unique: HashSet<_> = sources.iter().copied().collect();
        if unique.len() != sources.len() || sources.iter().any(|source| *source >= page_count) {
            return Err(crate::i18n::pick(
                "所选页面已失效。",
                "Selected pages are no longer valid.",
            )
            .into());
        }
        if rotations
            .iter()
            .any(|(source, turns)| *source >= page_count || *turns >= 4)
        {
            return Err(crate::i18n::pick(
                "页面旋转参数已失效。",
                "Page rotation parameters are invalid.",
            )
            .into());
        }
        if crops
            .iter()
            .any(|(source, crop)| *source >= page_count || !crop.is_valid())
        {
            return Err(crate::i18n::pick(
                "页面裁切参数已失效。",
                "Page crop parameters are invalid.",
            )
            .into());
        }

        if sources.len() == page_count as usize && sources.iter().copied().eq(0..page_count) {
            let mut output = baseline;
            for (source, crop) in crops {
                let mut page =
                    output
                        .pages_mut()
                        .get(*source as PdfPageIndex)
                        .map_err(|error| match crate::i18n::current() {
                            crate::i18n::Language::Zh => {
                                format!("无法裁切第 {} 页：{error}", source + 1)
                            }
                            crate::i18n::Language::En => {
                                format!("Could not crop page {}: {error}", source + 1)
                            }
                        })?;
                apply_crop(&mut page, *crop).map_err(|error| match crate::i18n::current() {
                    crate::i18n::Language::Zh => format!("无法裁切第 {} 页：{error}", source + 1),
                    crate::i18n::Language::En => {
                        format!("Could not crop page {}: {error}", source + 1)
                    }
                })?;
            }
            for (source, turns) in rotations {
                let mut page =
                    output
                        .pages_mut()
                        .get(*source as PdfPageIndex)
                        .map_err(|error| match crate::i18n::current() {
                            crate::i18n::Language::Zh => {
                                format!("无法旋转第 {} 页：{error}", source + 1)
                            }
                            crate::i18n::Language::En => {
                                format!("Could not rotate page {}: {error}", source + 1)
                            }
                        })?;
                let original = page.rotation().unwrap_or(PdfPageRenderRotation::None);
                page.set_rotation(rotate(original, *turns));
            }
            let _ = crate::annotation::pdf_sync::extract_and_strip_annotations(&mut output);
            return Ok(output);
        }

        let mut output = baseline;
        delete_unselected_pages(&mut output, sources, page_count)?;
        reorder_kept_pages(&mut output, sources)?;

        let bytes = output
            .save_to_bytes()
            .map_err(|error| match crate::i18n::current() {
                crate::i18n::Language::Zh => format!("无法保存编辑后的 PDF：{error}"),
                crate::i18n::Language::En => format!("Could not save edited PDF: {error}"),
            })?;
        drop(output);
        let mut output = self
            .pdfium
            .load_pdf_from_byte_vec(bytes, None)
            .map_err(|error| match crate::i18n::current() {
                crate::i18n::Language::Zh => format!("无法重新加载编辑后的 PDF：{error}"),
                crate::i18n::Language::En => format!("Could not reload edited PDF: {error}"),
            })?;

        for (slot, source) in sources.iter().copied().enumerate() {
            let crop = crops
                .iter()
                .find(|(page, _)| *page == source)
                .map(|(_, c)| *c);
            let turns = rotations
                .iter()
                .find(|(page, _)| *page == source)
                .map(|(_, t)| *t);
            if crop.is_some() || turns.is_some() {
                let mut page = output
                    .pages_mut()
                    .get(slot as PdfPageIndex)
                    .map_err(|error| match crate::i18n::current() {
                        crate::i18n::Language::Zh => {
                            format!("无法编辑第 {} 页：{error}", slot + 1)
                        }
                        crate::i18n::Language::En => {
                            format!("Could not edit page {}: {error}", slot + 1)
                        }
                    })?;
                if let Some(crop) = crop {
                    apply_crop(&mut page, crop).map_err(|error| match crate::i18n::current() {
                        crate::i18n::Language::Zh => {
                            format!("无法裁切第 {} 页：{error}", slot + 1)
                        }
                        crate::i18n::Language::En => {
                            format!("Could not crop page {}: {error}", slot + 1)
                        }
                    })?;
                }
                if let Some(turns) = turns {
                    let original = page.rotation().unwrap_or(PdfPageRenderRotation::None);
                    page.set_rotation(rotate(original, turns));
                }
            }
        }

        let _ = crate::annotation::pdf_sync::extract_and_strip_annotations(&mut output);
        Ok(output)
    }

    pub(super) fn copy_pages_pdf(
        &mut self,
        (request, doc, pages, annotations): (
            u64,
            u64,
            Vec<u32>,
            Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
        ),
    ) {
        if doc != self.info.id {
            (self.emit)(Event::PagesCopied {
                request,
                pages: 0,
                pdf: Err(crate::i18n::pick(
                    "要复制的页面已失效",
                    "Pages to copy are no longer valid",
                )
                .into()),
            });
            return;
        }
        let page_count = self.info.pages.len() as u32;
        let valid = !pages.is_empty()
            && pages.iter().all(|page| *page < page_count)
            && pages.iter().copied().collect::<HashSet<_>>().len() == pages.len();
        let pdf = if valid {
            (|| {
                let mut output =
                    self.pdfium
                        .create_new_pdf()
                        .map_err(|error| match crate::i18n::current() {
                            crate::i18n::Language::Zh => format!("无法创建复制的 PDF：{error}"),
                            crate::i18n::Language::En => {
                                format!("Could not create copied PDF: {error}")
                            }
                        })?;
                let range = pages
                    .iter()
                    .map(|page| (page + 1).to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                output
                    .pages_mut()
                    .copy_pages_from_document(&self.document, &range, 0)
                    .map_err(|error| match crate::i18n::current() {
                        crate::i18n::Language::Zh => format!("无法复制所选页面：{error}"),
                        crate::i18n::Language::En => {
                            format!("Could not copy selected pages: {error}")
                        }
                    })?;
                if let Some(snapshot) = annotations.filter(|s| s.has_any_annotations()) {
                    let mut copied_pages = std::collections::HashMap::new();
                    for (new_slot, &old_slot) in pages.iter().enumerate() {
                        if let Some(list) = snapshot.pages.get(&old_slot)
                            && !list.is_empty()
                        {
                            copied_pages.insert(new_slot as u32, list.clone());
                        }
                    }
                    if !copied_pages.is_empty() {
                        let copied_snapshot =
                            crate::annotation::rasterize::AnnotationExportSnapshot {
                                visible: snapshot.visible,
                                pages: copied_pages,
                            };
                        crate::annotation::pdf_sync::apply_annotations_to_document(
                            &mut output,
                            &copied_snapshot,
                            crate::annotation::rasterize::STAMP_DPI,
                        )?;
                    }
                }
                output.save_to_bytes().map_err(|error| error.to_string())
            })()
        } else {
            Err(crate::i18n::pick("要复制的页面已失效", "Pages to copy are no longer valid").into())
        };
        let copied = pdf.as_ref().map(|_| pages.len() as u32).unwrap_or(0);
        (self.emit)(Event::PagesCopied {
            request,
            pages: copied,
            pdf,
        });
    }

    pub(super) fn import_pages(&mut self, (id, request): (u64, ImportRequest)) {
        if request.edit.doc != self.info.id {
            return;
        }
        let result = (|| {
            let mut combined = if let Some(source) = &self.source_baseline {
                self.pdfium.load_pdf_from_byte_vec(
                    source.save_to_bytes().map_err(|e| e.to_string())?,
                    None,
                )
            } else {
                self.pdfium.load_pdf_from_file(&self.info.path, None)
            }
            .map_err(|e| e.to_string())?;
            let first_source = combined.pages().len() as u32;
            let mut rotations = request.edit.rotations.clone();
            let mut crops = request.edit.crops.clone();
            match &request.source {
                ImportSource::Files(paths) => {
                    for path in paths {
                        let current_len = combined.pages().len() as u32;
                        let extension = path
                            .extension()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_ascii_lowercase();
                        if crate::formats::is_word(path) {
                            let pdf = crate::engine::docx::read_pdf_bytes(path)?;
                            let incoming = self
                                .pdfium
                                .load_pdf_from_byte_vec(pdf, None)
                                .map_err(|error| error.to_string())?;
                            if current_len + incoming.pages().len() as u32 > u16::MAX as u32 {
                                return Err(crate::i18n::pick(
                                    "合并后的 PDF 页数超出支持范围",
                                    "Combined PDF exceeds the maximum supported page count",
                                )
                                .into());
                            }
                            combined
                                .pages_mut()
                                .append(&incoming)
                                .map_err(|error| error.to_string())?;
                        } else if extension == "pdf" {
                            let incoming = self
                                .pdfium
                                .load_pdf_from_file(path, None)
                                .map_err(|e| describe_open_error(&e))?;
                            if current_len + incoming.pages().len() as u32 > u16::MAX as u32 {
                                return Err(crate::i18n::pick(
                                    "合并后的 PDF 页数超出支持范围",
                                    "Combined PDF exceeds the maximum supported page count",
                                )
                                .into());
                            }
                            combined
                                .pages_mut()
                                .append(&incoming)
                                .map_err(|e| e.to_string())?;
                        } else {
                            if current_len == u16::MAX as u32 {
                                return Err(crate::i18n::pick(
                                    "PDF 页数超出支持范围",
                                    "PDF exceeds the maximum supported page count",
                                )
                                .into());
                            }
                            raster::append_image_file(&mut combined, path)?;
                        }
                    }
                }
                ImportSource::PdfBytes(bytes) => {
                    let incoming = self
                        .pdfium
                        .load_pdf_from_byte_vec(bytes.clone(), None)
                        .map_err(|error| error.to_string())?;
                    if first_source + incoming.pages().len() as u32 > u16::MAX as u32 {
                        return Err(crate::i18n::pick(
                            "合并后的 PDF 页数超出支持范围",
                            "Combined PDF exceeds the maximum supported page count",
                        )
                        .into());
                    }
                    combined
                        .pages_mut()
                        .append(&incoming)
                        .map_err(|error| error.to_string())?;
                }
                ImportSource::Blank {
                    width_pt,
                    height_pt,
                } => {
                    if first_source == u16::MAX as u32 {
                        return Err(crate::i18n::pick(
                            "PDF 页数超出支持范围",
                            "PDF exceeds the maximum supported page count",
                        )
                        .into());
                    }
                    combined
                        .pages_mut()
                        .create_page_at_end(PdfPagePaperSize::Custom(
                            PdfPoints::new(width_pt.max(72.0)),
                            PdfPoints::new(height_pt.max(72.0)),
                        ))
                        .map_err(|e| e.to_string())?;
                }
                ImportSource::ClonePage { source, rotation } => {
                    if first_source == u16::MAX as u32 {
                        return Err(crate::i18n::pick(
                            "PDF 页数超出支持范围",
                            "PDF exceeds the maximum supported page count",
                        )
                        .into());
                    }
                    if *source >= first_source {
                        return Err(crate::i18n::pick(
                            "要复制的页面已失效",
                            "Page to clone is no longer valid",
                        )
                        .into());
                    }
                    let mut scratch = self.pdfium.create_new_pdf().map_err(|e| e.to_string())?;
                    scratch
                        .pages_mut()
                        .copy_pages_from_document(&combined, &(source + 1).to_string(), 0)
                        .map_err(|e| e.to_string())?;
                    combined
                        .pages_mut()
                        .append(&scratch)
                        .map_err(|e| e.to_string())?;
                    let turns = rotation % 4;
                    if turns != 0 {
                        let mut cloned = combined
                            .pages_mut()
                            .get(first_source as PdfPageIndex)
                            .map_err(|e| e.to_string())?;
                        let original = cloned.rotation().unwrap_or(PdfPageRenderRotation::None);
                        cloned.set_rotation(rotate(original, turns));
                    }
                }
                ImportSource::SplitPage {
                    source,
                    first,
                    second,
                } => {
                    if first_source == u16::MAX as u32 {
                        return Err(crate::i18n::pick(
                            "PDF 页数超出支持范围",
                            "PDF exceeds the maximum supported page count",
                        )
                        .into());
                    }
                    if *source >= first_source || !first.is_valid() || !second.is_valid() {
                        return Err(crate::i18n::pick(
                            "要分开的页面已失效",
                            "Page to split is no longer valid",
                        )
                        .into());
                    }
                    let mut scratch = self.pdfium.create_new_pdf().map_err(|e| e.to_string())?;
                    scratch
                        .pages_mut()
                        .copy_pages_from_document(&combined, &(source + 1).to_string(), 0)
                        .map_err(|e| e.to_string())?;
                    combined
                        .pages_mut()
                        .append(&scratch)
                        .map_err(|e| e.to_string())?;
                    let turns = rotations
                        .iter()
                        .find(|(page, _)| page == source)
                        .map(|(_, turns)| *turns)
                        .unwrap_or(0);
                    if turns != 0 {
                        rotations.push((first_source, turns));
                    }
                    crops.retain(|(page, _)| page != source);
                    if !first.is_full() {
                        crops.push((*source, *first));
                    }
                    if !second.is_full() {
                        crops.push((first_source, *second));
                    }
                }
            }
            let count = combined.pages().len() as u32 - first_source;
            if count == 0 {
                return Err(crate::i18n::pick(
                    "拖入的文件没有可插入页面",
                    "Dropped file contains no insertable pages",
                )
                .into());
            }
            if request.slot as usize > request.edit.sources.len() {
                return Err(crate::i18n::pick(
                    "插入位置已失效",
                    "Insertion position is no longer valid",
                )
                .into());
            }
            let mut sources = request.edit.sources.clone();
            sources.splice(
                request.slot as usize..request.slot as usize,
                first_source..first_source + count,
            );
            let copy = self
                .pdfium
                .load_pdf_from_byte_vec(combined.save_to_bytes().map_err(|e| e.to_string())?, None)
                .map_err(|e| e.to_string())?;
            let document = self.rebuild_from(copy, &sources, &rotations, &crops)?;
            self.source_baseline = Some(combined);
            self.commit_rebuilt_document(document, &sources);
            (self.emit)(Event::Imported {
                request: id,
                info: self.info.clone(),
                first_source,
                count,
                slot: request.slot,
            });
            Ok(())
        })();
        if let Err(error) = result {
            (self.emit)(Event::EditFailed {
                request: id,
                doc: request.edit.doc,
                error,
            });
        }
    }
}

fn apply_crop(page: &mut PdfPage, crop: NormalizedCrop) -> Result<(), String> {
    if crop.is_full() {
        return Ok(());
    }
    let width = page.width().value;
    let height = page.height().value;
    if width <= 0.0 || height <= 0.0 {
        return Ok(());
    }
    let map = ViewMap::new(page);
    let pdf_rect = map.inverse_rect(
        crop.x0 * width,
        crop.y0 * height,
        crop.x1 * width,
        crop.y1 * height,
    );
    page.boundaries_mut()
        .set_crop(pdf_rect)
        .map_err(|error| error.to_string())
}

fn rotate(original: PdfPageRenderRotation, quarter_turns: u8) -> PdfPageRenderRotation {
    let turns = match original {
        PdfPageRenderRotation::None => 0,
        PdfPageRenderRotation::Degrees90 => 1,
        PdfPageRenderRotation::Degrees180 => 2,
        PdfPageRenderRotation::Degrees270 => 3,
    };

    match (turns + quarter_turns) % 4 {
        0 => PdfPageRenderRotation::None,
        1 => PdfPageRenderRotation::Degrees90,
        2 => PdfPageRenderRotation::Degrees180,
        _ => PdfPageRenderRotation::Degrees270,
    }
}

pub(super) fn remap_outline(outline: &[OutlineItem], sources: &[u32]) -> Vec<OutlineItem> {
    outline
        .iter()
        .filter_map(|item| {
            let page = item.page.and_then(|source| {
                sources
                    .iter()
                    .position(|candidate| *candidate == source)
                    .map(|slot| slot as u32)
            });
            (item.page.is_none() || page.is_some()).then(|| OutlineItem {
                id: item.id,
                title: item.title.clone(),
                depth: item.depth,
                page,
            })
        })
        .collect()
}

fn delete_unselected_pages(
    document: &mut PdfDocument<'_>,
    sources: &[u32],
    page_count: u32,
) -> Result<(), String> {
    let keep: HashSet<u32> = sources.iter().copied().collect();
    for index in (0..page_count).rev() {
        if keep.contains(&index) {
            continue;
        }
        document
            .pages_mut()
            .get(index as PdfPageIndex)
            .map_err(|error| match crate::i18n::current() {
                crate::i18n::Language::Zh => {
                    format!("无法删除第 {} 页：{error}", index + 1)
                }
                crate::i18n::Language::En => {
                    format!("Could not delete page {}: {error}", index + 1)
                }
            })?
            .delete()
            .map_err(|error| match crate::i18n::current() {
                crate::i18n::Language::Zh => {
                    format!("无法删除第 {} 页：{error}", index + 1)
                }
                crate::i18n::Language::En => {
                    format!("Could not delete page {}: {error}", index + 1)
                }
            })?;
    }
    Ok(())
}

fn reorder_kept_pages(document: &mut PdfDocument<'_>, sources: &[u32]) -> Result<(), String> {
    let keep: HashSet<u32> = sources.iter().copied().collect();
    let desired: Vec<usize> = sources
        .iter()
        .map(|source| (0..*source).filter(|index| keep.contains(index)).count())
        .collect();
    let mut arrangement: Vec<usize> = (0..desired.len()).collect();
    for (dest, &want) in desired.iter().enumerate() {
        let Some(from) = arrangement.iter().position(|&id| id == want) else {
            return Err(crate::i18n::pick("无法调整页面顺序。", "Could not reorder pages.").into());
        };
        if from == dest {
            continue;
        }
        document
            .pages_mut()
            .move_pages(&[from as PdfPageIndex], dest as PdfPageIndex)
            .map_err(|error| match crate::i18n::current() {
                crate::i18n::Language::Zh => format!("无法调整页面顺序：{error}"),
                crate::i18n::Language::En => format!("Could not reorder pages: {error}"),
            })?;
        let id = arrangement.remove(from);
        arrangement.insert(dest, id);
    }
    Ok(())
}

pub(super) fn temporary_path(dest: &Path, sequence: &AtomicU64) -> PathBuf {
    let parent = dest
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = dest
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document".into());
    parent.join(format!(
        ".{name}.folio-flow-{}-{}.tmp",
        std::process::id(),
        sequence.fetch_add(1, Ordering::Relaxed)
    ))
}

pub(super) fn create_temporary(
    dest: &Path,
    sequence: &AtomicU64,
) -> std::io::Result<(std::fs::File, PathBuf)> {
    for _ in 0..32 {
        let path = temporary_path(dest, sequence);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        crate::i18n::pick(
            "临时文件路径持续被占用",
            "Temporary file path remained in use",
        ),
    ))
}

pub(super) fn same_file(left: &Path, right: &Path) -> bool {
    left == right
        || fs::canonicalize(left)
            .ok()
            .zip(fs::canonicalize(right).ok())
            .is_some_and(|(left, right)| left == right)
}

pub(super) fn stage_save(document: &PdfDocument, dest: &Path) -> Result<PathBuf, String> {
    let (mut file, temp) =
        create_temporary(dest, &TEMP_SEQUENCE).map_err(|error| match crate::i18n::current() {
            crate::i18n::Language::Zh => format!("无法创建临时 PDF：{error}"),
            crate::i18n::Language::En => format!("Could not create temporary PDF: {error}"),
        })?;

    let saved = (|| {
        document
            .save_to_writer(&mut file)
            .map_err(|error| match crate::i18n::current() {
                crate::i18n::Language::Zh => format!("无法写入 PDF：{error}"),
                crate::i18n::Language::En => format!("Could not write PDF: {error}"),
            })?;
        file.flush().map_err(|error| match crate::i18n::current() {
            crate::i18n::Language::Zh => format!("无法刷新 PDF 文件：{error}"),
            crate::i18n::Language::En => format!("Could not flush PDF file: {error}"),
        })?;
        file.sync_all()
            .map_err(|error| match crate::i18n::current() {
                crate::i18n::Language::Zh => format!("无法同步 PDF 文件：{error}"),
                crate::i18n::Language::En => format!("Could not sync PDF file: {error}"),
            })
    })();

    if saved.is_err() {
        drop(file);
        let _ = fs::remove_file(&temp);
    }

    saved.map(|()| temp)
}

/// A placeholder left behind by a failed `replace_document` holds no pages
/// while `info` still lists the old ones. Refuse to save through it:
/// publishing would overwrite the intact file with an empty PDF.
pub(super) fn refuse_mismatched_document(actual: usize, expected: usize) -> Option<String> {
    if actual == expected {
        return None;
    }
    Some(
        crate::i18n::pick(
            "文档状态不一致，已拒绝保存以免覆盖原文件；请重新打开文档",
            "The document state is inconsistent, so saving was refused to protect the original file; please reopen the document",
        )
        .into(),
    )
}

pub(super) fn refuse_derived_overwrite(source: &Path, dest: &Path) -> Option<String> {
    if !crate::formats::is_derived(source) {
        return None;
    }
    if crate::formats::is_pdf(dest) && !same_file(dest, source) {
        return None;
    }
    Some(if crate::formats::is_word(source) {
        crate::i18n::pick(
            "请选择新的 PDF 文件，Word 原件不能被覆盖",
            "Choose a new PDF file to preserve the Word document",
        )
        .into()
    } else {
        crate::i18n::pick(
            "请选择新的 PDF 文件，原图不能被覆盖",
            "Choose a new PDF file to preserve the source image",
        )
        .into()
    })
}

pub(super) fn publish_save(temp: &Path, dest: &Path) -> Result<(), String> {
    fs::rename(temp, dest).map_err(|error| match crate::i18n::current() {
        crate::i18n::Language::Zh => format!("无法替换 {}：{error}", dest.display()),
        crate::i18n::Language::En => format!("Could not replace {}: {error}", dest.display()),
    })
}

pub(super) fn atomic_save(document: &PdfDocument, dest: &Path) -> Result<(), String> {
    let temp = stage_save(document, dest)?;
    publish_save(&temp, dest).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

pub(super) fn atomic_write(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let (mut file, temp) = create_temporary(dest, &TEMP_SEQUENCE)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, dest)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
