//! Background document jobs: copy, search, export, compact, save, and print.

use std::collections::HashSet;
use std::fs;
use std::sync::Arc;

use crate::engine::text;
use crate::engine::{
    CopyRequest, Event, Job, JobKind, MATCH_LIMIT, Match, PageSize, markdown, print, raster,
};

use super::document::{
    atomic_save, atomic_write, publish_save, remap_outline, same_file, stage_save,
};
use super::extract::{extract, markdown_page};
use super::{Active, LosslessStage, SEARCH_STRIDE, Session};

impl<'p> Session<'_, 'p> {
    pub(super) fn start(&mut self, job: Job) {
        let page_count = self.info.pages.len() as u32;

        self.job = Some(match job {
            #[cfg(windows)]
            Job::PrintPreview { preview, reply } => {
                if preview.doc == self.info.id && !reply.is_canceled() {
                    let _ = reply.send(preview.render(&self.document));
                }
                return;
            }
            #[cfg(windows)]
            Job::Snapshot { doc, reply } => {
                let result = if self.info.id != doc {
                    Err(crate::i18n::pick(
                        "文档已更改，请重试。",
                        "The document changed. Please retry.",
                    )
                    .into())
                } else if let Some(error) = super::document::refuse_mismatched_document(
                    self.document.pages().len() as usize,
                    self.info.pages.len(),
                ) {
                    Err(error)
                } else {
                    self.document.save_to_bytes().map_err(|e| e.to_string())
                };
                let _ = reply.send(result);
                return;
            }
            Job::Raster {
                request,
                dest,
                settings,
                pages,
                annotations,
            } => {
                let same_path = same_file(&dest, &self.info.path);
                if same_path {
                    (self.emit)(Event::JobFailed {
                        request,
                        kind: JobKind::Raster,
                        error: crate::i18n::pick(
                            "请选择新路径，纯图 PDF 不覆盖源文档",
                            "Please choose a new path; image-only PDF does not overwrite the source document",
                        )
                        .into(),
                    });
                    return;
                }
                let pages = match resolve_export_pages(pages, page_count) {
                    Ok(pages) => pages,
                    Err(error) => {
                        (self.emit)(Event::JobFailed {
                            request,
                            kind: JobKind::Raster,
                            error,
                        });
                        return;
                    }
                };
                match raster::Output::new(self.pdfium, &dest, settings.format) {
                    Ok(output) => Active::Raster {
                        request,
                        dest,
                        settings,
                        pages,
                        done: 0,
                        output,
                        annotations,
                    },
                    Err(error) => {
                        (self.emit)(Event::JobFailed {
                            request,
                            kind: JobKind::Raster,
                            error,
                        });
                        return;
                    }
                }
            }
            Job::Estimate { request, settings } => {
                if page_count == 0 {
                    (self.emit)(Event::RasterEstimated {
                        doc: self.info.id,
                        request,
                        bytes: Err(crate::i18n::pick(
                            "文档没有页面，无法估算导出体积",
                            "The document has no pages to estimate",
                        )
                        .into()),
                    });
                    return;
                }
                let mut samples = vec![0, page_count / 2, page_count.saturating_sub(1)];
                samples.sort_unstable();
                samples.dedup();
                Active::Estimate {
                    request,
                    settings,
                    samples,
                    done: 0,
                    bytes: 0,
                    area: 0.0,
                }
            }
            Job::Export {
                request,
                dest,
                pages,
            } => {
                if same_file(&dest, &self.info.path) {
                    (self.emit)(Event::JobFailed {
                        request,
                        kind: JobKind::Export,
                        error: crate::i18n::pick(
                            "请选择其他路径，Markdown 导出不覆盖源文档。",
                            "Please choose a different path; Markdown export does not overwrite the source document.",
                        )
                        .into(),
                    });
                    return;
                }
                let targets = match resolve_export_pages(pages, page_count) {
                    Ok(targets) => targets,
                    Err(error) => {
                        (self.emit)(Event::JobFailed {
                            request,
                            kind: JobKind::Export,
                            error,
                        });
                        return;
                    }
                };
                Active::Export {
                    request,
                    dest,
                    done: 0,
                    pages: Vec::with_capacity(targets.len()),
                    targets,
                }
            }
            Job::Print {
                request,
                target,
                annotations,
                cancel,
                emit,
            } => {
                if cancel.load(std::sync::atomic::Ordering::Acquire) {
                    emit(crate::engine::PrintEvent::Finished {
                        request,
                        cancelled: true,
                    });
                    return;
                }
                #[cfg(windows)]
                let include_annotations = target.print_annotations();
                #[cfg(not(windows))]
                let include_annotations = true;
                let source = if include_annotations
                    && annotations
                        .as_ref()
                        .is_some_and(|s| s.has_visible_annotations())
                {
                    self.document_with_annotations(annotations.as_ref())
                        .and_then(|stamped| {
                            let doc = stamped.as_ref().unwrap_or(&self.document);
                            doc.save_to_bytes().map_err(|e| e.to_string())
                        })
                        .map(print::Source::Bytes)
                } else if self.modified || annotations.is_some() {
                    self.document
                        .save_to_bytes()
                        .map_err(|e| e.to_string())
                        .map(print::Source::Bytes)
                } else {
                    Ok(print::Source::File(self.info.path.clone()))
                };
                match source {
                    Ok(source) => {
                        let info = std::sync::Arc::clone(&self.info);
                        let forward = std::sync::Arc::clone(&emit);
                        let spawn =
                            std::thread::Builder::new()
                                .name("pdf-print".into())
                                .spawn(move || {
                                    print::run_job(
                                        request,
                                        target,
                                        info,
                                        source,
                                        cancel,
                                        move |event| forward(event),
                                    );
                                });
                        if let Err(error) = spawn {
                            emit(crate::engine::PrintEvent::Failed {
                                request,
                                error: error.to_string(),
                            });
                        }
                    }
                    Err(error) => {
                        emit(crate::engine::PrintEvent::Failed { request, error });
                    }
                }
                return;
            }
            Job::Save {
                request,
                dest,
                annotations,
                bookmarks,
                bookmark_use_source,
            } => Active::Save {
                request,
                dest,
                annotations,
                bookmarks,
                bookmark_use_source,
            },
            Job::SmartPrepare {
                request,
                preset,
                use_source,
                annotations,
                cancel,
                bookmarks,
            } => {
                match self.start_smart_compact(
                    request,
                    None,
                    (preset, use_source),
                    Some(&annotations),
                    cancel,
                    &bookmarks,
                ) {
                    Ok(active) => active,
                    Err(error) => {
                        (self.emit)(Event::JobFailed {
                            request,
                            kind: JobKind::Compact,
                            error,
                        });
                        return;
                    }
                }
            }
            Job::PublishSmart {
                request,
                dest,
                prepared,
            } => {
                if let Err(error) = self.publish_smart_compress(request, dest, &prepared) {
                    (self.emit)(Event::JobFailed {
                        request,
                        kind: JobKind::Compact,
                        error,
                    });
                }
                return;
            }
            Job::Compact {
                request,
                dest,
                smart,
                annotations,
                bookmarks,
                bookmark_use_source,
            } => Active::Compact {
                request,
                dest,
                smart,
                annotations,
                bookmarks,
                bookmark_use_source,
            },
            Job::Extract {
                request,
                dest,
                pages,
                annotations,
            } => {
                if same_file(&dest, &self.info.path) {
                    (self.emit)(Event::JobFailed {
                        request,
                        kind: JobKind::Extract,
                        error: crate::i18n::pick(
                            "请选择其他路径，以免替换当前 PDF。",
                            "Please choose a different path to avoid replacing the current PDF.",
                        )
                        .into(),
                    });
                    return;
                }
                let valid = !pages.is_empty()
                    && pages.iter().all(|page| *page < page_count)
                    && pages.iter().copied().collect::<HashSet<_>>().len() == pages.len();
                let mut output = if valid {
                    self.pdfium
                        .create_new_pdf()
                        .map_err(|error| match crate::i18n::current() {
                            crate::i18n::Language::Zh => format!("无法创建提取的 PDF：{error}"),
                            crate::i18n::Language::En => {
                                format!("Could not create extracted PDF: {error}")
                            }
                        })
                } else {
                    Err(crate::i18n::pick(
                        "所选页面已失效。",
                        "Selected pages are no longer valid.",
                    )
                    .into())
                };

                if let Ok(document) = &mut output {
                    let range = pages
                        .iter()
                        .map(|page| (page + 1).to_string())
                        .collect::<Vec<_>>()
                        .join(",");
                    if let Err(error) =
                        document
                            .pages_mut()
                            .copy_pages_from_document(&self.document, &range, 0)
                    {
                        (self.emit)(Event::JobFailed {
                            request,
                            kind: JobKind::Extract,
                            error: match crate::i18n::current() {
                                crate::i18n::Language::Zh => format!("无法复制所选页面：{error}"),
                                crate::i18n::Language::En => {
                                    format!("Could not copy selected pages: {error}")
                                }
                            },
                        });
                        return;
                    }
                    if let Some(snapshot) = annotations.filter(|s| s.has_any_annotations()) {
                        let mut extracted_pages = std::collections::HashMap::new();
                        for (new_slot, &old_slot) in pages.iter().enumerate() {
                            if let Some(list) = snapshot.pages.get(&old_slot)
                                && !list.is_empty()
                            {
                                extracted_pages.insert(new_slot as u32, list.clone());
                            }
                        }
                        if !extracted_pages.is_empty() {
                            let extracted_snapshot =
                                crate::annotation::rasterize::AnnotationExportSnapshot {
                                    visible: snapshot.visible,
                                    pages: extracted_pages,
                                };
                            if let Err(error) =
                                crate::annotation::pdf_sync::apply_annotations_to_document(
                                    document,
                                    &extracted_snapshot,
                                    crate::annotation::rasterize::STAMP_DPI,
                                )
                            {
                                (self.emit)(Event::JobFailed {
                                    request,
                                    kind: JobKind::Extract,
                                    error,
                                });
                                return;
                            }
                        }
                    }
                }

                match output {
                    Ok(output) => {
                        let total = pages.len() as u32;
                        (self.emit)(Event::Progress {
                            request,
                            kind: JobKind::Extract,
                            done: total,
                            total,
                        });
                        Active::Extract {
                            request,
                            dest,
                            total,
                            output,
                        }
                    }
                    Err(error) => {
                        (self.emit)(Event::JobFailed {
                            request,
                            kind: JobKind::Extract,
                            error,
                        });
                        return;
                    }
                }
            }
        });
    }

    /// Appends one page's worth of selected text.
    pub(super) fn copy_step(&mut self) {
        let Some(mut copy) = self.copy.take() else {
            return;
        };

        let CopyRequest {
            from,
            to,
            granularity,
        } = copy.request;
        let last = (self.info.pages.len() as u32).saturating_sub(1);

        if copy.page > to.page.min(last) || self.info.pages.is_empty() {
            (self.emit)(Event::Copied(
                copy.out.trim_end_matches(['\n', ' ']).to_owned(),
            ));
            return;
        }

        let page = copy.page;

        if let Some(text) = self.with_passing_page(page, extract).flatten() {
            let range = text::selected_range(&text, page, &from, &to, granularity);
            let piece = text.text(range);

            if !copy.out.is_empty() && !copy.out.ends_with('\n') && !piece.is_empty() {
                copy.out.push('\n');
            }
            copy.out.push_str(&piece);
        }

        copy.page += 1;
        self.copy = Some(copy);
    }

    /// Searches on: past the pages known not to hold the query, which cost
    /// next to nothing, and through one that might.
    pub(super) fn search_step(&mut self) {
        let Some(mut search) = self.search.take() else {
            return;
        };

        let pages = self.info.pages.len() as u32;

        // Bounded, so that a long run of misses cannot hold up a tile.
        for _ in 0..SEARCH_STRIDE {
            let ruled_out = search.done < pages
                && self.haystacks[((search.from + search.done) % pages) as usize]
                    .as_ref()
                    .is_some_and(|haystack| !haystack.contains(&search.needle));

            if !ruled_out {
                break;
            }

            search.done += 1;
        }

        if search.done >= pages || search.found >= MATCH_LIMIT {
            (self.emit)(Event::SearchDone {
                doc: self.info.id,
                search: search.id,
                capped: search.found >= MATCH_LIMIT,
            });
            return;
        }

        let index = (search.from + search.done) % pages;

        // Still to be ruled out; the next step takes it from there.
        if self.haystacks[index as usize]
            .as_ref()
            .is_some_and(|haystack| !haystack.contains(&search.needle))
        {
            self.search = Some(search);
            return;
        }

        let text = self.with_passing_page(index, extract).flatten();

        if let Some(text) = text {
            self.remember(index, &text);

            let matches: Vec<Match> = text
                .find(&search.needle)
                .into_iter()
                .map(|range| Match {
                    page: index,
                    start: range.start,
                    rects: text.rects(range),
                })
                .filter(|found| !found.rects.is_empty())
                .take(MATCH_LIMIT - search.found)
                .collect();

            if !matches.is_empty() {
                search.found += matches.len();

                (self.emit)(Event::Matches {
                    doc: self.info.id,
                    search: search.id,
                    matches,
                });
            }
        }

        search.done += 1;
        self.search = Some(search);
    }

    fn start_smart_compact(
        &self,
        request: u64,
        dest: Option<std::path::PathBuf>,
        (preset, use_source): (crate::engine::smart_compression::Preset, bool),
        annotations: Option<&crate::annotation::rasterize::AnnotationExportSnapshot>,
        cancel: Arc<std::sync::atomic::AtomicBool>,
        bookmarks: &[crate::engine::BookmarkEdit],
    ) -> Result<Active<'p>, String> {
        let stamp = crate::engine::smart_compression::source_stamp(&self.info.path);
        let (input, before) =
            self.smart_compress_input(dest.as_deref(), use_source, annotations)?;
        let (input, expected_outline) = if let Some((bytes, outline)) =
            self.optional_bookmark_output(annotations, bookmarks, use_source)?
        {
            (
                crate::engine::smart_compression::Input::Snapshot {
                    source: None,
                    bytes,
                },
                Some(outline),
            )
        } else {
            // If optional sorting could not be verified, validate the original
            // PDFium snapshot order while checking it still has the same
            // destinations and hierarchy as the displayed document.
            let fallback = if self.needs_bookmark_write(bookmarks) {
                let actual = self.saved_info(&self.info.path).outline;
                let mut displayed = self.info.outline.clone();
                crate::engine::sort_outline_by_page(&mut displayed);
                let mut sorted_actual = actual.clone();
                crate::engine::sort_outline_by_page(&mut sorted_actual);
                if sorted_actual.len() != displayed.len()
                    || sorted_actual
                        .iter()
                        .zip(&displayed)
                        .any(|(a, b)| a.title != b.title || a.depth != b.depth || a.page != b.page)
                {
                    return Err(crate::engine::bookmark_edit::error());
                }
                Some(actual)
            } else {
                None
            };
            (input, fallback)
        };
        let progress = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let progress_worker = progress.clone();
        let cancel_worker = cancel.clone();
        let handle = std::thread::Builder::new()
            .name("pdf-smart-compress".into())
            .spawn(move || {
                input.compress(
                    preset,
                    |done, total| {
                        progress_worker.fetch_max(
                            (u64::from(total) << 32) | u64::from(done),
                            std::sync::atomic::Ordering::Relaxed,
                        );
                    },
                    &cancel_worker,
                )
            })
            .map_err(|e| e.to_string())?;
        Ok(Active::SmartCompact {
            request,
            dest,
            lossless_stage: None,
            expected_outline,
            before,
            stamp,
            cancel,
            handle,
            progress,
            last_progress: 0,
        })
    }

    fn finish_lossless_compact(
        &mut self,
        request: u64,
        dest: std::path::PathBuf,
        before: u64,
        temp: &std::path::Path,
        expected_outline: Option<Vec<crate::engine::OutlineItem>>,
    ) -> Result<(), String> {
        let after = fs::metadata(temp).map(|meta| meta.len()).unwrap_or(0);
        let same_path = same_file(&dest, &self.info.path);
        let replaced = !same_path || after < before;

        if same_path && after >= before {
            let _ = fs::remove_file(temp);
        } else if same_path {
            self.replace_document(temp, &dest)?;
            let mut info = self.saved_info(&dest);
            if let Some(outline) = expected_outline {
                info.outline = outline;
            }
            let info = Arc::new(info);
            self.bookmark_sources = (0..info.pages.len() as u32).collect();
            self.source_outline = info.outline.clone();
            self.source_title = info.title.clone();
            self.info = info.clone();
            self.source_baseline = None;
            self.modified = false;
            (self.emit)(Event::Saved {
                request,
                info,
                path: dest.clone(),
            });
        } else {
            publish_save(temp, &dest).inspect_err(|_| {
                let _ = fs::remove_file(temp);
            })?;
        }

        (self.emit)(Event::Compacted {
            request,
            path: dest,
            before,
            after,
            replaced,
        });
        Ok(())
    }

    /// Advances the active job by one page.
    pub(super) fn step(&mut self) {
        let Some(job) = self.job.take() else {
            return;
        };

        let kind = job.kind();
        let request = match &job {
            Active::Raster { request, .. }
            | Active::Estimate { request, .. }
            | Active::Export { request, .. }
            | Active::Save { request, .. }
            | Active::Extract { request, .. }
            | Active::Compact { request, .. }
            | Active::SmartCompact { request, .. } => *request,
        };
        let page_count = self.info.pages.len() as u32;

        let outcome: Result<Option<Active>, String> = match job {
            Active::Raster {
                request,
                dest,
                settings,
                pages,
                done,
                mut output,
                annotations,
            } => (|| {
                if let Some(&page) = pages.get(done) {
                    let size = self.info.pages[page as usize];
                    let stem = self
                        .info
                        .path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy();
                    let mut image = raster::render(&self.document, page, size, settings)?;
                    if let Some(anns) = annotations.as_ref().and_then(|s| s.page_visible(page)) {
                        crate::annotation::rasterize::composite_annotations_onto_rgb(
                            &mut image,
                            anns,
                            iced::Size::new(size.width, size.height),
                        );
                    }
                    output.add(&stem, page, page_count, size, &image, settings)?;
                    let total = pages.len() as u32;
                    (self.emit)(Event::Progress {
                        request,
                        kind,
                        done: (done + 1) as u32,
                        total,
                    });
                    Ok(Some(Active::Raster {
                        request,
                        dest,
                        settings,
                        pages,
                        done: done + 1,
                        output,
                        annotations,
                    }))
                } else {
                    match &mut output {
                        raster::Output::Pdf(document) => atomic_save(document, &dest)?,
                        raster::Output::Images(_) => output.publish_images(&dest)?,
                    }
                    (self.emit)(Event::Exported {
                        request,
                        path: dest,
                    });
                    Ok(None)
                }
            })(),
            Active::Estimate {
                request,
                settings,
                samples,
                done,
                bytes,
                area,
            } => {
                let estimate = (|| {
                    if done < samples.len() {
                        let page = samples[done];
                        let size = self.info.pages[page as usize];
                        let image = raster::render(&self.document, page, size, settings)?;
                        let length = raster::jpeg(&image, settings.quality)?.len() as u64;
                        Ok(Some(Active::Estimate {
                            request,
                            settings,
                            samples,
                            done: done + 1,
                            bytes: bytes + length,
                            area: area + f64::from(size.width) * f64::from(size.height),
                        }))
                    } else {
                        let total_area: f64 = self
                            .info
                            .pages
                            .iter()
                            .map(|p| f64::from(p.width) * f64::from(p.height))
                            .sum();
                        let estimated = (bytes as f64 * total_area / area.max(1.0)) as u64
                            + u64::from(page_count) * 1024
                            + 4096;
                        (self.emit)(Event::RasterEstimated {
                            doc: self.info.id,
                            request,
                            bytes: Ok(estimated),
                        });
                        Ok(None)
                    }
                })();
                match estimate {
                    Ok(next) => Ok(next),
                    Err(error) => {
                        (self.emit)(Event::RasterEstimated {
                            doc: self.info.id,
                            request,
                            bytes: Err(error),
                        });
                        Ok(None)
                    }
                }
            }
            Active::Export {
                request,
                dest,
                targets,
                done,
                mut pages,
            } => {
                if let Some(&page) = targets.get(done) {
                    let size = self.size(page).unwrap_or(PageSize {
                        width: 612.0,
                        height: 792.0,
                    });
                    pages.push(
                        self.with_passing_page(page, |page| markdown_page(page, size))
                            .unwrap_or_else(|| {
                                markdown::Page::new(&Default::default(), size, Vec::new())
                            }),
                    );

                    let total = targets.len() as u32;
                    (self.emit)(Event::Progress {
                        request,
                        kind,
                        done: (done + 1) as u32,
                        total,
                    });

                    Ok(Some(Active::Export {
                        request,
                        dest,
                        targets,
                        done: done + 1,
                        pages,
                    }))
                } else {
                    let is_full_order = targets.len() == page_count as usize
                        && targets
                            .iter()
                            .enumerate()
                            .all(|(index, &page)| page == index as u32);
                    let output = if is_full_order {
                        markdown::render(&pages, &self.info.outline)
                    } else {
                        let remapped = remap_outline(&self.info.outline, &targets);
                        markdown::render(&pages, &remapped)
                    };

                    match atomic_write(&dest, output.as_bytes()) {
                        Ok(()) => {
                            (self.emit)(Event::Exported {
                                request,
                                path: dest,
                            });
                            Ok(None)
                        }
                        Err(error) => Err(error.to_string()),
                    }
                }
            }
            Active::Save {
                request,
                dest,
                annotations,
                bookmarks,
                bookmark_use_source,
            } => match self.save_current(dest.clone(), annotations, bookmarks, bookmark_use_source)
            {
                Ok(info) => {
                    (self.emit)(Event::Saved {
                        request,
                        info,
                        path: dest,
                    });
                    Ok(None)
                }
                Err(error) => Err(error),
            },
            Active::Compact {
                request,
                dest,
                smart,
                annotations,
                bookmarks,
                bookmark_use_source,
            } => (|| {
                if let Some((preset, use_source)) = smart {
                    return self
                        .start_smart_compact(
                            request,
                            Some(dest),
                            (preset, use_source),
                            annotations.as_ref(),
                            Arc::new(std::sync::atomic::AtomicBool::new(false)),
                            &bookmarks,
                        )
                        .map(Some);
                }
                if let Some(error) =
                    super::document::refuse_derived_overwrite(&self.info.path, &dest)
                {
                    return Err(error);
                }
                let before = fs::metadata(&self.info.path)
                    .map(|meta| meta.len())
                    .unwrap_or(0);
                let stamp = crate::engine::smart_compression::source_stamp(&self.info.path);
                let stamped = self.document_with_annotations(annotations.as_ref())?;
                let doc_to_save = stamped.as_ref().unwrap_or(&self.document);
                let stage = Arc::new(LosslessStage(stage_save(doc_to_save, &dest)?));
                drop(stamped);
                let expected_outline = if let Some((bytes, outline)) = self
                    .optional_bookmark_output(
                        annotations.as_ref(),
                        &bookmarks,
                        bookmark_use_source,
                    )? {
                    atomic_write(&stage.0, &bytes).map_err(|e| e.to_string())?;
                    Some(outline)
                } else {
                    None
                };
                let worker_stage = stage.clone();
                let progress = Arc::new(std::sync::atomic::AtomicU64::new(0));
                let progress_worker = progress.clone();
                let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let cancel_worker = cancel.clone();
                // Preserve the original lossless path for signed documents. The
                // optional image optimization never operates on their snapshot.
                let optimize = self.document.signatures().is_empty();
                let handle = std::thread::Builder::new()
                    .name("pdf-lossless-predictor".into())
                    .spawn(move || {
                        if !optimize {
                            return Ok(Vec::new());
                        }
                        crate::engine::smart_compression::lossless_predict_file(
                            &worker_stage.0,
                            |done, total| {
                                progress_worker.fetch_max(
                                    (u64::from(total) << 32) | u64::from(done),
                                    std::sync::atomic::Ordering::Relaxed,
                                );
                            },
                            &cancel_worker,
                        )
                    })
                    .map_err(|e| e.to_string())?;
                Ok(Some(Active::SmartCompact {
                    request,
                    dest: Some(dest),
                    lossless_stage: Some(stage),
                    expected_outline,
                    before,
                    stamp,
                    cancel,
                    handle,
                    progress,
                    last_progress: 0,
                }))
            })(),
            Active::SmartCompact {
                request,
                dest,
                lossless_stage,
                expected_outline,
                before,
                stamp,
                cancel,
                handle,
                progress,
                mut last_progress,
            } => {
                if handle.is_finished() {
                    match handle.join() {
                        Ok(Ok(_)) if cancel.load(std::sync::atomic::Ordering::Relaxed) => Ok(None),
                        Ok(Ok(output)) => (|| {
                            if let Some(stage) = lossless_stage {
                                let dest = dest.ok_or("Missing lossless destination")?;
                                if stamp
                                    != crate::engine::smart_compression::source_stamp(
                                        &self.info.path,
                                    )
                                {
                                    return Err(crate::i18n::pick(
                                        "压缩期间原文件已变化，请重试。",
                                        "Source changed during compression.",
                                    )
                                    .into());
                                }
                                if !output.is_empty() {
                                    atomic_write(&stage.0, &output).map_err(|e| e.to_string())?;
                                }
                                self.finish_lossless_compact(
                                    request,
                                    dest,
                                    before,
                                    &stage.0,
                                    expected_outline,
                                )
                                .map(|()| None)
                            } else {
                                self.finish_smart_compress(
                                    request,
                                    dest,
                                    before,
                                    stamp,
                                    output,
                                    expected_outline,
                                )
                                .map(|()| None)
                            }
                        })(),
                        Ok(Err(error)) => Err(error),
                        Err(_) => Err(crate::i18n::pick(
                            "压缩任务异常退出。",
                            "Compression worker failed.",
                        )
                        .into()),
                    }
                } else {
                    let current = progress.load(std::sync::atomic::Ordering::Relaxed);
                    if current != last_progress {
                        last_progress = current;
                        (self.emit)(Event::Progress {
                            request,
                            kind,
                            done: current as u32,
                            total: (current >> 32) as u32,
                        });
                    }
                    Ok(Some(Active::SmartCompact {
                        request,
                        dest,
                        lossless_stage,
                        expected_outline,
                        before,
                        stamp,
                        cancel,
                        handle,
                        progress,
                        last_progress,
                    }))
                }
            }
            Active::Extract {
                request,
                dest,
                total,
                output,
            } => match atomic_save(&output, &dest) {
                Ok(()) => {
                    (self.emit)(Event::Extracted {
                        request,
                        path: dest,
                        pages: total,
                    });
                    Ok(None)
                }
                Err(error) => Err(error),
            },
        };

        match outcome {
            Ok(next) => self.job = next,
            Err(error) => (self.emit)(Event::JobFailed {
                request,
                kind,
                error,
            }),
        }
    }
}

fn resolve_export_pages(pages: Option<Vec<u32>>, page_count: u32) -> Result<Vec<u32>, String> {
    if page_count == 0 {
        return Err(
            crate::i18n::pick("文档没有可导出的页面", "Document has no pages to export").into(),
        );
    }
    match pages {
        None => Ok((0..page_count).collect()),
        Some(list) => {
            let valid = !list.is_empty()
                && list.iter().all(|page| *page < page_count)
                && list.iter().copied().collect::<HashSet<_>>().len() == list.len();
            if valid {
                Ok(list)
            } else {
                Err(
                    crate::i18n::pick("选中的导出页面无效", "Invalid pages selected for export")
                        .into(),
                )
            }
        }
    }
}
