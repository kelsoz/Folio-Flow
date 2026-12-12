//! Tab-strip events. Tear-off and merge stay on the window host.

use iced::Task;

use super::super::Message;
use crate::ui::tabs;

impl super::super::App {
    pub(super) fn handle_tabs(&mut self, message: tabs::Message) -> Task<Message> {
        match message {
            tabs::Message::New => self.open_new_tab(),
            tabs::Message::CloseActive => {
                self.close_more_menu();
                let Some(index) = self.active_live_tab() else {
                    return Task::none();
                };
                if self.live_tab_count() == 1 {
                    self.request_leave(super::super::LeaveAction::Close)
                } else {
                    self.request_close_tab(index)
                }
            }
            tabs::Message::Select(id) => self
                .live_tab_index(id)
                .map_or_else(Task::none, |index| self.select_tab(index)),
            tabs::Message::Close(id) => self
                .live_tab_index(id)
                .map_or_else(Task::none, |index| self.request_close_tab(index)),
            tabs::Message::Scroll(delta) => {
                let track = tabs::WindowsTabTrack::for_window(self);
                self.tab_scroll_x = (track.offset + delta).clamp(0.0, track.max_offset());
                Task::none()
            }
            tabs::Message::Step(delta) => self.step_tab(delta),
            tabs::Message::SelectNumbered(number) => self.select_numbered_tab(number),
            tabs::Message::Hover { id, hovered } => {
                self.handle_tab_hover(id, hovered);
                Task::none()
            }
            tabs::Message::Press(id) => self
                .live_tab_index(id)
                .map_or_else(Task::none, |index| self.tab_press(index)),
            tabs::Message::DragMove(position) => self.tab_drag_move(position),
            tabs::Message::DragRelease => self.tab_drag_release(),
        }
    }
}
