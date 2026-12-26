//! Viewer pointer interactions, annotation messages, trackpad gestures, keyboard, and clipboard input.

use super::super::*;

impl App {
    fn trackpad_rotate_target(&self, window_point: Point) -> Option<u32> {
        match self.tab.view_mode {
            ViewMode::Reader => {
                let anchor = self.reader_viewport_point(window_point)?;
                self.tab.viewer.hit_page(anchor)
            }
            ViewMode::Organizer => self
                .tab
                .organizer
                .hit_slot(window_point, self.tab.viewer.page_count()),
        }
    }

    pub(in crate::app) fn handle_trackpad_gesture(
        &mut self,
        gesture: native_window::TrackpadGesture,
    ) {
        if self.dialog.is_some()
            || self.presenting()
            || self.tab.crop.is_some()
            || self.tab.viewer.page_count() == 0
        {
            return;
        }

        if let native_window::TrackpadGesture::ScrollEnded { momentum } = gesture {
            if !self.hidden.scroll_inertia {
                return;
            }
            self.tab.viewer.end_trackpad_scroll(momentum);
            self.sidebar
                .end_trackpad_scroll(momentum, &self.tab.order, &self.tab.viewer_order);
            let tab = &mut *self.tab;
            tab.organizer
                .end_trackpad_scroll(momentum, tab.viewer.page_count());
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
                self.gesture.trackpad_rotate_accum = 0.0;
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
                    self.gesture.pending_rotate_start_angle = Some(current_angle);
                    self.tab.crop = None;
                    let mut next = self.tab.edits.current().clone();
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
            self.gesture.trackpad_rotate_accum -= degrees;
            if !is_live {
                if self.gesture.trackpad_rotate_accum.abs() < START_DEADZONE_DEG {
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
                self.gesture.trackpad_rotate_accum -=
                    self.gesture.trackpad_rotate_accum.signum() * START_DEADZONE_DEG;
            }
            let clamped = self
                .gesture
                .trackpad_rotate_accum
                .clamp(-MAX_LIVE_DEG, MAX_LIVE_DEG)
                .to_radians();
            if let Some(animation) = &mut self.edit_animation {
                animation.set_live_angle(clamped);
            }
            return;
        }

        match self.tab.view_mode {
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
                        self.gesture.trackpad_rotate_accum = 0.0;
                    }
                    self.close_more_menu();
                    let factor = magnification.clamp(-0.5, 0.5).exp();
                    self.tab.viewer.zoom_by(factor, Some(anchor));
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
                    let bounds = self.tab.organizer.drop_bounds;
                    if bounds.width > 0.0 && bounds.height > 0.0 && !bounds.contains(position) {
                        return;
                    }
                    self.close_more_menu();
                    let factor = magnification.clamp(-0.5, 0.5).exp();
                    self.tab.organizer.track = (self.tab.organizer.track * factor)
                        .clamp(organizer::MIN_TRACK, organizer::MAX_TRACK);
                    let tab = &mut *self.tab;
                    tab.organizer.clamp(tab.viewer.page_count());
                }
            }
        }
    }

    /// Hand tool for the single-page and double-page reader. Annotation mode,
    /// presentation, crop, and an open dialog keep the normal left button.
    pub(crate) fn page_hand(&self) -> crate::ui::viewer::HandInput {
        let enabled = self.tab.view_mode == ViewMode::Reader
            && !self.presenting()
            && !self.tab.annotation.mode_open
            && self.tab.crop.is_none()
            && self.dialog.is_none();
        crate::ui::viewer::HandInput {
            space: enabled && self.gesture.reader_space_held,
            habit_pan: enabled && self.left_button == crate::preferences::LeftButtonHabit::Pan,
        }
    }

    pub(super) fn handle_viewer_interaction(&mut self, interaction: Interaction) -> Task<Message> {
        match interaction {
            Interaction::Resized(size) => {
                // Published while the first frame was being drawn.
                trace::mark("first frame drawn");
                self.tab.viewer.set_viewport(size);
            }
            Interaction::PresentationStep(direction) => {
                let _ = self.presentation_step(direction);
            }
            Interaction::Scrolled { dx, dy } => self.tab.viewer.wheel_by(dx, dy),
            Interaction::TrackpadScrolled { dx, dy } => {
                self.tab
                    .viewer
                    .wheel_by_trackpad(dx, dy, native_window::current_scroll_phase())
            }
            Interaction::Panned { dx, dy } => {
                self.tab.viewer.scroll_by(dx, dy);
                if dx == 0.0 && dy == 0.0 {
                    return native_window::apply_grabbing_cursor_task(self.window_rt.id);
                }
            }
            Interaction::Zoomed { factor, at } => self.tab.viewer.zoom_by(factor, Some(at)),
            Interaction::Pressed {
                at,
                granularity,
                extend,
                pressure,
            } => {
                if let Some(page) = self.tab.viewer.hit_page(at) {
                    self.tab.viewer.focus_page(page);
                    self.refresh_page_input();
                    self.sync_active_tab_slot();
                }
                if !self.presenting() && self.tab.annotation.mode_open {
                    // VectorCraft `text.rs`: clicking outside while inline text editing is
                    // active commits and exits edit mode without immediately creating another
                    // text box or triggering a PDF link on that same click.
                    if self.tab.annotation.is_text_editing() {
                        if self.tab.annotation.commit_text_edit() {
                            self.record_annotation_undo();
                        }
                        self.gesture.annotation_consumed_press = true;
                        return iced::widget::operation::focus(iced::widget::Id::new("document"));
                    }

                    let temp_select = self.modifiers.command();
                    let effective_tool = self.tab.annotation.effective_tool(temp_select);
                    if effective_tool == ToolId::Highlight && self.tab.viewer.is_over_text(at) {
                        let initial = self.text_highlight_pages(at, at, granularity);
                        self.tab
                            .annotation
                            .begin_text_highlight(at, granularity, initial);
                        self.gesture.annotation_consumed_press = true;
                        self.tab.viewer.clear_selection();
                    } else if let Some(hit) = self.annotation_page_hit(at) {
                        let double_click = granularity == crate::engine::Granularity::Word;
                        let outcome = self.tab.annotation.pointer_down_with_select(
                            hit,
                            double_click,
                            temp_select,
                            pressure,
                        );
                        if outcome.recorded_edit {
                            self.record_annotation_undo();
                        }
                        if outcome.consumed {
                            self.gesture.annotation_consumed_press = true;
                            self.tab.viewer.clear_selection();
                            if outcome.focus_text_input {
                                return iced::widget::operation::focus(AnnotationState::TEXT_FIELD);
                            }
                        } else {
                            self.gesture.annotation_consumed_press = false;
                            self.tab.annotation.clear_selection();
                            self.tab.viewer.press(at, granularity, extend);
                        }
                    } else {
                        self.gesture.annotation_consumed_press = false;
                        self.tab.annotation.clear_selection();
                        self.tab.viewer.press(at, granularity, extend);
                    }
                } else {
                    self.gesture.annotation_consumed_press = false;
                    self.tab.viewer.press(at, granularity, extend);
                }
            }
            Interaction::Dragged { at, pressure } => {
                if let Some((start, granularity)) = self.tab.annotation.text_highlight_drag() {
                    let pages = self.text_highlight_pages(start, at, granularity);
                    self.tab.annotation.update_text_highlight(pages);
                } else if self.tab.annotation.is_dragging() {
                    if let Some(source) = self.tab.annotation.dragging_source()
                        && let Some(origin_view) = self.annotation_page_view(source)
                    {
                        let mods = PointerMods {
                            shift: self.modifiers.shift(),
                            alt: self.modifiers.alt(),
                            space: self.gesture.annotation_space_held,
                        };
                        let target = self
                            .tab
                            .viewer
                            .page_at_screen(at)
                            .or_else(|| {
                                self.tab
                                    .annotation
                                    .move_preview_center_screen(at, origin_view, mods.shift)
                                    .and_then(|center| self.tab.viewer.page_at_screen(center))
                            })
                            .map(|(slot, rect, page_size)| {
                                let target_source = self.tab.viewer_order.source_at(slot);
                                let rotation = self.tab.edits.current().rotation_of(target_source);
                                let crop = self
                                    .tab
                                    .edits
                                    .current()
                                    .crop_of(target_source)
                                    .unwrap_or(crate::engine::NormalizedCrop::FULL);
                                (
                                    target_source,
                                    PageView::new(
                                        rect,
                                        Size::new(page_size.width, page_size.height),
                                        rotation,
                                        crop,
                                    ),
                                )
                            });
                        self.tab.annotation.pointer_drag_with_pressure(
                            at,
                            origin_view,
                            target,
                            mods,
                            pressure,
                        );
                    }
                } else {
                    self.tab.viewer.drag(at);
                }
            }
            Interaction::Released => {
                if self.tab.annotation.is_dragging() {
                    let outcome = self.tab.annotation.pointer_up();
                    self.gesture.annotation_space_held = false;
                    if outcome.recorded_edit {
                        self.record_annotation_undo();
                    }
                    if outcome.focus_text_input {
                        return iced::widget::operation::focus(AnnotationState::TEXT_FIELD);
                    }
                }
            }
            Interaction::Clicked { at } => {
                if self.gesture.annotation_consumed_press {
                    self.gesture.annotation_consumed_press = false;
                } else if let Some(target) =
                    self.tab.viewer.link_at(at).map(|link| link.target.clone())
                {
                    self.follow(target);
                }
            }
            Interaction::ScrolledTo { fraction } => self.tab.viewer.scroll_to_fraction(fraction),
        }
        Task::none()
    }

    pub(super) fn handle_annotation_message(
        &mut self,
        annotation_message: AnnotationMessage,
    ) -> Task<Message> {
        if matches!(annotation_message, AnnotationMessage::ToggleMode)
            && (self.tab.view_mode != ViewMode::Reader || self.tab.viewer.document().is_none())
        {
            return Task::none();
        }
        let effect = self.tab.annotation.update(annotation_message);
        if effect.recorded_edit {
            self.record_annotation_undo();
        }
        if effect.mode_changed {
            if !self.tab.annotation.mode_open {
                self.gesture.annotation_space_held = false;
            } else {
                self.gesture.reader_space_held = false;
                self.tab.crop = None;
                // Entering annotation mode: snap popover spring to its initial
                // expanded/hidden target so the whole cluster slides in together.
                let want = self.tab.annotation.should_show_properties();
                self.motion.annotation_popover = crate::motion::Spring::with_spec(
                    if want { 1.0 } else { 0.0 },
                    crate::motion::spring::PANEL,
                );
            }
            self.motion.set_annotation(self.tab.annotation.mode_open);
        } else if self.tab.annotation.mode_open {
            self.motion
                .set_annotation_popover(self.tab.annotation.should_show_properties());
        }
        if effect.focus_text_input {
            return iced::widget::operation::focus(AnnotationState::TEXT_FIELD);
        }
        if effect.focus_document {
            return iced::widget::operation::focus(iced::widget::Id::new("document"));
        }
        Task::none()
    }

    pub(in crate::app) fn handle_escape(&mut self) -> Task<Message> {
        if let Some(task) = self.cancel_single_tab_drag() {
            return task;
        }
        if self.presenting() {
            return self.stop_presentation();
        }
        if self.dialog.is_some() {
            return self.handle(Message::Dialog(crate::ui::dialog::Message::Close));
        }
        if self.cancel_bookmark_rename() {
            return iced::widget::operation::focus(iced::widget::Id::new("document"));
        }
        if self.cancel_sidebar_resize() {
            return Task::none();
        }
        if self.more_open {
            self.close_more_menu();
            return Task::none();
        } else if self.tab.crop.is_some() {
            self.tab.crop = None;
            return Task::none();
        } else if self.tab.find.open || self.motion.find.target > 0.0 {
            // `target` still open covers a bar left on screen after the find
            // session was cleared. Its close button sends Escape.
            return self.close_find();
        } else if self.tab.annotation.is_text_editing() {
            if self.tab.annotation.commit_text_edit() {
                self.record_annotation_undo();
            }
            return iced::widget::operation::focus(iced::widget::Id::new("document"));
        } else if self.tab.annotation.cancel_drag() {
            self.gesture.annotation_space_held = false;
            return Task::none();
        } else if self.tab.annotation.selected().is_some() {
            self.tab.annotation.clear_selection();
            return Task::none();
        } else if self.tab.annotation.mode_open && self.tab.annotation.active_tool != ToolId::Select
        {
            self.tab
                .annotation
                .update(AnnotationMessage::SelectTool(ToolId::Select));
            return Task::none();
        }

        match self.tab.view_mode {
            ViewMode::Reader => self.tab.viewer.clear_selection(),
            ViewMode::Organizer => self.tab.organizer.clear_selection(),
        }
        Task::none()
    }

    pub(super) fn handle_key_event(&mut self, event: keyboard::Event) -> Task<Message> {
        match event {
            keyboard::Event::KeyPressed { key, modifiers, .. } => self.key_pressed(key, modifiers),
            keyboard::Event::KeyReleased { key, .. } => {
                if matches!(key.as_ref(), Key::Named(Named::Space)) {
                    self.gesture.annotation_space_held = false;
                    self.gesture.reader_space_held = false;
                }
                Task::none()
            }
            keyboard::Event::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers;
                Task::none()
            }
        }
    }

    pub(super) fn try_drop_image_annotation(
        &mut self,
        path: &std::path::Path,
        window_point: Point,
    ) -> bool {
        let canvas = self.viewer_canvas_bounds();
        if !canvas.contains(window_point) {
            return false;
        }
        let local_pt = Point::new(window_point.x - canvas.x, window_point.y - canvas.y);
        let (slot, rect, page_size, target_screen) =
            if let Some((slot, rect, page_size)) = self.tab.viewer.page_at_screen(local_pt) {
                (slot, rect, page_size, local_pt)
            } else {
                let slot = self.current_page();
                let Some((rect, page_size)) = self.tab.viewer.page_geometry(slot) else {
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
        let source = self.tab.viewer_order.source_at(slot);
        let rotation = self.tab.edits.current().rotation_of(source);
        let crop = self
            .tab
            .edits
            .current()
            .crop_of(source)
            .unwrap_or(crate::engine::NormalizedCrop::FULL);
        let view = PageView::new(
            rect,
            Size::new(page_size.width, page_size.height),
            rotation,
            crop,
        );
        if self.tab.annotation.insert_image_annotation(
            source,
            view,
            target_screen,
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

    pub(in crate::app) fn paste_annotation_from_clipboard(&mut self) {
        if !self.tab.annotation.mode_open
            || self.tab.view_mode != ViewMode::Reader
            || self.document().is_none()
            || self.tab.annotation.is_text_editing()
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
        let Some((rect, page_size)) = self.tab.viewer.page_geometry(slot) else {
            return;
        };
        let vp = self.tab.viewer.viewport();
        let vis_x0 = rect.x.max(0.0);
        let vis_y0 = rect.y.max(0.0);
        let vis_x1 = (rect.x + rect.width).min(vp.width);
        let vis_y1 = (rect.y + rect.height).min(vp.height);
        let screen_center = if vis_x1 > vis_x0 && vis_y1 > vis_y0 {
            Point::new((vis_x0 + vis_x1) * 0.5, (vis_y0 + vis_y1) * 0.5)
        } else {
            rect.center()
        };
        let source = self.tab.viewer_order.source_at(slot);
        let rotation = self.tab.edits.current().rotation_of(source);
        let crop = self
            .tab
            .edits
            .current()
            .crop_of(source)
            .unwrap_or(crate::engine::NormalizedCrop::FULL);
        let view = PageView::new(
            rect,
            Size::new(page_size.width, page_size.height),
            rotation,
            crop,
        );

        match content {
            crate::annotation::clipboard::ClipboardContent::Image { width, height, png } => {
                if self.tab.annotation.insert_image_annotation(
                    source,
                    view,
                    screen_center,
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
                if self.tab.annotation.insert_pasted_text_annotation(
                    source,
                    view,
                    screen_center,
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
