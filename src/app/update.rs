//! Primary Elm `update` / `handle` message dispatcher and macOS menu command routing.

use super::*;

impl App {
    pub fn update(&mut self, message: Message) -> Task<Message> {
        if matches!(message, Message::Animate(_)) {
            if self.pending.load(Ordering::Acquire) {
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
                .reveal_source(source, &self.order, &self.viewer_order);
        }

        let menu_sync = self.sync_menu_task();
        Task::batch([produced, task, menu_sync])
    }

    pub(super) fn menu_state(&self) -> macos_menu::MenuState {
        let has_document = self.viewer.document().is_some() && self.opening.is_none();
        let has_target = match self.view_mode {
            ViewMode::Reader => has_document,
            ViewMode::Organizer => has_document && !self.organizer.selected.is_empty(),
        };
        macos_menu::MenuState {
            language: self.language,
            has_document,
            busy: self.document_busy(),
            dirty: self.is_dirty(),
            can_undo: self.can_undo(),
            can_redo: self.can_redo(),
            can_extract: has_target,
            can_delete: has_target && self.can_delete(),
            can_find_step: self.find.open && self.viewer.match_count() > 0,
            sidebar_open: self.sidebar.open,
            view_mode: self.view_mode,
            double_page: self.viewer.is_double_page(),
            can_back: self.can_navigate_back(),
            can_forward: self.can_navigate_forward(),
            immersive: self.immersive,
            presenting: self.presenting(),
            dialog_open: self.dialog.is_some(),
            can_merge_windows: !cfg!(test) && crate::instance::has_other_live_windows(),
            recent_files: self.recent_files.clone(),
        }
    }

    pub(super) fn sync_menu_task(&mut self) -> Task<Message> {
        if !cfg!(target_os = "macos") || cfg!(test) {
            return Task::none();
        }
        let state = self.menu_state();
        if self.last_menu_state.as_ref() == Some(&state) {
            return Task::none();
        }
        self.last_menu_state = Some(state.clone());
        window::oldest()
            .and_then(move |id| {
                let state = state.clone();
                window::run(id, move |_| macos_menu::sync(state))
            })
            .discard()
    }

    pub(super) fn handle_menu_command(
        &mut self,
        command: macos_menu::MenuCommand,
    ) -> Task<Message> {
        use macos_menu::MenuCommand;

        if let Some(message) = command.into_message() {
            return self.handle(message);
        }

        match command {
            MenuCommand::OpenRecent(index) => {
                if let Some(path) = self.recent_files.get(index).cloned() {
                    self.handle(Message::OpenRecent(path))
                } else {
                    Task::none()
                }
            }
            MenuCommand::StartPresentation => self.start_presentation(false),
            _ => Task::none(),
        }
    }

    fn reader_viewport_point(&self, window_point: Point) -> Option<Point> {
        let origin = if self.immersive {
            Point::ORIGIN
        } else {
            let insets = self.reader_insets_at(self.window_size.width);
            Point::new(insets.left, insets.top)
        };
        let size = self.viewer.viewport();
        if size.width <= 0.0 || size.height <= 0.0 {
            return None;
        }
        let local = Point::new(window_point.x - origin.x, window_point.y - origin.y);
        (local.x >= 0.0 && local.y >= 0.0 && local.x <= size.width && local.y <= size.height)
            .then_some(local)
    }

    fn animate_viewer_transition(&mut self, apply: impl FnOnce(&mut Viewer)) {
        let old_zoom = self.viewer.zoom();
        let old_page = self.viewer.current_page();
        let old_rect = self.viewer.page_rect(old_page);
        let transition = ui::transition::Transition::capture(self);
        apply(&mut self.viewer);
        let new_rect = self.viewer.page_rect(old_page);
        let moved = (self.viewer.zoom() - old_zoom).abs() > 0.001
            || (new_rect.x - old_rect.x).abs() > 0.5
            || (new_rect.y - old_rect.y).abs() > 0.5;
        self.view_transition = if moved { transition } else { None };
    }

    fn trackpad_rotate_target(&self, window_point: Point) -> Option<u32> {
        match self.view_mode {
            ViewMode::Reader => {
                let anchor = self.reader_viewport_point(window_point)?;
                self.viewer.hit_page(anchor)
            }
            ViewMode::Organizer => self
                .organizer
                .hit_slot(window_point, self.viewer.page_count()),
        }
    }

    pub(super) fn handle_trackpad_gesture(&mut self, gesture: native_window::TrackpadGesture) {
        if self.dialog.is_some()
            || self.presenting()
            || self.crop.is_some()
            || self.viewer.page_count() == 0
        {
            return;
        }

        if let native_window::TrackpadGesture::ScrollEnded { momentum } = gesture {
            self.viewer.end_trackpad_scroll(momentum);
            self.sidebar
                .end_trackpad_scroll(momentum, &self.order, &self.viewer_order);
            self.organizer
                .end_trackpad_scroll(momentum, self.viewer.page_count());
            return;
        }

        if let native_window::TrackpadGesture::Rotate {
            degrees,
            position,
            ended,
        } = gesture
        {
            const START_DEADZONE_DEG: f32 = 4.0;
            const SNAP_THRESHOLD_DEG: f32 = 30.0;
            const MAX_LIVE_DEG: f32 = 135.0;

            if ended {
                self.trackpad_rotate_accum = 0.0;
                let Some(current_angle) = self
                    .edit_animation
                    .as_ref()
                    .and_then(EditAnimation::live_angle)
                else {
                    return;
                };
                let targets: Vec<u32> = self
                    .edit_animation
                    .as_ref()
                    .map(|anim| anim.pages.iter().filter_map(|p| p.to_slot).collect())
                    .unwrap_or_default();
                if current_angle.abs() >= SNAP_THRESHOLD_DEG.to_radians()
                    && !targets.is_empty()
                    && !self.document_busy()
                {
                    let raw_turns = (current_angle / std::f32::consts::FRAC_PI_2).round() as i8;
                    let quarter_turns = if raw_turns == 0 {
                        if current_angle > 0.0 { 1 } else { -1 }
                    } else {
                        raw_turns.clamp(-2, 2)
                    };
                    // Keep the live preview frozen at `current_angle` until the engine edit
                    // finishes, then seamlessly continue from `current_angle` to the 90° target,
                    // without changing the active page or jumping the viewport.
                    self.pending_rotate_start_angle = Some(current_angle);
                    self.crop = None;
                    let mut next = self.edits.current().clone();
                    next.rotate_slots(&targets, quarter_turns.rem_euclid(4) as u8);
                    self.commit_edit_in_place(next);
                } else if let Some(animation) = &mut self.edit_animation {
                    animation.snap_back_from_live();
                }
                return;
            }

            if !degrees.is_finite() || self.document_busy() {
                return;
            }

            let is_live = self
                .edit_animation
                .as_ref()
                .is_some_and(EditAnimation::is_live);
            let hovered_slot = if is_live {
                None
            } else {
                let Some(slot) = self.trackpad_rotate_target(position) else {
                    return;
                };
                Some(slot)
            };

            // AppKit `NSEvent.rotation` is positive counterclockwise; canvas `Radians` is positive clockwise.
            self.trackpad_rotate_accum -= degrees;
            if !is_live {
                if self.trackpad_rotate_accum.abs() < START_DEADZONE_DEG {
                    return;
                }
                let Some(slot) = hovered_slot else {
                    return;
                };
                self.close_more_menu();
                if !self.start_live_rotate_animation(&[slot]) {
                    return;
                }
                // Subtract the initial deadzone so live rotation begins smoothly at 0°.
                self.trackpad_rotate_accum -=
                    self.trackpad_rotate_accum.signum() * START_DEADZONE_DEG;
            }
            let clamped = self
                .trackpad_rotate_accum
                .clamp(-MAX_LIVE_DEG, MAX_LIVE_DEG)
                .to_radians();
            if let Some(animation) = &mut self.edit_animation {
                animation.set_live_angle(clamped);
            }
            return;
        }

        match self.view_mode {
            ViewMode::Reader => match gesture {
                native_window::TrackpadGesture::Magnify {
                    magnification,
                    position,
                } => {
                    if !magnification.is_finite() || magnification == 0.0 {
                        return;
                    }
                    // While an interactive two-finger rotation is in progress, ignore incidental
                    // pinch jitter from slight finger-distance drift (matches macOS Preview).
                    if self
                        .edit_animation
                        .as_ref()
                        .is_some_and(EditAnimation::is_live)
                    {
                        return;
                    }
                    let Some(anchor) = self.reader_viewport_point(position) else {
                        return;
                    };
                    if magnification.abs() > 0.008 {
                        self.trackpad_rotate_accum = 0.0;
                    }
                    self.close_more_menu();
                    let factor = magnification.clamp(-0.5, 0.5).exp();
                    self.viewer.zoom_by(factor, Some(anchor));
                }
                native_window::TrackpadGesture::SmartMagnify { position } => {
                    let Some(anchor) = self.reader_viewport_point(position) else {
                        return;
                    };
                    self.close_more_menu();
                    self.animate_viewer_transition(|viewer| viewer.smart_zoom(anchor));
                }
                native_window::TrackpadGesture::Rotate { .. }
                | native_window::TrackpadGesture::ScrollEnded { .. } => {}
            },
            ViewMode::Organizer => {
                if let native_window::TrackpadGesture::Magnify {
                    magnification,
                    position,
                } = gesture
                {
                    if !magnification.is_finite() || magnification == 0.0 {
                        return;
                    }
                    let bounds = self.organizer.drop_bounds;
                    if bounds.width > 0.0 && bounds.height > 0.0 && !bounds.contains(position) {
                        return;
                    }
                    self.close_more_menu();
                    let factor = magnification.clamp(-0.5, 0.5).exp();
                    self.organizer.track = (self.organizer.track * factor)
                        .clamp(organizer::MIN_TRACK, organizer::MAX_TRACK);
                    self.organizer.clamp(self.viewer.page_count());
                }
            }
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
                | Message::ZoomStep(_)
                | Message::ZoomReset
                | Message::Rotate(_)
                | Message::DeletePages
        ) {
            self.view_transition = None;
        }
        match message {
            // Every update takes in what the engine has produced.
            Message::Engine => {}
            Message::Animate(now) => {
                if let Some(transition) = &mut self.view_transition
                    && !transition.advance(now)
                {
                    self.view_transition = None;
                }
                if self.organizer.scrolling() {
                    self.organizer.advance_scroll(now);
                    self.sync();
                }
                if self.sidebar.scrolling() {
                    self.sidebar.advance_scroll(now);
                    self.sync();
                }
                if self.viewer.scrolling() {
                    let page_before = self.current_page();
                    self.viewer.advance_scroll(now);
                    self.sync();
                    let page = self.current_page();
                    if page != page_before {
                        self.refresh_page_input();
                        self.sidebar.reveal_source(
                            self.viewer_source(page),
                            &self.order,
                            &self.viewer_order,
                        );
                        self.sync_active_tab_slot();
                        self.sync_instance_documents();
                    }
                }
                self.motion.advance(now);
                self.dialog_motion.advance(now);
                self.presentation_fade.advance(now);
                if self.dialog_motion.value <= 0.001 && self.dialog_motion.to == 0.0 {
                    self.dialog = None;
                }
                self.toolbar_hover_amount.advance(now);
                self.advance_tab_animations(now);
                if let Some(animation) = &mut self.edit_animation {
                    animation.advance(now);
                }
                if !self.motion.is_active(now)
                    && !self.toolbar_hover_amount.is_active(now)
                    && self
                        .edit_animation
                        .as_ref()
                        .is_none_or(|animation| !animation.is_active(now))
                {
                    self.sync();
                }
                return self.sidebar.outline_scroll_task();
            }
            Message::ToolbarHover { control, hovered } => {
                if hovered {
                    if self.toolbar_hover_control != Some(control) {
                        self.toolbar_hover_control = Some(control);
                        self.toolbar_hover_amount = Tween::new(0.0);
                    }
                    self.toolbar_hover_amount
                        .retarget(1.0, crate::motion::duration::TOOLBAR_HOVER);
                } else if self.toolbar_hover_control == Some(control) {
                    self.toolbar_hover_amount
                        .retarget(0.0, crate::motion::duration::TOOLBAR_HOVER);
                }
            }
            Message::ExternalActivate(command) => {
                let _ = self.focus_open_document(&command.document);
            }
            Message::MenuCommand(command) => return self.handle_menu_command(command),
            Message::TrackpadGesture(gesture) => self.handle_trackpad_gesture(gesture),
            Message::Viewer(interaction) => match interaction {
                Interaction::Resized(size) => {
                    // Published while the first frame was being drawn.
                    trace::mark("first frame drawn");
                    self.viewer.set_viewport(size);
                }
                Interaction::PresentationStep(direction) => {
                    let _ = self.presentation_step(direction);
                }
                Interaction::Scrolled { dx, dy } => self.viewer.wheel_by(dx, dy),
                Interaction::TrackpadScrolled { dx, dy } => {
                    self.viewer
                        .wheel_by_trackpad(dx, dy, native_window::current_scroll_phase())
                }
                Interaction::Panned { dx, dy } => {
                    self.viewer.scroll_by(dx, dy);
                    if dx == 0.0 && dy == 0.0 {
                        return native_window::apply_grabbing_cursor_task();
                    }
                }
                Interaction::Zoomed { factor, at } => self.viewer.zoom_by(factor, Some(at)),
                Interaction::Pressed {
                    at,
                    granularity,
                    extend,
                } => {
                    if let Some(page) = self.viewer.hit_page(at) {
                        self.viewer.focus_page(page);
                        self.refresh_page_input();
                        self.sync_active_tab_slot();
                    }
                    if !self.presenting() && self.annotation.mode_open {
                        // VectorCraft `text.rs`: clicking outside while inline text editing is
                        // active commits and exits edit mode without immediately creating another
                        // text box or triggering a PDF link on that same click.
                        if self.annotation.is_text_editing() {
                            if self.annotation.commit_text_edit() {
                                self.record_annotation_undo();
                            }
                            self.annotation_consumed_press = true;
                            return iced::widget::operation::focus(iced::widget::Id::new(
                                "document",
                            ));
                        }

                        let temp_select = self.modifiers.command();
                        let effective_tool = self.annotation.effective_tool(temp_select);
                        if effective_tool == ToolId::Highlight {
                            if self.viewer.page_at_screen(at).is_some() {
                                let initial = self.text_highlight_pages(at, at, granularity);
                                self.annotation
                                    .begin_text_highlight(at, granularity, initial);
                                self.annotation_consumed_press = true;
                                self.viewer.clear_selection();
                            } else {
                                self.annotation_consumed_press = false;
                                self.annotation.clear_selection();
                            }
                        } else if let Some(hit) = self.annotation_page_hit(at) {
                            let double_click = granularity == crate::engine::Granularity::Word;
                            let outcome = self.annotation.pointer_down_with_select(
                                hit,
                                double_click,
                                temp_select,
                            );
                            if outcome.recorded_edit {
                                self.record_annotation_undo();
                            }
                            if outcome.consumed {
                                self.annotation_consumed_press = true;
                                self.viewer.clear_selection();
                                if outcome.focus_text_input {
                                    return iced::widget::operation::focus(
                                        AnnotationState::TEXT_FIELD,
                                    );
                                }
                            } else {
                                self.annotation_consumed_press = false;
                                self.annotation.clear_selection();
                                self.viewer.press(at, granularity, extend);
                            }
                        } else {
                            self.annotation_consumed_press = false;
                            self.annotation.clear_selection();
                            self.viewer.press(at, granularity, extend);
                        }
                    } else {
                        self.annotation_consumed_press = false;
                        self.viewer.press(at, granularity, extend);
                    }
                }
                Interaction::Dragged { at } => {
                    if let Some((start, granularity)) = self.annotation.text_highlight_drag() {
                        let pages = self.text_highlight_pages(start, at, granularity);
                        self.annotation.update_text_highlight(pages);
                    } else if self.annotation.is_dragging() {
                        if let Some(source) = self.annotation.dragging_source()
                            && let Some(tf) = self.annotation_page_transform(source)
                        {
                            let mods = PointerMods {
                                shift: self.modifiers.shift(),
                                alt: self.modifiers.alt(),
                                space: self.annotation_space_held,
                            };
                            let target = self
                                .viewer
                                .page_at_screen(at)
                                .or_else(|| {
                                    self.annotation
                                        .move_preview_center_screen(at, tf, mods.shift)
                                        .and_then(|center| self.viewer.page_at_screen(center))
                                })
                                .map(|(slot, rect, page_size)| {
                                    let target_source = self.viewer_order.source_at(slot);
                                    let rotation = self.edits.current().rotation_of(target_source);
                                    (
                                        target_source,
                                        PageTransform::new(rect, rotation),
                                        Size::new(page_size.width, page_size.height),
                                    )
                                });
                            self.annotation
                                .pointer_drag_with_target(at, tf, target, mods);
                        }
                    } else {
                        self.viewer.drag(at);
                    }
                }
                Interaction::Released => {
                    if self.annotation.is_dragging() {
                        let outcome = self.annotation.pointer_up();
                        self.annotation_space_held = false;
                        if outcome.recorded_edit {
                            self.record_annotation_undo();
                        }
                        if outcome.focus_text_input {
                            return iced::widget::operation::focus(AnnotationState::TEXT_FIELD);
                        }
                    }
                }
                Interaction::Clicked { at } => {
                    if self.annotation_consumed_press {
                        self.annotation_consumed_press = false;
                    } else if let Some(target) =
                        self.viewer.link_at(at).map(|link| link.target.clone())
                    {
                        self.follow(target);
                    }
                }
                Interaction::ScrolledTo { fraction } => self.viewer.scroll_to_fraction(fraction),
            },
            Message::Annotation(annotation_message) => {
                if matches!(annotation_message, AnnotationMessage::ToggleMode)
                    && (self.view_mode != ViewMode::Reader || self.viewer.document().is_none())
                {
                    return Task::none();
                }
                let effect = self.annotation.update(annotation_message);
                if effect.recorded_edit {
                    self.record_annotation_undo();
                }
                if effect.mode_changed {
                    if !self.annotation.mode_open {
                        self.annotation_space_held = false;
                    } else {
                        self.crop = None;
                        // Entering annotation mode: snap popover spring to its initial
                        // expanded/hidden target so the whole cluster slides in together.
                        let want = self.annotation.should_show_properties();
                        self.motion.annotation_popover = crate::motion::Spring::with_spec(
                            if want { 1.0 } else { 0.0 },
                            crate::motion::spring::PANEL,
                        );
                    }
                    self.motion.set_annotation(self.annotation.mode_open);
                } else if self.annotation.mode_open {
                    self.motion
                        .set_annotation_popover(self.annotation.should_show_properties());
                }
                if effect.focus_text_input {
                    return iced::widget::operation::focus(AnnotationState::TEXT_FIELD);
                }
                if effect.focus_document {
                    return iced::widget::operation::focus(iced::widget::Id::new("document"));
                }
            }
            Message::ToggleImmersive => {
                if self.dialog.is_none() {
                    self.cancel_sidebar_resize();
                    self.view_transition = None;
                    self.immersive = !self.immersive;
                    self.toolbar_hover_control = None;
                    self.toolbar_hover_amount = Tween::new(0.0);
                    self.close_more_menu();
                    self.notify(
                        if self.immersive {
                            self.language.pick(
                                "已进入沉浸模式 · 按 Tab 恢复工具栏",
                                "Immersive mode on · Press Tab to show toolbars",
                            )
                        } else {
                            self.language.pick(
                                "已退出沉浸模式 · 按 Tab 隐藏工具栏",
                                "Immersive mode off · Press Tab to hide toolbars",
                            )
                        },
                        Tone::Info,
                    );
                }
            }
            Message::PresentationMouseMoved => self.presentation_mouse_moved(),
            Message::SetReadingLayout(double_page) => {
                self.change_view(ViewMode::Reader, Some(double_page));
            }
            Message::SetView(mode) => {
                self.clone_drag_slot = None;
                if mode == ViewMode::Organizer {
                    let source = self.current_source();
                    self.organizer
                        .select(source, keyboard::Modifiers::default(), &self.order);
                    self.organizer
                        .reveal_source(source, self.viewer.page_count(), &self.order);
                }
                self.set_view(mode);
            }
            Message::OrganizerFrame {
                size,
                bounds,
                animating,
            } => {
                self.organizer.drop_bounds = bounds;
                self.organizer_animating = animating;
                self.organizer
                    .set_size(size, self.viewer.page_count(), &self.order);
            }
            Message::OrganizerScrolled(delta) => {
                self.organizer.wheel_by(delta, self.viewer.page_count());
            }
            Message::OrganizerTrackpadWheel(delta) => {
                self.organizer.wheel_by_trackpad(
                    delta,
                    self.viewer.page_count(),
                    native_window::current_scroll_phase(),
                );
            }
            Message::OrganizerScrolledTo(offset) => {
                self.organizer.scroll_to(offset, self.viewer.page_count());
            }
            Message::OrganizerClicked {
                slot,
                modifiers,
                double_click,
            } => {
                let source = self.order.source_at(slot);
                if double_click {
                    self.set_view(ViewMode::Reader);
                    self.navigate(navigation::Request {
                        destination: navigation::Destination::Source(source),
                        effect: navigation::Effect::Immediate,
                        record: false,
                    });
                } else {
                    self.organizer.select(source, modifiers, &self.order);
                    self.organizer
                        .reveal_source(source, self.viewer.page_count(), &self.order);
                }
            }
            Message::OrganizerDrag {
                source,
                slot,
                scroll,
                clone,
                commit,
            } => {
                if clone {
                    let page_count = self.viewer.page_count();
                    let slot = slot.min(page_count);
                    if !self.document_busy() {
                        self.order = self.edits.current().order.clone();
                        self.clone_drag_slot = Some((file_drop::Zone::Organizer, slot));
                    }
                    self.organizer.scroll_by(scroll, page_count + 1);
                    if commit {
                        self.start_clone_page(source, slot, file_drop::Zone::Organizer);
                    }
                } else {
                    self.clone_drag_slot = None;
                    if !self.document_busy() {
                        self.order.move_source(source, slot);
                    }
                    self.organizer.scroll_by(scroll, self.viewer.page_count());
                    if commit {
                        let mut next = self.edits.current().clone();
                        next.order.move_source(source, slot);
                        self.commit_edit(next);
                    }
                }
            }
            Message::SidebarPagesFrame {
                size,
                bounds,
                animating,
            } => {
                self.sidebar.drop_bounds = bounds;
                self.sidebar_animating = animating;
                let first_size = self.sidebar.set_pages_size(
                    size,
                    self.viewer.page_count(),
                    &self.order,
                    &self.viewer_order,
                );
                if first_size
                    && self.sidebar.open
                    && let Some(source) = self.focus_source()
                {
                    self.sidebar
                        .reveal_source(source, &self.order, &self.viewer_order);
                }
            }
            Message::SidebarPageClicked { source } => {
                self.jump(navigation::Destination::Source(source));
            }
            Message::SidebarPageDrag {
                source,
                slot,
                scroll,
                clone,
                commit,
            } => {
                if clone {
                    let page_count = self.viewer.page_count();
                    let slot = slot.min(page_count);
                    if !self.document_busy() {
                        self.order = self.edits.current().order.clone();
                        self.clone_drag_slot = Some((file_drop::Zone::Sidebar, slot));
                    }
                    self.sidebar
                        .scroll_for_insertion(scroll, &self.order, &self.viewer_order);
                    if commit {
                        self.start_clone_page(source, slot, file_drop::Zone::Sidebar);
                    }
                } else {
                    self.clone_drag_slot = None;
                    if !self.document_busy() {
                        self.order.move_source(source, slot);
                    }
                    self.sidebar
                        .scroll_by(scroll, &self.order, &self.viewer_order);
                    if commit {
                        let mut next = self.edits.current().clone();
                        next.order.move_source(source, slot);
                        self.commit_edit(next);
                    }
                }
            }
            Message::SidebarStopWheel => self.sidebar.stop_scroll(),
            Message::SidebarResize(resize) => match resize {
                sidebar::Resize::Begin => {
                    if !self.immersive && self.sidebar.open {
                        self.view_transition = None;
                        self.sidebar_resize_origin = Some(self.sidebar.width);
                    }
                }
                sidebar::Resize::Preview(requested) => {
                    if !self.immersive && self.sidebar.open {
                        if self.sidebar_resize_origin.is_none() {
                            self.sidebar_resize_origin = Some(self.sidebar.width);
                        }
                        self.view_transition = None;
                        self.sidebar.width = self.normalize_sidebar_width(requested);
                        self.sync_reader_viewport();
                    }
                }
                sidebar::Resize::Commit(requested) => {
                    self.sidebar_resize_origin = None;
                    if !self.immersive && self.sidebar.open {
                        self.view_transition = None;
                        self.sidebar.width = self.normalize_sidebar_width(requested);
                        self.sync_reader_viewport();
                        self.persist_sidebar_width();
                    }
                }
                sidebar::Resize::Cancel => {
                    self.cancel_sidebar_resize();
                }
                sidebar::Resize::Reset => {
                    self.sidebar_resize_origin = None;
                    if self.sidebar.width.take().is_some() {
                        self.view_transition = None;
                        self.sync_reader_viewport();
                        self.persist_sidebar_width();
                    }
                }
            },
            Message::SidebarWheel(delta) => {
                self.sidebar
                    .wheel_by(delta, &self.order, &self.viewer_order);
            }
            Message::SidebarTrackpadWheel(delta) => {
                return self.sidebar.wheel_by_trackpad(
                    delta,
                    &self.order,
                    &self.viewer_order,
                    native_window::current_scroll_phase(),
                );
            }
            Message::SidebarPagesScrolled(delta) => {
                self.sidebar
                    .scroll_by(delta, &self.order, &self.viewer_order);
            }
            Message::GridSize(track) => {
                self.organizer.track = track.clamp(organizer::MIN_TRACK, organizer::MAX_TRACK);
                self.organizer.clamp(self.viewer.page_count());

                if let Some(page) = self.organizer.focused() {
                    self.organizer
                        .reveal_source(page, self.viewer.page_count(), &self.order);
                }
            }
            Message::DragWindow => {
                return native_window::drag_window_task();
            }
            Message::WindowSize(size) => {
                self.reset_presentation_cursor();
                if size != self.window_size {
                    self.view_transition = None;
                }
                self.window_size = size;
                let revision = self.next_window_state_revision();
                let focus_task = if std::mem::take(&mut self.bring_to_front_on_ready) {
                    native_window::activate_foreground_task()
                } else {
                    Task::none()
                };
                return Task::batch([
                    self.shape_or_prepare_window_task(),
                    maximized_state_task(revision),
                    focus_task,
                ]);
            }
            Message::WindowMaximized {
                revision,
                maximized,
            } => {
                if revision == self.window_state_revision {
                    self.window_maximized = maximized;
                    let now = Instant::now();
                    if let Some(until) = self.pending_initial_maximize_until {
                        if maximized || now >= until {
                            self.pending_initial_maximize_until = None;
                        }
                        if self.pending_initial_maximize_until.is_some() {
                            return Task::none();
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
                                ..self.saved_window
                            }
                        } else {
                            crate::preferences::WindowPreferences {
                                width: self.window_size.width,
                                height: self.window_size.height,
                                maximized: false,
                            }
                        }
                        .sanitized();
                        if next != self.saved_window {
                            self.saved_window = next;
                            self.window_prefs_save_at = Some(now + Duration::from_millis(350));
                        }
                    }
                }
            }
            Message::WindowAction(action) => {
                return match action {
                    WindowAction::ToggleAlwaysOnTop => {
                        self.always_on_top = !self.always_on_top;
                        let level = if self.always_on_top {
                            window::Level::AlwaysOnTop
                        } else {
                            window::Level::Normal
                        };
                        window::oldest().and_then(move |id| window::set_level(id, level))
                    }
                    WindowAction::Minimize => window::oldest()
                        .and_then(|id| window::minimize::<Message>(id, true))
                        .discard(),
                    WindowAction::Maximize => native_window::toggle_maximize_task(),
                    WindowAction::Close => self.request_leave(LeaveAction::Close),
                };
            }
            Message::OpenDialog => {
                self.close_more_menu();
                if self.document_busy() {
                    return Task::none();
                }
                let lang = self.language;
                return Task::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .set_title(lang.pick("打开 PDF 或图片", "Open PDF or image"))
                            .add_filter(
                                lang.pick("支持的文档", "Supported documents"),
                                &[&["pdf"][..], crate::formats::IMAGES].concat(),
                            )
                            .add_filter(lang.pick("图片", "Images"), crate::formats::IMAGES)
                            .add_filter(lang.pick("PDF 文档", "PDF Document"), &["pdf"])
                            .add_filter(lang.pick("所有文件", "All Files"), &["*"])
                            .pick_file()
                            .await
                            .map(|file| file.path().to_path_buf())
                    },
                    Message::Open,
                );
            }
            Message::Open(path) => {
                if let Some(path) = path {
                    return self.request_open(path);
                }
            }
            Message::ToggleSidebar => {
                self.cancel_sidebar_resize();
                self.sidebar.open = !self.sidebar.open;
                self.motion.set_sidebar(self.sidebar.open);
                if self.sidebar.open
                    && let Some(source) = self.focus_source()
                {
                    self.sidebar
                        .reveal_source(source, &self.order, &self.viewer_order);
                }
            }
            Message::ShowTab(tab) => {
                self.sidebar.show(tab);
                if tab != sidebar::Tab::Pages {
                    self.sidebar_animating = false;
                }
                if let Some(source) = self.focus_source() {
                    self.sidebar
                        .reveal_source(source, &self.order, &self.viewer_order);
                }
            }
            Message::ToggleOutline(index) => {
                let doc = self.document().cloned();
                self.sidebar.toggle(doc.as_deref(), index);
            }
            Message::GoTo(page) => {
                self.jump(navigation::Destination::LoadedSlot { page, top: None });
            }
            Message::NavigateBack => {
                if self.dialog.is_none()
                    && !self.presenting()
                    && self.view_mode == ViewMode::Reader
                    && self.document().is_some()
                {
                    self.navigate_back();
                }
            }
            Message::NavigateForward => {
                if self.dialog.is_none()
                    && !self.presenting()
                    && self.view_mode == ViewMode::Reader
                    && self.document().is_some()
                {
                    self.navigate_forward();
                }
            }
            Message::SidebarScrolled(viewport) => {
                if !self.sidebar.scrolling() {
                    self.sidebar.offset = viewport.absolute_offset().y;
                }
                self.sidebar.height = viewport.bounds().height;
            }
            Message::PageInput(value) => {
                self.page_input = value.chars().filter(char::is_ascii_digit).take(7).collect();
            }
            Message::PageSubmit => {
                if let Ok(page) = self.page_input.parse::<u32>() {
                    self.jump(navigation::Destination::LoadedSlot {
                        page: page.saturating_sub(1),
                        top: None,
                    });
                }
                self.refresh_page_input();
                self.sync_active_tab_slot();
                self.sync_instance_documents();

                // Hand the keyboard back to the document, as closing the
                // find bar does.
                return iced::widget::operation::focus(iced::widget::Id::new("document"));
            }
            Message::ZoomTo(zoom) => {
                if self.view_mode == ViewMode::Reader {
                    self.viewer.zoom_to(zoom, None);
                }
            }
            Message::ZoomStep(step) => {
                if self.view_mode == ViewMode::Reader && self.viewer.document().is_some() {
                    self.viewer.zoom_step(step);
                }
            }
            Message::ZoomReset => self.viewer.zoom_to(1.0, None),
            Message::Fit(fit) => {
                // Single-page fit buttons also reset an overscrolled canvas; on mixed-size
                // documents, clicking the active fit button on a differently sized page
                // refits to that page rather than toggling off to Manual.
                let next_fit =
                    if self.viewer.is_fitted_to_current(fit) && !self.viewer.single_page_canvas() {
                        Fit::Manual
                    } else {
                        fit
                    };
                if next_fit == Fit::Manual {
                    self.viewer.set_fit(next_fit);
                    self.view_transition = None;
                } else {
                    self.animate_viewer_transition(|viewer| viewer.set_fit(next_fit));
                }
            }
            Message::Undo => self.perform_undo(),
            Message::Redo => self.perform_redo(),
            Message::Rotate(quarter_turns) => {
                self.crop = None;
                let targets = self.target_slots();
                if targets.is_empty() {
                    return Task::none();
                }
                let mut next = self.edits.current().clone();
                next.rotate_slots(&targets, quarter_turns.rem_euclid(4) as u8);
                self.commit_edit(next);
            }
            Message::CropToggle => {
                self.close_more_menu();
                if self.crop.is_some() {
                    self.crop = None;
                    return Task::none();
                }
                if self.document().is_none() || self.opening.is_some() || self.document_busy() {
                    return Task::none();
                }
                let targets = self.target_slots();
                if targets.is_empty() {
                    return Task::none();
                }
                if self.annotation.mode_open {
                    if self.annotation.commit_text_edit() {
                        self.record_annotation_undo();
                    }
                    let _ = self.annotation.cancel_drag();
                    self.annotation.mode_open = false;
                    self.annotation_space_held = false;
                    self.motion.set_annotation(false);
                }
                let page = targets[0];
                if self.view_mode != ViewMode::Reader {
                    self.set_view(ViewMode::Reader);
                    self.viewer.go_to_page(page);
                }
                self.crop = Some(ui::crop::CropSession::new(page, targets));
            }
            Message::CropUpdate(rect) => {
                if let Some(session) = &mut self.crop {
                    session.rect = rect;
                }
            }
            Message::CropScope(scope) => {
                if let Some(session) = &mut self.crop {
                    session.scope = scope;
                }
            }
            Message::CropReset => {
                let Some(session) = self.crop.as_mut() else {
                    return Task::none();
                };
                let targets = session.target_slots(self.viewer.page_count());
                let has_existing_crop = targets.iter().any(|&slot| {
                    self.edits
                        .current()
                        .crop_of(self.edits.current().order.source_at(slot))
                        .is_some()
                });
                if has_existing_crop {
                    let mut next = self.edits.current().clone();
                    next.reset_crop_slots(&targets);
                    self.crop = None;
                    self.commit_edit(next);
                } else {
                    session.rect = engine::NormalizedCrop::FULL;
                }
            }
            Message::CropApply => {
                let Some(session) = self.crop.take() else {
                    return Task::none();
                };
                if session.rect.is_full() || !session.rect.is_valid() {
                    return Task::none();
                }
                let targets = session.target_slots(self.viewer.page_count());
                if targets.is_empty() {
                    return Task::none();
                }
                let mut next = self.edits.current().clone();
                next.crop_slots(&targets, session.rect);
                self.commit_edit(next);
            }
            Message::CropCancel => {
                self.crop = None;
            }
            Message::InsertBlankPage => {
                let Some(doc) = self.document().cloned() else {
                    return Task::none();
                };
                if self.opening.is_some() || self.document_busy() {
                    return Task::none();
                }
                if self.annotation.commit_text_edit() {
                    self.record_annotation_undo();
                }
                let active_page = self.current_page();
                let slot = (active_page + 1).min(self.order.as_sources().len() as u32);
                let (width_pt, height_pt) = doc
                    .pages
                    .get(self.order.source_at(active_page) as usize)
                    .map(|p| (p.width, p.height))
                    .unwrap_or((595.0, 842.0));
                let request = self.engine.insert_blank_page(
                    engine::EditRequest {
                        doc: doc.id,
                        sources: self.edits.current().order.as_sources().to_vec(),
                        rotations: self.edits.current().rotations().collect(),
                        crops: self.edits.current().crops().collect(),
                    },
                    slot,
                    width_pt,
                    height_pt,
                );
                self.pending_edit = Some(PendingEdit {
                    request,
                    doc: doc.id,
                    imported: true,
                    previous: self.edits.clone(),
                    animation: None,
                    focus: None,
                    selection: Vec::new(),
                });
            }
            Message::DeletePages => {
                let targets = self.target_slots();
                if !self.can_delete() {
                    return Task::none();
                }
                let mut next = self.edits.current().clone();
                next.delete_slots(&targets);
                self.commit_edit(next);
            }
            Message::Extract => {
                self.close_more_menu();
                let Some(doc) = self.document().cloned() else {
                    return Task::none();
                };
                let pages = self.target_slots();
                if pages.is_empty() || self.document_busy() {
                    return Task::none();
                }
                let stem = doc
                    .path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "document".into());
                let name = if pages.len() == 1 {
                    format!("{stem}-page-{}.pdf", pages[0] + 1)
                } else {
                    format!("{stem}-extracted.pdf")
                };
                let directory = doc.path.parent().map(PathBuf::from);
                self.dialog_serial += 1;
                let serial = self.dialog_serial;
                let lang = self.language;

                return Task::perform(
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
                        doc: doc.id,
                        serial,
                        path,
                        pages,
                    },
                );
            }
            Message::ExtractTo {
                doc,
                serial,
                path,
                pages,
            } => {
                if let Some(path) = path {
                    if self.document().is_none_or(|current| current.id != doc)
                        || self.dialog_serial != serial
                        || self.document_busy()
                    {
                        return Task::none();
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
                    });
                    let annotations = self.annotation_export_snapshot();
                    let request = self.engine.extract_with_annotations(
                        path.clone(),
                        pages,
                        Some(annotations),
                    );
                    self.pending_job = Some(PendingJob {
                        request,
                        doc,
                        kind: JobKind::Extract,
                        path,
                    });
                }
            }
            Message::Save => {
                self.close_more_menu();
                let Some(doc) = self.document().cloned() else {
                    self.notify(
                        self.language
                            .pick("请先打开 PDF 再保存。", "Open a PDF before saving."),
                        Tone::Error,
                    );
                    return Task::none();
                };
                if self.document_busy() || self.opening.is_some() {
                    return Task::none();
                }
                if self.annotation.commit_text_edit() {
                    self.record_annotation_undo();
                }
                if crate::formats::is_image(&doc.path) {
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
                });
                let annotations = self.annotation_export_snapshot();
                let request = self
                    .engine
                    .save_with_annotations(doc.path.clone(), Some(annotations));
                self.pending_job = Some(PendingJob {
                    request,
                    doc: doc.id,
                    kind: JobKind::Save,
                    path: doc.path.clone(),
                });
            }
            Message::CloseDocument => {
                self.close_more_menu();
                if self.document().is_none() {
                    return Task::none();
                }
                return self.request_leave(LeaveAction::CloseDocument);
            }
            Message::SaveAs => {
                let Some(doc) = self.document().cloned() else {
                    return Task::none();
                };
                if self.document_busy() || self.opening.is_some() {
                    return Task::none();
                }
                self.close_more_menu();
                let suggested = if crate::formats::is_image(&doc.path) {
                    doc.path.with_extension("pdf")
                } else {
                    doc.path.clone()
                };
                let name = suggested
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "document.pdf".into());
                let directory = doc.path.parent().map(PathBuf::from);
                self.dialog_serial += 1;
                let serial = self.dialog_serial;
                let lang = self.language;

                return Task::perform(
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
                        doc: doc.id,
                        serial,
                        path,
                    },
                );
            }
            Message::SaveTo { doc, serial, path } => {
                if path.is_none()
                    && self.dialog_serial == serial
                    && self.document().is_some_and(|d| d.id == doc)
                    && self.leave_after_save
                {
                    self.leave_after_save = false;
                    self.leave_action = None;
                }
                if let Some(path) = path {
                    if self.document().is_none_or(|current| current.id != doc)
                        || self.dialog_serial != serial
                        || self.document_busy()
                        || self.opening.is_some()
                    {
                        return Task::none();
                    }
                    self.close_more_menu();
                    self.toast = Some(Toast {
                        text: self.language.pick("正在保存 PDF…", "Saving PDF…").into(),
                        tone: Tone::Info,
                        expires: None,
                        progress: None,
                    });
                    let annotations = self.annotation_export_snapshot();
                    let request = self
                        .engine
                        .save_with_annotations(path.clone(), Some(annotations));
                    self.pending_job = Some(PendingJob {
                        request,
                        doc,
                        kind: JobKind::Save,
                        path,
                    });
                }
            }
            Message::Compact => self.show_dialog(dialog::Kind::Compress),
            Message::LeaveChoice(choice) => {
                if self.document_busy() || self.leave_action.is_none() {
                    return Task::none();
                }
                self.dialog_motion
                    .retarget(0.0, crate::motion::duration::DIALOG_CLOSE);
                match choice {
                    LeaveChoice::Discard => {
                        let action = self.leave_action.take().unwrap();
                        return self.finish_leave(action);
                    }
                    LeaveChoice::Save => {
                        if !self.is_dirty() {
                            let action = self.leave_action.take().unwrap();
                            return self.finish_leave(action);
                        }
                        self.leave_after_save = true;
                        return self.handle(Message::Save);
                    }
                }
            }
            Message::DialogIgnore => {}
            Message::DialogClose => self.dialog_close(),
            Message::DialogFormat(format) => self.dialog_format(format),
            Message::DialogScope(scope) => self.dialog_scope(scope),
            Message::DialogScale(scale) => self.dialog_scale(scale),
            Message::DialogImagePdf(value) => self.dialog_image_pdf(value),
            Message::DialogDpi(dpi) => self.dialog_dpi(dpi),
            Message::DialogQuality(quality) => self.dialog_quality(quality),
            Message::DialogConfirm => return self.dialog_confirm(),
            Message::DialogDestination {
                doc,
                serial,
                operation,
                pages,
                path,
            } => self.dialog_destination(doc, serial, operation, pages, path),
            Message::ToggleMore => {
                self.more_open = !self.more_open;
                self.recent_menu_open = false;
                if self.more_open {
                    self.can_merge_windows =
                        !cfg!(test) && crate::instance::has_other_live_windows();
                }
            }
            Message::SetRecentMenu(open) => {
                self.recent_menu_open = self.more_open && open;
            }
            Message::OpenRecent(path) => {
                self.close_more_menu();
                return self.request_open(path);
            }
            Message::ClearRecentFiles => {
                self.recent_files.clear();
                self.recent_menu_open = false;
                if !cfg!(test) {
                    let _ = crate::preferences::save_recent_files(&self.recent_files);
                }
            }
            Message::ShowSettings => self.show_dialog(dialog::Kind::Settings),
            Message::ShowAbout => self.show_dialog(dialog::Kind::About),
            Message::ShowHiddenOptions => self.show_dialog(dialog::Kind::HiddenOptions),
            Message::SetChromeStyle(style) => {
                if self.chrome_style == style && self.hidden.chrome == Some(style) {
                    return Task::none();
                }
                self.chrome_style = style;
                self.hidden.chrome = Some(style);
                self.palette = resolve_palette(
                    self.theme_mode,
                    self.system_theme_light,
                    self.chrome_style,
                    self.hidden.accent,
                );
                let top_layout = self.top_chrome_layout();
                self.sidebar.height = (self.window_size.height
                    - top_layout.sidebar_top
                    - theme::sidebar_bottom_for(self.chrome_style)
                    - sidebar::header_height(self.chrome_style)
                    - sidebar::footer_height())
                .max(0.0);
                let insets = self.reader_insets_at(self.window_size.width);
                self.viewer.set_viewport(Size::new(
                    (self.window_size.width - insets.left - insets.right).max(1.0),
                    (self.window_size.height - insets.top - insets.bottom).max(1.0),
                ));
                if !cfg!(test) {
                    let _ = crate::preferences::save_hidden_preferences(self.hidden);
                }
                self.sync();
                return native_window::shape_window_task(
                    native_window::window_border_color(self.palette),
                    native_window::window_canvas_color(self.palette),
                    self.palette.is_dark,
                );
            }
            Message::SetFontRendering(rendering) => {
                if self.hidden.font_rendering == rendering {
                    return Task::none();
                }
                self.hidden.font_rendering = rendering;
                self.engine.set_lcd_text(rendering == FontRendering::Sharp);
                self.viewer.invalidate_tiles();
                self.last_wanted = None;
                if !cfg!(test) {
                    let _ = crate::preferences::save_hidden_preferences(self.hidden);
                }
                self.sync();
            }
            Message::SetWheelBehavior(behavior) => {
                if self.hidden.wheel_behavior == behavior {
                    return Task::none();
                }
                self.hidden.wheel_behavior = behavior;
                self.viewer
                    .set_wheel_zoom_default(behavior == WheelBehavior::Zoom);
                if !cfg!(test) {
                    let _ = crate::preferences::save_hidden_preferences(self.hidden);
                }
            }
            Message::SetAccentStyle(accent) => {
                if self.hidden.accent == accent {
                    return Task::none();
                }
                self.hidden.accent = accent;
                self.palette = resolve_palette(
                    self.theme_mode,
                    self.system_theme_light,
                    self.chrome_style,
                    self.hidden.accent,
                );
                if !cfg!(test) {
                    let _ = crate::preferences::save_hidden_preferences(self.hidden);
                }
            }
            Message::ToggleRemember => {
                let enabled = !self.remember_reading;
                match crate::preferences::save_remember(enabled) {
                    Ok(()) => {
                        self.remember_reading = enabled;
                        self.reading_suppressed = false;
                    }
                    Err(error) => self.notify(
                        self.language.save_remember_error(&error.to_string()),
                        Tone::Error,
                    ),
                }
            }
            Message::ToggleOpenInTabs => {
                let enabled = !self.open_in_tabs;
                if cfg!(test) {
                    self.open_in_tabs = enabled;
                } else {
                    match crate::preferences::save_open_in_tabs(enabled) {
                        Ok(()) => self.open_in_tabs = enabled,
                        Err(error) => self.notify(
                            format!(
                                "{}{error}",
                                self.language.pick(
                                    "无法保存标签页设置：",
                                    "Could not save tab preference: ",
                                )
                            ),
                            Tone::Error,
                        ),
                    }
                }
            }
            Message::WindowFocus(focused) => {
                self.window_focused = focused;
                if !cfg!(test) {
                    crate::instance::set_window_focused(focused);
                }
            }
            Message::OpenExternal(path) => {
                let open_in_tabs = if cfg!(test) {
                    self.open_in_tabs
                } else {
                    crate::preferences::load_open_in_tabs()
                };
                self.open_in_tabs = open_in_tabs;
                if let Some(existing) = self.find_tab_by_path(&path) {
                    let select = self.select_tab(existing);
                    let focus = if cfg!(test) {
                        Task::none()
                    } else {
                        window::oldest().and_then(window::gain_focus)
                    };
                    return Task::batch([select, focus]);
                }
                if !open_in_tabs && (self.document().is_some() || self.opening.is_some()) {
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
                if !self.window_focused
                    && !cfg!(test)
                    && crate::instance::try_handoff_to_focused_peer(&path)
                {
                    return Task::none();
                }
                let in_batch = self
                    .recent_drop_batch_at
                    .is_some_and(|at| at.elapsed() <= DROP_BATCH_WINDOW);
                self.recent_drop_batch_at = Some(Instant::now());
                let open_task = if self.opening.is_some() || in_batch {
                    self.open_in_background_tab(path);
                    Task::none()
                } else {
                    self.open_in_tab(path)
                };
                let focus = if cfg!(test) {
                    Task::none()
                } else {
                    window::oldest().and_then(window::gain_focus)
                };
                return Task::batch([open_task, focus]);
            }
            Message::ClearReading => {
                let empty = crate::reading::Store::default();
                if let Some(path) = &self.reading_path {
                    match empty.save(path) {
                        Ok(()) => {
                            self.reading_store = empty;
                            self.reading_suppressed = true;
                            self.notify(
                                self.language
                                    .pick("已清除阅读记录", "Reading history cleared"),
                                Tone::Info,
                            );
                        }
                        Err(error) => self.notify(
                            self.language.clear_reading_error(&error.to_string()),
                            Tone::Error,
                        ),
                    }
                }
            }
            Message::OpenProject(releases) => {
                if let Some(address) = web::Address::parse(if releases {
                    "https://github.com/kelsoz/Folio-Flow/releases"
                } else {
                    "https://github.com/kelsoz/Folio-Flow"
                }) {
                    address.open();
                }
            }
            Message::CheckUpdates => {
                let (channel, cmd) = if cfg!(windows) {
                    (
                        "Scoop",
                        "scoop bucket add kelsoz https://github.com/kelsoz/scoop-bucket; scoop install kelsoz/folio-flow; scoop update folio-flow",
                    )
                } else {
                    (
                        "Homebrew",
                        "brew list --cask folio-flow >/dev/null 2>&1 && brew upgrade --cask folio-flow || brew install --cask --force kelsoz/tap/folio-flow",
                    )
                };
                let notice = match self.language {
                    Language::Zh => {
                        format!(
                            "已复制 {channel} 更新命令，请在终端粘贴运行（未安装 {channel} 可点「更新说明」手动下载）"
                        )
                    }
                    Language::En => {
                        format!(
                            "Copied {channel} update command — paste in Terminal (or use Release Notes)"
                        )
                    }
                };
                self.notify(notice, Tone::Info);
                return iced::clipboard::write(cmd.to_string());
            }
            Message::DefaultPdf => {
                return Task::perform(
                    async { crate::web::default_pdf().map_err(|e| e.to_string()) },
                    Message::DefaultPdfResult,
                );
            }
            Message::DefaultPdfResult(result) => match result {
                Ok(()) => self.notify(
                    self.language.pick(
                        "请在 Windows 设置中选择 Folio Flow 作为 PDF 默认应用",
                        "Choose Folio Flow as your default PDF app in Windows Settings",
                    ),
                    Tone::Info,
                ),
                Err(error) => self.notify(self.language.default_pdf_error(&error), Tone::Error),
            },
            Message::Export => self.show_dialog(dialog::Kind::Export),
            Message::Print => {
                self.close_more_menu();
                if self.document_busy() || self.opening.is_some() {
                    return Task::none();
                }
                let Some(doc) = self.document().cloned() else {
                    return Task::none();
                };
                self.dialog_serial += 1;
                let serial = self.dialog_serial;
                return window::oldest()
                    .and_then(|id| window::run(id, |window| native_window::window_handle(window)))
                    .map(move |owner| Message::PrintOwner {
                        owner,
                        doc: doc.id,
                        serial,
                    });
            }
            Message::PrintOwner { owner, doc, serial } => {
                if self.document().is_none_or(|current| current.id != doc)
                    || self.dialog_serial != serial
                {
                    return Task::none();
                }
                let pages = self.viewer.page_count();
                let current = self.current_page();

                // The system dialog is modal and blocks its thread.
                let (sender, receiver) = oneshot::channel();

                std::thread::spawn(move || {
                    let _ = sender.send(print::prompt(owner, pages, current));
                });

                return Task::perform(receiver, move |target| Message::PrintTarget {
                    doc,
                    serial,
                    target: Once::new(target.unwrap_or(Ok(None))),
                });
            }
            Message::PrintTarget {
                doc,
                serial,
                target,
            } => match target.take() {
                Some(Ok(Some(target)))
                    if self.document().is_some_and(|current| current.id == doc)
                        && self.dialog_serial == serial =>
                {
                    self.toast = Some(Toast {
                        text: self.language.pick("正在打印…", "Printing…").into(),
                        tone: Tone::Info,
                        expires: None,
                        progress: Some(0.0),
                    });
                    let annotations = self.annotation_export_snapshot();
                    let request = self
                        .engine
                        .print_with_annotations(target, Some(annotations));
                    self.pending_print = Some((request, doc));
                }
                Some(Err(error))
                    if self.document().is_some_and(|current| current.id == doc)
                        && self.dialog_serial == serial =>
                {
                    self.notify(error, Tone::Error);
                }
                _ => {}
            },
            Message::SetTheme(mode) => {
                if self.theme_mode == mode {
                    return Task::none();
                }
                self.theme_mode = mode;
                if mode == ThemeMode::System && !cfg!(test) {
                    self.system_theme_light =
                        crate::preferences::system_is_light().or(self.system_theme_light);
                }
                self.palette = resolve_palette(
                    self.theme_mode,
                    self.system_theme_light,
                    self.chrome_style,
                    self.hidden.accent,
                );
                if !cfg!(test)
                    && let Err(error) = crate::preferences::save_theme(mode)
                {
                    self.notify(
                        self.language.save_theme_error(&error.to_string()),
                        Tone::Error,
                    );
                }
                let border = native_window::shape_window_task(
                    native_window::window_border_color(self.palette),
                    native_window::window_canvas_color(self.palette),
                    self.palette.is_dark,
                );
                let query = if mode == ThemeMode::System && !cfg!(test) {
                    iced::system::theme().map(Message::SystemThemeChanged)
                } else {
                    Task::none()
                };
                return Task::batch([border, query]);
            }
            Message::SystemThemeChanged(mode) => {
                match mode {
                    iced::theme::Mode::Light => self.system_theme_light = Some(true),
                    iced::theme::Mode::Dark => self.system_theme_light = Some(false),
                    iced::theme::Mode::None => {}
                }
                if self.theme_mode == ThemeMode::System {
                    let next = resolve_palette(
                        self.theme_mode,
                        self.system_theme_light,
                        self.chrome_style,
                        self.hidden.accent,
                    );
                    if next != self.palette {
                        self.palette = next;
                        return native_window::shape_window_task(
                            native_window::window_border_color(self.palette),
                            native_window::window_canvas_color(self.palette),
                            self.palette.is_dark,
                        );
                    }
                }
            }
            Message::SetLanguage(language) => {
                if self.language != language {
                    self.language = language;
                    if !cfg!(test) {
                        crate::i18n::set_current(language);
                        if let Err(error) = crate::preferences::save_language(language) {
                            self.notify(
                                self.language.save_language_error(&error.to_string()),
                                Tone::Error,
                            );
                        }
                    }
                }
            }
            Message::Find => {
                self.close_more_menu();
                self.set_view(ViewMode::Reader);
                return self.open_find();
            }
            Message::FindInput(query) => {
                self.find.query = query;
                self.search();
            }
            Message::FindSubmit => {
                return self.handle(Message::FindStep(step_match(&self.modifiers)));
            }
            Message::FindStep(direction) => self.viewer.step_match(direction),
            Message::Escape => {
                if self.presenting() {
                    return self.stop_presentation();
                }
                if self.dialog.is_some() {
                    return self.handle(Message::DialogClose);
                }
                if self.cancel_sidebar_resize() {
                    return Task::none();
                }
                if self.more_open {
                    self.close_more_menu();
                    return Task::none();
                } else if self.crop.is_some() {
                    self.crop = None;
                    return Task::none();
                } else if self.find.open {
                    return self.close_find();
                } else if self.annotation.is_text_editing() {
                    if self.annotation.commit_text_edit() {
                        self.record_annotation_undo();
                    }
                    return iced::widget::operation::focus(iced::widget::Id::new("document"));
                } else if self.annotation.cancel_drag() {
                    self.annotation_space_held = false;
                    return Task::none();
                } else if self.annotation.selected().is_some() {
                    self.annotation.clear_selection();
                    return Task::none();
                } else if self.annotation.mode_open && self.annotation.active_tool != ToolId::Select
                {
                    self.annotation
                        .update(AnnotationMessage::SelectTool(ToolId::Select));
                    return Task::none();
                }

                match self.view_mode {
                    ViewMode::Reader => self.viewer.clear_selection(),
                    ViewMode::Organizer => self.organizer.clear_selection(),
                }
            }
            Message::Key(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                return self.key_pressed(key, modifiers);
            }
            Message::Key(keyboard::Event::KeyReleased { key, .. }) => {
                if matches!(key.as_ref(), Key::Named(Named::Space)) {
                    self.annotation_space_held = false;
                }
            }
            Message::Key(keyboard::Event::ModifiersChanged(modifiers)) => {
                self.modifiers = modifiers;
            }
            Message::FileHovered(path) => {
                if self.document_busy() || self.opening.is_some() || self.dialog.is_some() {
                    return Task::none();
                }
                self.close_more_menu();
                self.external_drop.path = Some(path);
                self.external_drop.hovering = true;
                return external_position_task(None);
            }
            Message::FileHoverLeft => {
                self.organizer.clamp(self.viewer.page_count());
                self.sidebar.clamp_pages(&self.order, &self.viewer_order);
                if !self.external_drop.importing {
                    self.external_drop = file_drop::State::default();
                }
            }
            Message::ExternalPoll => {
                if self.external_drop.hovering {
                    return external_position_task(None);
                }
            }
            Message::ExternalPosition(point) => {
                if self.external_drop.hovering {
                    self.update_drop_target(point, true);
                }
            }
            Message::FileDropped(path) => return external_position_task(Some(path)),
            Message::DropAt { path, point } => {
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
                    .recent_drop_batch_at
                    .is_some_and(|at| at.elapsed() <= DROP_BATCH_WINDOW);
                if self.opening.is_some() {
                    self.external_drop = file_drop::State::default();
                    if file_drop::supported(&path) {
                        self.recent_drop_batch_at = Some(Instant::now());
                        if !cfg!(test) && crate::instance::try_activate_existing_document(&path) {
                            return Task::none();
                        }
                        self.open_in_background_tab(path);
                    } else {
                        self.notify(
                            self.language.pick(
                                "不支持此文件格式，请打开 PDF 或常见图片",
                                "Unsupported format. Open a PDF or supported image",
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
                    if !file_drop::supported(&path) {
                        self.external_drop = file_drop::State::default();
                        self.notify(
                            self.language.pick(
                                "支持拖入 PDF、PNG、JPG、WebP、BMP、GIF 和 TIFF 文件",
                                "Supported drop formats: PDF, PNG, JPG, WebP, BMP, GIF, and TIFF",
                            ),
                            Tone::Error,
                        );
                        return Task::none();
                    }
                    let doc = self.document().unwrap().clone();
                    self.external_drop.importing = true;
                    let request = self.engine.import_pages(engine::ImportRequest {
                        edit: engine::EditRequest {
                            doc: doc.id,
                            sources: self.edits.current().order.as_sources().to_vec(),
                            rotations: self.edits.current().rotations().collect(),
                            crops: self.edits.current().crops().collect(),
                        },
                        source: engine::ImportSource::File(path),
                        slot: target.slot,
                    });
                    self.pending_edit = Some(PendingEdit {
                        request,
                        doc: doc.id,
                        imported: true,
                        previous: self.edits.clone(),
                        animation: None,
                        focus: None,
                        selection: Vec::new(),
                    });
                    self.toast = Some(Toast {
                        text: self
                            .language
                            .pick("正在插入页面…", "Inserting pages…")
                            .into(),
                        tone: Tone::Info,
                        expires: None,
                        progress: None,
                    });
                } else {
                    self.external_drop = file_drop::State::default();
                    if self.annotation.mode_open
                        && self.view_mode == ViewMode::Reader
                        && self.document().is_some()
                        && crate::formats::is_image(&path)
                        && let Some(drop_pt) = point
                        && self.try_drop_image_annotation(&path, drop_pt)
                    {
                        return Task::none();
                    }
                    if file_drop::supported(&path) {
                        self.recent_drop_batch_at = Some(Instant::now());
                        if in_drop_batch {
                            if !cfg!(test) && crate::instance::try_activate_existing_document(&path)
                            {
                                return Task::none();
                            }
                            self.open_in_background_tab(path);
                            return Task::none();
                        }
                        return self.request_open(path);
                    } else {
                        self.notify(
                            self.language.pick(
                                "不支持此文件格式，请打开 PDF 或常见图片",
                                "Unsupported format. Open a PDF or supported image",
                            ),
                            Tone::Info,
                        );
                    }
                }
            }
            Message::ScaleFactor(scale_factor) => {
                self.set_scale_factor(scale_factor);
                return self.shape_or_prepare_window_task();
            }
            Message::Tick(now) => {
                if !cfg!(test) {
                    if crate::instance::take_merge_close_request() {
                        return self.request_leave(LeaveAction::Close);
                    }
                    let pending_opens = crate::instance::take_pending_open_requests();
                    if !pending_opens.is_empty() {
                        let mut tasks = Vec::new();
                        for (idx, path) in pending_opens.into_iter().enumerate() {
                            if idx == 0 && self.opening.is_none() {
                                tasks.push(self.open_in_tab(path));
                            } else {
                                self.open_in_background_tab(path);
                            }
                        }
                        tasks.push(native_window::activate_foreground_task());
                        return Task::batch(tasks);
                    }
                }

                self.presentation_cursor_tick(now);

                if self
                    .pending_initial_maximize_until
                    .is_some_and(|until| now >= until)
                {
                    self.pending_initial_maximize_until = None;
                }
                if self.window_prefs_save_at.is_some_and(|at| now >= at) {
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

                if self
                    .resting_since
                    .is_some_and(|since| now.duration_since(since) >= SCROLL_TEST_REST)
                {
                    trace::memory("at rest");
                    return iced::exit();
                }

                match self.screenshot_countdown {
                    Some(0) => {
                        self.screenshot_countdown = Some(u8::MAX);
                        trace::memory("settled");
                        trace::note(|| self.viewer.cache_report());

                        return window::oldest()
                            .and_then(window::screenshot)
                            .map(|shot| Message::Screenshot(Once::new(shot)));
                    }
                    Some(u8::MAX) => {}
                    Some(frames) => self.screenshot_countdown = Some(frames - 1),
                    None => {}
                }
            }
            Message::Frame(now) => return self.scroll_test_frame(now),
            Message::DismissToast => self.toast = None,
            Message::SelectTab(index) => return self.select_tab(index),
            Message::CloseTab(index) => return self.request_close_tab(index),
            Message::StepTab(delta) => return self.step_tab(delta),
            Message::TabHover { index, hovered } => {
                if hovered {
                    self.hovered_tab = Some(index);
                } else if self.hovered_tab == Some(index) {
                    self.hovered_tab = None;
                }
            }
            Message::TabPress(index) => return self.tab_press(index),
            Message::TabDragMove(position) => self.tab_drag_move(position),
            Message::TabDragRelease => return self.tab_drag_release(),
            Message::MergeAllWindows => return self.merge_all_windows(),
            Message::Screenshot(shot) => {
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

                return iced::exit();
            }
        }

        Task::none()
    }

    fn start_clone_page(&mut self, source: u32, slot: u32, zone: file_drop::Zone) {
        let Some(doc) = self.document().cloned() else {
            self.clone_drag_slot = None;
            return;
        };
        if self.opening.is_some() || self.document_busy() {
            self.clone_drag_slot = None;
            return;
        }
        if self.annotation.commit_text_edit() {
            self.record_annotation_undo();
        }
        let slot = slot.min(self.edits.current().order.as_sources().len() as u32);
        let rotation = self.edits.current().rotation_of(source);
        let request = self.engine.clone_page(
            engine::EditRequest {
                doc: doc.id,
                sources: self.edits.current().order.as_sources().to_vec(),
                rotations: self.edits.current().rotations().collect(),
                crops: self.edits.current().crops().collect(),
            },
            source,
            rotation,
            slot,
        );
        self.clone_drag_slot = Some((zone, slot));
        self.pending_edit = Some(PendingEdit {
            request,
            doc: doc.id,
            imported: true,
            previous: self.edits.clone(),
            animation: None,
            focus: None,
            selection: Vec::new(),
        });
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

    fn try_drop_image_annotation(&mut self, path: &std::path::Path, window_point: Point) -> bool {
        let canvas = self.viewer_canvas_bounds();
        if !canvas.contains(window_point) {
            return false;
        }
        let local_pt = Point::new(window_point.x - canvas.x, window_point.y - canvas.y);
        let (slot, rect, page_size, target_screen) =
            if let Some((slot, rect, page_size)) = self.viewer.page_at_screen(local_pt) {
                (slot, rect, page_size, local_pt)
            } else {
                let slot = self.current_page();
                let Some((rect, page_size)) = self.viewer.page_geometry(slot) else {
                    return false;
                };
                (slot, rect, page_size, rect.center())
            };
        let Ok((width, height, png)) = crate::annotation::image_store::decode_image_file(path)
        else {
            self.notify(
                self.language
                    .pick("无法读取该图片文件", "Could not decode image file"),
                Tone::Error,
            );
            return true;
        };
        let source = self.viewer_order.source_at(slot);
        let rotation = self.edits.current().rotation_of(source);
        let tf = crate::annotation::geometry::PageTransform::new(rect, rotation);
        let center_vis = tf.screen_to_vis(target_screen);
        let page_points = Size::new(page_size.width, page_size.height);
        if self.annotation.insert_image_annotation(
            source,
            tf,
            page_points,
            center_vis,
            width,
            height,
            png,
        ) {
            self.record_annotation_undo();
            self.notify(
                self.language
                    .pick("已插入图片标注", "Inserted image annotation"),
                Tone::Info,
            );
        }
        true
    }

    pub(super) fn paste_annotation_from_clipboard(&mut self) {
        if !self.annotation.mode_open
            || self.view_mode != ViewMode::Reader
            || self.document().is_none()
            || self.annotation.is_text_editing()
        {
            return;
        }
        let Some(content) = crate::annotation::clipboard::read_clipboard() else {
            return;
        };
        self.insert_clipboard_annotation(content);
    }

    pub(crate) fn insert_clipboard_annotation(
        &mut self,
        content: crate::annotation::clipboard::ClipboardContent,
    ) {
        let slot = self.current_page();
        let Some((rect, page_size)) = self.viewer.page_geometry(slot) else {
            return;
        };
        let vp = self.viewer.viewport();
        let vis_x0 = rect.x.max(0.0);
        let vis_y0 = rect.y.max(0.0);
        let vis_x1 = (rect.x + rect.width).min(vp.width);
        let vis_y1 = (rect.y + rect.height).min(vp.height);
        let screen_center = if vis_x1 > vis_x0 && vis_y1 > vis_y0 {
            Point::new((vis_x0 + vis_x1) * 0.5, (vis_y0 + vis_y1) * 0.5)
        } else {
            rect.center()
        };
        let source = self.viewer_order.source_at(slot);
        let rotation = self.edits.current().rotation_of(source);
        let tf = crate::annotation::geometry::PageTransform::new(rect, rotation);
        let center_vis = tf.screen_to_vis(screen_center);
        let page_points = Size::new(page_size.width, page_size.height);

        match content {
            crate::annotation::clipboard::ClipboardContent::Image { width, height, png } => {
                if self.annotation.insert_image_annotation(
                    source,
                    tf,
                    page_points,
                    center_vis,
                    width,
                    height,
                    png,
                ) {
                    self.record_annotation_undo();
                    self.notify(
                        self.language
                            .pick("已粘贴图片标注", "Pasted image annotation"),
                        Tone::Info,
                    );
                }
            }
            crate::annotation::clipboard::ClipboardContent::Text(text) => {
                if self.annotation.insert_pasted_text_annotation(
                    source,
                    tf,
                    page_points,
                    center_vis,
                    text,
                ) {
                    self.record_annotation_undo();
                    self.notify(
                        self.language
                            .pick("已粘贴文本标注", "Pasted text annotation"),
                        Tone::Info,
                    );
                }
            }
        }
    }
}
