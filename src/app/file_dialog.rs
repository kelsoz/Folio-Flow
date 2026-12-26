use std::path::PathBuf;

use iced::Task;

use crate::engine::{self, JobKind};
use crate::motion::Tween;
use crate::ui::dialog;

use super::{App, Message, PendingJob, Toast, Tone};

impl App {
    fn export_prefs(&mut self) -> &mut crate::preferences::ExportPreferences {
        self.export_prefs.get_or_insert_with(|| {
            if cfg!(test) {
                crate::preferences::ExportPreferences::default()
            } else {
                crate::preferences::load_export_preferences()
            }
        })
    }

    #[cfg(windows)]
    pub(super) fn print_prefs(&mut self) -> &mut crate::preferences::PrintPreferences {
        self.print_prefs.get_or_insert_with(|| {
            if cfg!(test) {
                crate::preferences::PrintPreferences::default()
            } else {
                crate::preferences::load_print_preferences()
            }
        })
    }

    #[cfg(windows)]
    pub(super) fn save_print_prefs(&mut self, prefs: crate::preferences::PrintPreferences) {
        if !cfg!(test)
            && let Err(error) = crate::preferences::save_print_preferences(prefs.clone())
        {
            log::warn!("could not save print preferences: {error}");
        }
        self.print_prefs = Some(prefs);
    }

    pub(super) fn show_dialog(&mut self, kind: dialog::Kind) {
        if !kind.is_preferences()
            && kind != dialog::Kind::Password
            && (self.document_busy()
                || self.tab.opening.is_some()
                || self.document().is_none_or(|doc| doc.pages.is_empty()))
        {
            return;
        }
        self.more_open = false;
        self.jobs.next_dialog_serial();
        let mut state = dialog::State::new(kind);
        if kind == dialog::Kind::Export {
            let prefs = *self.export_prefs();
            state.format = prefs.format;
            state.scale = prefs.scale_for(state.format);
            state.quality = prefs.jpg_quality;
            state.selected_pages = self.target_slots();
        }
        state.original_bytes = self
            .document()
            .and_then(|doc| std::fs::metadata(&doc.path).ok())
            .map(|metadata| metadata.len());
        self.dialog = Some(state);
        // The welcome screen deliberately starts on CPU. A settings page is
        // also interactive content, even when no PDF is open. Prepare DX12
        // off-thread after the next successful settings frame.
        #[cfg(windows)]
        if kind.is_preferences() {
            iced_winit::request_settings_acceleration(self.window_rt.id);
        }
        self.dialog_motion = Tween::new(0.0);
        self.dialog_motion
            .retarget(1.0, crate::motion::duration::DIALOG_OPEN);
    }

    pub(super) fn show_password_dialog(
        &mut self,
        path: PathBuf,
        wrong_password: bool,
    ) -> Task<Message> {
        self.more_open = false;
        self.jobs.next_dialog_serial();
        let mut state = dialog::State::new(dialog::Kind::Password);
        state.password = Some(dialog::PasswordState {
            path,
            value: String::new(),
            wrong_password,
        });
        self.dialog = Some(state);
        self.dialog_motion = Tween::new(0.0);
        self.dialog_motion
            .retarget(1.0, crate::motion::duration::DIALOG_OPEN);
        iced::widget::operation::focus(iced::widget::Id::new(dialog::PasswordState::FIELD))
    }

    fn estimate_dialog(&mut self) {
        self.jobs.next_estimate_revision();
        if let Some(dialog) = &mut self.dialog {
            dialog.estimate = None;
            if let dialog::Operation::Raster(settings) = dialog.operation()
                && settings.format == engine::raster::Format::Pdf
            {
                self.tab
                    .engine
                    .estimate_raster(self.jobs.estimate_revision, settings);
            }
        }
    }

    pub(super) fn apply_raster_estimate(
        &mut self,
        doc: u64,
        request: u64,
        bytes: Result<u64, String>,
    ) {
        if self.document().is_some_and(|current| current.id == doc)
            && request == self.jobs.estimate_revision
            && let Some(dialog) = &mut self.dialog
        {
            dialog.estimate = Some(bytes);
        }
    }

    pub(super) fn dialog_close(&mut self) {
        #[cfg(windows)]
        if let Some(cancel) = self
            .dialog
            .as_ref()
            .and_then(|d| d.print.as_ref())
            .and_then(|s| s.saving.as_ref())
        {
            cancel.store(true, std::sync::atomic::Ordering::Release);
            return;
        }
        if self
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.kind == dialog::Kind::Leave)
        {
            self.jobs.leave_action = None;
            self.jobs.leave_after_save = false;
        }
        if let Some(dialog) = &mut self.dialog {
            dialog.smart_stage = None;
        }
        self.jobs.next_dialog_serial();
        self.dialog_motion
            .retarget(0.0, crate::motion::duration::DIALOG_CLOSE);
    }

    pub(super) fn cancel_password_dialog(&mut self) -> Task<Message> {
        self.dialog = None;
        self.dialog_motion = Tween::new(0.0);
        self.jobs.next_dialog_serial();
        let task = if self.document().is_none() && !self.options.demo_tabs {
            if self.tab_slots.len() > 1 {
                self.close_tab_now(self.active_tab_index())
            } else {
                self.tab_slots.clear();
                self.tab.return_to_welcome();
                self.active_tab_id = None;
                Task::none()
            }
        } else {
            Task::none()
        };
        self.sync_instance_documents();
        task
    }

    fn save_export_prefs(&self) {
        if !cfg!(test)
            && let Some(prefs) = self.export_prefs
            && let Err(error) = crate::preferences::save_export_preferences(prefs)
        {
            log::warn!("could not save export preferences: {error}");
        }
    }

    pub(super) fn dialog_format(&mut self, format: dialog::ExportFormat) {
        let mut changed = false;
        let is_export = self
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.kind == dialog::Kind::Export);
        let prefs = is_export.then(|| *self.export_prefs());
        if let Some(dialog) = &mut self.dialog {
            dialog.format = format;
            if let Some(mut prefs) = prefs {
                dialog.scale = prefs.scale_for(format);
                dialog.quality = prefs.jpg_quality;
                if prefs.format != format {
                    prefs.format = format;
                    self.export_prefs = Some(prefs);
                    changed = true;
                }
            }
        }
        if changed {
            self.save_export_prefs();
        }
    }

    pub(super) fn dialog_scope(&mut self, scope: dialog::ExportScope) {
        if let Some(dialog) = &mut self.dialog
            && dialog.kind == dialog::Kind::Export
            && (scope == dialog::ExportScope::All || !dialog.selected_pages.is_empty())
        {
            dialog.scope = scope;
        }
    }

    pub(super) fn dialog_scale(&mut self, scale: f32) {
        let mut changed = false;
        if [1.0, 1.5, 2.0, 3.0].contains(&scale) {
            let is_export = self
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.kind == dialog::Kind::Export);
            let prefs = is_export.then(|| *self.export_prefs());
            if let Some(dialog) = &mut self.dialog {
                dialog.scale = scale;
                if let Some(mut prefs) = prefs {
                    match dialog.format {
                        dialog::ExportFormat::Jpg => {
                            if prefs.jpg_scale != scale {
                                prefs.jpg_scale = scale;
                                self.export_prefs = Some(prefs);
                                changed = true;
                            }
                        }
                        dialog::ExportFormat::Png => {
                            if prefs.png_scale != scale {
                                prefs.png_scale = scale;
                                self.export_prefs = Some(prefs);
                                changed = true;
                            }
                        }
                        dialog::ExportFormat::Markdown | dialog::ExportFormat::Pdf => {}
                    }
                }
            }
        }
        if changed {
            self.save_export_prefs();
        }
    }

    pub(super) fn dialog_compression_method(&mut self, value: dialog::CompressionMethod) {
        if let Some(dialog) = &mut self.dialog
            && dialog.compression_method != value
        {
            dialog.smart_stage = None;
            dialog.compression_method = value;
        }
        self.estimate_dialog();
    }

    pub(super) fn dialog_smart_prepare(&mut self) {
        let Some(doc) = self.document().cloned() else {
            return;
        };
        if self.document_busy() || self.tab.opening.is_some() {
            return;
        }
        let Some(dialog) = self.dialog.as_ref() else {
            return;
        };
        if dialog.kind != dialog::Kind::Compress
            || dialog.compression_method != dialog::CompressionMethod::Smart
            || dialog.choosing
        {
            return;
        }
        if dialog
            .smart_stage
            .as_ref()
            .is_some_and(|s| s.result.is_none())
        {
            return;
        }
        let preset = dialog.smart_preset;
        let annotations = self.annotation_export_snapshot();
        let bookmarks = self.tab.bookmarks.snapshot();
        let use_source = !self.tab.edits.dirty() && !self.tab.annotation.is_dirty();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let request = self.tab.engine.smart_prepare_with_edits(
            preset,
            use_source,
            annotations.clone(),
            cancel.clone(),
            bookmarks.clone(),
        );
        if let Some(dialog) = &mut self.dialog {
            dialog.smart_stage = Some(dialog::SmartStage {
                request,
                doc: doc.id,
                preset,
                annotations,
                bookmarks,
                cancel,
                progress: None,
                result: None,
            });
        }
    }

    pub(super) fn dialog_dpi(&mut self, dpi: f32) {
        if [72.0, 144.0, 216.0].contains(&dpi) {
            if let Some(dialog) = &mut self.dialog {
                dialog.dpi = dpi;
            }
            self.estimate_dialog();
        }
    }

    pub(super) fn dialog_quality(&mut self, quality: u8) {
        let mut changed = false;
        if [60, 75, 90].contains(&quality) {
            let is_export = self
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.kind == dialog::Kind::Export);
            let prefs = is_export.then(|| *self.export_prefs());
            if let Some(dialog) = &mut self.dialog {
                dialog.quality = quality;
                if let Some(mut prefs) = prefs
                    && dialog.format == dialog::ExportFormat::Jpg
                    && prefs.jpg_quality != quality
                {
                    prefs.jpg_quality = quality;
                    self.export_prefs = Some(prefs);
                    changed = true;
                }
            }
            self.estimate_dialog();
        }
        if changed {
            self.save_export_prefs();
        }
    }

    pub(super) fn dialog_confirm(&mut self) -> Task<Message> {
        if self.dialog.as_ref().is_some_and(|d| {
            matches!(
                d.kind,
                dialog::Kind::Settings
                    | dialog::Kind::About
                    | dialog::Kind::Changelog
                    | dialog::Kind::HiddenOptions
                    | dialog::Kind::Leave
                    | dialog::Kind::Password
            )
        }) {
            return Task::none();
        }
        let Some(doc) = self.document().cloned() else {
            return Task::none();
        };
        if self.document_busy() || self.tab.opening.is_some() {
            return Task::none();
        }
        let Some(dialog) = &mut self.dialog else {
            return Task::none();
        };
        if dialog.choosing
            || self.dialog_motion.to == 0.0
            || dialog
                .smart_stage
                .as_ref()
                .is_some_and(|s| s.result.is_none())
        {
            return Task::none();
        }
        let operation = dialog.operation();
        let pages = dialog.export_pages();
        if pages.as_ref().is_some_and(|list| {
            list.is_empty() || list.iter().any(|&page| page as usize >= doc.pages.len())
        }) {
            return Task::none();
        }
        if let dialog::Operation::Raster(settings) = operation {
            let oversized = match pages.as_deref() {
                Some(list) => list
                    .iter()
                    .find_map(|&page| settings.dimensions(doc.pages[page as usize]).err()),
                None => doc
                    .pages
                    .iter()
                    .find_map(|page| settings.dimensions(*page).err()),
            };
            if let Some(error) = oversized {
                self.notify(error, Tone::Error);
                return Task::none();
            }
        }
        dialog.choosing = true;
        let serial = self.jobs.dialog_serial;
        let tab = self.active_tab_id;
        let lang = self.language;
        let stem = doc
            .path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let directory = doc.path.parent().map(PathBuf::from);
        Task::perform(
            async move {
                let mut picker = rfd::AsyncFileDialog::new();
                if let Some(directory) = directory {
                    picker = picker.set_directory(directory);
                }
                let path = match operation {
                    dialog::Operation::Raster(settings)
                        if settings.format != engine::raster::Format::Pdf =>
                    {
                        let folder_name =
                            engine::raster::export_folder_name(&stem, settings.format);
                        if let Some(folder) = picker
                            .set_title(lang.pick("选择图片导出位置", "Choose Image Export Folder"))
                            .pick_folder()
                            .await
                        {
                            let target = folder.path().join(&folder_name);
                            if target.is_dir() {
                                let overwrite = rfd::AsyncMessageDialog::new()
                                    .set_level(rfd::MessageLevel::Warning)
                                    .set_title(
                                        lang.pick("覆盖已有导出？", "Overwrite existing export?"),
                                    )
                                    .set_description(lang.overwrite_export_folder(&folder_name))
                                    .set_buttons(rfd::MessageButtons::YesNo)
                                    .show()
                                    .await;
                                (overwrite == rfd::MessageDialogResult::Yes).then_some(target)
                            } else {
                                Some(target)
                            }
                        } else {
                            None
                        }
                    }
                    _ => {
                        let (title, name, filter, extension) = match operation {
                            dialog::Operation::Markdown => (
                                lang.pick("导出 Markdown", "Export Markdown"),
                                format!("{stem}.md"),
                                lang.pick("Markdown 文档", "Markdown Document"),
                                "md",
                            ),
                            dialog::Operation::Pdf => match pages.as_deref() {
                                Some(list) => (
                                    lang.pick("提取页面", "Extract Pages"),
                                    if list.len() == 1 {
                                        format!("{stem}-page-{}.pdf", list[0] + 1)
                                    } else {
                                        format!("{stem}-extracted.pdf")
                                    },
                                    lang.pick("PDF 文档", "PDF Document"),
                                    "pdf",
                                ),
                                None => (
                                    lang.pick("导出 PDF", "Export PDF"),
                                    format!("{stem}.pdf"),
                                    lang.pick("PDF 文档", "PDF Document"),
                                    "pdf",
                                ),
                            },
                            dialog::Operation::Compact | dialog::Operation::SmartCompress(_) => (
                                lang.pick("保存压缩副本", "Save Compressed Copy"),
                                lang.compact_filename(&stem),
                                lang.pick("PDF 文档", "PDF Document"),
                                "pdf",
                            ),
                            _ => (
                                lang.pick("保存纯图 PDF", "Save Image-Only PDF"),
                                lang.image_pdf_filename(&stem),
                                lang.pick("PDF 文档", "PDF Document"),
                                "pdf",
                            ),
                        };
                        picker
                            .set_title(title)
                            .set_file_name(name)
                            .add_filter(filter, &[extension])
                            .save_file()
                            .await
                            .map(|file| file.path().to_path_buf())
                    }
                };
                Message::Dialog(crate::ui::dialog::Message::Destination {
                    tab,
                    doc: doc.id,
                    serial,
                    operation,
                    pages,
                    path,
                })
            },
            |message| message,
        )
    }

    pub(super) fn dialog_destination(
        &mut self,
        doc: u64,
        serial: u64,
        operation: dialog::Operation,
        pages: Option<Vec<u32>>,
        path: Option<PathBuf>,
    ) {
        if self.document().is_none_or(|current| current.id != doc)
            || self.jobs.dialog_serial != serial
        {
            return;
        }
        if let Some(dialog) = &mut self.dialog {
            dialog.choosing = false;
        }
        let Some(path) = path else {
            return;
        };
        if self.document_busy() || self.tab.opening.is_some() {
            return;
        }
        if let Some(current) = self.document()
            && std::fs::canonicalize(&path)
                .ok()
                .zip(std::fs::canonicalize(&current.path).ok())
                .is_some_and(|(a, b)| a == b)
        {
            self.notify(
                self.language.pick(
                    "请选择其他路径，导出和压缩均保存为副本。",
                    "Please choose a different path; export and compression always save as a copy.",
                ),
                Tone::Error,
            );
            return;
        }
        let annotations = self.annotation_export_snapshot();
        let bookmarks = self.tab.bookmarks.snapshot();
        let use_source = !self.tab.edits.dirty() && !self.tab.annotation.is_dirty();
        let mut prepared = None;
        if let dialog::Operation::SmartCompress(preset) = operation
            && let Some(stage) = self.dialog.as_ref().and_then(|d| d.smart_stage.as_ref())
            && let Some(Ok(result)) = stage.result.as_ref()
        {
            if stage.doc != doc
                || stage.preset != preset
                || stage.annotations != annotations
                || stage.bookmarks != bookmarks
                || self.document().is_none_or(|doc| {
                    result.stamp != engine::smart_compression::source_stamp(&doc.path)
                })
            {
                if let Some(dialog) = &mut self.dialog {
                    dialog.smart_stage = None;
                }
                self.notify(
                    self.language.pick(
                        "文档已经变化，请重新预导出。",
                        "The document changed; prepare the PDF again.",
                    ),
                    Tone::Error,
                );
                return;
            }
            prepared = Some(result.clone());
        }
        self.dialog_motion
            .retarget(0.0, crate::motion::duration::DIALOG_CLOSE);
        self.toast = Some(Toast {
            text: self
                .language
                .pick("正在处理文档…", "Processing document…")
                .into(),
            tone: Tone::Info,
            expires: None,
            progress: Some(0.0),
            action: None,
        });
        let page_count = self
            .document()
            .map_or(0, |current| current.pages.len() as u32);
        let job_path = path.clone();
        let request = match operation {
            dialog::Operation::Markdown => self.tab.engine.export_markdown_pages(path, pages),
            dialog::Operation::Pdf => {
                let target_pages = pages.unwrap_or_else(|| (0..page_count).collect());
                self.tab
                    .engine
                    .extract_with_annotations(path, target_pages, Some(annotations))
            }
            dialog::Operation::Compact => {
                self.tab
                    .engine
                    .compact_with_edits(path, Some(annotations), bookmarks, use_source)
            }
            dialog::Operation::SmartCompress(preset) => {
                if let Some(prepared) = prepared {
                    self.tab.engine.publish_smart(path, prepared)
                } else {
                    self.tab.engine.smart_compress_with_edits(
                        path,
                        preset,
                        use_source,
                        Some(annotations),
                        bookmarks,
                    )
                }
            }
            dialog::Operation::Raster(settings) => self.tab.engine.export_raster_with_annotations(
                path,
                settings,
                pages,
                Some(annotations),
            ),
        };
        let kind = match operation {
            dialog::Operation::Markdown => JobKind::Export,
            dialog::Operation::Pdf => JobKind::Extract,
            dialog::Operation::Compact | dialog::Operation::SmartCompress(_) => JobKind::Compact,
            dialog::Operation::Raster(_) => JobKind::Raster,
        };
        self.tab.pending_job = Some(PendingJob {
            request,
            doc,
            kind,
            path: job_path,
        });
    }
}
