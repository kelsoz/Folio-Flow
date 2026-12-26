//! Organizer grid events.

use iced::Task;

use super::super::Message;
use crate::ui::organizer;

impl super::super::App {
    pub(super) fn handle_organizer(&mut self, message: organizer::Message) -> Task<Message> {
        match message {
            organizer::Message::Frame {
                size,
                bounds,
                animating,
            } => {
                self.handle_organizer_frame(size, bounds, animating);
                Task::none()
            }
            organizer::Message::Scrolled(delta) => {
                let tab = &mut *self.tab;
                if self.hidden.scroll_inertia {
                    tab.organizer.wheel_by(delta, tab.viewer.page_count());
                } else {
                    tab.organizer.scroll_by(delta, tab.viewer.page_count());
                }
                Task::none()
            }
            organizer::Message::TrackpadWheel(delta) => {
                let tab = &mut *self.tab;
                let phase = super::super::native_window::current_scroll_phase();
                if self.hidden.scroll_inertia {
                    tab.organizer
                        .wheel_by_trackpad(delta, tab.viewer.page_count(), phase);
                } else if phase == crate::motion::TrackpadScrollPhase::Direct {
                    tab.organizer.scroll_by(delta, tab.viewer.page_count());
                }
                Task::none()
            }
            organizer::Message::ScrolledTo(offset) => {
                let tab = &mut *self.tab;
                tab.organizer.scroll_to(offset, tab.viewer.page_count());
                Task::none()
            }
            organizer::Message::Clicked {
                slot,
                modifiers,
                double_click,
            } => {
                self.handle_organizer_clicked(slot, modifiers, double_click);
                Task::none()
            }
            organizer::Message::Drag {
                source,
                slot,
                scroll,
                clone,
                commit,
            } => self.handle_organizer_drag(source, slot, scroll, clone, commit),
            organizer::Message::CancelDrag => {
                self.clone_drag_slot = None;
                if !self.document_busy() {
                    self.tab.order = self.tab.edits.current().order.clone();
                }
                Task::none()
            }
            organizer::Message::GridSize(track) => {
                self.handle_grid_size(track);
                Task::none()
            }
        }
    }
}
