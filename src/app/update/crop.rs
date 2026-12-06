//! Crop-session events.

use iced::Task;

use super::super::Message;
use crate::ui::crop;

impl super::super::App {
    pub(super) fn handle_crop(&mut self, message: crop::Message) -> Task<Message> {
        match message {
            crop::Message::Toggle => {
                self.handle_crop_toggle();
                Task::none()
            }
            crop::Message::Update(rect) => {
                if let Some(session) = &mut self.tab.crop {
                    session.rect = rect;
                }
                Task::none()
            }
            crop::Message::Scope(scope) => {
                if let Some(session) = &mut self.tab.crop {
                    session.scope = scope;
                }
                Task::none()
            }
            crop::Message::Reset => {
                self.handle_crop_reset();
                Task::none()
            }
            crop::Message::Apply => {
                self.handle_crop_apply();
                Task::none()
            }
            crop::Message::Cancel => {
                self.tab.crop = None;
                Task::none()
            }
        }
    }
}
