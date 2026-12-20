//! Direct export of the current paper layout, independent of the spooler.
use super::super::*;
use crate::ui::dialog::print::Message as Print;

fn event(message: Print) -> Message {
    Message::Dialog(dialog::Message::Print(message))
}

impl App {
    pub(super) fn handle_print_pdf(&mut self, message: Print) -> Task<Message> {
        let serial = self.jobs.dialog_serial;
        let lang = self.language;
        let Some(doc) = self.tab.viewer.document() else {
            return Task::none();
        };
        let Some(state) = self
            .dialog
            .as_mut()
            .and_then(|d| d.print.as_mut())
            .filter(|state| state.doc == doc.id && self.dialog_motion.to > 0.0)
        else {
            return Task::none();
        };
        match message {
            Print::SaveLayout | Print::SaveComments
                if state.can_save_layout()
                    || (matches!(message, Print::SaveComments)
                        && !state.busy()
                        && state.plan.is_some()) =>
            {
                let comments = matches!(message, Print::SaveComments);
                state.comments = comments;
                state.choosing = true;
                state.error = None;
                let stem = doc
                    .suggested_path()
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy();
                let suffix = if comments {
                    lang.pick("注释小结", "comments")
                } else {
                    lang.pick("打印排版", "print-layout")
                };
                let filename = format!("{stem}-{suffix}.pdf");
                let title = if comments {
                    lang.pick("保存注释小结", "Save comment summary")
                } else {
                    lang.pick("保存排版 PDF", "Save layout PDF")
                };
                let directory = doc.path.parent().map(PathBuf::from);
                return Task::perform(
                    async move {
                        let mut dialog = rfd::AsyncFileDialog::new()
                            .set_title(title)
                            .set_file_name(filename)
                            .add_filter(lang.pick("PDF 文档", "PDF Document"), &["pdf"]);
                        if let Some(path) = directory {
                            dialog = dialog.set_directory(path);
                        }
                        dialog
                            .save_file()
                            .await
                            .map(|file| file.path().to_path_buf())
                    },
                    move |path| event(Print::SaveTo(serial, path)),
                );
            }
            Print::SaveTo(id, dest) if id == serial && state.choosing => {
                state.choosing = false;
                let (Some(mut path), Some(plan)) = (dest, state.plan.clone()) else {
                    return Task::none();
                };
                if path.extension().is_none() {
                    path.set_extension("pdf");
                }
                let mut protected = self
                    .tab_slots
                    .iter()
                    .filter_map(|slot| slot.effective_path(&self.tab).map(PathBuf::from))
                    .collect::<Vec<_>>();
                if !doc.untitled() {
                    protected.push(doc.path.clone());
                }
                let summary = state.comments.then(|| engine::impose::Summary {
                    pages: state.pages(),
                    name: doc
                        .suggested_path()
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    lang,
                });
                let output = engine::impose::Output {
                    plan,
                    appearance: state.appearance,
                    annotations: state.annotations.clone(),
                    engine: self.tab.engine.clone(),
                    doc: doc.id,
                    protected,
                };
                let cancel = Arc::new(AtomicBool::new(false));
                state.saving = Some(cancel.clone());
                state.saved_sides = 0;
                let (sender, receiver) = mpsc::unbounded();
                let job = std::thread::Builder::new()
                    .name("pdf-layout".into())
                    .spawn(move || {
                        let result = output
                            .write(&path, &cancel, summary.as_ref(), |done| {
                                let _ = sender.unbounded_send(Print::Saving(serial, done));
                            })
                            .map(|_| path);
                        let _ = sender.unbounded_send(Print::Saved(serial, result));
                    });
                if let Err(error) = job {
                    state.saving = None;
                    state.error = Some(error.to_string());
                    return Task::none();
                }
                return Task::run(receiver, event);
            }
            Print::Saving(id, done) if id == serial && state.saving.is_some() => {
                state.saved_sides = done
            }
            Print::Saved(id, result) if id == serial && state.saving.is_some() => {
                let cancelled = state.saving.take().unwrap().load(Ordering::Acquire);
                match result {
                    Ok(path) => {
                        self.dialog_close();
                        return self.open_in_tab(path);
                    }
                    Err(_) if cancelled => self.dialog_close(),
                    Err(error) => state.error = Some(error),
                }
            }
            _ => {}
        }
        Task::none()
    }
}
