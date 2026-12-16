//! View modes, immersive mode, sidebar, page organizer, navigation, zoom/fit, and find.

use super::super::*;

impl App {
    pub(super) fn handle_toggle_immersive(&mut self) {
        if self.dialog.is_none() {
            self.cancel_sidebar_resize();
            self.view_transition = None;
            self.immersive = !self.immersive;
            self.hover.clear();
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

    pub(super) fn handle_set_view(&mut self, mode: ViewMode) {
        self.clone_drag_slot = None;
        if mode == ViewMode::Organizer {
            let source = self.current_source();
            let tab = &mut *self.tab;
            tab.organizer
                .select(source, keyboard::Modifiers::default(), &tab.order);
            tab.organizer
                .reveal_source(source, tab.viewer.page_count(), &tab.order);
        }
        self.set_view(mode);
    }

    pub(super) fn handle_organizer_frame(
        &mut self,
        size: Size,
        bounds: Rectangle,
        animating: bool,
    ) {
        self.tab.organizer.drop_bounds = bounds;
        self.organizer_animating = animating;
        let tab = &mut *self.tab;
        tab.organizer
            .set_size(size, tab.viewer.page_count(), &tab.order);
    }

    pub(super) fn handle_organizer_clicked(
        &mut self,
        slot: u32,
        modifiers: keyboard::Modifiers,
        double_click: bool,
    ) {
        let source = self.tab.order.source_at(slot);
        if double_click {
            self.set_view(ViewMode::Reader);
            self.navigate(navigation::Request {
                destination: navigation::Destination::Source(source),
                effect: navigation::Effect::Immediate,
                record: false,
            });
        } else {
            let tab = &mut *self.tab;
            tab.organizer.select(source, modifiers, &tab.order);
            tab.organizer
                .reveal_source(source, tab.viewer.page_count(), &tab.order);
        }
    }

    fn organizer_drag_order(&self, source: u32, slot: u32) -> PageOrder {
        let mut order = self.tab.edits.current().order.clone();
        order.move_selection(source, slot, &self.tab.organizer.selected);
        order
    }

    pub(in crate::app) fn commit_local_page_drag(
        &mut self,
        source: u32,
        slot: u32,
        clone: bool,
        zone: file_drop::Zone,
    ) {
        if clone {
            let slot = slot.min(self.tab.viewer.page_count());
            self.start_clone_page(source, slot, zone);
        } else if !self.document_busy() {
            let mut next = self.tab.edits.current().clone();
            if zone == file_drop::Zone::Organizer {
                self.clone_drag_slot = None;
                next.order = self.organizer_drag_order(source, slot);
                // A no-op does not start an engine edit to replace a previous preview.
                self.tab.order = next.order.clone();
            } else {
                next.order.move_source(source, slot);
            }
            self.commit_edit(next);
        }
    }

    pub(super) fn handle_organizer_drag(
        &mut self,
        source: u32,
        slot: u32,
        scroll: f32,
        clone: bool,
        commit: bool,
    ) -> Task<Message> {
        if commit && self.sibling_windows && !self.document_busy() {
            let pages: Vec<u32> = if self.tab.organizer.selected.contains(&source)
                && self.tab.organizer.selected.len() > 1
            {
                self.tab
                    .edits
                    .current()
                    .order
                    .as_sources()
                    .iter()
                    .filter(|s| self.tab.organizer.selected.contains(s))
                    .filter_map(|s| self.tab.viewer_order.slot_of(*s))
                    .collect()
            } else {
                self.tab.viewer_order.slot_of(source).into_iter().collect()
            };
            if !pages.is_empty() {
                return Task::done(Message::PageDragCommit {
                    source,
                    slot,
                    clone,
                    zone: file_drop::Zone::Organizer,
                    pages,
                });
            }
        }
        if clone {
            let page_count = self.tab.viewer.page_count();
            let slot = slot.min(page_count);
            if !self.document_busy() {
                self.tab.order = self.tab.edits.current().order.clone();
                self.clone_drag_slot = Some((file_drop::Zone::Organizer, slot));
            }
            self.tab.organizer.scroll_by(scroll, page_count + 1);
            if commit {
                self.start_clone_page(source, slot, file_drop::Zone::Organizer);
            }
        } else {
            self.clone_drag_slot = None;
            let tab = &mut *self.tab;
            tab.organizer.scroll_by(scroll, tab.viewer.page_count());
            if commit {
                self.commit_local_page_drag(source, slot, false, file_drop::Zone::Organizer);
            } else if !self.document_busy() {
                self.tab.order = self.organizer_drag_order(source, slot);
            }
        }
        Task::none()
    }

    pub(super) fn handle_sidebar_pages_frame(
        &mut self,
        size: Size,
        bounds: Rectangle,
        animating: bool,
    ) {
        self.sidebar.drop_bounds = bounds;
        self.sidebar_animating = animating;
        let first_size = self.sidebar.set_pages_size(
            size,
            self.tab.viewer.page_count(),
            &self.tab.order,
            &self.tab.viewer_order,
        );
        if first_size
            && self.sidebar.open
            && let Some(source) = self.focus_source()
        {
            self.sidebar
                .reveal_source(source, &self.tab.order, &self.tab.viewer_order);
        }
    }

    pub(super) fn handle_sidebar_page_drag(
        &mut self,
        source: u32,
        slot: u32,
        scroll: f32,
        clone: bool,
        commit: bool,
    ) -> Task<Message> {
        let pages: Vec<u32> = self.tab.viewer_order.slot_of(source).into_iter().collect();
        if commit && self.sibling_windows && !self.document_busy() && !pages.is_empty() {
            return Task::done(Message::PageDragCommit {
                source,
                slot,
                clone,
                zone: file_drop::Zone::Sidebar,
                pages,
            });
        }
        if clone {
            let page_count = self.tab.viewer.page_count();
            let slot = slot.min(page_count);
            if !self.document_busy() {
                self.tab.order = self.tab.edits.current().order.clone();
                self.clone_drag_slot = Some((file_drop::Zone::Sidebar, slot));
            }
            self.sidebar
                .scroll_for_insertion(scroll, &self.tab.order, &self.tab.viewer_order);
            if commit {
                self.start_clone_page(source, slot, file_drop::Zone::Sidebar);
            }
        } else {
            self.clone_drag_slot = None;
            if !self.document_busy() {
                self.tab.order.move_source(source, slot);
            }
            self.sidebar
                .scroll_by(scroll, &self.tab.order, &self.tab.viewer_order);
            if commit {
                let mut next = self.tab.edits.current().clone();
                next.order.move_source(source, slot);
                self.commit_edit(next);
            }
        }
        Task::none()
    }

    pub(super) fn handle_sidebar_resize(&mut self, resize: sidebar::Resize) {
        match resize {
            sidebar::Resize::Begin => {
                if !self.immersive && self.sidebar.open {
                    self.view_transition = None;
                    self.gesture.sidebar_resize_origin = Some(self.sidebar.width);
                }
            }
            sidebar::Resize::Preview(requested) => {
                if !self.immersive && self.sidebar.open {
                    if self.gesture.sidebar_resize_origin.is_none() {
                        self.gesture.sidebar_resize_origin = Some(self.sidebar.width);
                    }
                    self.view_transition = None;
                    self.sidebar.width = self.normalize_sidebar_width(requested);
                    self.sync_reader_viewport();
                }
            }
            sidebar::Resize::Commit(requested) => {
                self.gesture.sidebar_resize_origin = None;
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
                self.gesture.sidebar_resize_origin = None;
                if self.sidebar.width.take().is_some() {
                    self.view_transition = None;
                    self.sync_reader_viewport();
                    self.persist_sidebar_width();
                }
            }
        }
    }

    pub(super) fn handle_grid_size(&mut self, track: f32) {
        self.tab.organizer.track = track.clamp(organizer::MIN_TRACK, organizer::MAX_TRACK);
        let tab = &mut *self.tab;
        tab.organizer.clamp(tab.viewer.page_count());

        if let Some(page) = self.tab.organizer.focused() {
            let tab = &mut *self.tab;
            tab.organizer
                .reveal_source(page, tab.viewer.page_count(), &tab.order);
        }
    }

    pub(super) fn handle_toggle_sidebar(&mut self) {
        if self.document().is_none() {
            return;
        }
        self.cancel_sidebar_resize();
        self.sidebar.open = !self.sidebar.open;
        self.motion.set_sidebar(self.sidebar.open);
        if self.sidebar.open
            && let Some(source) = self.focus_source()
        {
            self.sidebar
                .reveal_source(source, &self.tab.order, &self.tab.viewer_order);
        }
    }

    pub(super) fn handle_show_tab(&mut self, tab: sidebar::Tab) {
        self.sidebar.show(tab);
        if tab != sidebar::Tab::Pages {
            self.sidebar_animating = false;
        }
        if let Some(source) = self.focus_source() {
            self.sidebar
                .reveal_source(source, &self.tab.order, &self.tab.viewer_order);
        }
    }

    pub(super) fn handle_navigate_back(&mut self) {
        if self.dialog.is_none()
            && !self.presenting()
            && self.tab.view_mode == ViewMode::Reader
            && self.document().is_some()
        {
            self.navigate_back();
        }
    }

    pub(super) fn handle_navigate_forward(&mut self) {
        if self.dialog.is_none()
            && !self.presenting()
            && self.tab.view_mode == ViewMode::Reader
            && self.document().is_some()
        {
            self.navigate_forward();
        }
    }

    pub(super) fn handle_sidebar_scrolled(&mut self, viewport: iced::widget::scrollable::Viewport) {
        if !self.sidebar.scrolling() {
            self.sidebar.offset = viewport.absolute_offset().y;
        }
        self.sidebar.height = viewport.bounds().height;
    }

    pub(super) fn handle_page_submit(&mut self) -> Task<Message> {
        if let Ok(page) = self.tab.page_input.parse::<u32>() {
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
        iced::widget::operation::focus(iced::widget::Id::new("document"))
    }

    pub(super) fn handle_fit(&mut self, fit: Fit) {
        // Single-page fit buttons also reset an overscrolled canvas; on mixed-size
        // documents, clicking the active fit button on a differently sized page
        // refits to that page rather than toggling off to Manual.
        let next_fit =
            if self.tab.viewer.is_fitted_to_current(fit) && !self.tab.viewer.single_page_canvas() {
                Fit::Manual
            } else {
                fit
            };
        if next_fit == Fit::Manual {
            self.tab.viewer.set_fit(next_fit);
            self.view_transition = None;
        } else {
            self.animate_viewer_transition(|viewer| viewer.set_fit(next_fit));
        }
    }

    fn start_clone_page(&mut self, source: u32, slot: u32, zone: file_drop::Zone) {
        let Some(doc) = self.document().cloned() else {
            self.clone_drag_slot = None;
            return;
        };
        if self.tab.opening.is_some() || self.document_busy() {
            self.clone_drag_slot = None;
            return;
        }
        if self.tab.annotation.commit_text_edit() {
            self.record_annotation_undo();
        }
        let slot = slot.min(self.tab.edits.current().order.as_sources().len() as u32);
        let rotation = self.tab.edits.current().rotation_of(source);
        let request = self.tab.engine.clone_page(
            engine::EditRequest {
                doc: doc.id,
                sources: self.tab.edits.current().order.as_sources().to_vec(),
                rotations: self.tab.edits.current().rotations().collect(),
                crops: self.tab.edits.current().crops().collect(),
            },
            source,
            rotation,
            slot,
        );
        self.clone_drag_slot = Some((zone, slot));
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
}
