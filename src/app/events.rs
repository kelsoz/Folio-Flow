//! Engine event ingestion, edit completion, scroll-test driver, and keyboard shortcut handling.

use super::*;

impl App {
    pub(super) fn engine_event(&mut self, event: engine::Event) -> Task<Message> {
        let current = self.document().map(|doc| doc.id);

        match event {
            engine::Event::Opened { request, info } => {
                if !self
                    .tab
                    .opening
                    .as_ref()
                    .is_some_and(|opening| opening.request == request && opening.path == info.path)
                {
                    return Task::none();
                }
                trace::mark("opened received");
                self.tab.opening = None;
                self.tab.annotation.clear_document();
                self.tab.bookmarks = super::bookmarks::BookmarkSession::default();
                self.gesture.annotation_consumed_press = false;
                self.gesture.annotation_space_held = false;
                self.motion.set_annotation(false);
                let doc = info;

                if self.remember_reading
                    && let Some(path) = &self.reading_path
                {
                    self.reading_store = crate::reading::Store::load(path);
                }
                let image = crate::formats::is_image(&doc.path);
                if image {
                    let sidebar = if self.tab.view_mode == ViewMode::Organizer {
                        self.tab.reader_sidebar_open
                    } else {
                        self.sidebar.open
                    };
                    self.pdf_layout_before_image
                        .get_or_insert((sidebar, self.tab.viewer.is_double_page()));
                } else {
                    self.restore_pdf_layout();
                }
                let restore = if !image
                    && self.remember_reading
                    && self.options.page.is_none()
                    && self.options.zoom.is_none()
                    && self.options.screenshot.is_none()
                {
                    self.reading_store.get(&doc.path)
                } else {
                    None
                };
                let opened_path = doc.path.clone();
                if crate::formats::is_word(&opened_path) {
                    self.toast = None;
                }
                let defaults = self.opening_reading_defaults();
                let remembered_page = restore.as_ref().map(|position| position.page);
                present(
                    &mut self.tab.viewer,
                    &mut self.sidebar,
                    &mut self.options,
                    doc,
                    defaults,
                );
                self.record_recent(opened_path);
                self.sync_instance_documents();
                if let Some(position) = restore {
                    self.tab.viewer.restore_reading_progress(&position);
                    trace::note(|| {
                        format!(
                            "reading restored: page={}, top={}",
                            position.page + 1,
                            position.top
                        )
                    });
                }
                let tab = &mut *self.tab;
                tab.order.reset(tab.viewer.page_count());
                tab.edits.reset(tab.viewer.page_count());
                tab.viewer_order.reset(tab.viewer.page_count());
                self.sync_wheel_zoom();
                self.tab.navigation.clear();
                self.tab.pending_edit = None;
                self.tab.pending_job = None;
                self.edit_animation = None;
                self.close_more_menu();
                if !image && let Some(track) = defaults.organizer_track {
                    self.tab.organizer.track = track;
                }
                self.set_view(
                    if !image
                        && (self.options.organizer
                            || defaults.layout == Some(DefaultLayout::Organizer))
                    {
                        ViewMode::Organizer
                    } else {
                        ViewMode::Reader
                    },
                );
                if !image && let Some(open) = defaults.sidebar_open {
                    self.tab.reader_sidebar_open = open;
                    self.sidebar.open = open && self.tab.view_mode == ViewMode::Reader;
                    // Open at the final geometry; do not prefetch a differently
                    // sized first page while a hidden sidebar animates in/out.
                    self.motion.sidebar =
                        crate::motion::Spring::new(if self.sidebar.open { 1.0 } else { 0.0 });
                    self.sync_reader_viewport();
                }
                if image {
                    self.sidebar.open = false;
                    self.tab.reader_sidebar_open = false;
                    self.motion.set_sidebar(false);
                    self.tab.viewer.set_fit(Fit::Page);
                    if self
                        .document()
                        .and_then(|d| d.path.extension())
                        .is_some_and(|e| {
                            e.eq_ignore_ascii_case("tif") || e.eq_ignore_ascii_case("tiff")
                        })
                    {
                        self.notify(
                            self.language
                                .pick("TIFF 以首页静态图打开", "Showing the first TIFF page"),
                            Tone::Info,
                        );
                    }
                }
                if self.tab.view_mode == ViewMode::Reader {
                    // Prime `viewer.needed` before subsequent `Event::Tile`s in
                    // the same `drain()` batch arrive, so `plan()`'s prefetch
                    // tiles do not evict the first screen under the 8 MiB floor.
                    let _ = self.tab.viewer.wanted(0..0);
                }
                let tab = &mut *self.tab;
                tab.organizer.set_document(tab.viewer.page_count());
                if tab.view_mode == ViewMode::Organizer
                    && let Some(page) = remembered_page
                    && tab.viewer.page_count() > 0
                {
                    let slot = page.min(tab.viewer.page_count() - 1);
                    let source = tab.order.source_at(slot);
                    tab.organizer
                        .select(source, keyboard::Modifiers::default(), &tab.order);
                    tab.organizer
                        .reveal_source(source, tab.viewer.page_count(), &tab.order);
                }

                self.refresh_page_input();
                self.sync_active_tab_slot();
                self.sync_instance_documents();

                if let Some(query) = self.options.find.take() {
                    self.tab.find.open = true;
                    self.tab.find.query = query;
                }

                // The find bar stays open across documents, on its query.
                if self.tab.find.open {
                    self.search();
                }

                let print = if std::mem::take(&mut self.options.print) {
                    Task::done(Message::Print)
                } else {
                    Task::none()
                };

                return Task::batch([sidebar::reset_scroll(), print]);
            }
            engine::Event::Imported {
                request,
                info,
                first_source,
                count,
                slot,
            } => {
                let tab = &mut *self.tab;
                let Some(pending) = tab.pending_edit.as_ref() else {
                    return Task::none();
                };
                if pending.request != request || !pending.imported {
                    return Task::none();
                }
                let split = pending.split.clone();
                let mut next = tab.edits.current().clone();
                next.order.insert_sources(first_source, count, slot);
                if let Some(split) = &split {
                    next.set_source_crop(split.source, split.first);
                    next.set_rotation(split.source, split.turns);
                    if count > 0 {
                        next.set_source_crop(first_source, split.second);
                        next.set_rotation(first_source, split.turns);
                    }
                }
                tab.edits.commit(next);
                if let Some(pending) = tab.pending_edit.as_mut() {
                    if let Some(split) = &split {
                        pending.focus = Some(split.source);
                        pending.selection = vec![split.source, first_source];
                    } else {
                        pending.focus = Some(first_source);
                        pending.selection = (first_source..first_source + count).collect();
                    }
                }
                self.record_page_edit_undo();
                self.clone_drag_slot = None;
                self.external_drop = file_drop::State {
                    settling_doc: Some(info.id),
                    ..file_drop::State::default()
                };
                let pending = self.tab.pending_edit.take().unwrap();
                self.complete_edit(info, pending);
                if split.is_some() {
                    self.notify(
                        self.language.pick("已分成两页", "Split into two pages"),
                        Tone::Info,
                    );
                } else {
                    self.notify(self.language.inserted_pages(count), Tone::Info);
                }
            }
            engine::Event::Edited { request, info } => {
                let Some(pending) = self.tab.pending_edit.as_ref() else {
                    return Task::none();
                };
                if pending.request != request || pending.imported {
                    return Task::none();
                }
                let pending = self.tab.pending_edit.take().unwrap();
                self.complete_edit(info, pending);
            }
            engine::Event::EditFailed {
                request,
                doc,
                error,
            } => {
                let Some(pending) = self.tab.pending_edit.as_ref() else {
                    return Task::none();
                };
                if pending.request != request || pending.doc != doc {
                    return Task::none();
                }
                let pending = self.tab.pending_edit.take().unwrap();
                self.clone_drag_slot = None;
                self.external_drop = file_drop::State::default();
                self.tab.edits.restore(pending.previous);
                self.tab.order = self.tab.edits.current().order.clone();
                self.edit_animation = None;
                self.notify(self.language.cannot_edit(&error), Tone::Error);
            }
            engine::Event::AnnotationsLoaded { doc, loaded } => {
                if Some(doc) == current {
                    self.tab.annotation.load_document_annotations(loaded);
                }
            }
            engine::Event::PasswordRequired {
                request,
                path,
                wrong_password,
            } => {
                if !self
                    .tab
                    .opening
                    .as_ref()
                    .is_some_and(|opening| opening.request == request && opening.path == path)
                {
                    return Task::none();
                }
                self.tab.opening = None;
                self.toast = None;
                return self.show_password_dialog(path, wrong_password);
            }
            engine::Event::OpenFailed {
                request,
                path,
                error,
            } => {
                if !self
                    .tab
                    .opening
                    .as_ref()
                    .is_some_and(|opening| opening.request == request && opening.path == path)
                {
                    return Task::none();
                }
                self.tab.opening = None;
                if !path.exists() {
                    self.remove_recent(&path);
                }
                let fallback_task = if self.tab_slots.len() > 1 && self.document().is_none() {
                    self.close_tab_now(self.active_tab_index())
                } else {
                    if self.document().is_none() && !self.options.demo_tabs {
                        self.tab_slots.clear();
                        self.tab.return_to_welcome();
                        self.active_tab_id = None;
                    }
                    Task::none()
                };
                self.sync_instance_documents();

                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();

                self.notify(self.language.cannot_open(&name, &error), Tone::Error);
                return fallback_task;
            }
            engine::Event::Tile {
                doc,
                key,
                bitmap,
                lcd_text,
            } if Some(doc) == current => {
                if lcd_text
                    == (self.hidden.font_rendering == crate::preferences::FontRendering::Sharp)
                {
                    trace::mark("first tile received");
                    self.tab.viewer.insert_tile(key, bitmap);
                } else {
                    // A tile already rendering when the preference changed
                    // must not repopulate the newly invalidated cache.
                    self.tab.viewer.acknowledge_tile();
                }
            }
            engine::Event::Thumbnail { doc, page, bitmap } if Some(doc) == current => {
                self.tab.viewer.insert_thumbnail(page, bitmap);
            }
            engine::Event::Text { doc, page, text } if Some(doc) == current => {
                self.tab.viewer.insert_text(page, text);
            }
            engine::Event::Matches {
                doc,
                search,
                matches,
            } if Some(doc) == current && search == self.tab.find.id => {
                self.tab.viewer.add_matches(matches);
            }
            engine::Event::SearchDone {
                doc,
                search,
                capped,
            } if Some(doc) == current && search == self.tab.find.id => {
                trace::note(|| format!("search done: {} matches", self.tab.viewer.match_count()));
                self.tab.find.searching = false;
                self.tab.find.capped = capped;
                self.tab.viewer.finish_search();
            }
            engine::Event::Tile { .. }
            | engine::Event::Thumbnail { .. }
            | engine::Event::Text { .. }
            | engine::Event::Matches { .. }
            | engine::Event::SearchDone { .. } => {}
            engine::Event::Progress {
                request,
                kind,
                done,
                total,
            } => {
                if let Some(stage) = self.dialog.as_mut().and_then(|d| d.smart_stage.as_mut())
                    && stage.request == request
                    && Some(stage.doc) == current
                    && stage.result.is_none()
                {
                    stage.progress = Some(done as f32 / total.max(1) as f32);
                    return Task::none();
                }
                if !self.pending_job_matches(request, kind, None) {
                    return Task::none();
                }
                let label = match kind {
                    JobKind::Export => self
                        .language
                        .pick("正在导出 Markdown…", "Exporting Markdown…"),
                    JobKind::Save => self.language.pick("正在保存 PDF…", "Saving PDF…"),
                    JobKind::Extract => self.language.pick("正在提取页面…", "Extracting pages…"),
                    JobKind::Compact => self.language.pick("正在压缩 PDF…", "Compressing PDF…"),
                    JobKind::Raster => self.language.pick("正在导出页面…", "Exporting pages…"),
                };

                self.toast = Some(Toast {
                    text: label.into(),
                    tone: Tone::Info,
                    expires: None,
                    progress: Some(done as f32 / total.max(1) as f32),
                    action: None,
                });
            }
            engine::Event::Copied(text) => {
                if !text.is_empty() {
                    self.notify(
                        self.language.pick("已复制到剪贴板", "Copied to clipboard"),
                        Tone::Info,
                    );
                    return iced::clipboard::write(text);
                }
            }
            engine::Event::PagesCopied { request, .. } => {
                if self
                    .tab
                    .page_copy
                    .is_some_and(|(pending, _)| pending == request)
                {
                    self.tab.page_copy = None;
                }
            }
            engine::Event::RasterEstimated {
                doc,
                request,
                bytes,
            } => self.apply_raster_estimate(doc, request, bytes),
            engine::Event::SmartPrepared {
                doc,
                request,
                prepared,
            } => {
                if let Some(stage) = self.dialog.as_mut().and_then(|d| d.smart_stage.as_mut())
                    && stage.request == request
                    && stage.doc == doc
                    && Some(doc) == current
                {
                    stage.progress = Some(1.0);
                    stage.result = Some(Ok(prepared));
                }
            }
            engine::Event::Exported { request, path } => {
                let Some(job) = self
                    .take_pending_job(request, JobKind::Export, Some(&path))
                    .or_else(|| self.take_pending_job(request, JobKind::Raster, Some(&path)))
                else {
                    return Task::none();
                };
                if Some(job.doc) != current {
                    return Task::none();
                }
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();

                self.notify(self.language.exported_file(&name), Tone::Info);
            }
            engine::Event::Saved {
                request,
                info,
                path,
            } => {
                if Some(info.id) != current {
                    return Task::none();
                }
                if self.pending_job_matches(request, JobKind::Compact, Some(&path)) {
                    self.apply_saved_document(info);
                    return Task::none();
                }
                if !self.pending_job_matches(request, JobKind::Save, Some(&path)) {
                    return Task::none();
                }
                let job = self.tab.pending_job.take().unwrap();
                if job.doc != info.id {
                    return Task::none();
                }
                self.apply_saved_document(info);
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.notify(self.language.saved_file(&name), Tone::Info);
                if self.jobs.leave_after_save
                    && let Some(action) = self.jobs.leave_action.take()
                {
                    return self.finish_leave(action);
                }
            }
            engine::Event::Extracted {
                request,
                path,
                pages,
            } => {
                let Some(job) = self.take_pending_job(request, JobKind::Extract, Some(&path))
                else {
                    return Task::none();
                };
                if Some(job.doc) != current {
                    return Task::none();
                }
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.notify(self.language.extracted_pages(pages, &name), Tone::Info);
            }
            engine::Event::Compacted {
                request,
                path,
                before,
                after,
                replaced,
            } => {
                let Some(job) = self.take_pending_job(request, JobKind::Compact, Some(&path))
                else {
                    return Task::none();
                };
                if Some(job.doc) != current {
                    return Task::none();
                }
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let before_text = format_bytes(before);
                let after_text = format_bytes(after);
                let message = if !replaced {
                    self.language
                        .compact_kept_original(&after_text, &before_text)
                } else if after < before {
                    let saved = (before - after) as f64 / before as f64 * 100.0;
                    self.language
                        .compact_reduced(&name, &before_text, &after_text, saved)
                } else {
                    self.language
                        .compact_copy_not_smaller(&name, &after_text, &before_text)
                };
                self.notify(message, Tone::Info);
            }
            engine::Event::JobFailed {
                request,
                kind,
                error,
            } => {
                if let Some(stage) = self.dialog.as_mut().and_then(|d| d.smart_stage.as_mut())
                    && stage.request == request
                    && Some(stage.doc) == current
                    && stage.result.is_none()
                {
                    stage.result = Some(Err(error));
                    return Task::none();
                }
                if let Some(job) = self.take_pending_job(request, kind, None) {
                    if Some(job.doc) != current {
                        return Task::none();
                    }
                    if kind == JobKind::Save {
                        self.jobs.leave_action = None;
                        self.jobs.leave_after_save = false;
                    }
                } else {
                    return Task::none();
                }
                let what = match kind {
                    JobKind::Export => self.language.pick("导出失败", "Export failed"),
                    JobKind::Save => self.language.pick("保存失败", "Save failed"),
                    JobKind::Extract => self.language.pick("提取失败", "Extract failed"),
                    JobKind::Compact => self.language.pick("压缩失败", "Compression failed"),
                    JobKind::Raster => self.language.pick("图片导出失败", "Image export failed"),
                };

                self.notify(self.language.job_failed(what, &error), Tone::Error);
            }
        }

        Task::none()
    }

    pub(super) fn print_event(&mut self, event: engine::PrintEvent) {
        match event {
            engine::PrintEvent::Progress {
                request,
                done,
                total,
            } => {
                let Some(print) = self.jobs.pending_print.as_mut() else {
                    return;
                };
                if print.request != request {
                    return;
                }
                print.last_progress_at = Instant::now();
                print.slow_warned = false;
                self.set_print_toast(
                    self.language.pick("正在打印…", "Printing…"),
                    done as f32 / total.max(1) as f32,
                );
            }
            engine::PrintEvent::Finished { request, cancelled } => {
                if !self
                    .jobs
                    .pending_print
                    .as_ref()
                    .is_some_and(|print| print.request == request)
                {
                    return;
                }
                self.jobs.pending_print = None;
                if cancelled {
                    if self
                        .toast
                        .as_ref()
                        .is_some_and(|toast| toast.expires.is_none() && toast.progress.is_some())
                    {
                        self.toast = None;
                    }
                } else {
                    self.notify(
                        self.language.pick("已发送至打印机", "Sent to printer"),
                        Tone::Info,
                    );
                }
            }
            engine::PrintEvent::Failed { request, error } => {
                if !self
                    .jobs
                    .pending_print
                    .as_ref()
                    .is_some_and(|print| print.request == request)
                {
                    return;
                }
                self.jobs.pending_print = None;
                self.notify(
                    format!(
                        "{}：{error}",
                        self.language.pick("打印失败", "Print failed")
                    ),
                    Tone::Error,
                );
            }
        }
    }

    pub(super) fn pending_job_matches(
        &self,
        request: u64,
        kind: JobKind,
        path: Option<&PathBuf>,
    ) -> bool {
        self.tab.pending_job.as_ref().is_some_and(|job| {
            job.request == request
                && self.document().map(|doc| doc.id) == Some(job.doc)
                && job.kind == kind
                && path.is_none_or(|path| path == &job.path)
        })
    }

    pub(super) fn take_pending_job(
        &mut self,
        request: u64,
        kind: JobKind,
        path: Option<&PathBuf>,
    ) -> Option<PendingJob> {
        self.pending_job_matches(request, kind, path)
            .then(|| self.tab.pending_job.take().unwrap())
    }

    pub(super) fn complete_edit(&mut self, info: Arc<DocInfo>, pending: PendingEdit) {
        let PendingEdit {
            previous,
            animation,
            focus,
            selection,
            ..
        } = pending;
        let offset = self.tab.organizer.offset;
        let invalidated: Vec<_> = previous
            .current()
            .order
            .as_sources()
            .iter()
            .copied()
            .filter(|source| {
                rotation(previous.current(), *source) != rotation(self.tab.edits.current(), *source)
            })
            .collect();

        let retain_canvas_position = self.tab.viewer.single_page_canvas() && info.pages.len() > 1;
        let tab = &mut *self.tab;
        tab.viewer.set_document_after_edit(
            info.clone(),
            &previous.current().order,
            &tab.edits.current().order,
            &invalidated,
        );
        self.sync_wheel_zoom();
        self.sidebar.update_page_document(&info);
        self.tab.order = self.tab.edits.current().order.clone();
        self.tab.viewer_order = self.tab.edits.current().order.clone();
        self.refresh_bookmarks();
        self.sidebar
            .clamp_pages(&self.tab.order, &self.tab.viewer_order);
        let tab = &mut *self.tab;
        tab.organizer.set_document(tab.viewer.page_count());
        tab.organizer.offset = offset;
        tab.organizer.clamp(tab.viewer.page_count());

        let selected: Vec<_> = selection
            .into_iter()
            .filter(|source| self.edit_slot(*source).is_some())
            .collect();
        let focus_slot = focus.and_then(|source| self.edit_slot(source));

        match self.tab.view_mode {
            ViewMode::Reader => {
                if !retain_canvas_position && let Some(slot) = focus_slot {
                    self.navigate(navigation::Request {
                        destination: navigation::Destination::LoadedSlot {
                            page: slot,
                            top: None,
                        },
                        effect: navigation::Effect::Immediate,
                        record: false,
                    });
                }
            }
            ViewMode::Organizer => {
                self.tab.organizer.selected.clear();
                self.tab.organizer.selected.extend(selected.iter().copied());
                self.tab.organizer.anchor = focus
                    .filter(|source| self.edit_slot(*source).is_some())
                    .or_else(|| selected.first().copied());
                if let Some(anchor) = self.tab.organizer.anchor {
                    let tab = &mut *self.tab;
                    tab.organizer
                        .reveal_source(anchor, tab.viewer.page_count(), &tab.order);
                }
            }
        }

        if let Some(mut animation) = animation {
            animation.restart();
            self.edit_animation = Some(animation);
        }

        self.refresh_page_input();
        if self.tab.find.open {
            self.search();
        }
    }

    pub(super) fn apply_saved_document(&mut self, info: Arc<DocInfo>) {
        let selected: Vec<_> = self
            .tab
            .organizer
            .selected
            .iter()
            .filter_map(|source| self.edit_slot(*source))
            .collect();
        let anchor = self
            .tab
            .organizer
            .focused()
            .and_then(|source| self.edit_slot(source));
        self.tab.viewer.update_document_info(info.clone());
        self.tab.bookmarks = super::bookmarks::BookmarkSession::default();
        self.record_recent(info.path.clone());
        self.sync_active_tab_slot();
        self.sync_instance_documents();
        self.sidebar.update_document(&info);
        let tab = &mut *self.tab;
        let saved_sources = tab.viewer_order.as_sources().to_vec();
        tab.annotation.remap_after_save(
            &saved_sources,
            |source| tab.edits.current().rotation_of(source),
            |source| {
                tab.edits
                    .current()
                    .crop_of(source)
                    .unwrap_or(crate::engine::NormalizedCrop::FULL)
            },
            |slot| {
                let sz = tab.viewer.size(slot);
                Size::new(sz.width, sz.height)
            },
        );
        tab.undo_timeline.clear();
        tab.redo_timeline.clear();
        tab.navigation.remap_after_save(&tab.viewer_order);
        tab.order.reset(tab.viewer.page_count());
        tab.edits.reset(tab.viewer.page_count());
        tab.viewer_order.reset(tab.viewer.page_count());
        self.sidebar
            .clamp_pages(&self.tab.order, &self.tab.viewer_order);
        if self.tab.view_mode == ViewMode::Organizer {
            self.tab.organizer.selected.clear();
            self.tab.organizer.selected.extend(selected.iter().copied());
            self.tab.organizer.anchor = anchor.or_else(|| selected.first().copied());
        }
    }

    /// Advances the scroll test by a frame; at its end, reports and quits.
    pub(super) fn scroll_test_frame(&mut self, now: Instant) -> Task<Message> {
        let frames = self.options.scroll_test.unwrap_or(0) as usize;

        let Some(test) = self.probe.scroll_test.as_mut() else {
            return Task::none();
        };

        test.intervals
            .push(now.duration_since(test.last).as_secs_f32() * 1000.0);
        test.last = now;
        test.incomplete += test.missing as u32;

        if test.intervals.len() <= frames {
            self.tab.viewer.scroll_by(0.0, SCROLL_TEST_STEP);
            return Task::none();
        }

        // The first interval runs from the end of loading, not from a frame.
        let mut intervals = test.intervals.split_off(1);
        let incomplete = test.incomplete;
        let slowest = intervals
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or(0, |(frame, _)| frame + 1);

        intervals.sort_by(f32::total_cmp);

        let at =
            |quantile: f32| intervals[((intervals.len() - 1) as f32 * quantile).round() as usize];

        trace::note(|| {
            format!(
                "scroll test: {} frames, interval p50 {:.2} ms, p95 {:.2} ms, p99 {:.2} ms, \
                 max {:.2} ms at frame {slowest}; {incomplete} frames with tiles in view missing",
                intervals.len(),
                at(0.5),
                at(0.95),
                at(0.99),
                at(1.0),
            )
        });
        trace::memory("after scrolling");
        trace::note(|| self.tab.viewer.cache_report());

        // Stay a while, to see what is still held once things have settled.
        self.probe.scroll_test = None;
        self.options.scroll_test = None;
        self.probe.resting_since = Some(Instant::now());

        Task::none()
    }

    #[cfg(test)]
    pub(super) fn document_shortcut(
        &self,
        key: &Key,
        modifiers: keyboard::Modifiers,
    ) -> Option<Message> {
        shortcuts::resolve_document_shortcut(key, modifiers)
            .and_then(shortcuts::ShortcutAction::into_message)
    }

    pub(super) fn shortcut_context(&self) -> shortcuts::ShortcutContext {
        shortcuts::ShortcutContext {
            dialog_open: self.dialog.is_some(),
            presenting: self.presenting(),
            find_open: self.tab.find.open,
            view_mode: self.tab.view_mode,
            annotation_mode: self.tab.annotation.mode_open,
            annotation_selected: self.tab.annotation.selected().is_some(),
            annotation_text_editing: self.tab.annotation.is_text_editing(),
            tab_count: self.live_tab_count(),
        }
    }

    pub(super) fn key_pressed(
        &mut self,
        key: Key,
        modifiers: keyboard::Modifiers,
    ) -> Task<Message> {
        use shortcuts::ShortcutAction;

        if self.tab.bookmarks.renaming.is_some() {
            return if matches!(key, Key::Named(Named::Escape)) {
                self.handle_escape()
            } else {
                Task::none()
            };
        }
        if modifiers.is_empty()
            && matches!(key, Key::Named(Named::F2))
            && self.dialog.is_none()
            && !self.tab.find.open
            && !self.tab.annotation.is_text_editing()
            && !self.tab.annotation.mode_open
            && self.tab.crop.is_none()
            && self.bookmarks_editable()
            && let Some(id) = self.tab.bookmarks.selected
        {
            return self.begin_bookmark_rename(id);
        }

        if self.tab.crop.is_some()
            && self.dialog.is_none()
            && !self.tab.find.open
            && modifiers.is_empty()
            && matches!(key, Key::Named(Named::Enter))
        {
            return self.handle(Message::Crop(crate::ui::crop::Message::Apply));
        }

        let Some(action) = shortcuts::resolve(self.shortcut_context(), &key, modifiers) else {
            return Task::none();
        };

        if let Some(message) = action.into_message() {
            return self.handle(message);
        }

        match action {
            ShortcutAction::PresentationStep(direction) => {
                return self.presentation_step(direction);
            }
            ShortcutAction::PresentationEdge { end } => {
                let page = if end {
                    self.tab.viewer.page_count().saturating_sub(1)
                } else {
                    0
                };
                self.navigate(navigation::Request {
                    destination: navigation::Destination::LoadedSlot { page, top: None },
                    effect: navigation::Effect::Present,
                    record: false,
                });
            }
            ShortcutAction::StartPresentation { from_current } => {
                return self.start_presentation(from_current);
            }
            ShortcutAction::FindStep {
                step,
                switch_to_reader,
            } => {
                if switch_to_reader {
                    self.set_view(ViewMode::Reader);
                }
                return self.handle(Message::Find(crate::app::FindMessage::Step(step)));
            }
            ShortcutAction::AnnotationSpaceDown => {
                self.gesture.annotation_space_held = true;
                self.gesture.reader_space_held = false;
            }
            ShortcutAction::ReaderHandDown => {
                self.gesture.reader_space_held = true;
            }
            ShortcutAction::AnnotationSelectTool(tool) => {
                let effect = self
                    .tab
                    .annotation
                    .update(AnnotationMessage::SelectTool(tool));
                if self.tab.annotation.mode_open {
                    self.motion
                        .set_annotation_popover(self.tab.annotation.should_show_properties());
                }
                if effect.recorded_edit {
                    self.record_annotation_undo();
                }
                if effect.focus_document {
                    return iced::widget::operation::focus(iced::widget::Id::new("document"));
                }
            }
            ShortcutAction::AnnotationDeleteSelected => {
                if self.tab.annotation.delete_selected() {
                    self.record_annotation_undo();
                }
            }
            ShortcutAction::AnnotationNudge { dx_px, dy_px } => {
                if let Some((source, _)) = self.tab.annotation.selected()
                    && let Some(view) = self.annotation_page_view(source)
                    && self.tab.annotation.nudge_selected(view, dx_px, dy_px)
                {
                    self.record_annotation_undo();
                }
            }
            ShortcutAction::AnnotationPaste => {
                self.paste_annotation_from_clipboard();
            }
            ShortcutAction::CopySelection => {
                if let Some((from, to, granularity)) = self.tab.viewer.selection() {
                    self.tab.engine.copy(from, to, granularity);
                } else {
                    self.copy_pages_to_clipboard();
                }
            }
            ShortcutAction::CopyPages => self.copy_pages_to_clipboard(),
            ShortcutAction::PastePages => self.paste_pages_from_clipboard(),
            ShortcutAction::ReaderSelectAll => self.tab.viewer.select_all(),
            ShortcutAction::StepPage(step) => self.tab.viewer.step_page(step),
            ShortcutAction::ScrollBy { dx, dy } => self.tab.viewer.scroll_by(dx, dy),
            ShortcutAction::ScrollViewport(ratio) => self.tab.viewer.scroll_by_viewport(ratio),
            ShortcutAction::JumpEdge { end } => {
                self.jump(navigation::Destination::Edge { end });
            }
            ShortcutAction::OrganizerSelectAll => {
                let count = self.tab.viewer.page_count();
                let tab = &mut *self.tab;
                tab.organizer.select_all(count, &tab.order);
            }
            ShortcutAction::OrganizerGridDelta(delta) => {
                let count = self.tab.viewer.page_count();
                self.tab.organizer.track = (self.tab.organizer.track + delta)
                    .clamp(organizer::MIN_TRACK, organizer::MAX_TRACK);
                self.tab.organizer.clamp(count);
            }
            ShortcutAction::OrganizerGridReset => {
                let count = self.tab.viewer.page_count();
                self.tab.organizer.track = organizer::DEFAULT_TRACK;
                self.tab.organizer.clamp(count);
            }
            ShortcutAction::OrganizerMove { cols, rows } => {
                let count = self.tab.viewer.page_count();
                let columns = self.tab.organizer.columns().max(1) as i32;
                let tab = &mut *self.tab;
                tab.organizer
                    .move_by(cols + rows * columns, count, &tab.order);
            }
            ShortcutAction::OrganizerScrollViewport(ratio) => {
                let count = self.tab.viewer.page_count();
                let tab = &mut *self.tab;
                tab.organizer
                    .scroll_by(tab.organizer.size.height * ratio, count);
            }
            ShortcutAction::OrganizerEdge { end } => {
                let count = self.tab.viewer.page_count();
                let delta = if end { count as i32 } else { -(count as i32) };
                let tab = &mut *self.tab;
                tab.organizer.move_by(delta, count, &tab.order);
            }
            ShortcutAction::ReopenClosedTab => return self.reopen_closed_tab(),
            ShortcutAction::OrganizerOpenFocused => {
                if let Some(source) = self.tab.organizer.focused()
                    && self.viewer_slot(source).is_some()
                {
                    self.set_view(ViewMode::Reader);
                    self.navigate(navigation::Request {
                        destination: navigation::Destination::Source(source),
                        effect: navigation::Effect::Immediate,
                        record: false,
                    });
                }
            }
            _ => {}
        }

        Task::none()
    }
}
