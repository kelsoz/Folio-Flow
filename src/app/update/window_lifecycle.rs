//! Window lifecycle, animation frames, periodic ticks, native menu sync, tabs, and screenshots.

use super::super::*;

impl App {
    pub(in crate::app) fn menu_state(&self) -> macos_menu::MenuState {
        let has_document = self.tab.viewer.document().is_some() && self.tab.opening.is_none();
        let has_target = match self.tab.view_mode {
            ViewMode::Reader => has_document,
            ViewMode::Organizer => has_document && !self.tab.organizer.selected.is_empty(),
        };
        macos_menu::MenuState {
            language: self.language,
            can_close_tab: self.active_live_tab().is_some() && !self.tab_transition_blocked(),
            has_document,
            busy: self.document_busy(),
            dirty: self.is_dirty(),
            can_undo: self.can_undo(),
            can_redo: self.can_redo(),
            can_extract: has_target,
            can_delete: has_target && self.can_delete(),
            can_find_step: self.tab.find.open && self.tab.viewer.match_count() > 0,
            sidebar_open: self.sidebar.open,
            view_mode: self.tab.view_mode,
            double_page: self.tab.viewer.is_double_page(),
            can_back: self.can_navigate_back(),
            can_forward: self.can_navigate_forward(),
            immersive: self.immersive,
            presenting: self.presenting(),
            dialog_open: self.dialog.is_some(),
            can_merge_windows: self.sibling_windows
                || (self.window_rt.process_entry
                    && !cfg!(test)
                    && crate::instance::has_other_live_windows()),
            recent_files: self.listed_recent_files(),
        }
    }

    pub(in crate::app) fn sync_menu_task(&mut self) -> Task<Message> {
        if !cfg!(target_os = "macos") || cfg!(test) {
            return Task::none();
        }
        let state = self.menu_state();
        if self.window_rt.last_menu_state.as_ref() == Some(&state) {
            return Task::none();
        }
        self.window_rt.last_menu_state = Some(state.clone());
        Task::done(self.window_rt.id)
            .then(move |id| {
                let state = state.clone();
                window::run(id, move |_| macos_menu::sync(state))
            })
            .discard()
    }

    pub(in crate::app) fn handle_menu_command(
        &mut self,
        command: macos_menu::MenuCommand,
    ) -> Task<Message> {
        use macos_menu::MenuCommand;

        if let Some(message) = command.into_message() {
            return self.handle(message);
        }

        match command {
            MenuCommand::OpenRecent(index) => {
                if let Some(path) = self.listed_recent_files().get(index).cloned() {
                    self.handle(Message::OpenRecent(path))
                } else {
                    Task::none()
                }
            }
            MenuCommand::StartPresentation => self.start_presentation(false),
            _ => Task::none(),
        }
    }

    pub(super) fn handle_animate(&mut self, now: Instant) -> Task<Message> {
        if let Some(transition) = &mut self.view_transition
            && !transition.advance(now)
        {
            self.view_transition = None;
        }
        let organizer_scrolling = self.tab.organizer.scrolling();
        let sidebar_scrolling = self.sidebar.scrolling();
        let viewer_scrolling = self.tab.viewer.scrolling();
        if organizer_scrolling {
            self.tab.organizer.advance_scroll(now);
        }
        if sidebar_scrolling {
            self.sidebar.advance_scroll(now);
        }
        if viewer_scrolling {
            let page_before = self.current_page();
            let sidebar_before = self.sidebar_follow_source();
            self.tab.viewer.advance_scroll(now);
            let page = self.current_page();
            if page != page_before {
                self.refresh_page_input();
                self.sync_active_tab_slot();
            }
            let sidebar_after = self.sidebar_follow_source();
            if sidebar_after != sidebar_before
                && let Some(source) = sidebar_after
            {
                self.sidebar
                    .reveal_source(source, &self.tab.order, &self.tab.viewer_order);
            }
        }
        self.motion.advance(now);
        self.dialog_motion.advance(now);
        self.presentation_fade.advance(now);
        if self.dialog_motion.value <= 0.001 && self.dialog_motion.to == 0.0 {
            self.dialog = None;
        }
        self.hover.advance(now);
        self.advance_tab_animations(now);
        if let Some(animation) = &mut self.edit_animation {
            animation.advance(now);
        }
        // Request tiles and thumbnails once, using the final positions of
        // both views. Include the frame on which a scroll comes to rest.
        if viewer_scrolling
            || sidebar_scrolling
            || organizer_scrolling
            || (!self.motion.is_active(now)
                && !self.hover.is_active(now)
                && self
                    .edit_animation
                    .as_ref()
                    .is_none_or(|animation| !animation.is_active(now)))
        {
            self.sync();
        }
        if sidebar_scrolling {
            self.sidebar.outline_scroll_task()
        } else {
            Task::none()
        }
    }

    pub(super) fn handle_toolbar_hover(&mut self, control: ToolbarControl, hovered: bool) {
        self.hover.set(control, hovered);
    }

    pub(super) fn handle_window_size(&mut self, size: Size) -> Task<Message> {
        // Retain the last real layout during Win32 minimize/restore transitions.
        if iced_winit::folio_transient_window_size(size) {
            return Task::none();
        }
        self.reset_presentation_cursor();
        if size != self.window_size {
            self.view_transition = None;
        }
        self.window_size = size;
        let revision = self.next_window_state_revision();
        let focus_task = if std::mem::take(&mut self.window_rt.bring_to_front_on_ready) {
            native_window::activate_foreground_task(self.window_rt.id)
        } else {
            Task::none()
        };
        Task::batch([
            self.shape_or_prepare_window_task(),
            maximized_state_task(self.window_rt.id, revision),
            focus_task,
        ])
    }

    pub(super) fn handle_window_maximized(
        &mut self,
        revision: u64,
        maximized: bool,
        minimized: bool,
    ) {
        if revision == self.window_rt.state_revision {
            // A minimized window reports a sentinel origin and a tiny size.
            // Keep the last restored geometry until Windows restores it.
            if minimized {
                return;
            }
            self.window_maximized = maximized;
            let now = Instant::now();
            if let Some(until) = self.window_rt.pending_initial_maximize_until {
                if maximized || now >= until {
                    self.window_rt.pending_initial_maximize_until = None;
                }
                if self.window_rt.pending_initial_maximize_until.is_some() {
                    return;
                }
            }
            if !cfg!(test)
                && self.options.window_size.is_none()
                && !self.presenting()
                && !self.immersive
            {
                let next = if maximized {
                    crate::preferences::WindowPreferences {
                        maximized: true,
                        ..self.window_rt.saved
                    }
                } else {
                    crate::preferences::WindowPreferences {
                        width: self.window_size.width,
                        height: self.window_size.height,
                        maximized: false,
                        ..self.window_rt.saved
                    }
                }
                .sanitized();
                if next != self.window_rt.saved {
                    self.window_rt.saved = next;
                    self.window_rt.prefs_save_at = Some(now + Duration::from_millis(350));
                }
            }
        }
    }

    pub(super) fn handle_window_action(&mut self, action: WindowAction) -> Task<Message> {
        match action {
            WindowAction::ToggleAlwaysOnTop => {
                self.always_on_top = !self.always_on_top;
                let level = if self.always_on_top {
                    window::Level::AlwaysOnTop
                } else {
                    window::Level::Normal
                };
                Task::done(self.window_rt.id).then(move |id| window::set_level(id, level))
            }
            WindowAction::Minimize => Task::done(self.window_rt.id)
                .then(|id| window::minimize::<Message>(id, true))
                .discard(),
            WindowAction::Maximize => native_window::toggle_maximize_task(self.window_rt.id),
            WindowAction::Close => self.request_leave(LeaveAction::Close),
        }
    }

    pub(super) fn handle_window_focus(&mut self, focused: bool) {
        self.window_rt.focused = focused;
        if !focused {
            self.modifiers = keyboard::Modifiers::default();
            self.gesture.reader_space_held = false;
            self.gesture.annotation_space_held = false;
            crate::app::native_window::set_grabbing_cursor(false);
        }
        if self.window_rt.process_entry && !cfg!(test) {
            crate::instance::set_window_focused(focused);
        }
    }

    /// Opens files or closes this process after another process signals the inbox.
    pub(super) fn drain_external_inbox(&mut self) -> Task<Message> {
        if !self.window_rt.process_entry || cfg!(test) {
            return Task::none();
        }
        if crate::instance::take_merge_close_request() {
            return self.request_leave(LeaveAction::Close);
        }
        let pending_opens = crate::instance::take_pending_open_requests();
        if pending_opens.is_empty() {
            return Task::none();
        }
        let mut tasks = Vec::new();
        for (idx, path) in pending_opens.into_iter().enumerate() {
            if idx == 0 && !self.tab_transition_blocked() {
                tasks.push(self.open_in_tab(path));
            } else {
                self.open_in_background_tab(path);
            }
        }
        tasks.push(native_window::activate_foreground_task(self.window_rt.id));
        Task::batch(tasks)
    }

    pub(super) fn handle_tick(&mut self, now: Instant) -> Task<Message> {
        self.presentation_cursor_tick(now);

        if self
            .window_rt
            .pending_initial_maximize_until
            .is_some_and(|until| now >= until)
        {
            self.window_rt.pending_initial_maximize_until = None;
        }
        if self.window_rt.prefs_save_at.is_some_and(|at| now >= at) {
            self.flush_window_preferences();
        }

        if self
            .toast
            .as_ref()
            .and_then(|toast| toast.expires)
            .is_some_and(|expires| now >= expires)
        {
            self.toast = None;
        }

        if !cfg!(target_os = "macos") {
            const PRINT_SLOW_THRESHOLD: Duration = Duration::from_secs(10);
            if let Some(print) = self.jobs.pending_print.as_mut()
                && !print.slow_warned
                && now.duration_since(print.last_progress_at) >= PRINT_SLOW_THRESHOLD
            {
                print.slow_warned = true;
                let progress = self
                    .toast
                    .as_ref()
                    .and_then(|toast| toast.progress)
                    .unwrap_or(0.0);
                self.set_print_toast(
                    self.language.pick(
                        "打印机响应缓慢，可点击「取消打印」或检查系统打印队列",
                        "Printer is responding slowly. Click 'Cancel print' or check the system print queue.",
                    ),
                    progress,
                );
            }
        }

        if self
            .probe
            .resting_since
            .is_some_and(|since| now.duration_since(since) >= SCROLL_TEST_REST)
        {
            trace::memory("at rest");
            return iced::exit();
        }

        match self.probe.screenshot_countdown {
            Some(0) => {
                self.probe.screenshot_countdown = Some(u8::MAX);
                trace::memory("settled");
                trace::note(|| self.tab.viewer.cache_report());

                Task::done(self.window_rt.id)
                    .then(window::screenshot)
                    .map(|shot| Message::Screenshot(Once::new(shot)))
            }
            Some(u8::MAX) => Task::none(),
            Some(frames) => {
                self.probe.screenshot_countdown = Some(frames - 1);
                Task::none()
            }
            None => Task::none(),
        }
    }

    pub(super) fn handle_tab_hover(&mut self, id: tabs::TabId, hovered: bool) {
        if hovered && self.live_tab_index(id).is_some() {
            self.hovered_tab = Some(id);
        } else if self.hovered_tab == Some(id) {
            self.hovered_tab = None;
            // The widget that slid away reports exit. The cursor itself did not
            // move, so put the close button on the tab that now covers it.
            self.retarget_tab_hover();
        }
    }

    pub(super) fn handle_screenshot(&self, shot: Once<window::Screenshot>) -> Task<Message> {
        if let (Some(shot), Some(path)) = (shot.take(), self.options.screenshot.clone()) {
            let saved = image::save_buffer(
                &path,
                &shot.rgba,
                shot.size.width,
                shot.size.height,
                image::ColorType::Rgba8,
            );

            if let Err(error) = saved {
                eprintln!("screenshot failed: {error}");
            }
        }

        iced::exit()
    }
}
