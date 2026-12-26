//! Document lifecycle, open/close/leave flows, editing/undo, view transitions, sync, and find.

use super::*;

pub(super) struct PrintPipe {
    events: std::sync::mpsc::Receiver<engine::PrintEvent>,
    events_tx: std::sync::mpsc::Sender<engine::PrintEvent>,
    pending: Arc<AtomicBool>,
    job: PendingPrint,
    toast: Option<Toast>,
}

impl App {
    pub fn is_dirty(&self) -> bool {
        self.tab.is_dirty()
    }

    pub(super) fn annotation_export_snapshot(
        &mut self,
    ) -> crate::annotation::rasterize::AnnotationExportSnapshot {
        if self.tab.annotation.commit_text_edit() {
            self.record_annotation_undo();
        }
        self.tab.annotation_snapshot()
    }

    pub(super) fn save_reading(&mut self) {
        if !self.remember_reading
            || self.tab.reading_suppressed
            || self.is_dirty()
            || self.document_busy()
        {
            return;
        }
        let Some(doc) = self.document() else { return };
        if crate::formats::is_image(&doc.path) {
            return;
        }
        let path = doc.path.clone();
        let position = self.tab.viewer.navigation_position();
        if let Some(record_path) = &self.reading_path {
            self.reading_store = crate::reading::Store::load(record_path);
        }
        if self.reading_store.set(&path, position.clone())
            && let Some(record_path) = &self.reading_path
        {
            match self.reading_store.save(record_path) {
                Ok(()) => trace::note(|| {
                    format!(
                        "reading saved: page={}, top={}",
                        position.page + 1,
                        position.top
                    )
                }),
                Err(error) => {
                    self.notify(
                        self.language.save_reading_error(&error.to_string()),
                        Tone::Error,
                    );
                }
            }
        }
    }

    pub(super) fn close_more_menu(&mut self) {
        self.more_open = false;
        self.recent_menu_open = false;
    }

    pub(super) fn record_recent(&mut self, path: PathBuf) {
        if self.options.screenshot.is_some() || self.options.scroll_test.is_some() {
            return;
        }
        if self.is_recent_pinned(&path) {
            return;
        }
        if crate::preferences::record_recent_file(&mut self.recent_files, path) && !cfg!(test) {
            let _ = crate::preferences::save_recent_files(&self.recent_files);
        }
    }

    pub(super) fn remove_recent(&mut self, path: &std::path::Path) {
        if self.is_recent_pinned(path) {
            return;
        }
        if crate::preferences::remove_recent_file(&mut self.recent_files, path) && !cfg!(test) {
            let _ = crate::preferences::save_recent_files(&self.recent_files);
        }
    }

    pub(crate) fn is_recent_pinned(&self, path: &std::path::Path) -> bool {
        let key = crate::instance::normalize_document_key(path);
        self.pinned_files
            .iter()
            .any(|pinned| crate::instance::normalize_document_key(pinned) == key)
    }

    /// Pinned documents first, then the ordinary recent list.
    pub(crate) fn listed_recent_files(&self) -> Vec<PathBuf> {
        let mut listed = self.pinned_files.clone();
        for path in &self.recent_files {
            if !self.is_recent_pinned(path) {
                listed.push(path.clone());
            }
        }
        listed
    }

    pub(super) fn save_recent_lists(&self) {
        if cfg!(test) {
            return;
        }
        let _ = crate::preferences::save_recent_files(&self.recent_files);
        let _ = crate::preferences::save_pinned_files(&self.pinned_files);
    }

    pub(super) fn open(&mut self, path: PathBuf) {
        self.open_with_password(path, None);
    }

    pub(super) fn open_with_password(&mut self, path: PathBuf, password: Option<String>) {
        if !cfg!(test) {
            self.reading_defaults = crate::preferences::load_reading_defaults();
        }
        let from_welcome = self.document().is_none() && self.tab.opening.is_none();
        if from_welcome
            && self.tab.view_mode == ViewMode::Reader
            && !crate::formats::is_image(&path)
        {
            self.sidebar.open = self.tab.reader_sidebar_open;
            self.motion.set_sidebar(self.sidebar.open);
        }
        self.save_reading();
        self.tab.reading_suppressed = false;
        self.view_transition = None;
        self.external_drop = file_drop::State::default();
        self.clone_drag_slot = None;
        self.dialog = None;
        self.tab.crop = None;
        self.dialog_motion = Tween::new(0.0);
        self.jobs.dialog_serial += 1;
        self.edit_animation = None;
        self.sidebar_animating = false;
        self.organizer_animating = false;
        self.tab.last_wanted = None;
        self.close_more_menu();
        self.tab.load_generation = self.tab.load_generation.saturating_add(1);
        if crate::formats::is_word(&path) {
            self.toast = Some(Toast {
                text: self
                    .language
                    .pick("正在转换为 PDF…", "Converting to PDF…")
                    .into(),
                tone: Tone::Info,
                expires: None,
                progress: None,
                action: None,
            });
        }
        let request = self
            .tab
            .engine
            .open_with_password(path.clone(), password, Some(self.plan()));
        self.tab.opening = Some(Opening { request, path });
        self.sync_active_tab_slot();
        self.sync_instance_documents();
    }

    /// Works out what a document about to be opened will be asked for
    /// first, by laying it out in a view the shape of this one.
    pub(super) fn plan(&self) -> engine::Plan {
        let mut options = self.options.clone();
        let viewport = self.tab.viewer.viewport();
        let scale_factor = self.tab.viewer.scale_factor();
        let (open, height, width) = (self.sidebar.open, self.sidebar.height, self.sidebar.width);
        let defaults = self.opening_reading_defaults();
        let current_organizer = self.tab.view_mode == ViewMode::Organizer;
        let window_size = self.window_size;
        let chrome_style = self.chrome_style;
        let top_layout = self.top_chrome_layout_at(window_size.width);
        let reader_sidebar_open = self.tab.reader_sidebar_open;
        let double_page = self.tab.viewer.is_double_page();
        let remember = self.remember_reading;
        let reading_path = self.reading_path.clone();
        let high_zoom = self.hidden.high_zoom;
        let scroll_inertia = self.hidden.scroll_inertia;

        Box::new(move |doc| {
            let mut viewer = Viewer::default();
            let mut sidebar = sidebar::State::default();

            viewer.set_high_zoom(high_zoom);
            viewer.set_scroll_inertia(scroll_inertia);
            viewer.set_double_page(double_page);
            viewer.set_scale_factor(scale_factor);
            viewer.set_viewport(viewport);
            sidebar.open = open;
            sidebar.height = height;
            sidebar.width = width;

            let position = if remember
                && !crate::formats::is_image(&doc.path)
                && options.page.is_none()
                && options.zoom.is_none()
                && options.screenshot.is_none()
            {
                reading_path
                    .as_ref()
                    .and_then(|path| crate::reading::Store::load(path).get(&doc.path))
            } else {
                None
            };
            let image = crate::formats::is_image(&doc.path);
            let organizer =
                !image && (options.organizer || defaults.layout == Some(DefaultLayout::Organizer));
            if !image && let Some(open) = defaults.sidebar_open {
                sidebar.open = open && !organizer;
                let insets = theme::reader_insets_with_top(
                    chrome_style,
                    window_size.width,
                    if sidebar.open { 1.0 } else { 0.0 },
                    width,
                    top_layout,
                );
                viewer.set_viewport(Size::new(
                    (window_size.width - insets.left - insets.right).max(1.0),
                    (window_size.height - insets.top - insets.bottom).max(1.0),
                ));
            } else if !image && !organizer && current_organizer && defaults.layout.is_some() {
                sidebar.open = reader_sidebar_open;
            }
            present(
                &mut viewer,
                &mut sidebar,
                &mut options,
                doc.clone(),
                defaults,
            );
            let remembered_page = position.as_ref().map(|position| position.page);
            if let Some(position) = position {
                viewer.restore_reading_progress(&position);
            }

            let mut order = PageOrder::default();
            order.reset(viewer.page_count());
            let thumbnails = sidebar_thumbnails(&sidebar, &order, &order);

            if organizer && !crate::formats::is_image(&doc.path) {
                let focus = remembered_page
                    .unwrap_or(0)
                    .min(viewer.page_count().saturating_sub(1));
                let start = focus.saturating_sub(6);
                let mut pages: Vec<u32> = (start..viewer.page_count().min(start + 12)).collect();
                pages.extend(thumbnails);
                pages.sort_unstable();
                pages.dedup();
                viewer.wanted_thumbnails(&pages)
            } else {
                reader_wanted(&mut viewer, &thumbnails)
            }
        })
    }

    pub(super) fn opening_reading_defaults(&self) -> ReadingDefaults {
        // Keep the CLI render/benchmark fixtures deterministic; explicit CLI
        // startup controls also override their corresponding preferences.
        if self.options.screenshot.is_some() || self.options.scroll_test.is_some() {
            return ReadingDefaults::default();
        }
        let mut defaults = self.reading_defaults;
        if self.options.sidebar.is_some() {
            defaults.sidebar_open = None;
        }
        if self.options.organizer {
            defaults.layout = None;
        }
        if self.options.zoom.is_some() {
            defaults.zoom = None;
        }
        defaults
    }

    /// Takes in everything the engine has produced since last asked.
    pub(super) fn drain(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();

        loop {
            while let Ok(event) = self.tab.events.try_recv() {
                tasks.push(self.engine_event(event));
            }

            // Re-arm the waker with a full barrier, then check once more so a
            // concurrent send cannot slip past without either being drained
            // here or observing `pending == false` and queueing a wakeup.
            self.tab.pending.swap(false, Ordering::SeqCst);

            match self.tab.events.try_recv() {
                Ok(event) => tasks.push(self.engine_event(event)),
                Err(_) => break,
            }
        }

        loop {
            while let Ok(event) = self.print_events.try_recv() {
                self.print_event(event);
            }

            self.print_pending.swap(false, Ordering::SeqCst);

            match self.print_events.try_recv() {
                Ok(event) => self.print_event(event),
                Err(_) => break,
            }
        }

        Task::batch(tasks)
    }

    /// The print channel, cancel flag, and progress toast for one in-flight job.
    ///
    /// The worker already holds the sender, so the pipe has to move with the
    /// receiver. A fresh channel is left behind for the next print.
    pub(super) fn detach_print_pipe(&mut self) -> Option<PrintPipe> {
        let job = self.jobs.pending_print.take()?;
        let toast = self.toast.take().filter(|toast| toast.progress.is_some());
        let (events_tx, events) = std::sync::mpsc::channel();
        let pending = Arc::new(AtomicBool::new(false));
        Some(PrintPipe {
            events: std::mem::replace(&mut self.print_events, events),
            events_tx: std::mem::replace(&mut self.print_events_tx, events_tx),
            pending: std::mem::replace(&mut self.print_pending, pending),
            job,
            toast,
        })
    }

    /// Installs a print job that started on another window. Refuses when this
    /// window is already printing, and returns the pipe unchanged.
    pub(super) fn adopt_print_pipe(&mut self, pipe: PrintPipe) -> Result<(), Box<PrintPipe>> {
        if self.jobs.pending_print.is_some() {
            return Err(Box::new(pipe));
        }
        self.print_events = pipe.events;
        self.print_events_tx = pipe.events_tx;
        self.print_pending = pipe.pending;
        self.jobs.pending_print = Some(pipe.job);
        if pipe.toast.is_some() {
            self.toast = pipe.toast;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn stage_print_for_test(&mut self, request: u64) {
        self.jobs.pending_print = Some(PendingPrint {
            request,
            cancel: Arc::new(AtomicBool::new(false)),
            last_progress_at: Instant::now(),
            slow_warned: false,
        });
        self.set_print_toast("正在打印…", 0.25);
    }

    #[cfg(test)]
    pub(super) fn print_request(&self) -> Option<u64> {
        self.jobs.pending_print.as_ref().map(|print| print.request)
    }

    #[cfg(test)]
    pub(super) fn print_sender_for_test(&self) -> std::sync::mpsc::Sender<engine::PrintEvent> {
        self.print_events_tx.clone()
    }

    #[cfg(test)]
    pub(super) fn mark_print_pending_for_test(&self) {
        self.print_pending.store(true, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(super) fn jobs_dialog_serial_for_test(&self) -> u64 {
        self.jobs.dialog_serial
    }

    pub(super) fn set_print_toast(&mut self, text: impl Into<String>, progress: f32) {
        let action = if cfg!(target_os = "macos") {
            None
        } else {
            Some(ToastAction {
                label: self.language.pick("取消打印", "Cancel print").into(),
                message: Message::CancelPrint,
            })
        };
        self.toast = Some(Toast {
            text: text.into(),
            tone: Tone::Info,
            expires: None,
            progress: Some(progress),
            action,
        });
    }

    pub(super) fn notify(&mut self, text: impl Into<String>, tone: Tone) {
        self.toast = Some(Toast {
            text: text.into(),
            tone,
            expires: Some(
                Instant::now()
                    + Duration::from_millis(if tone == Tone::Error { 6000 } else { 2600 }),
            ),
            progress: None,
            action: None,
        });
    }

    /// Goes where a link leads.
    pub(super) fn follow(&mut self, target: Target) {
        // What the press that clicked the link began to select.
        self.tab.viewer.clear_selection();

        match target {
            Target::Page { page, top } => self.jump(navigation::Destination::Link { page, top }),
            Target::Uri(uri) => {
                self.set_view(ViewMode::Reader);
                match web::Address::parse(&uri) {
                    Some(address) => {
                        self.notify(self.language.opening_link(address.place()), Tone::Info);
                        address.open();
                    }
                    None => self.notify(
                        self.language.pick(
                            "Folio Flow 仅支持打开网页和电子邮件链接。",
                            "Folio Flow only supports opening web and email links.",
                        ),
                        Tone::Error,
                    ),
                }
            }
        }
    }

    pub(super) fn update_drop_target(&mut self, point: Option<Point>, autoscroll: bool) {
        let previous = self.external_drop.target;
        self.external_drop.target = None;
        if self.document().is_none() || self.document_busy() || self.dialog.is_some() {
            return;
        }
        let Some(point) = point else {
            return;
        };
        if self.sidebar.open
            && self.sidebar.tab == sidebar::Tab::Pages
            && self.sidebar.drop_bounds.contains(point)
        {
            let local = point - self.sidebar.drop_bounds.position();
            if autoscroll {
                let height = self.sidebar.drop_bounds.height;
                let delta = if local.y < 26.0 {
                    -10.0
                } else if local.y > height - 26.0 {
                    10.0
                } else {
                    0.0
                };
                self.sidebar
                    .scroll_for_insertion(delta, &self.tab.order, &self.tab.viewer_order);
            }
            let slot = self.sidebar.insertion_slot(
                local.y,
                &self.tab.order,
                &self.tab.viewer_order,
                previous
                    .filter(|target| target.zone == file_drop::Zone::Sidebar)
                    .map(|target| target.slot),
            );
            self.external_drop.target = Some(file_drop::Target {
                zone: file_drop::Zone::Sidebar,
                slot,
            });
        } else if self.tab.view_mode == ViewMode::Organizer
            && self.tab.organizer.drop_bounds.contains(point)
        {
            let local = point - self.tab.organizer.drop_bounds.position();
            if autoscroll {
                let height = self.tab.organizer.drop_bounds.height;
                let delta = if local.y < 28.0 {
                    -10.0
                } else if local.y > height - 28.0 {
                    10.0
                } else {
                    0.0
                };
                let tab = &mut *self.tab;
                tab.organizer.scroll_by(delta, tab.viewer.page_count() + 1);
            }
            self.external_drop.target = Some(file_drop::Target {
                zone: file_drop::Zone::Organizer,
                slot: self.tab.organizer.insertion_slot(
                    Point::new(local.x, local.y),
                    self.tab.viewer.page_count(),
                    previous
                        .filter(|target| target.zone == file_drop::Zone::Organizer)
                        .map(|target| target.slot),
                ),
            });
        }
    }

    pub(super) fn request_open(&mut self, path: PathBuf) -> Task<Message> {
        self.recent_hover = None;
        if !cfg!(test) && crate::instance::try_activate_existing_document(&path) {
            return Task::none();
        }
        self.open_in_tab(path)
    }

    pub(super) fn request_leave(&mut self, action: LeaveAction) -> Task<Message> {
        self.commit_bookmark_rename();
        if self.document_busy() || self.tab.opening.is_some() {
            self.notify(
                self.language.pick(
                    "请等待当前操作完成后再关闭或切换文档",
                    "Please wait for the current operation to finish before closing or switching documents",
                ),
                Tone::Info,
            );
            return Task::none();
        }
        if self.is_dirty() {
            self.show_dialog(dialog::Kind::Leave);
            self.jobs.leave_action = Some(action);
            return Task::none();
        }
        if matches!(action, LeaveAction::Close)
            && let Some(dirty_idx) = self.first_dirty_dormant_tab()
        {
            let switch_task = self.select_tab(dirty_idx);
            self.show_dialog(dialog::Kind::Leave);
            self.jobs.leave_action = Some(action);
            return switch_task;
        }
        self.finish_leave(action)
    }

    pub(super) fn finish_leave(&mut self, action: LeaveAction) -> Task<Message> {
        self.jobs.leave_action = None;
        self.jobs.leave_after_save = false;
        match action {
            LeaveAction::CloseDocument => {
                if self.tab_slots.len() > 1 {
                    self.close_tab_now(self.active_tab_index())
                } else {
                    self.close_current_document()
                }
            }
            LeaveAction::CloseTab(id) => self
                .live_tab_index(id)
                .map_or_else(Task::none, |index| self.close_tab_now(index)),
            LeaveAction::Close => {
                if let Some(dirty_idx) = self.first_dirty_dormant_tab() {
                    let switch_task = self.select_tab(dirty_idx);
                    self.show_dialog(dialog::Kind::Leave);
                    self.jobs.leave_action = Some(LeaveAction::Close);
                    return switch_task;
                }
                self.flush_window_preferences();
                self.save_reading();
                Task::done(Message::CloseHostedWindow)
            }
        }
    }

    /// Closes the currently active document without exiting the application.
    ///
    /// In single-document windows this releases the engine session and returns
    /// to the welcome screen; future multi-tab builds can remove only the
    /// active tab and activate a remaining tab here when one exists.
    pub(super) fn restore_pdf_layout(&mut self) {
        if let Some((sidebar, double)) = self.pdf_layout_before_image.take() {
            self.tab.reader_sidebar_open = sidebar;
            self.sidebar.open = sidebar && self.tab.view_mode == ViewMode::Reader;
            self.motion.set_sidebar(self.sidebar.open);
            self.tab.viewer.set_double_page(double);
        }
    }

    pub(super) fn close_current_document(&mut self) -> Task<Message> {
        if self.document().is_none() {
            return Task::none();
        }
        self.remember_closed_tab(self.document().map(|doc| doc.path.clone()));
        self.save_reading();
        self.tab.engine.close();
        self.restore_pdf_layout();
        self.tab.viewer.clear_document();
        self.sidebar.clear_document();
        self.tab.organizer.set_document(0);
        self.tab.annotation.clear_document();
        self.tab.bookmarks = bookmarks::BookmarkSession::default();
        self.tab.undo_timeline.clear();
        self.tab.redo_timeline.clear();
        self.gesture.annotation_consumed_press = false;
        self.gesture.annotation_space_held = false;
        self.motion.set_annotation(false);
        if self.tab.view_mode == ViewMode::Organizer {
            self.tab.view_mode = ViewMode::Reader;
            self.sidebar.open = self.tab.reader_sidebar_open;
            self.motion.set_sidebar(self.sidebar.open);
        }
        self.immersive = false;
        self.presentation = None;
        self.view_transition = None;
        self.tab.order = PageOrder::default();
        self.tab.edits = EditHistory::default();
        self.tab.viewer_order = PageOrder::default();
        self.tab.navigation.clear();
        self.tab.page_input.clear();
        self.tab.find = Find {
            id: self.tab.find.id,
            ..Find::default()
        };
        // The bar is drawn from this spring as well as `find.open`. Leaving it
        // at 1 brings a bar back on the next document whose close button does
        // nothing, because Escape only runs while `find.open` is set.
        self.motion.find = crate::motion::Spring::with_spec(0.0, crate::motion::spring::PANEL);
        self.toast = None;
        self.tab.opening = None;
        self.close_more_menu();
        self.tab.reading_suppressed = false;
        self.external_drop = file_drop::State::default();
        self.clone_drag_slot = None;
        self.dialog = None;
        self.tab.crop = None;
        self.dialog_motion = Tween::new(0.0);
        self.jobs.next_dialog_serial();
        self.jobs.next_estimate_revision();
        self.jobs.leave_action = None;
        self.jobs.leave_after_save = false;
        self.tab.pending_edit = None;
        self.tab.page_copy = None;
        self.tab.page_paste_waiting = false;
        self.tab.pending_job = None;
        self.edit_animation = None;
        self.sidebar_animating = false;
        self.organizer_animating = false;
        self.tab.last_wanted = None;
        if !self.options.demo_tabs {
            self.tab_slots.clear();
            self.tab.return_to_welcome();
            self.active_tab_id = None;
            self.hovered_tab = None;
        }
        self.sync_reader_viewport();
        self.sync_instance_documents();
        if self.tab.view_mode == ViewMode::Reader {
            self.tab.reader_sidebar_open = self.sidebar.open;
        }
        self.sidebar.open = false;
        self.motion.set_sidebar(false);
        sidebar::reset_scroll()
    }

    pub(super) fn document(&self) -> Option<&Arc<DocInfo>> {
        self.tab.viewer.document()
    }

    pub(crate) fn opening_path(&self) -> Option<&PathBuf> {
        self.tab.opening.as_ref().map(|opening| &opening.path)
    }

    pub fn document_busy(&self) -> bool {
        let busy = self.tab.pending_edit.is_some() || self.tab.pending_job.is_some();
        #[cfg(windows)]
        let busy = busy
            || self
                .dialog
                .as_ref()
                .and_then(|dialog| dialog.print.as_ref())
                .is_some_and(|s| s.saving.is_some());
        busy
    }

    /// Whether switching away from or closing the active tab must wait for an
    /// in-flight local document edit, file job, or document open to settle.
    ///
    /// Intentionally excludes `pending_print` so an unresponsive printer cannot
    /// trap the user on the current tab (full print isolation is tracked in TD-3B).
    pub(super) fn tab_transition_blocked(&self) -> bool {
        self.document_busy()
            || self.tab.opening.is_some()
            || self
                .dialog
                .as_ref()
                .is_some_and(|d| d.kind == dialog::Kind::Password)
    }

    pub(super) fn edit_slot(&self, source: u32) -> Option<u32> {
        self.tab.edits.current().order.slot_of(source)
    }

    pub(super) fn edit_source(&self, slot: u32) -> u32 {
        self.tab.edits.current().order.source_at(slot)
    }

    pub(super) fn viewer_slot(&self, source: u32) -> Option<u32> {
        self.tab.viewer_order.slot_of(source)
    }

    pub(super) fn viewer_source(&self, slot: u32) -> u32 {
        self.tab.viewer_order.source_at(slot)
    }

    pub fn target_slots(&self) -> Vec<u32> {
        let count = self.tab.viewer.page_count();
        match self.tab.view_mode {
            ViewMode::Reader => {
                if count > 0 {
                    vec![self.current_page()]
                } else {
                    Vec::new()
                }
            }
            ViewMode::Organizer => {
                let mut slots: Vec<_> = self
                    .tab
                    .organizer
                    .selected
                    .iter()
                    .filter_map(|source| self.edit_slot(*source))
                    .collect();
                slots.sort_unstable();
                slots
            }
        }
    }

    pub fn can_delete(&self) -> bool {
        let targets = self.target_slots();
        !targets.is_empty() && targets.len() < self.tab.viewer.page_count() as usize
    }

    pub(super) fn selected_sources(&self) -> Vec<u32> {
        self.target_slots()
            .iter()
            .map(|slot| self.edit_source(*slot))
            .collect()
    }

    pub(super) fn focus_source(&self) -> Option<u32> {
        match self.tab.view_mode {
            ViewMode::Reader => (self.tab.viewer.page_count() > 0).then(|| self.current_source()),
            ViewMode::Organizer => self.tab.organizer.focused(),
        }
    }

    pub(super) fn commit_edit(&mut self, next: EditState) {
        self.commit_edit_inner(next, true);
    }

    /// Commits a page edit without navigating the reader viewport or changing
    /// the active/selected page (used for pointer-targeted trackpad rotation).
    pub(super) fn commit_edit_in_place(&mut self, next: EditState) {
        self.commit_edit_inner(next, false);
    }

    fn commit_edit_inner(&mut self, next: EditState, navigate_focus: bool) {
        if self.document_busy() || self.tab.opening.is_some() || self.document().is_none() {
            return;
        }

        if self.tab.annotation.commit_text_edit() {
            self.record_annotation_undo();
        }
        let _ = self.tab.annotation.cancel_drag();
        self.gesture.annotation_space_held = false;
        if let Some((source, _)) = self.tab.annotation.selected()
            && next.order.slot_of(source).is_none()
        {
            self.tab.annotation.clear_selection();
        }

        let previous = self.tab.edits.clone();
        let selection = self.selected_sources();
        let focus = if navigate_focus || self.tab.view_mode == ViewMode::Organizer {
            self.focus_source()
        } else {
            None
        };
        if self.tab.edits.commit(next) {
            self.record_page_edit_undo();
            self.start_engine_edit(previous, selection, focus);
        }
    }

    pub(super) fn start_live_rotate_animation(&mut self, targets: &[u32]) -> bool {
        if targets.is_empty() {
            return false;
        }
        let pages: Vec<_> = targets
            .iter()
            .copied()
            .filter_map(|slot| {
                let source = self.tab.viewer_order.source_at(slot);
                let old_rotation = self.tab.edits.current().rotation_of(source);
                let old_crop = self
                    .tab
                    .edits
                    .current()
                    .crop_of(source)
                    .unwrap_or(crate::engine::NormalizedCrop::FULL);
                let sz = self.tab.viewer.size(slot);
                let old_page_points = Size::new(sz.width, sz.height);
                Some(PageEditAnimation {
                    source,
                    old_rotation,
                    old_crop,
                    old_page_points,
                    from_slot: slot,
                    to_slot: Some(slot),
                    turns: 0,
                    snapshot: self.tab.viewer.snapshot(slot)?,
                })
            })
            .collect();
        if pages.is_empty() {
            return false;
        }
        self.view_transition = None;
        self.edit_animation = Some(EditAnimation::live_rotate(
            pages,
            self.tab.edits.current().order.as_sources().len() as u32,
            self.sidebar.offset,
            self.sidebar
                .page_tops(&self.tab.order, &self.tab.viewer_order),
            self.tab.viewer.page_rects(),
        ));
        true
    }

    pub(super) fn capture_edit_animation(
        &self,
        previous: &EditHistory,
        next: &EditState,
    ) -> Option<EditAnimation> {
        let (kind, changes) = edit_changes(previous.current(), next);
        if changes.is_empty() {
            return None;
        }

        let pages: Vec<_> = changes
            .into_iter()
            .filter_map(|(from_slot, to_slot, turns)| {
                let source = previous.current().order.source_at(from_slot);
                let old_rotation = previous.current().rotation_of(source);
                let old_crop = previous
                    .current()
                    .crop_of(source)
                    .unwrap_or(crate::engine::NormalizedCrop::FULL);
                let sz = self.tab.viewer.size(from_slot);
                let old_page_points = Size::new(sz.width, sz.height);
                Some(PageEditAnimation {
                    source,
                    old_rotation,
                    old_crop,
                    old_page_points,
                    from_slot,
                    to_slot,
                    turns,
                    snapshot: self.tab.viewer.snapshot(from_slot)?,
                })
            })
            .collect();
        if pages.is_empty() {
            return None;
        }

        Some(EditAnimation::new(
            kind,
            pages,
            previous.current().order.as_sources().len() as u32,
            self.sidebar.offset,
            self.sidebar
                .page_tops(&previous.current().order, &previous.current().order),
            self.tab.viewer.page_rects(),
        ))
    }

    pub(super) fn start_engine_edit(
        &mut self,
        previous: EditHistory,
        selection: Vec<u32>,
        focus: Option<u32>,
    ) {
        self.view_transition = None;
        let Some(doc) = self.document().cloned() else {
            self.tab.edits.restore(previous);
            return;
        };
        let state = self.tab.edits.current().clone();
        let mut animation = self.capture_edit_animation(&previous, &state);
        if let (Some(anim), Some(start_angle)) = (
            animation.as_mut(),
            self.gesture.pending_rotate_start_angle.take(),
        ) && anim.kind == EditKind::Rotate
        {
            anim.set_start_angle(start_angle);
        }
        let request = self.tab.engine.apply_edit(engine::EditRequest {
            doc: doc.id,
            sources: state.order.as_sources().to_vec(),
            rotations: state.rotations().collect(),
            crops: state.crops().collect(),
        });
        self.tab.pending_edit = Some(PendingEdit {
            request,
            doc: doc.id,
            imported: false,
            previous,
            animation,
            focus,
            selection,
            split: None,
        });
        self.close_more_menu();
    }

    pub(super) fn undo_edit(&mut self) -> bool {
        if self.document_busy() || self.tab.opening.is_some() {
            return false;
        }
        let previous = self.tab.edits.clone();
        let selection = self.selected_sources();
        let focus = self.focus_source();
        if self.tab.edits.undo() {
            self.start_engine_edit(previous, selection, focus);
            true
        } else {
            false
        }
    }

    pub(super) fn redo_edit(&mut self) -> bool {
        if self.document_busy() || self.tab.opening.is_some() {
            return false;
        }
        let previous = self.tab.edits.clone();
        let selection = self.selected_sources();
        let focus = self.focus_source();
        if self.tab.edits.redo() {
            self.start_engine_edit(previous, selection, focus);
            true
        } else {
            false
        }
    }

    pub(super) fn set_scale_factor(&mut self, scale_factor: f32) {
        self.tab.viewer.set_scale_factor(scale_factor);
        icon::set_scale_factor(scale_factor);
    }

    pub(super) fn set_view(&mut self, mode: ViewMode) {
        self.change_view(mode, None);
    }

    pub(super) fn change_view(&mut self, mode: ViewMode, double_page: Option<bool>) {
        if mode == self.tab.view_mode
            && double_page.is_none_or(|double| double == self.tab.viewer.is_double_page())
        {
            return;
        }
        let transition = ui::transition::Transition::capture(self);
        let focus = (self.tab.view_mode == ViewMode::Organizer && mode == ViewMode::Reader)
            .then(|| {
                self.tab
                    .organizer
                    .focused()
                    .and_then(|source| self.tab.viewer_order.slot_of(source))
            })
            .flatten();
        self.tab.viewer.stop_scroll();
        let tab = &mut *self.tab;
        tab.organizer.clamp(tab.viewer.page_count());

        if mode != self.tab.view_mode && mode == ViewMode::Organizer {
            self.tab.crop = None;
            self.cancel_sidebar_resize();
            native_window::set_grabbing_cursor(false);
            self.tab.reader_sidebar_open = self.sidebar.open;
            self.sidebar.open = false;
            self.sidebar_animating = false;
            self.motion.set_sidebar(false);
            if self.tab.annotation.suspend_for_organizer() {
                self.motion.set_annotation(false);
            }
        } else if mode != self.tab.view_mode {
            self.organizer_animating = false;
            if self.tab.reader_sidebar_open && !self.sidebar.open {
                self.sidebar.open = true;
                self.motion.set_sidebar(true);
            }
            if self.tab.annotation.restore_from_organizer() {
                self.motion.set_annotation(true);
            }
        }

        self.tab.view_mode = mode;
        if let Some(double_page) = double_page {
            self.tab.viewer.set_double_page(double_page);
        }
        let size = self.window_size;
        let top_layout = self.top_chrome_layout_at(size.width);
        let viewport = if self.immersive {
            size
        } else {
            self.page_view_size_at(size)
        };
        let tab = &mut *self.tab;
        match mode {
            ViewMode::Reader => tab.viewer.set_viewport(viewport),
            ViewMode::Organizer => tab.organizer.set_size(
                Size::new(
                    size.width,
                    (size.height
                        - if self.immersive {
                            0.0
                        } else {
                            top_layout.content_top
                        })
                    .max(0.0),
                ),
                tab.viewer.page_count(),
                &tab.order,
            ),
        }
        if let Some(page) = focus {
            self.navigate(navigation::Request {
                destination: navigation::Destination::LoadedSlot { page, top: None },
                effect: navigation::Effect::Immediate,
                record: false,
            });
        }
        if mode == ViewMode::Organizer
            && let Some(source) = self.tab.organizer.focused()
        {
            let tab = &mut *self.tab;
            tab.organizer
                .reveal_source(source, tab.viewer.page_count(), &tab.order);
        }
        if transition.is_some() {
            self.motion.view = Tween::new(1.0);
        } else {
            self.motion.switch_view();
        }
        self.view_transition = transition;
    }

    /// Tells the engine what the current view is missing. Called after
    /// anything that changes what is on screen.
    pub(super) fn settle_edit_animation(&mut self, sidebar_pages: &[u32], content_ready: bool) {
        let Some(animation) = &self.edit_animation else {
            return;
        };
        let now = Instant::now();
        if animation.is_live() || animation.is_active(now) {
            return;
        }
        if animation.kind == EditKind::Delete {
            self.edit_animation = None;
            return;
        }

        let main_pages: Vec<u32> = match self.tab.view_mode {
            ViewMode::Reader => self.tab.viewer.visible_pages().collect(),
            ViewMode::Organizer => self.tab.organizer.wanted_pages(
                self.tab.viewer.page_count(),
                &self.tab.order,
                &self.tab.viewer_order,
            ),
        };
        let visible = animation.pages.iter().any(|page| {
            page.to_slot
                .is_some_and(|slot| main_pages.contains(&slot) || sidebar_pages.contains(&slot))
        });
        if !visible || content_ready {
            self.edit_animation = None;
        }
    }

    pub(super) fn sync(&mut self) {
        #[cfg(test)]
        {
            self.probe.sync_count += 1;
        }
        let mut sidebar_pages =
            sidebar_thumbnails(&self.sidebar, &self.tab.order, &self.tab.viewer_order);
        if let Some(transition) = &self.view_transition {
            sidebar_pages.extend(
                transition
                    .sources()
                    .filter_map(|source| self.tab.viewer_order.slot_of(source)),
            );
            sidebar_pages.sort_unstable();
            sidebar_pages.dedup();
        }
        let thumbnail_pages = sidebar_pages.as_slice();
        #[cfg(windows)]
        let print_pages = self
            .dialog
            .as_ref()
            .and_then(|dialog| dialog.print.as_ref())
            .filter(|state| {
                self.dialog_motion.to > 0.0
                    && self.document().is_some_and(|doc| doc.id == state.doc)
            })
            .map(|state| {
                let mut pages: Vec<_> = state.preview_pages().collect();
                pages.extend_from_slice(&sidebar_pages);
                pages
            });
        #[cfg(windows)]
        let thumbnail_pages = print_pages.as_deref().unwrap_or(thumbnail_pages);

        let wanted = match self.tab.view_mode {
            ViewMode::Reader => reader_wanted(&mut self.tab.viewer, thumbnail_pages),
            ViewMode::Organizer => {
                let mut pages = self.tab.organizer.wanted_pages(
                    self.tab.viewer.page_count(),
                    &self.tab.order,
                    &self.tab.viewer_order,
                );
                pages.extend_from_slice(thumbnail_pages);
                pages.sort_unstable();
                pages.dedup();
                self.tab.viewer.wanted_thumbnails(&pages)
            }
        };

        self.settle_edit_animation(
            &sidebar_pages,
            wanted.tiles.is_empty() && wanted.thumbnails.is_empty(),
        );

        if self.tab.view_mode == ViewMode::Reader
            && self.document().is_some()
            && self.tab.viewer.has_viewport()
            && self.tab.viewer.is_complete()
        {
            trace::mark("view complete");
            #[cfg(windows)]
            iced_winit::request_acceleration(self.window_rt.id);
        }

        if self.tab.view_mode == ViewMode::Reader
            && let Some(test) = self.probe.scroll_test.as_mut()
        {
            test.missing = !self.tab.viewer.is_complete();
        }

        let has_view = match self.tab.view_mode {
            ViewMode::Reader => self.tab.viewer.has_viewport(),
            ViewMode::Organizer => self.tab.organizer.size != Size::ZERO,
        };
        let settled = self.tab.opening.is_none()
            && !self.tab.find.searching
            && has_view
            && wanted.tiles.is_empty()
            && wanted.texts.is_empty()
            && wanted.thumbnails.is_empty();

        #[cfg(windows)]
        if settled && self.document().is_some() && self.tab.view_mode == ViewMode::Organizer {
            iced_winit::request_acceleration(self.window_rt.id);
        }

        if settled && self.probe.screenshot_countdown.is_none() && self.options.screenshot.is_some()
        {
            self.probe.screenshot_countdown = Some(2);
        }

        if settled
            && self.document().is_some()
            && self.tab.view_mode == ViewMode::Reader
            && self.probe.scroll_test.is_none()
            && self.options.scroll_test.is_some()
        {
            trace::memory("before scrolling");
            self.probe.scroll_test = Some(ScrollTest {
                last: Instant::now(),
                intervals: Vec::new(),
                missing: false,
                incomplete: 0,
            });
        }

        let page = match self.tab.view_mode {
            ViewMode::Reader => self.current_page(),
            ViewMode::Organizer => self
                .tab
                .organizer
                .focused()
                .and_then(|source| self.viewer_slot(source))
                .unwrap_or_else(|| self.current_page()),
        };

        if let Some(doc) = self.document().cloned() {
            let changed = self
                .tab
                .last_wanted
                .as_ref()
                .is_none_or(|(last_doc, last)| *last_doc != doc.id || last != &wanted);
            if changed {
                let last = engine::Wanted {
                    received: wanted.received,
                    tiles: wanted.tiles.clone(),
                    texts: wanted.texts.clone(),
                    thumbnails: wanted.thumbnails.clone(),
                };
                self.tab.engine.want(doc.id, wanted);
                self.tab.last_wanted = Some((doc.id, last));
            }
            if self.tab.bookmarks.renaming.is_none() {
                self.sidebar.follow_outline(
                    Some(self.tab.outline()),
                    page,
                    self.tab.viewer.navigation_page(),
                );
                self.tab.bookmarks.selected = self
                    .sidebar
                    .clicked_outline()
                    .and_then(|index| self.tab.outline().get(index))
                    .map(|item| item.id);
            }
        } else {
            self.tab.last_wanted = None;
        }
    }

    /// Searches the document for the find bar's query, from where the reader
    /// is. A blank query only clears the last search.
    pub(super) fn search(&mut self) {
        let from = self.tab.viewer.begin_search();

        self.tab.find.id += 1;
        self.tab.find.searching = !self.tab.find.query.trim().is_empty();
        self.tab.find.capped = false;
        trace::note(|| format!("search for {:?}", self.tab.find.query));
        self.tab
            .engine
            .search(self.tab.find.id, self.tab.find.query.clone(), from);
    }

    pub(super) fn open_find(&mut self) -> Task<Message> {
        if self.document().is_none() {
            return Task::none();
        }

        // Reopening brings the last query's matches back.
        if !self.tab.find.open {
            self.tab.find.open = true;
            self.motion.set_find(true);
            self.search();
        }

        Task::batch([
            iced::widget::operation::focus(Find::FIELD),
            iced::widget::operation::select_all(Find::FIELD),
        ])
    }

    pub(super) fn close_find(&mut self) -> Task<Message> {
        self.tab.find.open = false;
        self.motion.set_find(false);
        self.tab.find.id += 1;
        self.tab.find.searching = false;
        self.tab.engine.search(self.tab.find.id, String::new(), 0);
        self.tab.viewer.clear_matches();

        // Hand the keyboard back to the document: focusing an id nothing
        // carries takes focus away from the field.
        iced::widget::operation::focus(iced::widget::Id::new("document"))
    }

    pub(super) fn refresh_page_input(&mut self) {
        self.tab.page_input = if self.document().is_some() {
            (self.current_page() + 1).to_string()
        } else {
            String::new()
        };
    }
}
