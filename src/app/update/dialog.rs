//! Dialog-draft events. Theme, language, and other preferences stay on `App`.

use iced::Task;

use super::super::Message;
use crate::ui::dialog;

impl super::super::App {
    pub(super) fn handle_dialog(&mut self, message: dialog::Message) -> Task<Message> {
        match message {
            dialog::Message::Leave(choice) => self.handle_leave_choice(choice),
            dialog::Message::Password(value) => {
                if let Some(pw) = self.dialog.as_mut().and_then(|d| d.password.as_mut()) {
                    pw.value = value.0;
                    pw.wrong_password = false;
                }
                Task::none()
            }
            dialog::Message::SubmitPassword => {
                let submitted = self
                    .dialog
                    .as_mut()
                    .filter(|d| d.kind == dialog::Kind::Password)
                    .and_then(|d| d.password.as_mut())
                    .filter(|pw| !pw.value.is_empty())
                    .map(|pw| (pw.path.clone(), std::mem::take(&mut pw.value)));
                if let Some((path, password)) = submitted {
                    self.open_with_password(path, Some(password));
                }
                Task::none()
            }
            dialog::Message::Ignore => Task::none(),
            #[cfg(windows)]
            dialog::Message::Print(message) => self.handle_print_dialog(message),
            dialog::Message::Close => {
                if self
                    .dialog
                    .as_ref()
                    .is_some_and(|d| d.kind == dialog::Kind::Password)
                {
                    return self.cancel_password_dialog();
                }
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
            dialog::Message::CompressionMethod(value) => {
                self.dialog_compression_method(value);
                Task::none()
            }
            dialog::Message::SmartPreset(preset) => {
                if let Some(dialog) = &mut self.dialog
                    && dialog.smart_preset != preset
                {
                    dialog.smart_stage = None;
                    dialog.smart_preset = preset;
                }
                Task::none()
            }
            dialog::Message::SmartPrepare => {
                self.dialog_smart_prepare();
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
