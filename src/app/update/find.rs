//! Find-bar events.

use iced::Task;

use super::super::{FindMessage, Message, ViewMode};

impl super::super::App {
    pub(super) fn handle_find(&mut self, message: FindMessage) -> Task<Message> {
        match message {
            FindMessage::Open => {
                self.close_more_menu();
                self.set_view(ViewMode::Reader);
                self.open_find()
            }
            FindMessage::Input(query) => {
                self.tab.find.query = query;
                self.search();
                Task::none()
            }
            FindMessage::Submit => self.handle(Message::Find(FindMessage::Step(
                super::super::step_match(&self.modifiers),
            ))),
            FindMessage::Step(direction) => {
                self.tab.viewer.step_match(direction);
                Task::none()
            }
        }
    }
}
