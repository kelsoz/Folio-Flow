//! Primary Elm `update` / `handle` message dispatcher and macOS menu command routing.

mod document_ops;
mod input;
mod preferences;
mod view_nav;
mod window_lifecycle;

use super::*;

impl App {
    pub fn update(&mut self, mut message: Message) -> Task<Message> {
        while let Message::WindowInput {
            source,
            message: input,
        } = message
        {
            if source != self.window_rt.id {
                if self.tab_drag.is_some() {
                    match *input {
                        Message::TabDragMove(position) => {
                            self.note_foreign_drag(source, position);
                            let outside = self.tab_drag.as_ref().is_some_and(|drag| drag.detached);
                            return self.drag_ghost_task(outside);
                        }
                        Message::TabDragRelease => {
                            self.note_foreign_drag(source, Point::ORIGIN);
                            message = Message::TabDragRelease;
                            break;
                        }
                        _ => return Task::none(),
                    }
                }
                return Task::none();
            }
            message = *input;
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
        task
    }

    fn update_inner(&mut self, message: Message) -> Task<Message> {
        if matches!(message, Message::Animate(_)) {
            if self.has_pending_engine_events() {
                let produced = self.drain();
                let task = self.handle(message);
                return Task::batch([produced, task]);
            }
            return self.handle(message);
        }

        let page_before = self.current_page();
        let focus_before = self.focus_source();
        let produced = self.drain();
        let task = self.handle(message);

        self.sync();

        let page = self.current_page();
        let focus = self.focus_source();

        if page != page_before {
            self.refresh_page_input();
        }
        if focus != focus_before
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
                | Message::OrganizerScrolled(_)
                | Message::OrganizerTrackpadWheel(_)
                | Message::OrganizerScrolledTo(_)
                | Message::OrganizerClicked { .. }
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
            | Message::MoveTab { .. }
            | Message::CloseHostedWindow => Task::none(),
            Message::Animate(now) => self.handle_animate(now),
            Message::ToolbarHover { control, hovered } => {
                self.handle_toolbar_hover(control, hovered);
                Task::none()
            }
            Message::ExternalActivate(command) => {
                let _ = self.focus_open_document(&command.document);
                Task::none()
            }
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
            Message::SetReadingLayout(double_page) => {
                self.change_view(ViewMode::Reader, Some(double_page));
                Task::none()
            }
            Message::SetView(mode) => {
                self.handle_set_view(mode);
                Task::none()
            }
            Message::OrganizerFrame {
                size,
                bounds,
                animating,
            } => {
                self.handle_organizer_frame(size, bounds, animating);
                Task::none()
            }
            Message::OrganizerScrolled(delta) => {
                let tab = &mut *self.tab;
                tab.organizer.wheel_by(delta, tab.viewer.page_count());
                Task::none()
            }
            Message::OrganizerTrackpadWheel(delta) => {
                let tab = &mut *self.tab;
                tab.organizer.wheel_by_trackpad(
                    delta,
                    tab.viewer.page_count(),
                    native_window::current_scroll_phase(),
                );
                Task::none()
            }
            Message::OrganizerScrolledTo(offset) => {
                let tab = &mut *self.tab;
                tab.organizer.scroll_to(offset, tab.viewer.page_count());
                Task::none()
            }
            Message::OrganizerClicked {
                slot,
                modifiers,
                double_click,
            } => {
                self.handle_organizer_clicked(slot, modifiers, double_click);
                Task::none()
            }
            Message::OrganizerDrag {
                source,
                slot,
                scroll,
                clone,
                commit,
            } => {
                self.handle_organizer_drag(source, slot, scroll, clone, commit);
                Task::none()
            }
            Message::SidebarPagesFrame {
                size,
                bounds,
                animating,
            } => {
                self.handle_sidebar_pages_frame(size, bounds, animating);
                Task::none()
            }
            Message::SidebarPageClicked { source } => {
                self.jump(navigation::Destination::Source(source));
                Task::none()
            }
            Message::SidebarPageDrag {
                source,
                slot,
                scroll,
                clone,
                commit,
            } => {
                self.handle_sidebar_page_drag(source, slot, scroll, clone, commit);
                Task::none()
            }
            Message::SidebarStopWheel => {
                self.sidebar.stop_scroll();
                Task::none()
            }
            Message::SidebarResize(resize) => {
                self.handle_sidebar_resize(resize);
                Task::none()
            }
            Message::SidebarWheel(delta) => {
                self.sidebar
                    .wheel_by(delta, &self.tab.order, &self.tab.viewer_order);
                Task::none()
            }
            Message::SidebarTrackpadWheel(delta) => self.sidebar.wheel_by_trackpad(
                delta,
                &self.tab.order,
                &self.tab.viewer_order,
                native_window::current_scroll_phase(),
            ),
            Message::SidebarPagesScrolled(delta) => {
                self.sidebar
                    .scroll_by(delta, &self.tab.order, &self.tab.viewer_order);
                Task::none()
            }
            Message::GridSize(track) => {
                self.handle_grid_size(track);
                Task::none()
            }
            Message::DragWindow => native_window::drag_window_task(self.window_rt.id),
            Message::WindowSize(size) => self.handle_window_size(size),
            Message::WindowMaximized {
                revision,
                maximized,
            } => {
                self.handle_window_maximized(revision, maximized);
                Task::none()
            }
            Message::WindowAction(action) => self.handle_window_action(action),
            Message::OpenDialog => self.handle_open_dialog(),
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
            Message::ShowTab(tab) => {
                self.handle_show_tab(tab);
                Task::none()
            }
            Message::ToggleOutline(index) => {
                let doc = self.document().cloned();
                self.sidebar.toggle(doc.as_deref(), index);
                Task::none()
            }
            Message::OpenOutline(index) => {
                self.sidebar.select_outline(index);
                if let Some(page) = self
                    .document()
                    .and_then(|doc| doc.outline.get(index))
                    .and_then(|item| item.page)
                {
                    self.jump(navigation::Destination::LoadedSlot { page, top: None });
                }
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
            Message::SidebarScrolled(viewport) => {
                self.handle_sidebar_scrolled(viewport);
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
            Message::CropToggle => {
                self.handle_crop_toggle();
                Task::none()
            }
            Message::CropUpdate(rect) => {
                if let Some(session) = &mut self.tab.crop {
                    session.rect = rect;
                }
                Task::none()
            }
            Message::CropScope(scope) => {
                if let Some(session) = &mut self.tab.crop {
                    session.scope = scope;
                }
                Task::none()
            }
            Message::CropReset => {
                self.handle_crop_reset();
                Task::none()
            }
            Message::CropApply => {
                self.handle_crop_apply();
                Task::none()
            }
            Message::CropCancel => {
                self.tab.crop = None;
                Task::none()
            }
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
                self.show_dialog(dialog::Kind::Compress);
                Task::none()
            }
            Message::LeaveChoice(choice) => self.handle_leave_choice(choice),
            Message::DialogIgnore => Task::none(),
            Message::DialogClose => {
                self.dialog_close();
                Task::none()
            }
            Message::DialogFormat(format) => {
                self.dialog_format(format);
                Task::none()
            }
            Message::DialogScope(scope) => {
                self.dialog_scope(scope);
                Task::none()
            }
            Message::DialogScale(scale) => {
                self.dialog_scale(scale);
                Task::none()
            }
            Message::DialogImagePdf(value) => {
                self.dialog_image_pdf(value);
                Task::none()
            }
            Message::DialogDpi(dpi) => {
                self.dialog_dpi(dpi);
                Task::none()
            }
            Message::DialogQuality(quality) => {
                self.dialog_quality(quality);
                Task::none()
            }
            Message::DialogConfirm => self.dialog_confirm(),
            Message::DialogDestination {
                tab,
                doc,
                serial,
                operation,
                pages,
                path,
            } => {
                if tab == self.active_tab_id {
                    self.dialog_destination(doc, serial, operation, pages, path);
                }
                Task::none()
            }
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
            Message::ClearRecentFiles => {
                self.handle_clear_recent_files();
                Task::none()
            }
            Message::ShowSettings => {
                self.show_dialog(dialog::Kind::Settings);
                Task::none()
            }
            Message::ShowAbout => {
                self.show_dialog(dialog::Kind::About);
                Task::none()
            }
            Message::ShowHiddenOptions => {
                self.show_dialog(dialog::Kind::HiddenOptions);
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
            Message::SetAccentStyle(accent) => {
                self.handle_set_accent_style(accent);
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
                self.show_dialog(dialog::Kind::Export);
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
            Message::Find => {
                self.close_more_menu();
                self.set_view(ViewMode::Reader);
                self.open_find()
            }
            Message::FindInput(query) => {
                self.tab.find.query = query;
                self.search();
                Task::none()
            }
            Message::FindSubmit => self.handle(Message::FindStep(step_match(&self.modifiers))),
            Message::FindStep(direction) => {
                self.tab.viewer.step_match(direction);
                Task::none()
            }
            Message::Escape => self.handle_escape(),
            Message::Key(event) => self.handle_key_event(event),
            Message::FileHovered(path) => self.handle_file_hovered(path),
            Message::FileHoverLeft => {
                self.handle_file_hover_left();
                Task::none()
            }
            Message::ExternalPoll => {
                if self.external_drop.hovering {
                    external_position_task(self.window_rt.id, None)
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
            Message::FileDropped(path) => external_position_task(self.window_rt.id, Some(path)),
            Message::DropAt { path, point } => self.handle_drop_at(path, point),
            Message::ScaleFactor(scale_factor) => {
                self.set_scale_factor(scale_factor);
                self.shape_or_prepare_window_task()
            }
            Message::Tick(now) => self.handle_tick(now),
            Message::Frame(now) => self.scroll_test_frame(now),
            Message::DismissToast => {
                self.toast = None;
                Task::none()
            }
            Message::SelectTab(id) => self
                .live_tab_index(id)
                .map_or_else(Task::none, |index| self.select_tab(index)),
            Message::CloseTab(id) => self
                .live_tab_index(id)
                .map_or_else(Task::none, |index| self.request_close_tab(index)),
            Message::ScrollTabStrip(delta) => {
                let track = ui::tabs::WindowsTabTrack::for_window(self);
                self.tab_scroll_x = (track.offset + delta).clamp(0.0, track.max_offset());
                Task::none()
            }
            Message::StepTab(delta) => self.step_tab(delta),
            Message::SelectNumberedTab(number) => self.select_numbered_tab(number),
            Message::CopyDocumentPath => self.copy_document_path(),
            Message::TabHover { id, hovered } => {
                self.handle_tab_hover(id, hovered);
                Task::none()
            }
            Message::TabPress(id) => self
                .live_tab_index(id)
                .map_or_else(Task::none, |index| self.tab_press(index)),
            Message::TabDragMove(position) => self.tab_drag_move(position),
            Message::TabDragRelease => self.tab_drag_release(),
            Message::MergeAllWindows => self.merge_all_windows(),
            Message::Screenshot(shot) => self.handle_screenshot(shot),
        }
    }
}
