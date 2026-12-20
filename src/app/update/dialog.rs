//! Dialog-draft events. Theme, language, and other preferences stay on `App`.

use iced::Task;

use super::super::Message;
use crate::ui::dialog;

impl super::super::App {
    pub(super) fn handle_dialog(&mut self, message: dialog::Message) -> Task<Message> {
        match message {
            dialog::Message::Leave(choice) => self.handle_leave_choice(choice),
            dialog::Message::Ignore => Task::none(),
            dialog::Message::Merge(message) => self.handle_merge(message),
            #[cfg(windows)]
            dialog::Message::Print(message) => self.handle_print_dialog(message),
            dialog::Message::Close => {
                self.dialog_close();
                Task::none()
            }
            dialog::Message::Format(format) => {
                self.dialog_format(format);
                Task::none()
            }
            dialog::Message::Scope(scope) => {
                self.dialog_scope(scope);
                Task::none()
            }
            dialog::Message::Scale(scale) => {
                self.dialog_scale(scale);
                Task::none()
            }
            dialog::Message::ImagePdf(value) => {
                self.dialog_image_pdf(value);
                Task::none()
            }
            dialog::Message::Dpi(dpi) => {
                self.dialog_dpi(dpi);
                Task::none()
            }
            dialog::Message::Quality(quality) => {
                self.dialog_quality(quality);
                Task::none()
            }
            dialog::Message::Confirm => self.dialog_confirm(),
            dialog::Message::Destination {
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
        }
    }
}
