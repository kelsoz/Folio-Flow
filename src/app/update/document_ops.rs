//! Document open/close/save/extract/print, page edits/crop, and external file drag-and-drop.

use super::super::*;

impl App {
    pub(super) fn handle_open_dialog(&mut self) -> Task<Message> {
        self.close_more_menu();
        if self.document_busy() {
            return Task::none();
        }
        let lang = self.language;
        Task::perform(
            async move {
                rfd::AsyncFileDialog::new()
                    .set_title(lang.pick("打开 PDF、图片或 Word", "Open PDF, image, or Word"))
                    .add_filter(
                        lang.pick("支持的文档", "Supported documents"),
                        &[&["pdf", "doc", "docx"][..], crate::formats::IMAGES].concat(),
                    )
                    .add_filter(lang.pick("Word 文档", "Word document"), &["doc", "docx"])
                    .add_filter(lang.pick("图片", "Images"), crate::formats::IMAGES)
                    .add_filter(lang.pick("PDF 文档", "PDF Document"), &["pdf"])
                    .add_filter(lang.pick("所有文件", "All Files"), &["*"])
                    .pick_files()
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|file| file.path().to_owned())
                    .collect::<Vec<_>>()
            },
            |mut paths| match paths.len() {
                0 | 1 => Message::Open(paths.pop()),
                _ => Message::OpenFiles(paths),
            },
        )
    }

    pub(super) fn handle_open_files(&mut self, paths: Vec<PathBuf>) -> Task<Message> {
        let mut paths = paths.into_iter();
        let Some(first) = paths.next() else {
            return Task::none();
        };
        let task = self.request_open(first);
        // Match Explorer multi-open. Only load the foreground document now.
        for path in paths {
            if cfg!(test) || !crate::instance::try_activate_existing_document(&path) {
                self.open_in_background_tab(path);
            }
        }
        task
    }

    pub(super) fn handle_rotate(&mut self, quarter_turns: i8) {
        self.tab.crop = None;
        let targets = self.target_slots();
        if targets.is_empty() {
            return;
        }
        let mut next = self.tab.edits.current().clone();
        next.rotate_slots(&targets, quarter_turns.rem_euclid(4) as u8);
        self.commit_edit(next);
    }

    pub(super) fn handle_crop_toggle(&mut self) {
        self.close_more_menu();
        if self.tab.crop.is_some() {
            self.tab.crop = None;
            return;
        }
        if self.document().is_none() || self.tab.opening.is_some() || self.document_busy() {
            return;
        }
        let targets = self.target_slots();
        if targets.is_empty() {
            return;
        }
        if self.tab.annotation.mode_open {
            if self.tab.annotation.commit_text_edit() {
                self.record_annotation_undo();
            }
            let _ = self.tab.annotation.cancel_drag();
            self.tab.annotation.mode_open = false;
            self.gesture.annotation_space_held = false;
            self.motion.set_annotation(false);
        }
        let page = targets[0];
        if self.tab.view_mode != ViewMode::Reader {
            self.set_view(ViewMode::Reader);
            self.tab.viewer.go_to_page(page);
        }
        self.tab.crop = Some(ui::crop::CropSession::new(page, targets));
    }

    pub(super) fn handle_crop_reset(&mut self) {
        let tab = &mut *self.tab;
        let Some(session) = tab.crop.as_mut() else {
            return;
        };
        let targets = session.target_slots(tab.viewer.page_count());
        let has_existing_crop = targets.iter().any(|&slot| {
            tab.edits
                .current()
                .crop_of(tab.edits.current().order.source_at(slot))
                .is_some()
        });
        if has_existing_crop {
            let mut next = tab.edits.current().clone();
            next.reset_crop_slots(&targets);
            tab.crop = None;
            self.commit_edit(next);
        } else {
            session.rect = engine::NormalizedCrop::FULL;
        }
    }

    pub(super) fn handle_crop_apply(&mut self) {
        let Some(session) = self.tab.crop.take() else {
            return;
        };
        if session.rect.is_full() || !session.rect.is_valid() {
            return;
        }
        let targets = session.target_slots(self.tab.viewer.page_count());
        if targets.is_empty() {
            return;
        }
        let mut next = self.tab.edits.current().clone();
        next.crop_slots(&targets, session.rect);
        self.commit_edit(next);
    }

    pub(in crate::app) fn copy_pages_to_clipboard(&mut self) {
        let Some(doc) = self.document().cloned() else {
            return;
        };
        if self.tab.opening.is_some() || self.document_busy() {
            self.notify(
                self.language.pick(
                    "请等待当前操作完成后再复制页面",
                    "Please wait for the current operation to finish before copying pages",
                ),
                Tone::Info,
            );
            return;
        }
        let pages = self.target_slots();
        if pages.is_empty() {
            self.notify(
                self.language
                    .pick("请先选择要复制的页面", "Select pages to copy first"),
                Tone::Info,
            );
            return;
        }
        let annotations = self.annotation_export_snapshot();
        let request = self
            .tab
            .engine
            .copy_pages_pdf(doc.id, pages, Some(annotations));
        super::super::page_clipboard::begin(request);
        self.tab.page_copy = Some((request, false));
        self.notify(
            self.language.pick("正在复制页面…", "Copying pages…"),
            Tone::Info,
        );
    }

    pub(in crate::app) fn apply_page_copy_notice(&mut self) {
        let Some(notice) = super::super::page_clipboard::take_notice() else {
            self.paste_ready_pages();
            return;
        };
        if let Some(error) = notice.error {
            self.tab.page_paste_waiting = false;
            self.notify(self.language.cannot_edit(&error), Tone::Error);
            return;
        }
        self.notify(self.language.copied_pages(notice.pages), Tone::Info);
        self.paste_ready_pages();
    }

    fn paste_ready_pages(&mut self) {
        if !self.tab.page_paste_waiting || super::super::page_clipboard::copying() {
            return;
        }
        if super::super::page_clipboard::load().is_none() {
            self.tab.page_paste_waiting = false;
            self.notify(
                self.language
                    .pick("没有已复制的页面", "No copied pages to paste"),
                Tone::Info,
            );
            return;
        }
        self.tab.page_paste_waiting = false;
        self.paste_pages_from_clipboard();
    }

    pub(in crate::app) fn paste_pages_from_clipboard(&mut self) {
        let Some(doc) = self.document().cloned() else {
            return;
        };
        if self.tab.opening.is_some() || self.document_busy() || self.dialog.is_some() {
            self.notify(
                self.language.pick(
                    "请等待当前操作完成后再粘贴页面",
                    "Please wait for the current operation to finish before pasting pages",
                ),
                Tone::Info,
            );
            return;
        }
        if super::super::page_clipboard::copying() || super::super::page_clipboard::load().is_none()
        {
            if super::super::page_clipboard::copying() {
                self.tab.page_paste_waiting = true;
                self.notify(
                    self.language.pick("正在复制页面…", "Copying pages…"),
                    Tone::Info,
                );
            } else {
                self.notify(
                    self.language
                        .pick("没有已复制的页面", "No copied pages to paste"),
                    Tone::Info,
                );
            }
            return;
        }
        let Some((bytes, _)) = super::super::page_clipboard::load() else {
            return;
        };
        let order_len = self.tab.edits.current().order.as_sources().len() as u32;
        let slot = self
            .target_slots()
            .last()
            .copied()
            .map(|page| page + 1)
            .unwrap_or(0)
            .min(order_len);
        let request = self.tab.engine.import_pages(engine::ImportRequest {
            edit: engine::EditRequest {
                doc: doc.id,
                sources: self.tab.edits.current().order.as_sources().to_vec(),
                rotations: self.tab.edits.current().rotations().collect(),
                crops: self.tab.edits.current().crops().collect(),
            },
            source: engine::ImportSource::PdfBytes(bytes),
            slot,
        });
        self.tab.pending_edit = Some(PendingEdit {
            request,
            doc: doc.id,
            imported: true,
            previous: self.tab.edits.clone(),
            animation: None,
            focus: None,
            selection: Vec::new(),
            split: None,
        });
        self.toast = Some(Toast {
            text: self
                .language
                .pick("正在插入页面…", "Inserting pages…")
                .into(),
            tone: Tone::Info,
            expires: None,
            progress: None,
            action: None,
        });
    }

    pub(in crate::app) fn start_cross_window_page_copy(
        &mut self,
        pages: Vec<u32>,
        target: window::Id,
        point: Option<Point>,
    ) {
        let Some(doc) = self.document().cloned() else {
            return;
        };
        if self.tab.opening.is_some() || self.document_busy() || pages.is_empty() {
            return;
        }
        let annotations = self.annotation_export_snapshot();
        let request = self
            .tab
            .engine
            .copy_pages_pdf(doc.id, pages, Some(annotations));
        super::super::page_clipboard::begin_drop(request, target, point);
    }

    pub(in crate::app) fn import_dropped_pdf_bytes(
        &mut self,
        bytes: Vec<u8>,
        point: Option<Point>,
    ) {
        let Some(doc) = self.document().cloned() else {
            self.external_drop = file_drop::State::default();
            return;
        };
        if self.tab.opening.is_some() || self.document_busy() || self.dialog.is_some() {
            self.external_drop = file_drop::State::default();
            self.notify(
                self.language.pick(
                    "请等待当前操作完成后再插入页面",
                    "Please wait for the current operation to finish before inserting pages",
                ),
                Tone::Info,
            );
            return;
        }
        self.update_drop_target(point, false);
        let order_len = self.tab.edits.current().order.as_sources().len() as u32;
        let slot = self
            .external_drop
            .target
            .take()
            .map(|target| target.slot.min(order_len))
            .unwrap_or_else(|| (self.current_page() + 1).min(order_len));
        self.external_drop = file_drop::State::default();
        self.sidebar_animating = true;
        self.organizer_animating = true;
        let request = self.tab.engine.import_pages(engine::ImportRequest {
            edit: engine::EditRequest {
                doc: doc.id,
                sources: self.tab.edits.current().order.as_sources().to_vec(),
                rotations: self.tab.edits.current().rotations().collect(),
                crops: self.tab.edits.current().crops().collect(),
            },
            source: engine::ImportSource::PdfBytes(bytes),
            slot,
        });
        self.tab.pending_edit = Some(PendingEdit {
            request,
            doc: doc.id,
            imported: true,
            previous: self.tab.edits.clone(),
            animation: None,
            focus: None,
            selection: Vec::new(),
            split: None,
        });
        self.toast = Some(Toast {
            text: self
                .language
                .pick("正在插入页面…", "Inserting pages…")
                .into(),
            tone: Tone::Info,
            expires: None,
            progress: None,
            action: None,
        });
    }

    pub(super) fn handle_insert_blank_page(&mut self) {
        let Some(doc) = self.document().cloned() else {
            return;
        };
        if self.tab.opening.is_some() || self.document_busy() {
            return;
        }
        if self.tab.annotation.commit_text_edit() {
            self.record_annotation_undo();
        }
        let active_page = self.current_page();
        let slot = (active_page + 1).min(self.tab.order.as_sources().len() as u32);
        let (width_pt, height_pt) = doc
            .pages
            .get(self.tab.order.source_at(active_page) as usize)
            .map(|p| (p.width, p.height))
            .unwrap_or((595.0, 842.0));
        let request = self.tab.engine.insert_blank_page(
            engine::EditRequest {
                doc: doc.id,
                sources: self.tab.edits.current().order.as_sources().to_vec(),
                rotations: self.tab.edits.current().rotations().collect(),
                crops: self.tab.edits.current().crops().collect(),
            },
            slot,
            width_pt,
            height_pt,
        );
        self.tab.pending_edit = Some(PendingEdit {
            request,
            doc: doc.id,
            imported: true,
            previous: self.tab.edits.clone(),
            animation: None,
            focus: None,
            selection: Vec::new(),
            split: None,
        });
    }

    pub(super) fn handle_delete_pages(&mut self) {
        let targets = self.target_slots();
        if !self.can_delete() {
            return;
        }
        let mut next = self.tab.edits.current().clone();
        next.delete_slots(&targets);
        self.commit_edit(next);
    }

    pub(super) fn handle_extract(&mut self) -> Task<Message> {
        self.close_more_menu();
        let Some(doc) = self.document().cloned() else {
            return Task::none();
        };
        let pages = self.target_slots();
        if pages.is_empty() || self.document_busy() {
            return Task::none();
        }
        let stem = doc
            .suggested_path()
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "document".into());
        let name = if pages.len() == 1 {
            format!("{stem}-page-{}.pdf", pages[0] + 1)
        } else {
            format!("{stem}-extracted.pdf")
        };
        let directory = doc.path.parent().map(PathBuf::from);
        let serial = self.jobs.next_dialog_serial();
        let tab = self.active_tab_id;
        let lang = self.language;

        Task::perform(
            async move {
                let mut dialog = rfd::AsyncFileDialog::new()
                    .set_title(lang.pick("提取页面", "Extract Pages"))
                    .set_file_name(name)
                    .add_filter(lang.pick("PDF 文档", "PDF Document"), &["pdf"]);
                if let Some(directory) = directory {
                    dialog = dialog.set_directory(directory);
                }
                dialog
                    .save_file()
                    .await
                    .map(|file| file.path().to_path_buf())
            },
            move |path| Message::ExtractTo {
                tab,
                doc: doc.id,
                serial,
                path,
                pages,
            },
        )
    }

    pub(super) fn handle_extract_to(
        &mut self,
        doc: u64,
        serial: u64,
        path: Option<PathBuf>,
        pages: Vec<u32>,
    ) {
        if let Some(path) = path {
            if self.document().is_none_or(|current| current.id != doc)
                || self.jobs.dialog_serial != serial
                || self.document_busy()
            {
                return;
            }
            self.close_more_menu();
            self.toast = Some(Toast {
                text: self
                    .language
                    .pick("正在提取页面…", "Extracting pages…")
                    .into(),
                tone: Tone::Info,
                expires: None,
                progress: Some(0.0),
                action: None,
            });
            let annotations = self.annotation_export_snapshot();
            let request =
                self.tab
                    .engine
                    .extract_with_annotations(path.clone(), pages, Some(annotations));
            self.tab.pending_job = Some(PendingJob {
                request,
                doc,
                kind: JobKind::Extract,
                path,
            });
        }
    }

    pub(super) fn handle_save(&mut self) -> Task<Message> {
        self.close_more_menu();
        let Some(doc) = self.document().cloned() else {
            self.notify(
                self.language
                    .pick("请先打开 PDF 再保存。", "Open a PDF before saving."),
                Tone::Error,
            );
            return Task::none();
        };
        if self.document_busy() || self.tab.opening.is_some() {
            return Task::none();
        }
        if self.tab.annotation.commit_text_edit() {
            self.record_annotation_undo();
        }
        if doc.untitled() || crate::formats::is_derived(&doc.path) {
            return if self.is_dirty() {
                self.handle(Message::SaveAs)
            } else {
                Task::none()
            };
        }
        if !self.is_dirty() {
            self.notify(
                self.language.pick("没有未保存的更改", "No unsaved changes"),
                Tone::Info,
            );
            return Task::none();
        }
        self.close_more_menu();
        self.toast = Some(Toast {
            text: self.language.pick("正在保存 PDF…", "Saving PDF…").into(),
            tone: Tone::Info,
            expires: None,
            progress: None,
            action: None,
        });
        let annotations = self.annotation_export_snapshot();
        let request = self
            .tab
            .engine
            .save_with_annotations(doc.path.clone(), Some(annotations));
        self.tab.pending_job = Some(PendingJob {
            request,
            doc: doc.id,
            kind: JobKind::Save,
            path: doc.path.clone(),
        });
        Task::none()
    }

    pub(super) fn handle_close_document(&mut self) -> Task<Message> {
        self.close_more_menu();
        if self.document().is_none() {
            return Task::none();
        }
        self.request_leave(LeaveAction::CloseDocument)
    }

    pub(super) fn handle_save_as(&mut self) -> Task<Message> {
        let Some(doc) = self.document().cloned() else {
            return Task::none();
        };
        if self.document_busy() || self.tab.opening.is_some() {
            return Task::none();
        }
        self.close_more_menu();
        let suggested = if crate::formats::is_derived(&doc.path) {
            doc.path.with_extension("pdf")
        } else {
            doc.suggested_path().to_owned()
        };
        let name = suggested
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "document.pdf".into());
        let directory = doc.path.parent().map(PathBuf::from);
        let serial = self.jobs.next_dialog_serial();
        let tab = self.active_tab_id;
        let lang = self.language;

        Task::perform(
            async move {
                let mut dialog = rfd::AsyncFileDialog::new()
                    .set_title(lang.pick("PDF 另存为", "Save PDF As"))
                    .set_file_name(name)
                    .add_filter(lang.pick("PDF 文档", "PDF Document"), &["pdf"]);
                if let Some(directory) = directory {
                    dialog = dialog.set_directory(directory);
                }
                dialog
                    .save_file()
                    .await
                    .map(|file| file.path().to_path_buf())
            },
            move |path| Message::SaveTo {
                tab,
                doc: doc.id,
                serial,
                path,
            },
        )
    }

    pub(super) fn handle_save_to(&mut self, doc: u64, serial: u64, path: Option<PathBuf>) {
        if path.is_none()
            && self.jobs.dialog_serial == serial
            && self.document().is_some_and(|d| d.id == doc)
            && self.jobs.leave_after_save
        {
            self.jobs.leave_after_save = false;
            self.jobs.leave_action = None;
        }
        if let Some(mut path) = path {
            if self.document().is_none_or(|current| current.id != doc)
                || self.jobs.dialog_serial != serial
                || self.document_busy()
                || self.tab.opening.is_some()
            {
                return;
            }
            if self.document().is_some_and(|info| info.untitled()) {
                if path.extension().is_none() {
                    path.set_extension("pdf");
                }
                if !crate::formats::is_pdf(&path) || self.find_tab_by_path(&path).is_some() {
                    self.jobs.leave_after_save = false;
                    self.jobs.leave_action = None;
                    self.notify(
                        self.language.pick(
                            "请另选一个 PDF 文件名，不能覆盖已打开的文档。",
                            "Choose a PDF file name that is not already open.",
                        ),
                        Tone::Error,
                    );
                    return;
                }
            }
            self.close_more_menu();
            self.toast = Some(Toast {
                text: self.language.pick("正在保存 PDF…", "Saving PDF…").into(),
                tone: Tone::Info,
                expires: None,
                progress: None,
                action: None,
            });
            let annotations = self.annotation_export_snapshot();
            let request = self
                .tab
                .engine
                .save_with_annotations(path.clone(), Some(annotations));
            self.tab.pending_job = Some(PendingJob {
                request,
                doc,
                kind: JobKind::Save,
                path,
            });
        }
    }

    pub(super) fn handle_leave_choice(&mut self, choice: LeaveChoice) -> Task<Message> {
        if self.document_busy() || self.jobs.leave_action.is_none() {
            return Task::none();
        }
        self.dialog_motion
            .retarget(0.0, crate::motion::duration::DIALOG_CLOSE);
        match choice {
            LeaveChoice::Discard => {
                let action = self.jobs.leave_action.take().unwrap();
                if matches!(action, LeaveAction::Close)
                    && let Some(tab) = self.active_tab_id
                {
                    self.jobs.discarded_on_close.insert(tab);
                }
                self.finish_leave(action)
            }
            LeaveChoice::Save => {
                if !self.is_dirty() {
                    let action = self.jobs.leave_action.take().unwrap();
                    return self.finish_leave(action);
                }
                self.jobs.leave_after_save = true;
                self.handle(Message::Save)
            }
        }
    }

    pub(super) fn handle_open_external(&mut self, path: PathBuf) -> Task<Message> {
        let open_in_tabs = if cfg!(test) {
            self.open_in_tabs
        } else {
            crate::preferences::load_open_in_tabs()
        };
        self.open_in_tabs = open_in_tabs;
        if let Some(existing) = self.find_tab_by_path(&path) {
            let select = self.select_tab(existing);
            let focus = native_window::activate_foreground_task(self.window_rt.id);
            return Task::batch([select, focus]);
        }
        if !open_in_tabs && (self.document().is_some() || self.tab.opening.is_some()) {
            if cfg!(windows) && !cfg!(test) {
                return Task::done(Message::OpenHostedWindow(path));
            }
            if !cfg!(test)
                && let Err(error) = tabs::spawn_detached_window(
                    &path,
                    None,
                    self.options.chrome,
                    self.options.light,
                )
            {
                self.notify(
                    format!(
                        "{}{error}",
                        self.language
                            .pick("无法打开独立窗口：", "Could not open a new window: ")
                    ),
                    Tone::Error,
                );
            }
            return Task::none();
        }
        if !self.window_rt.focused
            && !cfg!(test)
            && crate::instance::try_handoff_to_focused_peer(&path)
        {
            return Task::none();
        }
        let in_batch = self
            .gesture
            .recent_drop_batch_at
            .is_some_and(|at| at.elapsed() <= DROP_BATCH_WINDOW);
        self.gesture.recent_drop_batch_at = Some(Instant::now());
        let open_task = if self.tab_transition_blocked() || in_batch {
            self.open_in_background_tab(path);
            Task::none()
        } else {
            self.open_in_tab(path)
        };
        let focus = native_window::activate_foreground_task(self.window_rt.id);
        Task::batch([open_task, focus])
    }

    pub(super) fn handle_print(&mut self) -> Task<Message> {
        self.close_more_menu();
        if self.jobs.pending_print.is_some() {
            let progress = self
                .toast
                .as_ref()
                .and_then(|toast| toast.progress)
                .unwrap_or(0.0);
            self.set_print_toast(
                self.language.pick(
                    "当前已有打印任务正在进行，请等待或点击「取消打印」",
                    "A print job is already in progress. Wait or click 'Cancel print'.",
                ),
                progress,
            );
            return Task::none();
        }
        if self.document_busy() || self.tab.opening.is_some() {
            return Task::none();
        }
        let Some(doc) = self.document().cloned() else {
            return Task::none();
        };
        let serial = self.jobs.next_dialog_serial();
        let tab = self.active_tab_id;
        Task::done(self.window_rt.id)
            .then(|id| window::run(id, |window| native_window::window_handle(window)))
            .map(move |owner| Message::PrintOwner {
                tab,
                owner,
                doc: doc.id,
                serial,
            })
    }

    pub(super) fn handle_cancel_print(&mut self) {
        if let Some(print) = self.jobs.pending_print.take() {
            print.cancel.store(true, Ordering::Release);
            self.notify(
                self.language.pick(
                    "已取消打印（若驱动仍在等待响应，请检查系统打印队列）",
                    "Print cancelled (check the system print queue if the driver is still busy)",
                ),
                Tone::Info,
            );
        }
    }

    /// Runs printer work off the UI thread; most printer calls block until a
    /// driver or the spooler answers.
    #[cfg(windows)]
    fn printer_task<T: Send + 'static>(
        work: impl FnOnce() -> T + Send + 'static,
        cancelled: T,
        finish: impl FnOnce(T) -> Message + Send + 'static,
    ) -> Task<Message> {
        let (sender, receiver) = oneshot::channel();
        // A failed spawn drops the sender. The ordinary error path below
        // then returns the supplied fallback instead of aborting the app.
        let _ = std::thread::Builder::new()
            .name("print-driver".into())
            .spawn(move || {
                let _ = sender.send(work());
            });
        Task::perform(receiver, move |value| finish(value.unwrap_or(cancelled)))
    }

    #[cfg(not(windows))]
    pub(super) fn handle_print_owner(
        &mut self,
        owner: isize,
        doc: u64,
        serial: u64,
    ) -> Task<Message> {
        if self.document().is_none_or(|current| current.id != doc)
            || self.jobs.dialog_serial != serial
        {
            return Task::none();
        }
        self.prompt_system_print(owner, doc, serial)
    }

    fn prompt_system_print(&self, owner: isize, doc: u64, serial: u64) -> Task<Message> {
        let pages = self.tab.viewer.page_count();
        let current = self.current_page();

        // The system dialog is modal and blocks its thread.
        let (sender, receiver) = oneshot::channel();

        std::thread::spawn(move || {
            let _ = sender.send(print::prompt(owner, pages, current));
        });

        let tab = self.active_tab_id;
        Task::perform(receiver, move |target| Message::PrintTarget {
            tab,
            doc,
            serial,
            target: Once::new(target.unwrap_or(Ok(None))),
        })
    }

    pub(super) fn handle_print_target(
        &mut self,
        doc: u64,
        serial: u64,
        target: Once<Result<Option<print::Target>, String>>,
    ) {
        match target.take() {
            Some(Ok(Some(target)))
                if self.document().is_some_and(|current| current.id == doc)
                    && self.jobs.dialog_serial == serial =>
            {
                self.start_print(target);
            }
            Some(Err(error))
                if self.document().is_some_and(|current| current.id == doc)
                    && self.jobs.dialog_serial == serial =>
            {
                self.notify(error, Tone::Error);
            }
            _ => {}
        }
    }

    fn start_print(&mut self, target: print::Target) {
        if self.jobs.pending_print.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let tx = self.print_events_tx.clone();
        let pending = self.print_pending.clone();
        let waker = self.waker.clone();
        let annotations = self.annotation_export_snapshot();
        let request = self.tab.engine.print_with_annotations(
            target,
            Some(annotations),
            cancel.clone(),
            move |event| {
                let _ = tx.send(event);
                if !pending.swap(true, Ordering::SeqCst) {
                    let _ = waker.unbounded_send(());
                }
            },
        );
        self.jobs.pending_print = Some(PendingPrint {
            request,
            cancel,
            last_progress_at: Instant::now(),
            slow_warned: false,
        });
        self.set_print_toast(self.language.pick("正在打印…", "Printing…"), 0.0);
    }

    #[cfg(windows)]
    pub(super) fn handle_print_owner(
        &mut self,
        owner: isize,
        doc: u64,
        serial: u64,
    ) -> Task<Message> {
        if self.document().is_none_or(|current| current.id != doc)
            || self.jobs.dialog_serial != serial
        {
            return Task::none();
        }
        let page_count = self.tab.viewer.page_count();
        let current = self.current_page();
        let prefs = self.print_prefs().clone();
        let annotations = Arc::new(self.annotation_export_snapshot());
        let from_organizer = if self.tab.view_mode == ViewMode::Organizer {
            self.target_slots()
        } else {
            Vec::new()
        };
        self.show_dialog(dialog::Kind::Print);
        if let Some(dialog) = &mut self.dialog {
            let mut state = dialog::print::State::new(doc, owner, page_count, current, prefs);
            state.load_presets(self.language);
            state.annotations = annotations;
            state.from_organizer = from_organizer;
            dialog.print = Some(state);
        }
        let serial = self.jobs.dialog_serial;
        let devices = Self::printer_task(
            print::printers,
            Err(
                crate::i18n::pick("打印机列表读取失败。", "Could not read the printer list.")
                    .into(),
            ),
            move |printers| {
                Message::Dialog(dialog::Message::Print(dialog::print::Message::Devices(
                    serial,
                    Once::new(printers),
                )))
            },
        );
        Task::batch([devices, self.refresh_print_preview()])
    }

    #[cfg(windows)]
    pub(super) fn handle_print_dialog(&mut self, message: dialog::print::Message) -> Task<Message> {
        use dialog::print::Message as Print;

        match message {
            Print::Preset(action) => {
                let Some(state) = self.dialog.as_mut().and_then(|d| d.print.as_mut()) else {
                    return Task::none();
                };
                if state.busy() || self.dialog_motion.to == 0.0 {
                    return Task::none();
                }
                use dialog::print::presets::{Action, NAME_FIELD};
                let editing = matches!(action, Action::Edit);
                let refresh = state.preset_action(action, self.language);
                if editing {
                    return Task::batch([
                        iced::widget::operation::focus(NAME_FIELD),
                        iced::widget::operation::select_all(NAME_FIELD),
                    ]);
                }
                if !refresh {
                    return Task::none();
                }
                let printer = state.selected.clone();
                let reload = if printer.is_empty() || state.printers.is_none() {
                    Task::none()
                } else {
                    self.print_load(printer)
                };
                Task::batch([reload, self.refresh_print_preview()])
            }
            save @ (Print::SaveLayout
            | Print::SaveComments
            | Print::SaveTo(..)
            | Print::Saving(..)
            | Print::Saved(..)) => self.handle_print_pdf(save),
            Print::Devices(serial, printers) => {
                if serial == self.jobs.dialog_serial {
                    self.print_devices(printers)
                } else {
                    Task::none()
                }
            }
            Print::SelectPrinter(printer) => {
                if let Some(state) = self
                    .dialog
                    .as_mut()
                    .and_then(|d| d.print.as_mut())
                    .filter(|s| !s.busy())
                {
                    state.presets.pending_paper = None;
                    state.presets.warning = None;
                }
                self.print_load(printer)
            }
            Print::Device {
                serial,
                revision,
                printer,
                settings,
            } => {
                if serial != self.jobs.dialog_serial
                    || self
                        .dialog
                        .as_ref()
                        .and_then(|d| d.print.as_ref())
                        .is_none_or(|s| s.device_revision != revision)
                {
                    return Task::none();
                }
                self.print_device(printer, settings);
                let pending = self
                    .dialog
                    .as_mut()
                    .and_then(|d| d.print.as_mut())
                    .and_then(|state| state.restore_paper(self.language));
                let paper = if let Some(choice) = pending {
                    self.print_properties(Some(choice))
                } else {
                    Task::none()
                };
                Task::batch([paper, self.refresh_print_preview()])
            }
            Print::Properties => self.print_properties(None),
            Print::SelectPaper(choice) => self.print_properties(Some(choice)),
            Print::PropertiesDone {
                serial,
                printer,
                settings,
            } => {
                if serial != self.jobs.dialog_serial {
                    return Task::none();
                }
                self.print_properties_done(printer, settings);
                self.refresh_print_preview()
            }
            Print::Rendered {
                serial,
                revision,
                bitmap,
            } => {
                if self.jobs.dialog_serial == serial
                    && let Some(state) = self.dialog.as_mut().and_then(|d| d.print.as_mut())
                    && state.revision == revision
                    && let Some(result) = bitmap.take()
                {
                    match result {
                        Ok(image) => {
                            state.image = Some(iced::widget::image::Handle::from_rgba(
                                image.width,
                                image.height,
                                image.rgba,
                            ));
                        }
                        Err(error) => state.preview_error = Some(error),
                    }
                }
                Task::none()
            }
            Print::PreviewStart(start) => {
                if let Some(state) = self
                    .dialog
                    .as_mut()
                    .and_then(|d| d.print.as_mut())
                    .filter(|s| !s.busy())
                {
                    state.show_preview_group(start);
                    iced::widget::operation::snap_to(
                        iced::widget::Id::new(dialog::print::PREVIEW_SCROLL),
                        iced::widget::scrollable::RelativeOffset::START,
                    )
                } else {
                    Task::none()
                }
            }
            Print::Confirm => self.print_confirm(),
            Print::SystemDialog => self.print_system_dialog(),
            Print::Started { doc, target } => {
                if self.document().is_some_and(|current| current.id == doc) {
                    match target.take() {
                        Some(Ok(target)) => self.start_print(target),
                        Some(Err(error)) => self.notify(error, Tone::Error),
                        None => {}
                    }
                }
                Task::none()
            }
            option => {
                if let Some(state) = self.dialog.as_mut().and_then(|d| d.print.as_mut()) {
                    state.change(option);
                }
                self.refresh_print_preview()
            }
        }
    }

    #[cfg(windows)]
    fn print_system_dialog(&mut self) -> Task<Message> {
        let Some(state) = self
            .dialog
            .as_ref()
            .and_then(|dialog| dialog.print.as_ref())
        else {
            return Task::none();
        };
        let (owner, doc) = (state.owner, state.doc);
        if state.busy()
            || self.dialog_motion.to == 0.0
            || self.document().is_none_or(|current| current.id != doc)
        {
            return Task::none();
        }
        self.dialog_close();
        self.prompt_system_print(owner, doc, self.jobs.dialog_serial)
    }

    #[cfg(windows)]
    fn refresh_print_preview(&mut self) -> Task<Message> {
        let serial = self.jobs.dialog_serial;
        let Some(doc) = self.tab.viewer.document() else {
            return Task::none();
        };
        let Some(state) = self
            .dialog
            .as_mut()
            .and_then(|d| d.print.as_mut())
            .filter(|s| s.doc == doc.id && self.dialog_motion.to > 0.0)
        else {
            return Task::none();
        };
        let Some(preview) = state.refresh(&doc.pages, self.language) else {
            return Task::none();
        };
        let revision = state.revision;
        let receiver = self.tab.engine.print_preview(preview);
        Task::perform(receiver, move |result| {
            Message::Dialog(dialog::Message::Print(dialog::print::Message::Rendered {
                serial,
                revision,
                bitmap: Once::new(result.unwrap_or_else(|_| {
                    Err(crate::i18n::pick("无法生成预览。", "Preview unavailable.").into())
                })),
            }))
        })
    }

    #[cfg(windows)]
    fn print_devices(
        &mut self,
        printers: Once<Result<Vec<print::PrinterInfo>, String>>,
    ) -> Task<Message> {
        let Some(printers) = printers.take() else {
            return Task::none();
        };
        let Some(state) = self
            .dialog
            .as_mut()
            .and_then(|dialog| dialog.print.as_mut())
        else {
            return Task::none();
        };
        state.printers = Some(printers);
        let Ok(printers) = state.printers.as_ref().expect("just set") else {
            return Task::none();
        };
        let remembered = !state.selected.is_empty()
            && printers
                .iter()
                .any(|printer| printer.name == state.selected);
        if !remembered && state.presets.has_printer() {
            state.presets.printer_missing(self.language);
            // A named printer may be at a different location. Require an
            // explicit choice before sending the job anywhere else.
            state.selected.clear();
            state.device = None;
            return Task::none();
        }
        let name = if remembered {
            state.selected.clone()
        } else {
            printers
                .iter()
                .find(|printer| printer.is_default)
                .or_else(|| printers.first())
                .map(|printer| printer.name.clone())
                .unwrap_or_default()
        };
        if name.is_empty() {
            state.selected.clear();
            state.device = None;
            return Task::none();
        }
        self.print_load(name)
    }

    #[cfg(windows)]
    fn print_load(&mut self, printer: String) -> Task<Message> {
        let serial = self.jobs.dialog_serial;
        let revision = {
            let Some(state) = self
                .dialog
                .as_mut()
                .and_then(|dialog| dialog.print.as_mut())
            else {
                return Task::none();
            };
            if state.busy() {
                return Task::none();
            }
            state.selected = printer.clone();
            state.device = None;
            state.error = None;
            state.device_revision = state.device_revision.wrapping_add(1);
            state.device_revision
        };

        let work = printer.clone();
        let finish = printer;
        Self::printer_task(
            move || print::device_settings(&work),
            Err(crate::i18n::pick(
                "打印机设置读取失败。",
                "Could not read the printer settings.",
            )
            .into()),
            move |settings| {
                Message::Dialog(dialog::Message::Print(dialog::print::Message::Device {
                    serial,
                    revision,
                    printer: finish,
                    settings: Once::new(settings),
                }))
            },
        )
    }

    #[cfg(windows)]
    fn print_device(
        &mut self,
        printer: String,
        settings: Once<Result<print::DeviceSettings, String>>,
    ) {
        let Some(settings) = settings.take() else {
            return;
        };
        let Some(state) = self
            .dialog
            .as_mut()
            .and_then(|dialog| dialog.print.as_mut())
        else {
            return;
        };
        if state.selected != printer {
            return;
        }
        if settings.as_ref().is_ok_and(|device| !device.can_duplex()) {
            if state.duplex != print::Duplex::Simplex && state.presets.active.is_some() {
                state.presets.warn(self.language.pick(
                    "当前打印机不支持预设的双面模式，已切换为单面。",
                    "This printer cannot duplex. Switched to single-sided.",
                ));
            }
            state.duplex = print::Duplex::Simplex;
        }
        state.device = Some(settings);
    }

    #[cfg(windows)]
    fn print_properties(&mut self, paper: Option<print::PaperChoice>) -> Task<Message> {
        let serial = self.jobs.dialog_serial;
        let Some(state) = self
            .dialog
            .as_mut()
            .and_then(|dialog| dialog.print.as_mut())
        else {
            return Task::none();
        };
        let Some(Ok(device)) = state.device.as_ref() else {
            return Task::none();
        };
        if state.busy() {
            return Task::none();
        }
        let printer = state.selected.clone();
        let owner = state.owner;
        let mut settings = device.clone();
        state.properties_open = true;

        let finish = printer;
        Self::printer_task(
            move || {
                if let Some(choice) = paper {
                    settings.select_paper(&choice).map(|()| Some(settings))
                } else {
                    print::show_properties(owner, &mut settings)
                        .map(|kept| kept.then_some(settings))
                }
            },
            Err(crate::i18n::pick(
                "打印机属性无法打开。",
                "The printer properties could not be opened.",
            )
            .into()),
            move |settings| {
                Message::Dialog(dialog::Message::Print(
                    dialog::print::Message::PropertiesDone {
                        serial,
                        printer: finish,
                        settings: Once::new(settings),
                    },
                ))
            },
        )
    }

    #[cfg(windows)]
    fn print_properties_done(
        &mut self,
        printer: String,
        settings: Once<Result<Option<print::DeviceSettings>, String>>,
    ) {
        let Some(settings) = settings.take() else {
            return;
        };
        let Some(state) = self
            .dialog
            .as_mut()
            .and_then(|dialog| dialog.print.as_mut())
        else {
            return;
        };
        if state.selected != printer {
            return;
        }
        state.properties_open = false;
        match settings {
            Ok(Some(device)) => {
                state.error = None;
                if let Some(Ok(old)) = &state.device {
                    if device.driver_orientation() != old.driver_orientation() {
                        state.orientation = device.driver_orientation();
                    }
                    if device.driver_duplex() != old.driver_duplex() || !device.can_duplex() {
                        state.duplex = device.driver_duplex();
                    }
                }
                state.device = Some(Ok(device));
            }
            Ok(None) => {}
            Err(error) => state.error = Some(error),
        }
    }

    #[cfg(windows)]
    fn print_confirm(&mut self) -> Task<Message> {
        let prepared = {
            let Some(state) = self
                .dialog
                .as_mut()
                .and_then(|dialog| dialog.print.as_mut())
            else {
                return Task::none();
            };
            if !state.can_print() || self.dialog_motion.to == 0.0 {
                return Task::none();
            }
            let Some(Ok(device)) = state.device.as_ref() else {
                return Task::none();
            };
            let pages = state.pages();
            if pages.is_empty() {
                return Task::none();
            }
            let duplex = if state.can_duplex() {
                state.duplex
            } else {
                print::Duplex::Simplex
            };
            Some((
                device.clone(),
                state.doc,
                print::TargetOptions {
                    selection: print::Selection::Pages(pages),
                    orientation: state.output_orientation(),
                    duplex: state.output_duplex(),
                    copies: state.copies,
                    layout: state.layout,
                    appearance: state.appearance,
                    collate: state.collate,
                },
                crate::preferences::PrintPreferences {
                    printer: Some(state.selected.clone()),
                    orientation: state.orientation,
                    duplex,
                    copies: state.copies,
                },
            ))
        };
        let Some((settings, doc, options, prefs)) = prepared else {
            return Task::none();
        };

        self.dialog_close();
        self.save_print_prefs(prefs);
        Self::printer_task(
            move || print::target(&settings, options),
            Err(crate::i18n::pick("无法打开打印机。", "Could not open the printer.").into()),
            move |target| {
                Message::Dialog(dialog::Message::Print(dialog::print::Message::Started {
                    doc,
                    target: Once::new(target),
                }))
            },
        )
    }

    pub(super) fn handle_file_hovered(&mut self, path: PathBuf) -> Task<Message> {
        if self.document_busy() || self.tab.opening.is_some() || self.dialog.is_some() {
            return Task::none();
        }
        self.close_more_menu();
        self.external_drop.path = Some(path);
        self.external_drop.hovering = true;
        external_position_task(self.window_rt.id)
    }

    pub(super) fn handle_file_hover_left(&mut self) {
        let tab = &mut *self.tab;
        tab.organizer.clamp(tab.viewer.page_count());
        self.sidebar
            .clamp_pages(&self.tab.order, &self.tab.viewer_order);
        if !self.external_drop.importing {
            self.external_drop = file_drop::State::default();
        }
    }

    pub(super) fn handle_drop_paths(
        &mut self,
        paths: Vec<PathBuf>,
        point: Option<Point>,
    ) -> Task<Message> {
        let mut paths = paths.into_iter();
        let mut tasks = Vec::new();
        while let Some(path) = paths.next() {
            tasks.push(self.handle_drop_at(path, point, &mut paths));
        }
        Task::batch(tasks)
    }

    fn handle_drop_at(
        &mut self,
        path: PathBuf,
        point: Option<Point>,
        remaining: &mut std::vec::IntoIter<PathBuf>,
    ) -> Task<Message> {
        if self.document_busy() || self.dialog.is_some() {
            self.notify(
                self.language.pick(
                    "请等待当前操作完成后再拖入文件",
                    "Please wait for the current operation to finish before dropping files",
                ),
                Tone::Info,
            );
            return Task::none();
        }
        let in_drop_batch = self
            .gesture
            .recent_drop_batch_at
            .is_some_and(|at| at.elapsed() <= DROP_BATCH_WINDOW);
        if self.tab.opening.is_some() {
            self.external_drop = file_drop::State::default();
            if file_drop::supported(&path) {
                self.gesture.recent_drop_batch_at = Some(Instant::now());
                if !cfg!(test) && crate::instance::try_activate_existing_document(&path) {
                    return Task::none();
                }
                self.open_in_background_tab(path);
            } else {
                self.notify(
                    self.language.pick(
                        "不支持此文件格式，请打开 PDF、常见图片或 Word 文档",
                        "Unsupported format. Open a PDF, a supported image, or a Word document",
                    ),
                    Tone::Info,
                );
            }
            return Task::none();
        }
        if point.is_none() && self.document().is_some() {
            self.external_drop = file_drop::State::default();
            self.notify(
                self.language.pick(
                    "无法确定放置位置，请重新拖入页面导航栏或页面编排视图",
                    "Could not determine drop position; drop onto the Pages sidebar or Page Organizer",
                ),
                Tone::Error,
            );
            return Task::none();
        }
        self.external_drop.path = Some(path.clone());
        self.update_drop_target(point, false);
        self.external_drop.hovering = false;
        if let Some(target) = self.external_drop.target {
            let paths: Vec<_> = std::iter::once(path).chain(remaining).collect();
            if paths.iter().any(|path| !file_drop::supported(path)) {
                self.external_drop = file_drop::State::default();
                self.notify(
                    self.language.pick(
                        "支持拖入 PDF、Word、PNG、JPG、WebP、BMP、GIF 和 TIFF 文件",
                        "Supported drop formats: PDF, Word, PNG, JPG, WebP, BMP, GIF, and TIFF",
                    ),
                    Tone::Error,
                );
                return Task::none();
            }
            let doc = self.document().unwrap().clone();
            self.external_drop.importing = true;
            let request = self.tab.engine.import_pages(engine::ImportRequest {
                edit: engine::EditRequest {
                    doc: doc.id,
                    sources: self.tab.edits.current().order.as_sources().to_vec(),
                    rotations: self.tab.edits.current().rotations().collect(),
                    crops: self.tab.edits.current().crops().collect(),
                },
                source: engine::ImportSource::Files(paths),
                slot: target.slot,
            });
            self.tab.pending_edit = Some(PendingEdit {
                request,
                doc: doc.id,
                imported: true,
                previous: self.tab.edits.clone(),
                animation: None,
                focus: None,
                selection: Vec::new(),
                split: None,
            });
            self.toast = Some(Toast {
                text: self
                    .language
                    .pick("正在插入页面…", "Inserting pages…")
                    .into(),
                tone: Tone::Info,
                expires: None,
                progress: None,
                action: None,
            });
            Task::none()
        } else {
            self.external_drop = file_drop::State::default();
            if self.tab.annotation.mode_open
                && self.tab.view_mode == ViewMode::Reader
                && self.document().is_some()
                && crate::formats::is_image(&path)
                && let Some(drop_pt) = point
                && self.try_drop_image_annotation(&path, drop_pt)
            {
                return Task::none();
            }
            if file_drop::supported(&path) {
                self.gesture.recent_drop_batch_at = Some(Instant::now());
                if in_drop_batch {
                    if !cfg!(test) && crate::instance::try_activate_existing_document(&path) {
                        return Task::none();
                    }
                    self.open_in_background_tab(path);
                    return Task::none();
                }
                return self.request_open(path);
            } else {
                self.notify(
                    self.language.pick(
                        "不支持此文件格式，请打开 PDF、常见图片或 Word 文档",
                        "Unsupported format. Open a PDF, a supported image, or a Word document",
                    ),
                    Tone::Info,
                );
            }
            Task::none()
        }
    }
}
