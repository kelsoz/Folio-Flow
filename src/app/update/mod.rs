//! Primary Elm `update` / `handle` message dispatcher and macOS menu command routing.

mod crop;
mod dialog;
mod document_ops;
mod find;
mod input;
mod organizer;
mod preferences;
#[cfg(windows)]
mod print_pdf;
mod sidebar;
mod tabs;
mod view_nav;
mod window_lifecycle;

use super::*;

impl App {
    fn compact_cache(&mut self, now: Instant) -> Task<Message> {
        use crate::ui::viewer::PackedImages;
        if self.packing_tab.is_some() || self.active_tab_id.is_none() {
            return Task::none();
        }
        if self.tab.viewer.scrolling()
            || self.view_transition.is_some()
            || self.sidebar.scrolling()
            || self.tab.organizer.scrolling()
        {
            self.tab.viewer.postpone_compaction();
            return Task::none();
        }
        let batch = self.tab.viewer.compact_batch(now);
        if batch.is_empty() {
            return Task::none();
        }
        self.packing_tab = self.active_tab_id;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || PackedImages::pack(batch))
                    .await
                    .unwrap_or_default()
            },
            |result| Message::CachePacked(Box::new(result)),
        )
    }

    pub fn update(&mut self, mut message: Message) -> Task<Message> {
        while let Message::WindowInput {
            source,
            message: input,
        } = message
        {
            if source != self.window_rt.id {
                if self.tab_drag.is_some() {
                    match *input {
                        Message::Tabs(crate::ui::tabs::Message::DragMove(position)) => {
                            self.note_foreign_drag(source, position);
                            let outside = self.tab_drag.as_ref().is_some_and(|drag| drag.detached);
                            return self.drag_ghost_task(outside);
                        }
                        Message::Tabs(crate::ui::tabs::Message::DragRelease) => {
                            self.note_foreign_drag(source, Point::ORIGIN);
                            message = Message::Tabs(crate::ui::tabs::Message::DragRelease);
                            break;
                        }
                        _ => return Task::none(),
                    }
                }
                return Task::none();
            }
            message = *input;
        }
        match message {
            Message::CompactCache(now) => return self.compact_cache(now),
            Message::CachePacked(result) => {
                if let Some(id) = self.packing_tab.take()
                    && let Some(viewer) = self.tab.viewer_mut(id)
                {
                    viewer.apply_packed(*result);
                }
                return self.compact_cache(Instant::now());
            }
            _ => {}
        }
        let tab_layout = |app: &Self| {
            (
                app.active_tab_index(),
                app.tab_slots.len(),
                app.window_size.width,
                app.chrome_style,
            )
        };
        let before = tab_layout(self);
        let task = self.update_inner(message);
        if before != tab_layout(self) && !self.tab_drag.is_some_and(|drag| drag.moved) {
            self.reveal_active_tab();
        }
        #[cfg(windows)]
        iced_winit::block_acceleration(
            self.window_rt.id,
            self.dialog
                .as_ref()
                .is_some_and(|dialog| !dialog.kind.is_preferences())
                || self.tab.find.open
                || self.tab.annotation.is_text_editing()
                || self.tab_drag.is_some(),
        );
        task
    }

    // Follow the destination of a deliberate reader jump, not the transient
    // pages swept past during its animation. Ordinary scrolling still follows
    // the current visible page.
    fn sidebar_follow_source(&self) -> Option<u32> {
        if self.tab.view_mode == ViewMode::Reader
            && let Some(page) = self.tab.viewer.navigation_page()
        {
            return Some(self.viewer_source(page));
        }
        self.focus_source()
    }

    fn update_inner(&mut self, message: Message) -> Task<Message> {
        if matches!(message, Message::Animate(_)) {
            if self.has_pending_engine_events() {
                let produced = self.drain();
                self.apply_page_copy_notice();
                let task = self.handle(message);
                return Task::batch([produced, task]);
            }
            return self.handle(message);
        }

        let page_before = self.current_page();
        let focus_before = self.sidebar_follow_source();
        // A thumbnail is already reachable by the pointer, including when
        // partly clipped at the top or bottom. Do not recenter it on selection.
        let thumbnail_click = matches!(
            &message,
            Message::Sidebar(crate::ui::sidebar::Message::PageClicked { .. })
        );
        let produced = self.drain();
        let task = self.handle(message);
        self.apply_page_copy_notice();

        self.sync();

        let page = self.current_page();
        let focus = self.sidebar_follow_source();

        if page != page_before {
            self.refresh_page_input();
        }
        if !thumbnail_click
            && focus != focus_before
            && let Some(source) = focus
        {
            self.sidebar
                .reveal_source(source, &self.tab.order, &self.tab.viewer_order);
        }

        let menu_sync = self.sync_menu_task();
        Task::batch([produced, task, menu_sync])
    }

    fn reader_viewport_point(&self, window_point: Point) -> Option<Point> {
        let origin = if self.immersive {
            Point::ORIGIN
        } else {
            let insets = self.reader_insets_at(self.window_size.width);
            Point::new(insets.left, insets.top)
        };
        let size = self.tab.viewer.viewport();
        if size.width <= 0.0 || size.height <= 0.0 {
            return None;
        }
        let local = Point::new(window_point.x - origin.x, window_point.y - origin.y);
        (local.x >= 0.0 && local.y >= 0.0 && local.x <= size.width && local.y <= size.height)
            .then_some(local)
    }

    fn animate_viewer_transition(&mut self, apply: impl FnOnce(&mut Viewer)) {
        let old_zoom = self.tab.viewer.zoom();
        let old_page = self.tab.viewer.current_page();
        let old_rect = self.tab.viewer.page_rect(old_page);
        let transition = ui::transition::Transition::capture(self);
        apply(&mut self.tab.viewer);
        let new_rect = self.tab.viewer.page_rect(old_page);
        let moved = (self.tab.viewer.zoom() - old_zoom).abs() > 0.001
            || (new_rect.x - old_rect.x).abs() > 0.5
            || (new_rect.y - old_rect.y).abs() > 0.5;
        self.view_transition = if moved { transition } else { None };
    }

    pub(crate) fn viewer_canvas_bounds(&self) -> Rectangle {
        if self.immersive || self.presenting() {
            return Rectangle::new(Point::ORIGIN, self.window_size);
        }
        let insets = self.reader_insets_at(self.window_size.width);
        Rectangle {
            x: insets.left,
            y: insets.top,
            width: (self.window_size.width - insets.left - insets.right).max(0.0),
            height: (self.window_size.height - insets.top - insets.bottom).max(0.0),
        }
    }

    pub(super) fn handle(&mut self, message: Message) -> Task<Message> {
        if self.tab.bookmarks.renaming.is_some()
            && matches!(
                &message,
                Message::ToggleSidebar
                    | Message::ToggleImmersive
                    | Message::SetView(_)
                    | Message::ShowSettings
                    | Message::ShowAbout
                    | Message::ShowChangelog
                    | Message::ShowHiddenOptions
                    | Message::Export
                    | Message::Compact
                    | Message::Print
                    | Message::OpenDialog
                    | Message::CloseDocument
                    | Message::WindowAction(WindowAction::Close)
            )
        {
            self.commit_bookmark_rename();
        }

        if self.presenting()
            && matches!(
                &message,
                Message::ToggleImmersive
                    | Message::SetReadingLayout(_)
                    | Message::SetView(_)
                    | Message::Annotation(_)
            )
        {
            return Task::none();
        }
        if matches!(
            message,
            Message::Save | Message::SaveAs | Message::WindowAction(WindowAction::Close)
        ) {
            self.close_more_menu();
        }
        let is_tiny_transition_scroll_jitter = matches!(
            &message,
            Message::Viewer(
                Interaction::Scrolled { dx, dy } | Interaction::TrackpadScrolled { dx, dy }
            ) if dx.abs() + dy.abs() < 6.0
        ) && self.view_transition.as_ref().is_some_and(
            |transition| transition.progress.started.elapsed() < Duration::from_millis(180),
        );
        if is_tiny_transition_scroll_jitter {
            return Task::none();
        }
        if matches!(
            &message,
            Message::Viewer(
                Interaction::Scrolled { .. }
                    | Interaction::TrackpadScrolled { .. }
                    | Interaction::Panned { .. }
                    | Interaction::Zoomed { .. }
                    | Interaction::Pressed { .. }
                    | Interaction::Dragged { .. }
                    | Interaction::ScrolledTo { .. }
            ) | Message::TrackpadGesture(native_window::TrackpadGesture::Magnify { .. })
                | Message::Organizer(crate::ui::organizer::Message::Scrolled(_))
                | Message::Organizer(crate::ui::organizer::Message::TrackpadWheel(_))
                | Message::Organizer(crate::ui::organizer::Message::ScrolledTo(_))
                | Message::Organizer(crate::ui::organizer::Message::Clicked { .. })
                | Message::ZoomTo(_)
                | Message::ZoomBy(_)
                | Message::ZoomStep(_)
                | Message::ZoomReset
                | Message::Rotate(_)
                | Message::DeletePages
        ) {
            self.view_transition = None;
        }
        match message {
            // Every update takes in what the engine has produced.
            Message::Engine
            | Message::WindowInput { .. }
            | Message::OpenHostedWindow(_)
            | Message::DetachTab { .. }
            | Message::DropSingleTab { .. }
            | Message::MoveTab { .. }
            | Message::CloseHostedWindow
            | Message::PageDragCommit { .. } => Task::none(),
            Message::Animate(now) => self.handle_animate(now),
            Message::ToolbarHover { control, hovered } => {
                self.handle_toolbar_hover(control, hovered);
                Task::none()
            }
            Message::ExternalActivate(command) => {
                let _ = self.focus_open_document(&command.document);
                Task::none()
            }
            Message::ExternalInbox => self.drain_external_inbox(),
            Message::MenuCommand(command) => self.handle_menu_command(command),
            Message::TrackpadGesture(gesture) => {
                self.handle_trackpad_gesture(gesture);
                Task::none()
            }
            Message::Viewer(interaction) => self.handle_viewer_interaction(interaction),
            Message::Annotation(annotation_message) => {
                self.handle_annotation_message(annotation_message)
            }
            Message::ToggleImmersive => {
                self.handle_toggle_immersive();
                Task::none()
            }
            Message::PresentationMouseMoved => {
                self.presentation_mouse_moved();
                Task::none()
            }
            Message::ToolbarClick(control) => self.handle_toolbar_click(control),
            Message::ToolbarSliderReleased(control) => {
                self.handle_toolbar_slider_released(control);
                Task::none()
            }
            Message::SetReadingLayout(double_page) => {
                self.change_view(ViewMode::Reader, Some(double_page));
                Task::none()
            }
            Message::SetView(mode) => {
                self.handle_set_view(mode);
                Task::none()
            }
            Message::Organizer(message) => self.handle_organizer(message),
            Message::Sidebar(message) => self.handle_sidebar(message),
            Message::DragWindow => native_window::drag_window_task(self.window_rt.id),
            Message::WindowSize(size) => self.handle_window_size(size),
            Message::WindowMaximized {
                revision,
                maximized,
                minimized,
            } => {
                self.handle_window_maximized(revision, maximized, minimized);
                Task::none()
            }
            Message::WindowAction(action) => self.handle_window_action(action),
            Message::OpenDialog => self.handle_open_dialog(),
            Message::ReopenLastSession => self.reopen_last_session(),
            Message::Open(path) => {
                if let Some(path) = path {
                    self.request_open(path)
                } else {
                    Task::none()
                }
            }
            Message::ToggleSidebar => {
                self.handle_toggle_sidebar();
                Task::none()
            }
            Message::GoTo(page) => {
                self.jump(navigation::Destination::LoadedSlot { page, top: None });
                Task::none()
            }
            Message::NavigateBack => {
                self.handle_navigate_back();
                Task::none()
            }
            Message::NavigateForward => {
                self.handle_navigate_forward();
                Task::none()
            }
            Message::PageInput(value) => {
                self.tab.page_input = value.chars().filter(char::is_ascii_digit).take(7).collect();
                Task::none()
            }
            Message::PageSubmit => self.handle_page_submit(),
            Message::ZoomTo(zoom) => {
                if self.tab.view_mode == ViewMode::Reader {
                    self.tab.viewer.zoom_to(zoom, None);
                }
                Task::none()
            }
            Message::ZoomBy(factor) => {
                if self.tab.view_mode == ViewMode::Reader {
                    self.tab.viewer.zoom_by(factor, None);
                }
                Task::none()
            }
            Message::ZoomStep(step) => {
                if self.tab.view_mode == ViewMode::Reader && self.tab.viewer.document().is_some() {
                    self.tab.viewer.zoom_step(step);
                }
                Task::none()
            }
            Message::ZoomReset => {
                self.tab.viewer.zoom_to(1.0, None);
                Task::none()
            }
            Message::Fit(fit) => {
                self.handle_fit(fit);
                Task::none()
            }
            Message::Undo => {
                self.perform_undo();
                Task::none()
            }
            Message::Redo => {
                self.perform_redo();
                Task::none()
            }
            Message::Rotate(quarter_turns) => {
                self.handle_rotate(quarter_turns);
                Task::none()
            }
            Message::Crop(message) => self.handle_crop(message),
            Message::InsertBlankPage => {
                self.handle_insert_blank_page();
                Task::none()
            }
            Message::DeletePages => {
                self.handle_delete_pages();
                Task::none()
            }
            Message::Extract => self.handle_extract(),
            Message::ExtractTo {
                tab,
                doc,
                serial,
                path,
                pages,
            } => {
                if tab == self.active_tab_id {
                    self.handle_extract_to(doc, serial, path, pages);
                }
                Task::none()
            }
            Message::Save => self.handle_save(),
            Message::CloseDocument => self.handle_close_document(),
            Message::SaveAs => self.handle_save_as(),
            Message::SaveTo {
                tab,
                doc,
                serial,
                path,
            } => {
                if tab == self.active_tab_id {
                    self.handle_save_to(doc, serial, path);
                }
                Task::none()
            }
            Message::Compact => {
                self.show_dialog(crate::ui::dialog::Kind::Compress);
                Task::none()
            }
            Message::Dialog(message) => self.handle_dialog(message),
            Message::ToggleMore => {
                self.handle_toggle_more();
                Task::none()
            }
            Message::SetRecentMenu(open) => {
                self.recent_menu_open = self.more_open && open;
                Task::none()
            }
            Message::OpenRecent(path) => {
                self.close_more_menu();
                self.request_open(path)
            }
            Message::RemoveRecent(path) => {
                self.handle_remove_recent(path);
                Task::none()
            }
            Message::ToggleRecentPin(path) => {
                self.handle_toggle_recent_pin(path);
                Task::none()
            }
            Message::RecentCardHover { path, hovered } => {
                self.handle_recent_card_hover(path, hovered);
                Task::none()
            }
            Message::WelcomeTip(delta) => {
                let count = crate::ui::tips::all().len();
                if count > 1 {
                    let len = count as i32;
                    let next = (self.welcome_tip as i32 + i32::from(delta)).rem_euclid(len);
                    self.welcome_tip = next as usize;
                }
                Task::none()
            }
            Message::ClearRecentFiles => {
                self.handle_clear_recent_files();
                Task::none()
            }
            Message::ShowSettings => {
                self.show_dialog(crate::ui::dialog::Kind::Settings);
                Task::none()
            }
            Message::ShowAbout => {
                self.show_dialog(crate::ui::dialog::Kind::About);
                Task::none()
            }
            Message::ShowChangelog => {
                self.show_dialog(crate::ui::dialog::Kind::Changelog);
                Task::none()
            }
            Message::ShowHiddenOptions => {
                self.show_dialog(crate::ui::dialog::Kind::HiddenOptions);
                Task::none()
            }
            Message::SetChromeStyle(style) => self.handle_set_chrome_style(style),
            Message::SetFontRendering(rendering) => {
                self.handle_set_font_rendering(rendering);
                Task::none()
            }
            Message::SetWheelBehavior(behavior) => {
                self.handle_set_wheel_behavior(behavior);
                Task::none()
            }
            Message::SetSinglePageWheel(behavior) => {
                self.handle_set_single_page_wheel(behavior);
                Task::none()
            }
            Message::SetLeftButton(habit) => {
                self.handle_set_left_button(habit);
                Task::none()
            }
            Message::SetAccentStyle(accent) => {
                self.handle_set_accent_style(accent);
                Task::none()
            }
            Message::ToggleVrrCompat => {
                self.handle_toggle_vrr_compat();
                Task::none()
            }
            Message::ToggleHighZoom => {
                self.handle_toggle_high_zoom();
                Task::none()
            }
            Message::ToggleScrollInertia => self.handle_toggle_scroll_inertia(),
            Message::TogglePageNightMode => {
                self.handle_toggle_page_night_mode();
                Task::none()
            }
            Message::TogglePortableMode => {
                self.handle_toggle_portable_mode();
                Task::none()
            }
            Message::ToggleRemember => {
                self.handle_toggle_remember();
                Task::none()
            }
            Message::ToggleOpenInTabs => {
                self.handle_toggle_open_in_tabs();
                Task::none()
            }
            Message::WindowFocus(focused) => {
                self.handle_window_focus(focused);
                Task::none()
            }
            Message::OpenExternal(path) => self.handle_open_external(path),
            Message::ClearReading => {
                self.handle_clear_reading();
                Task::none()
            }
            Message::OpenProject(releases) => {
                self.handle_open_project(releases);
                Task::none()
            }
            Message::CheckUpdates => self.handle_check_updates(),
            Message::DefaultPdf => Task::perform(
                async { crate::web::default_pdf().map_err(|e| e.to_string()) },
                Message::DefaultPdfResult,
            ),
            Message::DefaultPdfResult(result) => {
                self.handle_default_pdf_result(result);
                Task::none()
            }
            Message::Export => {
                self.show_dialog(crate::ui::dialog::Kind::Export);
                Task::none()
            }
            Message::Print => self.handle_print(),
            Message::CancelPrint => {
                self.handle_cancel_print();
                Task::none()
            }
            Message::PrintOwner {
                tab,
                owner,
                doc,
                serial,
            } => {
                if tab == self.active_tab_id {
                    self.handle_print_owner(owner, doc, serial)
                } else {
                    Task::none()
                }
            }
            Message::PrintTarget {
                tab,
                doc,
                serial,
                target,
            } => {
                if tab == self.active_tab_id {
                    self.handle_print_target(doc, serial, target);
                }
                Task::none()
            }
            Message::SetTheme(mode) => self.handle_set_theme(mode),
            Message::SystemThemeChanged(mode) => self.handle_system_theme_changed(mode),
            Message::SetLanguage(language) => {
                self.handle_set_language(language);
                Task::none()
            }
            Message::Find(message) => self.handle_find(message),
            Message::Escape => self.handle_escape(),
            Message::Key(event) => self.handle_key_event(event),
            Message::CapturedKey(event) => {
                if self.tab.find.open
                    || self.tab.annotation.is_text_editing()
                    || self.tab.bookmarks.renaming.is_some()
                {
                    Task::none()
                } else {
                    self.handle_key_event(event)
                }
            }
            Message::FileHovered(path) => self.handle_file_hovered(path),
            Message::FileHoverLeft => {
                self.handle_file_hover_left();
                Task::none()
            }
            Message::ExternalPoll => {
                if self.external_drop.hovering {
                    external_position_task(self.window_rt.id)
                } else {
                    Task::none()
                }
            }
            Message::ExternalPosition(point) => {
                if self.external_drop.hovering {
                    self.update_drop_target(point, true);
                }
                Task::none()
            }
            Message::FileDropped(path) => {
                self.gesture.dropped_paths.push(path);
                if self.gesture.dropped_paths.len() == 1 {
                    window::run(self.window_rt.id, native_drop_position)
                        .map(Message::ResolveFileDrop)
                } else {
                    Task::none()
                }
            }
            Message::ResolveFileDrop(point) => {
                let paths = std::mem::take(&mut self.gesture.dropped_paths);
                self.handle_drop_paths(paths, point)
            }
            #[cfg(test)]
            Message::DropAt { paths, point } => self.handle_drop_paths(paths, point),
            Message::ScaleFactor(scale_factor) => {
                self.set_scale_factor(scale_factor);
                self.shape_or_prepare_window_task()
            }
            Message::Tick(now) => self.handle_tick(now),
            Message::CompactCache(_) | Message::CachePacked(_) => Task::none(),
            Message::Frame(now) => self.scroll_test_frame(now),
            Message::DismissToast => {
                self.toast = None;
                Task::none()
            }
            Message::Tabs(message) => self.handle_tabs(message),
            Message::TabPointer(point) => {
                self.note_tab_pointer(point);
                Task::none()
            }
            Message::CopyDocumentPath => self.copy_document_path(),
            Message::MergeAllWindows => self.merge_all_windows(),
            Message::Screenshot(shot) => self.handle_screenshot(shot),
        }
    }
}
